//! Keep one checked file and at most one current run per module.

use super::activity::{self, Activity, Running};
use super::log::{Log, Output};
use super::module::Mailbox;
use super::native::{Linked, Native};
use super::permit::Budget;
use super::request::{Caller, Request};
use super::{
    Answer, Call, CodeCache, Ended, Limits, Module, Permit, Permits, RequestError, State,
    TimedEngine, contract, start,
};
use argone_abi::Callers;
use argone_policy::access::Access;
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::manifest::{Contract, Manifest};
use argone_policy::module::{Identity, ModuleId};
use argone_policy::module_file::{FileError, ModuleFile};
use argone_policy::registry::{Cause, LoadId, Registry, Selection, Start};
use argone_policy::signer::TrustedKeys;
use futures_util::task::AtomicWaker;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::pin::Pin;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use wasmtime::component::{Component, Linker};

/// What prompted a request, which account pays and whether a restart is allowed.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    /// A user action may restart a module that has ended.
    User,
    /// Background work from the core may start a module for the first time.
    Core,
    /// A module's host function supplies its identity and load from the store.
    Module {
        caller: &'a ModuleId,
        load: LoadId,
        chain: &'a Chain,
    },
}

struct Reserved {
    mailbox: Mailbox,
    request: Arc<Request>,
    chain: Chain,
}

enum StartError {
    Request(RequestError),
    Launch(std::io::Error),
}

impl From<RequestError> for StartError {
    fn from(error: RequestError) -> Self {
        Self::Request(error)
    }
}

/// The files, linked modules, initial selection and grants for one workbench.
pub struct Modules {
    /// Linked modules indexed by ID. A file with the same ID is refused.
    pub native: BTreeMap<ModuleId, Native>,
    /// Module files indexed by their expected IDs.
    pub files: BTreeMap<ModuleId, PathBuf>,
    /// Enabled modules and any choices among service providers.
    pub selection: Selection,
    /// The host registers each linked module and each verified file with this grants store.
    pub access: Access,
}

/// One workbench. Dropping its last handle stops every module.
#[derive(Clone)]
pub struct Host(Arc<Workbench>);

type Link = dyn Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync;
type Report = dyn Fn(&ModuleId, Ended) + Send + Sync;

struct Workbench {
    #[cfg(test)]
    streams: Mutex<(usize, usize)>,
    #[cfg(test)]
    buffers: Mutex<Vec<Weak<AtomicUsize>>>,
    #[cfg(test)]
    results: Arc<()>,
    access: Arc<Access>,
    callers: Callers,
    native: BTreeMap<ModuleId, Arc<Linked>>,
    engine: TimedEngine,
    limits: Limits,
    code: Option<Arc<CodeCache>>,
    link: Arc<Link>,
    report: Arc<Report>,
    core: Permits,
    table: Mutex<Table>,
}

struct Table {
    registry: Registry,
    entries: BTreeMap<ModuleId, Entry>,
}

pub(super) struct Service {
    pub identity: Identity,
    pub contract: Contract,
    pub native: Option<Arc<Linked>>,
}

impl Table {
    fn subscribers(&self, event: &str) -> impl Iterator<Item = &ModuleId> {
        self.registry.available().filter(move |id| {
            self.entries.get(*id).is_some_and(|entry| {
                entry
                    .file
                    .manifest()
                    .subscriptions
                    .iter()
                    .any(|name| name.as_str() == event)
            })
        })
    }

    fn run_mut(&mut self, id: &ModuleId, load: LoadId) -> Option<&mut Run> {
        self.entries
            .get_mut(id)?
            .run
            .as_mut()
            .filter(|run| run.load == load)
    }

    fn current(&self, id: &ModuleId, load: LoadId) -> Result<&Entry, RequestError> {
        self.entries
            .get(id)
            .filter(|entry| entry.run.as_ref().is_some_and(|run| run.load == load))
            .ok_or(RequestError::Unavailable)
    }
}

