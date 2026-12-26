//! Module activation and service availability for one workbench.

use std::collections::{BTreeMap, BTreeSet};

use crate::module::ModuleId;

/// Tracks modules, their load state and the services they provide.
#[derive(Debug)]
pub struct Registry {
    modules: BTreeMap<ModuleId, Module>,
    last_load: u64,
}

#[derive(Debug)]
struct Module {
    services: BTreeSet<String>,
    state: State,
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Disabled,
    Inactive,
    Loading(LoadId),
    Active(LoadId),
    Down,
}

impl State {
    fn load(&self) -> Option<LoadId> {
        match self {
            Self::Loading(load) | Self::Active(load) => Some(*load),
            Self::Disabled | Self::Inactive | Self::Down => None,
        }
    }
}

/// Identifies one attempt to load a module in this registry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoadId(u64);

/// What prompted a request to load a module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// You opened a view, ran a command or asked to restart the module.
    User,
    /// The core or another module needs the module.
    Background,
}

/// Tells the caller how to handle a request to load a module.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// Load the module and keep this number for its reports.
    Load(LoadId),
    /// Leave the load in progress to its original caller.
    Loading,
    /// Use the already loaded module.
    Active,
    /// Wait for a user action to restart a stopped or failed module.
    Down,
    /// Skip the module because it is unknown or disabled.
    NotEnabled,
}

impl Registry {
    /// Selects enabled modules from a catalog of module IDs and declared service IDs.
    ///
    /// The core resolves identities before building the catalog. IDs match exactly.
    /// All selected modules start inactive.
    pub fn new(
        catalog: BTreeMap<ModuleId, BTreeSet<String>>,
        enabled: &BTreeSet<ModuleId>,
    ) -> Self {
        let modules = catalog
            .into_iter()
            .map(|(id, services)| {
                let state = if enabled.contains(&id) {
                    State::Inactive
                } else {
                    State::Disabled
                };
                (id, Module { services, state })
            })
            .collect();
        Self {
            modules,
            last_load: 0,
        }
    }

    /// Reserves a first load or a restart requested by the user.
    ///
    /// Load only on [`Start::Load`], outside any lock on the registry.
    /// Call [`Self::loaded`] when ready and [`Self::ended`] when the module
    /// ends, including when it fails to load.
    pub fn begin_load(&mut self, id: &ModuleId, cause: Cause) -> Start {
        let Some(module) = self.modules.get_mut(id) else {
            return Start::NotEnabled;
        };
        match module.state {
            State::Disabled => Start::NotEnabled,
            State::Loading(_) => Start::Loading,
            State::Active(_) => Start::Active,
            State::Down if cause == Cause::Background => Start::Down,
            State::Inactive | State::Down => {
                self.last_load = self
                    .last_load
                    .checked_add(1)
                    .expect("load numbers exhausted");
                let load = LoadId(self.last_load);
                module.state = State::Loading(load);
                Start::Load(load)
            }
        }
    }

    /// Marks the module active if this load is still current.
    /// Returns false for a late report and changes nothing.
    pub fn loaded(&mut self, id: &ModuleId, load: LoadId) -> bool {
        self.update(id, load, State::Active(load))
    }

    /// Records a failed load or the end of a run if this load is still current.
    /// Returns false for a late report and changes nothing.
    pub fn ended(&mut self, id: &ModuleId, load: LoadId) -> bool {
        self.update(id, load, State::Down)
    }

    fn update(&mut self, id: &ModuleId, load: LoadId, state: State) -> bool {
        if let Some(module) = self.modules.get_mut(id)
            && module.state.load() == Some(load)
        {
            module.state = state;
            return true;
        }
        false
    }

    /// Stops a loading or active module. Returns whether it had a run to stop.
    pub fn stop(&mut self, id: &ModuleId) -> bool {
        if let Some(module) = self.modules.get_mut(id)
            && module.state.load().is_some()
        {
            module.state = State::Down;
            return true;
        }
        false
    }

    /// Applies the workbench selection and lists the modules to stop in ID order.
    /// A newly enabled module starts inactive even if it previously failed.
    pub fn set_enabled(&mut self, enabled: &BTreeSet<ModuleId>) -> Vec<ModuleId> {
        let mut stopped = Vec::new();
        for (id, module) in &mut self.modules {
            if !enabled.contains(id) {
                if module.state.load().is_some() {
                    stopped.push(id.clone());
                }
                module.state = State::Disabled;
            } else if module.state == State::Disabled {
                module.state = State::Inactive;
            }
        }
        stopped
    }

    /// Enabled modules in ID order, including stopped and failed modules.
    pub fn enabled(&self) -> impl Iterator<Item = &ModuleId> {
        self.modules
            .iter()
            .filter_map(|(id, module)| (module.state != State::Disabled).then_some(id))
    }

    /// Returns whether the module is active.
    pub fn is_active(&self, id: &ModuleId) -> bool {
        self.modules
            .get(id)
            .is_some_and(|module| matches!(module.state, State::Active(_)))
    }

    /// Modules that can accept background work, in ID order.
    pub fn available(&self) -> impl Iterator<Item = &ModuleId> {
        self.available_modules().map(|(id, _)| id)
    }

    fn available_modules(&self) -> impl Iterator<Item = (&ModuleId, &Module)> {
        self.modules
            .iter()
            .filter(|(_, module)| !matches!(module.state, State::Disabled | State::Down))
    }

    /// Lists providers of a service in ID order. Enabled modules provide
    /// services before they start and while loading. A stopped or failed
    /// module provides nothing until it starts again.
    pub fn providers(&self, service: &str) -> impl Iterator<Item = &ModuleId> {
        self.available_modules()
            .filter_map(move |(id, module)| module.services.contains(service).then_some(id))
    }

    /// Returns whether a provider is available.
    /// Availability grants no permission to call the service.
    pub fn has_provider(&self, service: &str) -> bool {
        self.providers(service).next().is_some()
    }
}
