//! Check the identities, declarations and grants behind a request.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use crate::capability::Capability;
use crate::chain::Chain;
use crate::module::{Identity, ModuleId, Owner};
use crate::store::Store;

/// One workbench's modules and its view of the shared grants.
pub struct Access {
    modules: BTreeMap<ModuleId, (Owner, Rights)>,
    path: PathBuf,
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
    /// The plugin needs a grant tied to a particular project.
    Project(Identity, Capability),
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
            Self::Project(module, capability) => {
                write!(f, "{} needs a project for {capability}", module.id())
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
            path: path.clone(),
            store: Mutex::new(Store::new(path)),
        }
    }

    /// Register a module linked into Argone, such as the editor.
    /// If the ID is already registered, keep its owner and capabilities.
    pub fn add_built_in(&mut self, id: ModuleId) {
        self.modules
            .entry(id)
            .or_insert((Owner::Argone, Rights::BuiltIn));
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

    /// Check every identity in chain order before reading the grants file.
    /// Read it once if a plugin needs a capability. Run off the UI thread.
    ///
    /// # Errors
    /// Returns the first unknown identity. If all are known, a store error
    /// takes precedence over the first undeclared capability or missing grant.
    pub fn check(&self, chain: &Chain, needed: &BTreeSet<Capability>) -> Result<(), AccessError> {
        let mut declarations = Vec::with_capacity(chain.modules().len());
        let mut has_plugin = false;
        for module in chain.modules() {
            let Rights::Declared(declared) = self.rights(module)? else {
                continue;
            };
            has_plugin |= module.owner() != Owner::Argone;
            declarations.push((module, declared));
        }

        let store = if has_plugin && !needed.is_empty() {
            // After a panic, refresh rereads the file before we use the store.
            let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
            store.refresh().map_err(AccessError::Store)?;
            Some(store)
        } else {
            None
        };

        for (module, declared) in declarations {
            let grants = granted(store.as_deref(), module);
            for capability in needed {
                if !declared.contains(capability) {
                    return Err(AccessError::Undeclared(module.clone(), capability.clone()));
                }
                if module.owner() != Owner::Argone && !grants.contains(capability) {
                    return Err(AccessError::Missing(module.clone(), capability.clone()));
                }
            }
        }
        Ok(())
    }

    /// Add grants for the requested capabilities. Argone's own modules
    /// need no stored grants. Run off the UI thread.
    ///
    /// # Errors
    /// Refuses unknown identities, undeclared capabilities and project
    /// grants for plugins. Reports errors reading or writing the store.
    /// After a store error the grant may already be in effect. Withdraw it
    /// or read the store again before reporting that Argone refused it.
    pub fn grant(
        &self,
        module: &Identity,
        capabilities: &BTreeSet<Capability>,
    ) -> Result<(), AccessError> {
        let Rights::Declared(declared) = self.rights(module)? else {
            return Ok(());
        };
        for capability in capabilities {
            if !declared.contains(capability) {
                return Err(AccessError::Undeclared(module.clone(), capability.clone()));
            }
            if module.owner() != Owner::Argone && capability.is_for_project() {
                return Err(AccessError::Project(module.clone(), capability.clone()));
            }
        }
        if capabilities.is_empty() {
            return Ok(());
        }
        let Some(owner) = owner_text(module.owner()) else {
            return Ok(());
        };
        Store::new(self.path.clone())
            .update(|doc| {
                let names = grant_list(doc, module.id(), &owner);
                for capability in capabilities {
                    let name = capability.to_string();
                    if !names.iter().any(|item| item.as_str() == Some(&name)) {
                        names.push(name);
                    }
                }
            })
            .map_err(AccessError::Store)?;
        Ok(())
    }

    /// Withdraw a capability from every entry for this identity, even
    /// entries with fields this version does not know. Run off the UI thread.
    ///
    /// # Errors
    /// Report a store error to the user. The grant may still be in effect.
    pub fn withdraw(&self, module: &Identity, capability: &Capability) -> Result<(), AccessError> {
        let Some(owner) = owner_text(module.owner()) else {
            return Ok(());
        };
        let name = capability.to_string();
        self.revoke(|entries| {
            for entry in entries.iter_mut() {
                if matches_owner(entry, module.id(), &owner)
                    && let Some(names) = entry.get_mut("capabilities").and_then(Item::as_array_mut)
                {
                    names.retain(|item| item.as_str() != Some(&name));
                }
            }
            entries.retain(|entry| {
                !matches_owner(entry, module.id(), &owner)
                    || entry
                        .get("capabilities")
                        .and_then(Item::as_array)
                        .is_some_and(|names| !names.is_empty())
            });
        })
    }

    /// Clear every owner's grants for this module ID. The module stays
    /// registered in this workbench. Run off the UI thread.
    ///
    /// # Errors
    /// Report a store error to the user. Grants may still be in effect.
    pub fn remove_grants(&self, id: &ModuleId) -> Result<(), AccessError> {
        self.revoke(|entries| {
            entries.retain(|entry| entry.get("module").and_then(Item::as_str) != Some(id.as_str()));
        })
    }

    fn revoke(&self, change: impl FnOnce(&mut ArrayOfTables)) -> Result<(), AccessError> {
        Store::new(self.path.clone())
            .update(|doc| {
                if let Some(entries) = doc.get_mut("grants").and_then(Item::as_array_of_tables_mut)
                {
                    change(entries);
                }
            })
            .map_err(AccessError::Store)?;
        Ok(())
    }
}