struct Entry {
    file: Arc<ModuleFile>,
    account: Permits,
    inbox: Permits,
    missed: Arc<AtomicBool>,
    log: Arc<Log>,
    run: Option<Run>,
}

impl Entry {
    fn take_run(&mut self) -> Option<Run> {
        // A late refusal by this run cannot mark the next one.
        self.missed = Arc::default();
        self.run.take()
    }
}

struct Run {
    load: LoadId,
    module: Module,
    waits: Waits,
}

/// The run drops its module before interrupting the answers it still holds.
#[derive(Default)]
struct Waits {
    next: u64,
    slots: BTreeMap<u64, Box<dyn FnOnce() + Send>>,
}

impl Drop for Waits {
    fn drop(&mut self) {
        for interrupt in std::mem::take(&mut self.slots).into_values() {
            interrupt();
        }
    }
}

struct Awaited<T> {
    host: Weak<Workbench>,
    caller: ModuleId,
    load: LoadId,
    id: u64,
    slot: Arc<Mutex<Option<Answer<T>>>>,
    waker: Arc<AtomicWaker>,
}

impl<T> Future for Awaited<T> {
    type Output = Result<T, RequestError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.waker.register(cx.waker());
        match self.slot.lock().unwrap().as_mut() {
            Some(answer) => answer.as_mut().poll(cx),
            None => Poll::Ready(Err(RequestError::Interrupted)),
        }
    }
}

impl<T> Drop for Awaited<T> {
    fn drop(&mut self) {
        if let Some(host) = self.host.upgrade() {
            let mut table = host.table.lock().unwrap();
            let interrupt = table
                .run_mut(&self.caller, self.load)
                .and_then(|run| run.waits.slots.remove(&self.id));
            drop(table);
            drop(interrupt);
        }
    }
}

pub(crate) struct Origin {
    pub identity: Identity,
    pub load: LoadId,
    pub(super) log: Arc<Log>,
    host: Weak<Workbench>,
}

impl Origin {
    pub fn host(&self) -> Option<Host> {
        self.host.upgrade().map(Host)
    }

    #[cfg(test)]
    pub fn isolated() -> Self {
        use std::collections::BTreeSet;

        let id: ModuleId = "test.module".parse().unwrap();
        let mut registry = Registry::new(
            BTreeMap::from([(id.clone(), BTreeSet::new())]),
            &Selection {
                enabled: BTreeSet::from([id.clone()]),
                ..Selection::default()
            },
        );
        let Start::Load(load) = registry.begin_load(&id, Cause::User) else {
            unreachable!()
        };
        Self {
            identity: Identity::new(id, argone_policy::module::Owner::Argone).unwrap(),
            load,
            log: Arc::new(Log::new(Limits::default().log)),
            host: Weak::new(),
        }
    }
}

