//! Module activation and service availability for one workbench.

use std::collections::{BTreeMap, BTreeSet};

/// Tracks which enabled modules have loaded successfully.
pub struct Registry {
    modules: BTreeMap<String, Module>,
}

struct Module {
    services: BTreeSet<String>,
    active: bool,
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
                        active: false,
                    },
                )
            })
            .collect();
        Self { modules }
    }

    /// Returns true only when this call activates the module.
    ///
    /// Unknown, disabled and already active modules skip the loader. A failed
    /// load can be retried. The loader runs on the caller's thread, so keep
    /// blocking work off the UI thread.
    pub fn activate(&mut self, id: &str, load: impl FnOnce() -> bool) -> bool {
        let Some(module) = self.modules.get_mut(id) else {
            return false;
        };
        if module.active || !load() {
            return false;
        }
        module.active = true;
        true
    }

    /// Returns whether the module has loaded successfully.
    pub fn is_active(&self, id: &str) -> bool {
        self.modules.get(id).is_some_and(|module| module.active)
    }

    /// Returns whether any active module declares this service.
    /// Availability grants no permission to call the service.
    pub fn has_provider(&self, service: &str) -> bool {
        self.modules
            .values()
            .any(|module| module.active && module.services.contains(service))
    }
}
