//! Check the identities, declarations and grants behind a request.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use crate::capability::Capability;
use crate::chain::Chain;
use crate::module::{Identity, ModuleId, Owner};
use crate::store::Store;

/// One workbench's modules and its view of the shared grants.
pub struct Access {
    modules: BTreeMap<ModuleId, (Owner, Rights)>,
    store: Mutex<Store>,
}

enum Rights {
    BuiltIn,
    Declared(BTreeSet<Capability>),
}

/// Why a request or a change to the grants was refused.
#[derive(Debug)]
pub enum AccessError {
    /// The workbench has no module with this ID and owner.
    Unknown(Identity),
    /// The module's manifest does not request this capability.
    Undeclared(Identity, Capability),
    /// The plugin lacks a grant for this capability.
    Missing(Identity, Capability),
    /// The shared grants could not be read or written.
    Store(io::Error),
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(module) => write!(f, "unknown module {}", module.id()),
            Self::Undeclared(module, capability) => {
                write!(f, "{} did not declare {capability}", module.id())
            }
            Self::Missing(module, capability) => {
                write!(f, "{} needs a grant for {capability}", module.id())
            }
            Self::Store(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for AccessError {}

impl Access {
    /// Start with no modules. Supply an absolute path to the grants file
    /// in a private folder as described by [`Store::new`].
    pub fn new(path: PathBuf) -> Self {
        Self {
            modules: BTreeMap::new(),
            store: Mutex::new(Store::new(path)),
        }
    }

    /// Register a module linked into Argone, such as the editor.
    pub fn add_built_in(&mut self, id: ModuleId) {
        self.modules.insert(id, (Owner::Argone, Rights::BuiltIn));
    }

    /// Register the identity and capabilities from a checked module file,
    /// replacing any earlier owner or declaration for this ID.
    pub fn add(&mut self, module: &Identity, declared: BTreeSet<Capability>) {
        self.modules.insert(
            module.id().clone(),
            (module.owner(), Rights::Declared(declared)),
        );
    }

    fn rights(&self, module: &Identity) -> Result<&Rights, AccessError> {
        match self.modules.get(module.id()) {
            Some((owner, rights)) if *owner == module.owner() => Ok(rights),
            _ => Err(AccessError::Unknown(module.clone())),
        }
    }

    /// Check every module in order, using one reading of the grants file
    /// when a plugin needs access. Run off the UI thread.
    ///
    /// # Errors
    /// Returns a store error if the grants cannot be read, or the first
    /// unknown identity, undeclared capability or missing grant.
    pub fn check(&self, chain: &Chain, needed: &BTreeSet<Capability>) -> Result<(), AccessError> {
        let _store =
            if !needed.is_empty() && chain.modules().iter().any(|m| m.owner() != Owner::Argone) {
                let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
                store.refresh().map_err(AccessError::Store)?;
                Some(store)
            } else {
                None
            };

        for module in chain.modules() {
            let Rights::Declared(declared) = self.rights(module)? else {
                continue;
            };
            for capability in needed {
                if !declared.contains(capability) {
                    return Err(AccessError::Undeclared(module.clone(), capability.clone()));
                }
                if module.owner() != Owner::Argone {
                    return Err(AccessError::Missing(module.clone(), capability.clone()));
                }
            }
        }
        Ok(())
    }
}