impl Host {
    /// Read and check files off the UI thread. Refused files are returned in
    /// ID order. The others can start on their first request.
    /// Pass `None` for `code` to compile each module at every start.
    ///
    /// The module thread calls `link` before instantiation. Each run reports
    /// once after cleanup, even after replacement. If a thread cannot start,
    /// the requesting thread reports the failure. Neither callback holds the
    /// table lock. Avoid capturing the host in either callback.
    pub fn new(
        engine: TimedEngine,
        modules: Modules,
        limits: Limits,
        code: Option<CodeCache>,
        link: impl Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync + 'static,
        report: impl Fn(&ModuleId, Ended) + Send + Sync + 'static,
    ) -> (Self, Vec<(ModuleId, FileError)>) {
        let Modules {
            files,
            native,
            selection,
            mut access,
        } = modules;
        let budget = Budget::new(limits.total_bytes, files.len() + 1);
        let events = Budget::new(limits.total_event_bytes, files.len());
        let keys = TrustedKeys::built_in();
        let mut errors = Vec::new();
        let mut catalog = BTreeMap::new();
        let mut entries = BTreeMap::new();
        let mut linked = BTreeMap::new();
        for (id, module) in native {
            access.add_built_in(id.clone());
            let module = Linked::new(id.clone(), module, limits.unfinished);
            catalog.insert(id.clone(), module.services());
            linked.insert(id, Arc::new(module));
        }
        for (id, path) in files {
            if linked.contains_key(&id) {
                errors.push((id, FileError::BuiltInId));
                continue;
            }
            match ModuleFile::read(path, &id, &keys, limits.file) {
                Ok(file) => {
                    access.add(file.identity(), file.manifest().capabilities.clone());
                    catalog.insert(
                        id.clone(),
                        file.manifest()
                            .services
                            .iter()
                            .map(|service| service.name.to_string())
                            .collect(),
                    );
                    entries.insert(
                        id,
                        Entry {
                            file: Arc::new(file),
                            account: Permits::new(limits.requests, &budget),
                            inbox: Permits::new(limits.events, &events),
                            missed: Arc::default(),
                            log: Arc::new(Log::new(limits.log)),
                            run: None,
                        },
                    );
                }
                Err(error) => errors.push((id, error)),
            }
        }
        let table = Table {
            registry: Registry::new(catalog, &selection),
            entries,
        };
        let host = Self(Arc::new(Workbench {
            #[cfg(test)]
            streams: Mutex::default(),
            #[cfg(test)]
            buffers: Mutex::default(),
            #[cfg(test)]
            results: Arc::default(),
            access: Arc::new(access),
            callers: Callers::default(),
            native: linked,
            engine,
            limits,
            code: code.map(Arc::new),
            link: Arc::new(link),
            report: Arc::new(report),
            core: Permits::new(limits.requests, &budget),
            table: Mutex::new(table),
        }));
        (host, errors)
    }

    /// Verified identities and manifests of enabled module files in ID order, even before they run.
    pub fn manifests(&self) -> Vec<(Identity, Manifest)> {
        let table = self.0.table.lock().unwrap();
        table
            .registry
            .enabled()
            .filter_map(|id| table.entries.get(id))
            .map(|entry| {
                let file = &entry.file;
                (file.identity().clone(), file.manifest().clone())
            })
            .collect()
    }

    pub(super) fn declares_command(&self, module: &ModuleId, command: &str) -> bool {
        let table = self.0.table.lock().unwrap();
        table.entries.get(module).is_some_and(|entry| {
            entry
                .file
                .manifest()
                .commands
                .iter()
                .any(|item| item.id == command)
        })
    }

    pub(super) fn provider(&self, service: &ContractName) -> Option<Service> {
        let table = self.0.table.lock().unwrap();
        let id = table.registry.provider(service.as_str())?;
        if let Some(native) = self.0.native.get(id) {
            return Some(Service {
                identity: native.identity.clone(),
                contract: native.contract(service)?.clone(),
                native: Some(native.clone()),
            });
        }
        let file = &table.entries[id].file;
        let contract = file
            .manifest()
            .services
            .iter()
            .find(|item| item.name == *service)?;
        Some(Service {
            identity: file.identity().clone(),
            contract: contract.clone(),
            native: None,
        })
    }

    pub(super) fn native_callers(&self) -> &Callers {
        &self.0.callers
    }

    pub(super) fn access(&self) -> &Arc<Access> {
        &self.0.access
    }

