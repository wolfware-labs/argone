//! Resolve declared settings without reading files or starting programs.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::RangeInclusive;

use toml_edit::{Item, Table};

use crate::module::{ModuleId, is_part};

/// A checked setting name and declaration within one module.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Setting {
    name: String,
    kind: Kind,
    policy: Policy,
}

/// Which layers may supply a value and what applying it can do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    /// What applying the setting can do.
    pub effect: Effect,
    /// Whether a workbench may set this key, subject to approval.
    pub workbench: bool,
    /// Whether a project may set this key, subject to trust and effect.
    pub project: bool,
}

/// Why a setting could not be constructed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingError {
    /// The name is not a single module ID part.
    InvalidName(String),
    /// The limit has no allowed values.
    EmptyRange(String),
    /// The limit's default falls outside its inclusive bounds.
    DefaultOutOfRange(String),
    /// A text setting was declared inert.
    InertText(String),
}

impl fmt::Display for SettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "invalid setting name {name:?}"),
            Self::EmptyRange(name) => write!(f, "limit {name:?} has an empty range"),
            Self::DefaultOutOfRange(name) => {
                write!(f, "default for limit {name:?} is out of range")
            }
            Self::InertText(name) => write!(f, "text setting {name:?} cannot be inert"),
        }
    }
}

impl std::error::Error for SettingError {}

/// Settings declared so far, with one declaration per key.
#[derive(Clone, Debug, Default)]
pub struct Declarations {
    settings: BTreeMap<String, (ModuleId, Setting)>,
}

/// Why a batch of setting declarations was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeclarationError {
    /// The key was already declared or appears twice in this batch.
    RepeatedKey(String),
}

impl fmt::Display for DeclarationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RepeatedKey(key) => write!(f, "repeated setting key {key:?}"),
        }
    }
}

impl std::error::Error for DeclarationError {}

impl Declarations {
    /// Add one module's settings. Each key is the module ID, a dot and the name.
    ///
    /// # Errors
    /// Returns [`DeclarationError::RepeatedKey`] if a key was already declared
    /// or appears twice in this batch. All declarations stay unchanged on error.
    pub fn add(&mut self, module: &ModuleId, batch: Vec<Setting>) -> Result<(), DeclarationError> {
        let mut pending = BTreeMap::new();
        for setting in batch {
            let key = format!("{module}.{}", setting.name);
            if self.settings.contains_key(&key) || pending.contains_key(&key) {
                return Err(DeclarationError::RepeatedKey(key));
            }
            pending.insert(key, (module.clone(), setting));
        }
        self.settings.extend(pending);
        Ok(())
    }
}

/// The type and fallback for a setting.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Kind {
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
///
/// # Panics
/// Panics if the editor ID or a built-in declaration is invalid, or a key repeats.
pub fn built_in() -> Declarations {
    let policy = Policy {
        effect: Effect::Inert,
        workbench: true,
        project: true,
    };
    let editor = "editor".parse().expect("valid editor ID");
    let undo =
        Setting::limit("undo-limit-mib".into(), 16, 1..=256, policy).expect("valid undo limit");
    let mut declarations = Declarations::default();
    declarations
        .add(&editor, vec![undo])
        .expect("distinct editor settings");
    declarations
}

/// Resolve each declared key. Later usable values win in the order
/// default, workbench, your changes, project. Undeclared keys have no effect.
pub fn resolve(declarations: &Declarations, layers: &Layers<'_>) -> BTreeMap<String, Value> {
    declarations
        .settings
        .iter()
        .map(|(key, (module, setting))| (key.clone(), setting.resolve(module, layers)))
        .collect()
}

impl Setting {
    /// Declare a numeric limit. Only values from layers are clamped.
    ///
    /// # Errors
    /// Returns [`SettingError::InvalidName`] unless the name is a single module ID part.
    /// Returns [`SettingError::EmptyRange`] for an empty range or
    /// [`SettingError::DefaultOutOfRange`] if the default lies outside it.
    pub fn limit(
        name: String,
        default: u64,
        bounds: RangeInclusive<u64>,
        policy: Policy,
    ) -> Result<Self, SettingError> {
        if !is_part(&name) {
            return Err(SettingError::InvalidName(name));
        }
        if bounds.is_empty() {
            return Err(SettingError::EmptyRange(name));
        }
        if !bounds.contains(&default) {
            return Err(SettingError::DefaultOutOfRange(name));
        }
        let (min, max) = bounds.into_inner();
        Ok(Self {
            name,
            kind: Kind::Limit { default, min, max },
            policy,
        })
    }

    /// Declare a text setting.
    ///
    /// # Errors
    /// Returns [`SettingError::InvalidName`] unless the name is a single module ID part.
    /// Returns [`SettingError::InertText`] for [`Effect::Inert`].
    pub fn text(name: String, default: String, policy: Policy) -> Result<Self, SettingError> {
        if !is_part(&name) {
            return Err(SettingError::InvalidName(name));
        }
        if policy.effect == Effect::Inert {
            return Err(SettingError::InertText(name));
        }
        Ok(Self {
            name,
            kind: Kind::Text { default },
            policy,
        })
    }

    fn resolve(&self, module: &ModuleId, layers: &Layers<'_>) -> Value {
        let permitted = match self.policy.effect {
            Effect::Inert => true,
            Effect::Ordinary => layers.trusted,
            Effect::Access => false,
        };
        if self.policy.project
            && permitted
            && let Some(value) = self.value(module, layers.project, None)
        {
            return value;
        }
        if let Some(value) = self.value(module, layers.yours, None) {
            return value;
        }
        let approval = match self.policy.effect {
            Effect::Inert | Effect::Ordinary => None,
            Effect::Access => Some(layers.approved),
        };
        if self.policy.workbench
            && let Some(value) = self.value(module, layers.workbench, approval)
        {
            return value;
        }
        match &self.kind {
            Kind::Limit { default, .. } => Value::Limit(*default),
            Kind::Text { default } => Value::Text(default.clone()),
        }
    }

    fn value<'a>(
        &self,
        module: &ModuleId,
        layer: &'a Table,
        approval: Option<&'a Table>,
    ) -> Option<Value> {
        let find = |table: &'a Table| table.get(module.as_str())?.get(self.name.as_str());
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
