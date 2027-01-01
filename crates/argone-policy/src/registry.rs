//! Module activation and service availability for one workbench.

use std::collections::{BTreeMap, BTreeSet};

use crate::contract::ContractName;
use crate::module::ModuleId;

/// The modules enabled in a workbench and its choices of service providers.
#[derive(Clone, Debug, Default)]
pub struct Selection {
    /// Modules that can start.
    pub enabled: BTreeSet<ModuleId>,
    /// The module chosen for each service, by short contract name.
    pub providers: BTreeMap<ContractName, ModuleId>,
}

/// Tracks modules, their load state and the services they provide.
#[derive(Debug)]
pub struct Registry {
    modules: BTreeMap<ModuleId, Module>,
    choices: BTreeMap<ContractName, ModuleId>,
    last_load: u64,
}

#[derive(Debug)]
struct Module {
    services: BTreeSet<ContractName>,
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
    fn available(&self) -> bool {
        !matches!(self, Self::Disabled | Self::Down)
    }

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
    /// Wait for a user action to restart a module that has ended.
    Down,
    /// Skip the module because it is unknown or disabled.
    NotEnabled,
}

impl Registry {
    /// Selects enabled modules from a catalog of module IDs and declared service names.
    ///
    /// The core resolves identities before building the catalog. IDs match exactly.
    /// All selected modules start inactive.
    pub fn new(catalog: BTreeMap<ModuleId, BTreeSet<ContractName>>, selection: &Selection) -> Self {
        let modules = catalog
            .into_iter()
            .map(|(id, services)| {
                (
                    id,
                    Module {
                        services,
                        state: State::Disabled,
                    },
                )
            })
            .collect();
        let mut registry = Self {
            modules,
            choices: BTreeMap::new(),
            last_load: 0,
        };
        registry.select(selection);
        registry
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
    pub fn select(&mut self, selection: &Selection) -> Vec<ModuleId> {
        self.choices.clone_from(&selection.providers);
        let mut stopped = Vec::new();
        for (id, module) in &mut self.modules {
            if !selection.enabled.contains(id) {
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

    /// Enabled modules in ID order, including those that have ended.
    pub fn enabled(&self) -> impl Iterator<Item = &ModuleId> {
        self.enabled_modules().map(|(id, _)| id)
    }

    fn enabled_modules(&self) -> impl Iterator<Item = (&ModuleId, &Module)> {
        self.modules
            .iter()
            .filter(|(_, module)| module.state != State::Disabled)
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
            .filter(|(_, module)| module.state.available())
    }

    /// Lists available candidates in ID order, including modules that have yet
    /// to start. Use [`Self::provider`] for calls. Never pick from this list.
    pub fn providers(&self, service: &ContractName) -> impl Iterator<Item = &ModuleId> {
        self.available_modules()
            .filter_map(move |(id, module)| module.services.contains(service).then_some(id))
    }

    /// The chosen provider, or the only enabled provider when none was chosen.
    /// A module that ends cannot take calls, but still counts in a conflict.
    pub fn provider(&self, service: &ContractName) -> Option<&ModuleId> {
        if let Some(chosen) = self.choices.get(service) {
            let module = self.modules.get(chosen)?;
            return (module.state.available() && module.services.contains(service))
                .then_some(chosen);
        }
        let mut candidates = self
            .enabled_modules()
            .filter(|(_, module)| module.services.contains(service));
        let (id, module) = candidates.next()?;
        (module.state.available() && candidates.next().is_none()).then_some(id)
    }

    /// Services with multiple enabled providers and no choice, in name order.
    pub fn conflicts(&self) -> Vec<&ContractName> {
        let mut seen = BTreeSet::new();
        let mut conflicts = BTreeSet::new();
        for (_, module) in self.enabled_modules() {
            for service in &module.services {
                if !self.choices.contains_key(service) && !seen.insert(service) {
                    conflicts.insert(service);
                }
            }
        }
        conflicts.into_iter().collect()
    }

    /// Returns whether a call has a single available destination.
    /// Availability grants no permission to call the service.
    pub fn has_provider(&self, service: &ContractName) -> bool {
        self.provider(service).is_some()
    }
}