    /// Services with several enabled providers and no choice, in name order.
    pub fn conflicts(&self) -> Vec<String> {
        let table = self.0.table.lock().unwrap();
        table
            .registry
            .conflicts()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    /// Available candidates in ID order. Never pick a provider for a call
    /// from this list. It makes no permission check.
    pub fn providers(&self, service: &str) -> Vec<ModuleId> {
        self.0
            .table
            .lock()
            .unwrap()
            .registry
            .providers(service)
            .cloned()
            .collect()
    }

    /// Each available subscriber starts its own chain. This makes no permission check.
    pub fn subscriptions(&self, event: &str) -> Vec<Chain> {
        let table = self.0.table.lock().unwrap();
        table
            .subscribers(event)
            .map(|id| Chain::begin(table.entries[id].file.identity()))
            .collect()
    }

    fn prepare_event(
        &self,
        event: &str,
        publisher: &ModuleId,
        load: LoadId,
        chain: &Chain,
        bytes: usize,
    ) -> Result<(Chain, BTreeSet<Capability>), RequestError> {
        let table = self.0.table.lock().unwrap();
        let entry = table.current(publisher, load)?;
        if bytes > self.0.limits.events.bytes_per_peer {
            return Err(RequestError::TooLarge);
        }
        let contract = entry
            .file
            .manifest()
            .events
            .iter()
            .find(|item| item.name.as_str() == event)
            .ok_or(RequestError::NotAllowed)?;
        let needed = contract
            .requires
            .union(&contract.reveals)
            .cloned()
            .collect();
        Ok((chain.pass_to(entry.file.identity()), needed))
    }

    /// Publish an event without waiting for the subscribers. Take the publisher,
    /// load and caller chain from the store. Run off the UI thread because
    /// this can read the grants file.
    ///
    /// The host adds the publisher to the chain if it is missing.
    /// Return [`RequestError::NotAllowed`] if the publisher did not declare
    /// the event or its chain fails the check for `requires` and `reveals`.
    /// Skip each subscriber whose own chain fails the same check without
    /// marking the event as missed.
    ///
    /// The host reads the flag for missed events when the delivery runs.
    /// The flag can therefore include an event published after this one.
    /// This is safe because the subscriber reads the current state.
    ///
    /// `call` runs once per delivery on the subscriber's thread. A panic in
    /// `call` ends that subscriber. A `call` that always panics ends every
    /// subscriber it reaches.
    pub fn publish(
        &self,
        event: &str,
        publisher: &ModuleId,
        load: LoadId,
        chain: &Chain,
        bytes: usize,
        call: impl Fn(bool) -> Call<()> + Send + Sync + 'static,
    ) -> Result<(), RequestError> {
        let (chain, needed) = self.prepare_event(event, publisher, load, chain, bytes)?;
        let allows = |chain: &Chain| self.access().check(chain, &needed).is_ok();
        if !allows(&chain) {
            return Err(RequestError::NotAllowed);
        }
        let allowed: BTreeSet<_> = self
            .subscriptions(event)
            .iter()
            .filter(|chain| allows(chain))
            .map(|chain| chain.modules()[0].id().clone())
            .collect();
        let mut table = self.0.table.lock().unwrap();
        table.current(publisher, load)?;
        let subscribers: Vec<_> = table
            .subscribers(event)
            .filter(|id| allowed.contains(id))
            .cloned()
            .collect();
        let mut deliveries = Vec::new();
        let mut failed = Vec::new();
        for id in subscribers {
            let entry = &table.entries[&id];
            let mark = entry.missed.clone();
            let Ok(permit) = entry.inbox.take(publisher.clone(), bytes) else {
                mark.store(true, Ordering::Relaxed);
                continue;
            };
            match self.reserve(&mut table, &id, Cause::Background, Some(&chain), permit) {
                Ok(delivery) => deliveries.push((delivery, mark)),
                Err(StartError::Request(RequestError::Busy)) => mark.store(true, Ordering::Relaxed),
                Err(StartError::Request(_)) => {}
                Err(StartError::Launch(error)) => failed.push((id, error)),
            }
        }
        drop(table);
        for (id, error) in failed {
            self.launch_failed(&id, error);
        }
        let call = Arc::new(call);
        for (delivery, mark) in deliveries {
            let call = call.clone();
            let missed = mark.clone();
            drop(delivery.mailbox.deliver(
                delivery.request,
                delivery.chain,
                Box::new(move |cx, instance, caller| {
                    call(missed.swap(false, Ordering::Relaxed))(cx, instance, caller)
                }),
                Caller::Event(mark),
            ));
        }
        Ok(())
    }

    /// Read a known module's output, even if the module has stopped.
    pub fn output(&self, module: &ModuleId) -> Option<Output> {
        let table = self.0.table.lock().unwrap();
        let log = table.entries.get(module)?.log.clone();
        drop(table);
        Some(log.read())
    }

    /// One reading for each loading or running module, in ID order.
    pub fn activity(&self) -> Vec<Activity> {
        let table = self.0.table.lock().unwrap();
        let running = table
            .entries
            .iter()
            .filter_map(|(id, entry)| {
                let run = entry.run.as_ref()?;
                Some((
                    id.clone(),
                    Running {
                        load: run.load,
                        loading: !table.registry.is_active(id),
                        mailbox: run.module.mailbox.clone(),
                    },
                ))
            })
            .collect();
        drop(table);
        activity::snapshot(
            running,
            &self.0.native,
            self.0.limits.unfinished,
            self.0.engine.now(),
        )
    }

    /// Stop and start the module only when the user asks. Restarting loses
    /// unsaved work in this module. Disabled modules stay disabled.
    pub fn restart(&self, module: &ModuleId) {
        self.stop(module);
        let mut table = self.0.table.lock().unwrap();
        let result = self.start(&mut table, module, Cause::User);
        drop(table);
        if let Err(StartError::Launch(error)) = result {
            self.launch_failed(module, error);
        }
    }

    /// Stop the current run without waiting for its thread to end.
    pub fn stop(&self, module: &ModuleId) {
        let mut table = self.0.table.lock().unwrap();
        if table.registry.stop(module) {
            let run = table.entries.get_mut(module).unwrap().take_run();
            drop(table);
            drop(run);
        }
    }

    /// Apply provider choices and enabled modules together. Stop modules turned off.
    pub fn select(&self, selection: &Selection) {
        let mut table = self.0.table.lock().unwrap();
        let stopped: Vec<_> = table
            .registry
            .select(selection)
            .into_iter()
            .filter_map(|id| table.entries.get_mut(&id).unwrap().take_run())
            .collect();
        drop(table);
        drop(stopped);
    }

    /// Queue work even while the receiver loads. Only user actions can restart
    /// a module that has ended. This makes no permission check.
    pub fn request<T: Send + 'static>(
        &self,
        receiver: &ModuleId,
        source: Source<'_>,
        bytes: usize,
        call: Call<T>,
    ) -> Answer<T> {
        let Ok(answer) = self.request_with_buffers(receiver, source, bytes, 0, |_| {
            Ok::<_, std::convert::Infallible>(call)
        });
        answer
    }

