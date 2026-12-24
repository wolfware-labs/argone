//! Module activation and service availability for one workbench.

use std::collections::{BTreeMap, BTreeSet};

/// Tracks which enabled modules have loaded successfully.
#[derive(Debug)]
pub struct Registry {
    modules: BTreeMap<String, Module>,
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
    pub fn new(catalog: BTreeMap<String, BTreeSet<String>>, enabled: &BTreeSet<String>) -> Self {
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

    /// Reserves an enabled module for loading if it is inactive.
    ///
    /// Load only on [`Start::Load`], outside any lock on the registry.
    /// Call [`Self::finish_load`] for every such load, even on failure.
    /// Otherwise later requests keep returning [`Start::Loading`].
    pub fn begin_load(&mut self, id: &str) -> Start {
        let Some(module) = self.modules.get_mut(id) else {
            return Start::NotEnabled;
        };
        match module.state {
            State::Inactive => {
                module.state = State::Loading;
                Start::Load
            }
            State::Loading => Start::Loading,
            State::Active => Start::Active,
        }
    }

    /// Records a load result. A failed load can be retried with [`Self::begin_load`].
    /// Ignores the result if there is no load in progress.
    pub fn finish_load(&mut self, id: &str, loaded: bool) {
        if let Some(module) = self.modules.get_mut(id)
            && module.state == State::Loading
        {
            module.state = if loaded {
                State::Active
            } else {
                State::Inactive
            };
        }
    }

    /// Returns whether the module has loaded successfully.
    pub fn is_active(&self, id: &str) -> bool {
        self.modules
            .get(id)
            .is_some_and(|module| module.state == State::Active)
    }

    /// Returns whether any active module declares this service.
    /// Availability grants no permission to call the service.
    pub fn has_provider(&self, service: &str) -> bool {
        self.modules
            .values()
            .any(|module| module.state == State::Active && module.services.contains(service))
    }
}
