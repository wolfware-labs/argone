//! Resolve declared settings without reading files or starting programs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use toml_edit::{Item, Table};

/// A setting declared by the core or editor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Setting {
    /// Dotted path of the key in each TOML table.
    pub key: String,
    /// Accepted type, default and any bounds.
    pub kind: Kind,
    /// What applying the setting can do.
    pub effect: Effect,
    /// Whether a workbench may set this key, subject to approval.
    pub workbench: bool,
    /// Whether a project may set this key, subject to trust and effect.
    pub project: bool,
}

/// Settings declared so far, with one declaration per key.
#[derive(Clone, Debug, Default)]
pub struct Declarations {
    settings: BTreeMap<String, Setting>,
}

/// Why a batch of setting declarations was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeclarationError {
    /// The key was already declared or appears twice in this batch.
    RepeatedKey(String),
    /// A text setting was declared inert.
    InertText(String),
}

impl fmt::Display for DeclarationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepeatedKey(key) => write!(f, "repeated setting key {key:?}"),
            Self::InertText(key) => write!(f, "text setting {key:?} cannot be inert"),
        }
    }
}

impl std::error::Error for DeclarationError {}

impl Declarations {
    /// Add one batch of settings. Keys match exactly.
    ///
    /// # Errors
    /// Returns [`DeclarationError::RepeatedKey`] if a key was already declared
    /// or appears twice in this batch, or [`DeclarationError::InertText`] for
    /// a text setting declared inert. Either error leaves all declarations unchanged.
    pub fn add(&mut self, batch: Vec<Setting>) -> Result<(), DeclarationError> {
        let mut keys = BTreeSet::new();
        for setting in &batch {
            if self.settings.contains_key(&setting.key) || !keys.insert(&setting.key) {
                return Err(DeclarationError::RepeatedKey(setting.key.clone()));
            }
            let may_be_inert = match setting.kind {
                Kind::Limit { .. } => true,
                Kind::Text { .. } => false,
            };
            if setting.effect == Effect::Inert && !may_be_inert {
                return Err(DeclarationError::InertText(setting.key.clone()));
            }
        }
        for setting in batch {
            self.settings.insert(setting.key.clone(), setting);
        }
        Ok(())
    }
}

/// The type and fallback for a setting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    /// A nonnegative integer in the units of the declared key.
    Limit {
        /// Used if no layer supplies a usable value.
        default: u64,
        /// Smallest permitted value, inclusive.
        min: u64,
        /// Largest permitted value, inclusive.
        max: u64,
    },
    /// A TOML string.
    Text {
        /// Used if no layer supplies a usable value.
        default: String,
    },
}

/// Rules for accepting values from workbenches and projects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    /// Starts nothing and reaches nothing outside the editor. Only a limit may be inert.
    Inert,
    /// Requires project trust.
    Ordinary,
    /// Names a program, its arguments, its environment or a network host.
    /// Only you or an approved workbench value may supply it.
    Access,
}

/// The result for one key, owned independently of the layers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    /// A limit in the units of the declared key.
    Limit(u64),
    /// Text supplied by a layer or the default.
    Text(String),
}

/// Current inputs for one window. Refresh the stores before resolving.
/// Use an empty table for a missing or unreadable layer.
#[derive(Clone, Copy, Debug)]
pub struct Layers<'a> {
    /// The workbench's settings.
    pub workbench: &'a Table,
    /// Workbench values you approved, keyed like the workbench table.
    pub approved: &'a Table,
    /// Your changes to the workbench.
    pub yours: &'a Table,
    /// Settings from the project.
    pub project: &'a Table,
    /// False if trust is absent or cannot be checked.
    pub trusted: bool,
}

/// Interim home of the editor's declarations until it supplies them through the ABI.
pub fn built_in() -> Vec<Setting> {
    vec![Setting {
        key: "editor.undo-limit-mib".into(),
        kind: Kind::Limit {
            default: 16,
            min: 1,
            max: 256,
        },
        effect: Effect::Inert,
        workbench: true,
        project: true,
    }]
}

/// Resolve each declared key. Later usable values win in the order
/// default, workbench, your changes, project. Undeclared keys have no effect.
pub fn resolve(declarations: &Declarations, layers: &Layers<'_>) -> BTreeMap<String, Value> {
    declarations
        .settings
        .iter()
        .map(|(key, setting)| (key.clone(), setting.resolve(layers)))
        .collect()
}

impl Setting {
    fn resolve(&self, layers: &Layers<'_>) -> Value {
        let permitted = match self.effect {
            Effect::Inert => true,
            Effect::Ordinary => layers.trusted,
            Effect::Access => false,
        };
        if self.project
            && permitted
            && let Some(value) = self.value(layers.project, None)
        {
            return value;
        }
        if let Some(value) = self.value(layers.yours, None) {
            return value;
        }
        let approval = match self.effect {
            Effect::Inert | Effect::Ordinary => None,
            Effect::Access => Some(layers.approved),
        };
        if self.workbench
            && let Some(value) = self.value(layers.workbench, approval)
        {
            return value;
        }
        match &self.kind {
            Kind::Limit { default, .. } => Value::Limit(*default),
            Kind::Text { default } => Value::Text(default.clone()),
        }
    }

    fn value<'a>(&self, layer: &'a Table, approval: Option<&'a Table>) -> Option<Value> {
        let find = |table: &'a Table| {
            let mut parts = self.key.split('.');
            let mut item = table.get(parts.next()?)?;
            for part in parts {
                item = item.get(part)?;
            }
            Some(item)
        };
        let item = find(layer)?;
        match self.kind {
            Kind::Limit { min, max, .. } => {
                let n = item.as_integer()?;
                if approval.is_some_and(|t| find(t).and_then(Item::as_integer) != Some(n)) {
                    return None;
                }
                Some(Value::Limit(
                    u64::try_from(n).unwrap_or(min).max(min).min(max),
                ))
            }
            Kind::Text { .. } => {
                let text = item.as_str()?;
                if approval.is_some_and(|t| find(t).and_then(Item::as_str) != Some(text)) {
                    return None;
                }
                Some(Value::Text(text.to_owned()))
            }
        }
    }
}