    pub(super) fn request_with_buffers<T: Send + 'static, E>(
        &self,
        receiver: &ModuleId,
        source: Source<'_>,
        bytes: usize,
        buffers: usize,
        make_call: impl FnOnce(&Arc<Request>) -> Result<Call<T>, E>,
    ) -> Result<Answer<T>, E> {
        let mut table = self.0.table.lock().unwrap();
        let prepared = self.prepare(&mut table, receiver, source, bytes, buffers);
        drop(table);
        let error = match prepared {
            Ok(delivery) => {
                let call = make_call(&delivery.request)?;
                let sender = match source {
                    Source::Module { caller, load, .. } => Caller::Module(caller.clone(), load),
                    Source::User | Source::Core => Caller::Core,
                };
                let answer =
                    delivery
                        .mailbox
                        .deliver(delivery.request, delivery.chain, call, sender);
                return Ok(match source {
                    Source::Module { caller, load, .. } => self.track(caller, load, answer),
                    Source::User | Source::Core => answer,
                });
            }
            Err(StartError::Request(error)) => error,
            Err(StartError::Launch(error)) => {
                self.launch_failed(receiver, error);
                RequestError::Unavailable
            }
        };
        Ok(Box::pin(async move { Err(error) }))
    }

    fn track<T: Send + 'static>(
        &self,
        caller: &ModuleId,
        load: LoadId,
        answer: Answer<T>,
    ) -> Answer<T> {
        let mut table = self.0.table.lock().unwrap();
        // The caller can end after we reserve the request but before we list its answer.
        let Some(run) = table.run_mut(caller, load) else {
            drop(table);
            return Box::pin(async { Err(RequestError::Interrupted) });
        };
        let id = run.waits.next;
        run.waits.next += 1;
        let awaited = Awaited {
            host: Arc::downgrade(&self.0),
            caller: caller.clone(),
            load,
            id,
            slot: Arc::new(Mutex::new(Some(answer))),
            waker: Arc::default(),
        };
        let slot = awaited.slot.clone();
        let waker = awaited.waker.clone();
        let end = run.module.end().clone();
        run.waits.slots.insert(
            id,
            Box::new(move || {
                let answer = slot.lock().unwrap().take();
                end.discard(answer);
                let _ = end.attempt(|| {
                    waker.wake();
                    Ok(())
                });
            }),
        );
        drop(table);
        Box::pin(awaited)
    }

    pub(super) fn native_request(
        &self,
        provider: &Linked,
        caller: &ModuleId,
        load: LoadId,
        bytes: usize,
        buffers: usize,
    ) -> Result<Arc<Request>, RequestError> {
        let table = self.0.table.lock().unwrap();
        let sender = table.current(caller, load)?;
        let provider_id = provider.identity.id();
        if !table.registry.available().any(|id| id == provider_id) {
            return Err(RequestError::Unavailable);
        }
        let permit = sender
            .account
            .take_with_buffers(provider_id.clone(), bytes, buffers)?;
        provider.requests.reserve(permit)
    }

    fn prepare(
        &self,
        table: &mut Table,
        receiver: &ModuleId,
        source: Source<'_>,
        bytes: usize,
        buffers: usize,
    ) -> Result<Reserved, StartError> {
        let (payer, cause, chain) = match source {
            Source::User => (&self.0.core, Cause::User, None),
            Source::Core => (&self.0.core, Cause::Background, None),
            Source::Module {
                caller,
                load,
                chain,
            } => {
                let entry = table.current(caller, load)?;
                (&entry.account, Cause::Background, Some(chain))
            }
        };
        let permit = payer.take_with_buffers(receiver.clone(), bytes, buffers)?;
        self.reserve(table, receiver, cause, chain, permit)
    }

    fn reserve(
        &self,
        table: &mut Table,
        id: &ModuleId,
        cause: Cause,
        chain: Option<&Chain>,
        permit: Permit,
    ) -> Result<Reserved, StartError> {
        self.start(table, id, cause)?;
        let entry = &table.entries[id];
        let (mailbox, request) = entry.run.as_ref().unwrap().module.reserve(permit)?;
        let receiver = entry.file.identity();
        let chain = match chain {
            Some(chain) => chain.pass_to(receiver),
            None => Chain::begin(receiver),
        };
        Ok(Reserved {
            mailbox,
            request,
            chain,
        })
    }

    fn start(&self, table: &mut Table, id: &ModuleId, cause: Cause) -> Result<(), StartError> {
        if !table.entries.contains_key(id) {
            return Err(RequestError::Unavailable.into());
        }
        match table.registry.begin_load(id, cause) {
            Start::NotEnabled | Start::Down => Err(RequestError::Unavailable.into()),
            Start::Active | Start::Loading => Ok(()),
            Start::Load(load) => {
                let entry = table.entries.get_mut(id).unwrap();
                match self.launch(entry, load) {
                    Ok(module) => {
                        entry.run = Some(Run {
                            load,
                            module,
                            waits: Waits::default(),
                        });
                        Ok(())
                    }
                    Err(error) => {
                        table.registry.ended(id, load);
                        Err(StartError::Launch(error))
                    }
                }
            }
        }
    }

    fn launch_failed(&self, id: &ModuleId, error: std::io::Error) {
        (self.0.report)(id, Ended::failed(&error.into()));
    }

    fn launch(&self, entry: &Entry, load: LoadId) -> std::io::Result<Module> {
        let file = entry.file.clone();
        let limits = self.0.limits;
        let code = self.0.code.clone();
        let link = self.0.link.clone();
        let report = self.0.report.clone();
        let host = Arc::downgrade(&self.0);
        let id = file.identity().id().clone();
        let origin = Origin {
            identity: file.identity().clone(),
            load,
            log: entry.log.clone(),
            host: host.clone(),
        };
        let ready = host.clone();
        let loading = id.clone();
        start(
            &self.0.engine,
            limits,
            origin,
            move |engine| {
                let bytes = file.read_again(limits.file)?;
                let component = match code {
                    Some(cache) => cache.component(engine, file.digest(), &bytes),
                    None => Component::from_binary(engine, &bytes),
                }?;
                contract::check(&component, file.manifest())?;
                Ok(component)
            },
            move |linker| link(linker),
            move || {
                if let Some(host) = ready.upgrade() {
                    host.table.lock().unwrap().registry.loaded(&loading, load);
                }
            },
            move |end| {
                if let Some(host) = host.upgrade() {
                    let mut table = host.table.lock().unwrap();
                    if table.registry.ended(&id, load) {
                        let run = table.entries.get_mut(&id).unwrap().take_run().unwrap();
                        debug_assert_eq!(run.load, load);
                        drop(table);
                        drop(run);
                    }
                }
                report(&id, end);
            },
        )
    }

    #[cfg(test)]
    pub(super) fn track_pipe(&self) -> (Arc<AtomicUsize>, Arc<()>) {
        let held = Arc::new(AtomicUsize::new(0));
        let mut buffers = self.0.buffers.lock().unwrap();
        buffers.retain(|buffer| buffer.strong_count() > 0);
        buffers.push(Arc::downgrade(&held));
        (held, self.0.results.clone())
    }

    #[cfg(test)]
    pub(super) fn open_pipes(&self) -> (Vec<usize>, usize) {
        let buffers = self
            .0
            .buffers
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .map(|held| held.load(Ordering::Relaxed))
            .collect();
        (buffers, Arc::strong_count(&self.0.results) - 1)
    }

    #[cfg(test)]
    pub(super) fn stream_stats(&self) -> (usize, usize) {
        *self.0.streams.lock().unwrap()
    }

    #[cfg(test)]
    pub(super) fn buffered(&self, bytes: usize) {
        let mut stats = self.0.streams.lock().unwrap();
        stats.0 = stats.0.max(bytes);
    }

    #[cfg(test)]
    pub(super) fn checked_stream(&self) {
        self.0.streams.lock().unwrap().1 += 1;
    }

    #[cfg(test)]
    pub(super) fn usage(&self, id: &ModuleId) -> (usize, usize, usize) {
        self.0.table.lock().unwrap().entries[id].account.usage()
    }

    #[cfg(test)]
    pub(super) fn inbox_usage(&self, id: &ModuleId) -> (usize, usize, usize) {
        self.0.table.lock().unwrap().entries[id].inbox.usage()
    }

    #[cfg(test)]
    pub(super) fn available(&self, id: &ModuleId) -> usize {
        let table = self.0.table.lock().unwrap();
        table.entries[id]
            .run
            .as_ref()
            .unwrap()
            .module
            .mailbox
            .requests
            .available()
    }

    #[cfg(test)]
    pub(super) fn running(&self) -> BTreeMap<ModuleId, (LoadId, bool)> {
        let table = self.0.table.lock().unwrap();
        table
            .entries
            .iter()
            .filter_map(|(id, entry)| {
                let run = entry.run.as_ref()?;
                Some((id.clone(), (run.load, table.registry.is_active(id))))
            })
            .collect()
    }
}
