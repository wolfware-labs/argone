//! Resolve declared settings without reading files or starting programs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::RangeInclusive;

use toml_edit::{Item, Table};

use crate::module::{Identity, ModuleId, Owner, is_part};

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
    /// Whether other modules may read this key.
    pub readable: bool,
}

/// Why a setting could not be constructed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingError {
    /// The name is not a single module ID part.
    InvalidName(String),
    /// The limit has no allowed values.
    EmptyRange(String),
    /// The default is outside the bounds or absent from the choices.
    DefaultOutOfRange(String),
    /// A choice is not a single module ID part.
    InvalidChoice(String),
    /// A choice appears more than once.
    RepeatedChoice(String),
    /// A text setting was declared inert.
    InertText(String),
}

impl fmt::Display for SettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "invalid setting name {name:?}"),
            Self::EmptyRange(name) => write!(f, "limit {name:?} has an empty range"),
            Self::DefaultOutOfRange(name) => {
                write!(f, "default for setting {name:?} is out of range")
            }
            Self::InvalidChoice(name) => write!(f, "invalid choice for setting {name:?}"),
            Self::RepeatedChoice(name) => write!(f, "repeated choice for setting {name:?}"),
            Self::InertText(name) => write!(f, "text setting {name:?} cannot be inert"),
        }
    }
}

impl std::error::Error for SettingError {}

/// Settings declared so far, with one declaration per key.
#[derive(Clone, Debug, Default)]
pub struct Declarations {
    settings: BTreeMap<String, (Identity, Setting)>,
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
    /// For plugins, raise free text to [`Effect::Access`] and other settings
    /// to at least [`Effect::Ordinary`].
    ///
    /// # Errors
    /// Returns [`DeclarationError::RepeatedKey`] if a key was already declared
    /// or appears twice in this batch. All declarations stay unchanged on error.
    pub fn add(&mut self, module: &Identity, batch: Vec<Setting>) -> Result<(), DeclarationError> {
        let mut pending = BTreeMap::new();
        for mut setting in batch {
            let key = format!("{}.{}", module.id(), setting.name);
            if self.settings.contains_key(&key) || pending.contains_key(&key) {
                return Err(DeclarationError::RepeatedKey(key));
            }
            if module.owner() != Owner::Argone {
                let minimum = match setting.kind {
                    Kind::Text { .. } => Effect::Access,
                    Kind::Limit { .. } | Kind::Switch { .. } | Kind::Choice { .. } => {
                        Effect::Ordinary
                    }
                };
                setting.policy.effect = setting.policy.effect.max(minimum);
            }
            pending.insert(key, (module.clone(), setting));
        }
        self.settings.extend(pending);
        Ok(())
    }

    /// The declaring identity can read its own keys. Every other reader
    /// needs a declaration that explicitly allows sharing.
    pub fn can_read(&self, reader: &Identity, key: &str) -> bool {
        self.settings
            .get(key)
            .is_some_and(|(module, setting)| module == reader || setting.policy.readable)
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
    /// An on or off switch.
    Switch {
        /// Used if no layer supplies a usable value.
        default: bool,
    },
    /// One of the declared strings.
    Choice {
        /// Used if no layer supplies a usable value.
        default: String,
        /// Distinct ID parts, including the default.
        choices: BTreeSet<String>,
    },
}

/// Rules for accepting values from workbenches and projects.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Effect {
    /// Starts nothing and reaches nothing outside the editor. Free text cannot be inert.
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
    /// Free text or one of the declared choices.
    Text(String),
    /// Whether a switch is on.
    Switch(bool),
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
        readable: false,
    };
    let editor = Identity::new("editor".parse().expect("valid editor ID"), Owner::Argone)
        .expect("Argone owns the editor");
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
        .map(|(key, (module, setting))| (key.clone(), setting.resolve(module.id(), layers)))
        .collect()
}

impl Setting {
    /// The single ID part appended to the declaring module's ID.
    pub fn name(&self) -> &str {
        &self.name
    }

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

    /// Declare an on or off switch.
    ///
    /// # Errors
    /// Returns [`SettingError::InvalidName`] unless the name is a single module ID part.
    pub fn switch(name: String, default: bool, policy: Policy) -> Result<Self, SettingError> {
        if !is_part(&name) {
            return Err(SettingError::InvalidName(name));
        }
        Ok(Self {
            name,
            kind: Kind::Switch { default },
            policy,
        })
    }

    /// Declare a choice among distinct module ID parts.
    ///
    /// # Errors
    /// Returns a [`SettingError`] for an invalid name or choice, a repeated
    /// choice or a default that is missing from the list.
    pub fn choice(
        name: String,
        default: String,
        choices: Vec<String>,
        policy: Policy,
    ) -> Result<Self, SettingError> {
        if !is_part(&name) {
            return Err(SettingError::InvalidName(name));
        }
        let mut allowed = BTreeSet::new();
        for choice in choices {
            if !is_part(&choice) {
                return Err(SettingError::InvalidChoice(name));
            }
            if !allowed.insert(choice) {
                return Err(SettingError::RepeatedChoice(name));
            }
        }
        if !allowed.contains(&default) {
            return Err(SettingError::DefaultOutOfRange(name));
        }
        Ok(Self {
            name,
            kind: Kind::Choice {
                default,
                choices: allowed,
            },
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
            Kind::Text { default } | Kind::Choice { default, .. } => Value::Text(default.clone()),
            Kind::Switch { default } => Value::Switch(*default),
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
            Kind::Switch { .. } => {
                let switch = item.as_bool()?;
                if approval.is_some_and(|t| find(t).and_then(Item::as_bool) != Some(switch)) {
                    return None;
                }
                Some(Value::Switch(switch))
            }
            Kind::Text { .. } | Kind::Choice { .. } => {
                let text = item.as_str()?;
                if let Kind::Choice { ref choices, .. } = self.kind
                    && !choices.contains(text)
                {
                    return None;
                }
                if approval.is_some_and(|t| find(t).and_then(Item::as_str) != Some(text)) {
                    return None;
                }
                Some(Value::Text(text.to_owned()))
            }
        }
    }
}
