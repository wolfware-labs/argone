//! Keep one checked file and at most one current run per module.

use super::permit::Budget;
use super::{
    Answer, Call, Ended, Limits, Module, Permits, RequestError, State, TimedEngine, start,
};
use argone_policy::chain::Chain;
use argone_policy::manifest::Manifest;
use argone_policy::module::{Identity, ModuleId};
use argone_policy::module_file::{FileError, ModuleFile};
use argone_policy::registry::{Cause, LoadId, Registry, Start};
use argone_policy::signer::TrustedKeys;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use wasmtime::component::{Component, Linker};

/// One workbench. Dropping its last handle stops every module.
#[derive(Clone)]
pub struct Host(Arc<Workbench>);

type Link = dyn Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync;
type Report = dyn Fn(&ModuleId, Ended) + Send + Sync;

struct Workbench {
    engine: TimedEngine,
    limits: Limits,
    link: Arc<Link>,
    report: Arc<Report>,
    core: Permits<ModuleId>,
    table: Mutex<Table>,
}

struct Table {
    registry: Registry,
    entries: BTreeMap<ModuleId, Entry>,
}

struct Entry {
    file: Arc<ModuleFile>,
    run: Option<Run>,
}

struct Run {
    load: LoadId,
    module: Arc<Module>,
}

pub(crate) struct Origin {
    pub identity: Identity,
    pub load: LoadId,
    host: Weak<Workbench>,
}

impl Origin {
    pub fn host(&self) -> Option<Host> {
        self.host.upgrade().map(Host)
    }

    #[cfg(test)]
    pub fn isolated() -> Self {
        let id: ModuleId = "test.module".parse().unwrap();
        let mut registry = Registry::new(
            BTreeMap::from([(id.clone(), BTreeSet::new())]),
            &BTreeSet::from([id.clone()]),
        );
        let Start::Load(load) = registry.begin_load(&id, Cause::User) else {
            unreachable!()
        };
        Self {
            identity: Identity::new(id, argone_policy::module::Owner::Argone).unwrap(),
            load,
            host: Weak::new(),
        }
    }
}

impl Host {
    /// Read and check files off the UI thread. Refused files are returned in
    /// ID order. The others can start on their first request.
    ///
    /// The module thread calls `link` before instantiation. Each run reports
    /// once after cleanup, even after replacement. If a thread cannot start,
    /// the requesting thread reports the failure. Neither callback holds the
    /// table lock. Avoid capturing the host in either callback.
    pub fn new(
        engine: TimedEngine,
        files: BTreeMap<ModuleId, PathBuf>,
        enabled: &BTreeSet<ModuleId>,
        limits: Limits,
        link: impl Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync + 'static,
        report: impl Fn(&ModuleId, Ended) + Send + Sync + 'static,
    ) -> (Self, Vec<(ModuleId, FileError)>) {
        let budget = Budget::new(limits.total_bytes, files.len() + 1);
        let keys = TrustedKeys::built_in();
        let mut errors = Vec::new();
        let mut catalog = BTreeMap::new();
        let mut entries = BTreeMap::new();
        for (id, path) in files {
            match ModuleFile::read(path, &id, &keys, limits.file) {
                Ok(file) => {
                    catalog.insert(
                        id.clone(),
                        file.manifest().services.iter().cloned().collect(),
                    );
                    entries.insert(
                        id,
                        Entry {
                            file: Arc::new(file),
                            run: None,
                        },
                    );
                }
                Err(error) => errors.push((id, error)),
            }
        }
        let table = Table {
            registry: Registry::new(catalog, enabled),
            entries,
        };
        let host = Self(Arc::new(Workbench {
            engine,
            limits,
            link: Arc::new(link),
            report: Arc::new(report),
            core: Permits::new(limits.requests, &budget),
            table: Mutex::new(table),
        }));
        (host, errors)
    }

    /// Declarations of all enabled modules in ID order, even before they run.
    pub fn manifests(&self) -> Vec<Manifest> {
        let table = self.0.table.lock().unwrap();
        table
            .registry
            .enabled()
            .map(|id| table.entries[id].file.manifest().clone())
            .collect()
    }

    /// Available providers in ID order. This makes no permission check.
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

    /// Stop the current run without waiting for its thread to end.
    pub fn stop(&self, module: &ModuleId) {
        let mut table = self.0.table.lock().unwrap();
        if table.registry.stop(module) {
            let run = table.entries.get_mut(module).unwrap().run.take();
            drop(table);
            drop(run);
        }
    }

    /// Stop modules turned off and allow newly enabled modules to start.
    pub fn set_enabled(&self, enabled: &BTreeSet<ModuleId>) {
        let mut table = self.0.table.lock().unwrap();
        let stopped: Vec<_> = table
            .registry
            .set_enabled(enabled)
            .into_iter()
            .filter_map(|id| table.entries.get_mut(&id).unwrap().run.take())
            .collect();
        drop(table);
        drop(stopped);
    }

    /// Run a user command, starting the module if needed. This makes no permission check.
    pub fn request<T: Send + 'static>(
        &self,
        receiver: &ModuleId,
        bytes: usize,
        call: Call<T>,
    ) -> Answer<T> {
        let permit = match self.0.core.take(receiver.clone(), bytes) {
            Ok(permit) => permit,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        match self.receiver(receiver) {
            Ok(Some((module, chain))) => return module.request(permit, chain, call),
            Ok(None) => {}
            Err(error) => (self.0.report)(receiver, Ended::Failed(error.to_string())),
        }
        Box::pin(async { Err(RequestError::Unavailable) })
    }

    fn receiver(&self, id: &ModuleId) -> std::io::Result<Option<(Arc<Module>, Chain)>> {
        let mut table = self.0.table.lock().unwrap();
        match table.registry.begin_load(id, Cause::User) {
            Start::NotEnabled | Start::Down => return Ok(None),
            Start::Active | Start::Loading => {}
            Start::Load(load) => {
                let entry = table.entries.get_mut(id).unwrap();
                match self.launch(entry.file.clone(), load) {
                    Ok(module) => {
                        entry.run = Some(Run {
                            load,
                            module: Arc::new(module),
                        })
                    }
                    Err(error) => {
                        table.registry.ended(id, load);
                        return Err(error);
                    }
                }
            }
        }
        let entry = &table.entries[id];
        Ok(Some((
            entry.run.as_ref().unwrap().module.clone(),
            Chain::begin(entry.file.identity()),
        )))
    }

    fn launch(&self, file: Arc<ModuleFile>, load: LoadId) -> std::io::Result<Module> {
        let limits = self.0.limits;
        let link = self.0.link.clone();
        let report = self.0.report.clone();
        let host = Arc::downgrade(&self.0);
        let id = file.identity().id().clone();
        let origin = Origin {
            identity: file.identity().clone(),
            load,
            host: host.clone(),
        };
        let ready = host.clone();
        let loading = id.clone();
        start(
            &self.0.engine,
            limits,
            origin,
            move |engine| Component::from_binary(engine, &file.read_again(limits.file)?),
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
                        let run = table.entries.get_mut(&id).unwrap().run.take().unwrap();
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