fn owner_text(owner: Owner) -> Option<String> {
    let (prefix, bytes) = match owner {
        Owner::Argone => return None,
        Owner::Publisher(key) => ("key:", key.0),
        Owner::Content(hash) => ("file:", hash),
    };
    let mut text = String::from(prefix);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a string cannot fail");
    }
    Some(text)
}

fn matches_owner(entry: &Table, id: &ModuleId, owner: &str) -> bool {
    entry.get("module").and_then(Item::as_str) == Some(id.as_str())
        && entry.get("owner").and_then(Item::as_str) == Some(owner)
}

fn matches_grant(entry: &Table, id: &ModuleId, owner: &str) -> bool {
    entry.len() == 3 && entry.contains_key("capabilities") && matches_owner(entry, id, owner)
}

fn granted(store: Option<&Store>, module: &Identity) -> BTreeSet<Capability> {
    let Some(store) = store else {
        return BTreeSet::new();
    };
    let Some(owner) = owner_text(module.owner()) else {
        return BTreeSet::new();
    };
    let Some(entries) = store
        .document()
        .get("grants")
        .and_then(Item::as_array_of_tables)
    else {
        return BTreeSet::new();
    };
    entries
        .iter()
        .filter(|entry| matches_grant(entry, module.id(), &owner))
        .filter_map(|entry| entry["capabilities"].as_array())
        .flatten()
        .filter_map(|name| name.as_str()?.parse::<Capability>().ok())
        .filter(|capability| !capability.is_for_project())
        .collect()
}

fn grant_list<'a>(doc: &'a mut DocumentMut, id: &ModuleId, owner: &str) -> &'a mut Array {
    if !doc.get("grants").is_some_and(Item::is_array_of_tables) {
        doc["grants"] = Item::ArrayOfTables(ArrayOfTables::new());
    }
    let entries = doc["grants"]
        .as_array_of_tables_mut()
        .expect("grants is now an array of tables");
    let index = entries
        .iter()
        .position(|entry| matches_grant(entry, id, owner));
    let index = index.unwrap_or_else(|| {
        let index = entries.len();
        let mut entry = Table::new();
        entry["module"] = value(id.as_str());
        entry["owner"] = value(owner);
        entries.push(entry);
        index
    });
    let entry = entries
        .get_mut(index)
        .expect("the entry was found or added");
    let names = &mut entry["capabilities"];
    if !names.is_array() {
        *names = value(Array::new());
    }
    names.as_array_mut().expect("capabilities is now an array")
}
