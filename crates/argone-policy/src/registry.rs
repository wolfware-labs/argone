//! Module activation and service availability for one workbench.

use std::collections::{BTreeMap, BTreeSet};

use crate::module::ModuleId;

/// Tracks enabled modules, their load state and the services they provide.
#[derive(Debug)]
pub struct Registry {
    modules: BTreeMap<ModuleId, Module>,
}

#[derive(Debug)]
struct Module {
    services: BTreeSet<String>,
    state: State,
}

#[derive(Debug, PartialEq, Eq)]
enum State {
    Inactive,
    Loading,
    Active,
    Failed,
}

/// Tells the caller how to handle a request to load a module.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// Load the module and report the result to [`Registry::finish_load`].
    Load,
    /// Leave the load in progress to its original caller.
    Loading,
    /// Use the already loaded module.
    Active,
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
            .filter(|(id, _)| enabled.contains(id))
            .map(|(id, services)| {
                (
                    id,
                    Module {
                        services,
                        state: State::Inactive,
                    },
                )
            })
            .collect();
        Self { modules }
    }

    /// Reserves an enabled module for loading if it is inactive or its last load failed.
    ///
    /// Load only on [`Start::Load`], outside any lock on the registry.
    /// Call [`Self::finish_load`] for every such load, even on failure.
    /// Otherwise later requests keep returning [`Start::Loading`].
    pub fn begin_load(&mut self, id: &ModuleId) -> Start {
        let Some(module) = self.modules.get_mut(id) else {
            return Start::NotEnabled;
        };
        match module.state {
            State::Inactive | State::Failed => {
                module.state = State::Loading;
                Start::Load
            }
            State::Loading => Start::Loading,
            State::Active => Start::Active,
        }
    }

    /// Records a load result. After a failed load the module provides
    /// no services until [`Self::begin_load`] starts it again.
    /// Ignores the result if there is no load in progress.
    pub fn finish_load(&mut self, id: &ModuleId, loaded: bool) {
        if let Some(module) = self.modules.get_mut(id)
            && module.state == State::Loading
        {
            module.state = if loaded { State::Active } else { State::Failed };
        }
    }

    /// Returns whether the module has loaded successfully.
    pub fn is_active(&self, id: &ModuleId) -> bool {
        self.modules
            .get(id)
            .is_some_and(|module| module.state == State::Active)
    }

    /// Returns whether an enabled module declares this service and has not failed.
    /// A module provides its services even before it starts. On the first
    /// call, the caller starts the module and waits for it to load.
    /// Availability grants no permission to call the service.
    pub fn has_provider(&self, service: &str) -> bool {
        self.modules
            .values()
            .any(|module| module.state != State::Failed && module.services.contains(service))
    }
}
