//! Ask a running module about unsaved work before a change.

use super::{Answer, Host, RequestError, Source, State};
use argone_abi::VALUE_BYTES;
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use argone_policy::text::shorten;
use wasmtime::component::{
    Access, ComponentNamedList, ComponentType, Instance, Lift, Lower, TypedFunc,
};

const MAX_NAMES: usize = 100;

/// What is about to close or stop.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Change {
    /// A tab in the receiving module's run.
    Tab { load: LoadId, id: u64 },
    /// Modules that will stop, possibly including the receiver.
    Modules(Vec<ModuleId>),
}

/// What the module could not save. An empty list means ready.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct Unsaved {
    /// The first 100 names, each on one line.
    pub names: Vec<String>,
    /// How many more names the module returned.
    pub more: usize,
}

#[derive(ComponentType, Lower)]
#[component(variant)]
enum GuestChange {
    #[component(name = "tab")]
    Tab(u64),
    #[component(name = "modules")]
    Modules(Vec<String>),
}

fn list_bytes<'a>(names: impl Iterator<Item = &'a str>) -> usize {
    names.fold(VALUE_BYTES, |bytes, name| {
        bytes.saturating_add(VALUE_BYTES).saturating_add(name.len())
    })
}

impl Change {
    fn guest(&self) -> (GuestChange, Option<LoadId>) {
        match self {
            Self::Tab { id, load } => (GuestChange::Tab(*id), Some(*load)),
            Self::Modules(ids) => (
                GuestChange::Modules(ids.iter().map(|id| id.as_str().to_owned()).collect()),
                None,
            ),
        }
    }
}

impl GuestChange {
    fn bytes(&self) -> usize {
        VALUE_BYTES.saturating_add(match self {
            Self::Tab(_) => VALUE_BYTES,
            Self::Modules(ids) => list_bytes(ids.iter().map(String::as_str)),
        })
    }

    fn function<P: ComponentNamedList + Lower, R: ComponentNamedList + Lift>(
        &self,
        mut ctx: Access<'_, State>,
        instance: Instance,
        load: Option<LoadId>,
        name: &str,
    ) -> wasmtime::Result<Option<TypedFunc<P, R>>> {
        if matches!(self, Self::Tab(_)) && load != Some(ctx.data_mut().load()) {
            return Ok(None);
        }
        let Some(interface) =
            instance.get_export_index(&mut ctx, None, "argone:core/lifecycle@0.1.0")
        else {
            return Ok(None);
        };
        let function = instance
            .get_export_index(&mut ctx, Some(&interface), name)
            .ok_or_else(|| wasmtime::Error::msg(format!("missing lifecycle function {name}")))?;
        instance.get_typed_func(ctx, function).map(Some)
    }
}

impl Host {
    /// Ask a module to save what it can. Only a module without a run gives
    /// `None`. Treat every error from a queued question as unresponsive.
    pub fn prepare_change(&self, module: &ModuleId, change: &Change) -> Option<Answer<Unsaved>> {
        if !self.may_have_hook(module)? {
            return Some(Box::pin(async { Ok(Unsaved::default()) }));
        }
        let (change, load) = change.guest();
        Some(self.request(
            module,
            Source::Running,
            change.bytes(),
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let prepare = cx.with(|mut ctx| {
                        if let GuestChange::Tab(id) = &change
                            && !ctx.data_mut().has_tab(*id)
                        {
                            return Ok(None);
                        }
                        change.function(ctx, instance, load, "prepare")
                    })?;
                    let Some(prepare) = prepare else {
                        cx.with(|mut ctx| ctx.data_mut().take_caller(caller))?;
                        return Ok((Unsaved::default(), 0));
                    };
                    let (reply,): (Vec<String>,) =
                        prepare.call_concurrent(cx, (caller, change)).await?;
                    let bytes = list_bytes(reply.iter().map(String::as_str));
                    let unsaved = Unsaved {
                        names: reply
                            .iter()
                            .take(MAX_NAMES)
                            .map(|name| shorten(name))
                            .collect(),
                        more: reply.len().saturating_sub(MAX_NAMES),
                    };
                    Ok((unsaved, bytes))
                })
            }),
        ))
    }

    /// Tell a module that stayed open whether the change was canceled.
    pub fn finish_change(&self, module: &ModuleId, change: &Change, canceled: bool) -> Answer<()> {
        match self.may_have_hook(module) {
            None => return Box::pin(async { Err(RequestError::Unavailable) }),
            Some(false) => return Box::pin(async { Ok(()) }),
            Some(true) => {}
        }
        let (change, load) = change.guest();
        self.request(
            module,
            Source::Running,
            change.bytes().saturating_add(VALUE_BYTES),
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let finish = cx.with(|ctx| change.function(ctx, instance, load, "finish"))?;
                    if let Some(finish) = finish {
                        let () = finish
                            .call_concurrent(cx, (caller, change, canceled))
                            .await?;
                    } else {
                        cx.with(|mut ctx| ctx.data_mut().take_caller(caller))?;
                    }
                    Ok(((), 0))
                })
            }),
        )
    }
}
