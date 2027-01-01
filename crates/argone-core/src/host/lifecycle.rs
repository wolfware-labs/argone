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

/// The run that was asked and the change it was asked about.
/// Keep this value for the finish. It can outlive the answer.
pub struct Asked {
    module: ModuleId,
    load: LoadId,
    change: Change,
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
    fn guest(&self) -> GuestChange {
        match self {
            Self::Tab { id, .. } => GuestChange::Tab(*id),
            Self::Modules(ids) => {
                GuestChange::Modules(ids.iter().map(|id| id.as_str().to_owned()).collect())
            }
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
        mut ctx: Access<'_, State>,
        instance: Instance,
        name: &str,
    ) -> wasmtime::Result<Option<TypedFunc<P, R>>> {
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
    /// Ask a module to save what it can. A missing run or a tab from an
    /// earlier run gives `None`. Keep the question for [`Self::finish_change`]
    /// and treat every error in the answer as unresponsive.
    pub fn prepare_change(
        &self,
        module: &ModuleId,
        change: &Change,
    ) -> Option<(Asked, Answer<Unsaved>)> {
        let target = match change {
            Change::Tab { load, .. } => Some(*load),
            Change::Modules(_) => None,
        };
        let (load, may_have_hook) = self.lifecycle_run(module, target)?;
        let asked = Asked {
            module: module.clone(),
            load,
            change: change.clone(),
        };
        if !may_have_hook {
            return Some((asked, Box::pin(async { Ok(Unsaved::default()) })));
        }
        let change = change.guest();
        let answer = self.request(
            module,
            Source::Running(load),
            change.bytes(),
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let prepare = cx.with(|mut ctx| {
                        if let GuestChange::Tab(id) = &change
                            && !ctx.data_mut().has_tab(*id)
                        {
                            return Ok(None);
                        }
                        GuestChange::function(ctx, instance, "prepare")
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
        );
        Some((asked, answer))
    }

    /// Tell the run that was asked whether the change was canceled.
    /// Retry with the same question after [`RequestError::Busy`]. If the
    /// run ended, the answer is [`RequestError::Unavailable`].
    pub fn finish_change(&self, asked: &Asked, canceled: bool) -> Answer<()> {
        match self.lifecycle_run(&asked.module, Some(asked.load)) {
            None => return Box::pin(async { Err(RequestError::Unavailable) }),
            Some((_, false)) => return Box::pin(async { Ok(()) }),
            Some((_, true)) => {}
        }
        let change = asked.change.guest();
        self.request(
            &asked.module,
            Source::Running(asked.load),
            change.bytes().saturating_add(VALUE_BYTES),
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let finish = cx.with(|ctx| GuestChange::function(ctx, instance, "finish"))?;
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
