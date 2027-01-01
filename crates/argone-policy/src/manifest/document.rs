//! Read the TOML declarations in a format 1 manifest.

use std::collections::BTreeSet;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{Error, MapAccess, Unexpected, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer};

use super::{
    Command, CommandRef, Contract, Entry, MAX_BYTES, MAX_ITEMS, Manifest, ManifestError,
    SettingEntry, View,
};
use crate::capability::Capability;
use crate::contract::{ContractError, ContractName};
use crate::module::is_part;
use crate::settings::{Effect, Policy, Setting};
use crate::text::{LABEL_CHARS, is_drawable};

const MAX_TEXT_CHARS: usize = 200;

/// Require named fields. Derived structs also accept positional arrays.
struct Named<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TableVisitor<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for TableVisitor<T> {
            type Value = Named<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a table with named fields")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Named)
            }
        }

        deserializer.deserialize_map(TableVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContractTable {
    name: String,
    requires: Vec<String>,
    reveals: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandTable {
    id: String,
    label: String,
    requires: Vec<String>,
    reveals: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowTable {
    id: String,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ViewTable {
    id: String,
    label: String,
    file_types: Vec<String>,
}

enum SettingDefault {
    Number(u64),
    Text(String),
    Switch(bool),
}

impl<'de> Deserialize<'de> for SettingDefault {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DefaultVisitor;

        impl Visitor<'_> for DefaultVisitor {
            type Value = SettingDefault;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a nonnegative integer, a string or a boolean for `default`")
            }

            fn visit_i64<E: Error>(self, value: i64) -> Result<Self::Value, E> {
                u64::try_from(value)
                    .map(SettingDefault::Number)
                    .map_err(|_| E::invalid_value(Unexpected::Signed(value), &self))
            }

            fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(SettingDefault::Text(value.to_owned()))
            }

            fn visit_bool<E: Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(SettingDefault::Switch(value))
            }
        }

        deserializer.deserialize_any(DefaultVisitor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingTable {
    name: String,
    label: String,
    default: SettingDefault,
    min: Option<u64>,
    max: Option<u64>,
    choices: Option<Vec<String>>,
    effect: String,
    #[serde(default)]
    workbench: bool,
    #[serde(default)]
    project: bool,
    #[serde(default)]
    readable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Document {
    id: String,
    name: String,
    version: String,
    interface: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    services: Vec<Named<ContractTable>>,
    #[serde(default)]
    events: Vec<Named<ContractTable>>,
    #[serde(default)]
    subscriptions: Vec<String>,
    #[serde(default)]
    commands: Vec<Named<CommandTable>>,
    #[serde(default)]
    settings: Vec<Named<SettingTable>>,
    #[serde(default)]
    views: Vec<Named<ViewTable>>,
    #[serde(default)]
    tool_windows: Vec<Named<WindowTable>>,
    #[serde(default)]
    menu: Vec<String>,
    #[serde(default)]
    toolbar: Vec<String>,
}

/// Parse the text of a format 1 manifest, including its field and list limits.
pub fn parse(text: &[u8]) -> Result<Manifest, ManifestError> {
    if text.len() > MAX_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let doc: Document = toml_edit::de::from_slice(text).map_err(|error| {
        const MAX_MESSAGE_CHARS: usize = 400;
        let mut escaped = error.message().escape_debug();
        let mut reason: String = escaped.by_ref().take(MAX_MESSAGE_CHARS).collect();
        if escaped.next().is_some() {
            reason.push_str("...");
        }
        ManifestError::Malformed(reason)
    })?;
    if doc.capabilities.len()
        + doc.services.len()
        + doc.events.len()
        + doc.subscriptions.len()
        + doc.commands.len()
        + doc.settings.len()
        + doc.views.len()
        + doc.tool_windows.len()
        + doc.menu.len()
        + doc.toolbar.len()
        > MAX_ITEMS
    {
        return Err(ManifestError::TooManyItems);
    }
    if !is_label(&doc.name) {
        return Err(ManifestError::Invalid("name"));
    }
    if !is_line(&doc.description, MAX_TEXT_CHARS) {
        return Err(ManifestError::Invalid("description"));
    }
    let capabilities = capabilities(doc.capabilities, "capabilities")?;
    let manifest = Manifest {
        id: doc.id.parse().map_err(|_| ManifestError::Invalid("id"))?,
        name: doc.name,
        version: doc
            .version
            .parse()
            .map_err(|_| ManifestError::Invalid("version"))?,
        interface: doc
            .interface
            .parse()
            .map_err(|_| ManifestError::Invalid("interface"))?,
        description: doc.description,
        services: contracts(doc.services, "services", &capabilities)?,
        events: contracts(doc.events, "events", &capabilities)?,
        subscriptions: subscriptions(doc.subscriptions)?,
        commands: commands(doc.commands, &capabilities)?,
        settings: settings(doc.settings)?,
        views: views(doc.views)?,
        capabilities,
        tool_windows: tool_windows(doc.tool_windows)?,
        menu: command_refs(doc.menu, "menu")?,
        toolbar: command_refs(doc.toolbar, "toolbar")?,
    };
    for (key, references) in [("menu", &manifest.menu), ("toolbar", &manifest.toolbar)] {
        for reference in references {
            if reference.module == manifest.id
                && !manifest
                    .commands
                    .iter()
                    .any(|entry| entry.id == reference.command)
            {
                return Err(ManifestError::Invalid(key));
            }
        }
    }
    if manifest
        .services
        .iter()
        .any(|service| manifest.subscriptions.contains(&service.name))
    {
        return Err(ManifestError::Invalid("subscriptions"));
    }
    Ok(manifest)
}

fn is_labeled_part(id: &str, label: &str) -> bool {
    is_part(id) && is_label(label)
}

fn is_label(text: &str) -> bool {
    is_line(text, LABEL_CHARS)
        && text.chars().any(|c| {
            // Unicode classifies these four blank Hangul fillers as letters.
            c.is_alphanumeric() && !matches!(c, '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}')
        })
}

fn is_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && text.chars().all(is_drawable)
}

fn unique<'a>(mut items: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    items.all(|item| seen.insert(item))
}

fn capabilities(
    names: Vec<String>,
    key: &'static str,
) -> Result<BTreeSet<Capability>, ManifestError> {
    let mut result = BTreeSet::new();
    for name in names {
        let capability = name.parse().map_err(|_| ManifestError::Invalid(key))?;
        if !result.insert(capability) {
            return Err(ManifestError::Invalid(key));
        }
    }
    Ok(result)
}

fn item_capabilities(
    names: Vec<String>,
    key: &'static str,
    requested: &BTreeSet<Capability>,
) -> Result<BTreeSet<Capability>, ManifestError> {
    let set = capabilities(names, key)?;
    if set.contains(&Capability::Storage) || !set.is_subset(requested) {
        return Err(ManifestError::Invalid(key));
    }
    Ok(set)
}

fn contract_name(text: &str, key: &'static str) -> Result<ContractName, ManifestError> {
    text.parse().map_err(|error| match error {
        ContractError::Invalid => ManifestError::Invalid(key),
        ContractError::FullVersion(short) => ManifestError::FullVersion { key, short },
    })
}

fn contracts(
    tables: Vec<Named<ContractTable>>,
    key: &'static str,
    requested: &BTreeSet<Capability>,
) -> Result<Vec<Contract>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for Named(table) in tables {
        items.push(Contract {
            name: contract_name(&table.name, key)?,
            requires: item_capabilities(table.requires, key, requested)?,
            reveals: item_capabilities(table.reveals, key, requested)?,
        });
    }
    if !unique(items.iter().map(|item| item.name.as_str())) {
        return Err(ManifestError::Invalid(key));
    }
    Ok(items)
}

fn subscriptions(names: Vec<String>) -> Result<Vec<ContractName>, ManifestError> {
    if !unique(names.iter().map(String::as_str)) {
        return Err(ManifestError::Invalid("subscriptions"));
    }
    names
        .iter()
        .map(|name| contract_name(name, "subscriptions"))
        .collect()
}

fn commands(
    tables: Vec<Named<CommandTable>>,
    requested: &BTreeSet<Capability>,
) -> Result<Vec<Command>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for Named(table) in tables {
        if !is_labeled_part(&table.id, &table.label) {
            return Err(ManifestError::Invalid("commands"));
        }
        items.push(Command {
            id: table.id,
            label: table.label,
            requires: item_capabilities(table.requires, "commands", requested)?,
            reveals: item_capabilities(table.reveals, "commands", requested)?,
        });
    }
    if !unique(items.iter().map(|item| item.id.as_str())) {
        return Err(ManifestError::Invalid("commands"));
    }
    Ok(items)
}

fn settings(tables: Vec<Named<SettingTable>>) -> Result<Vec<SettingEntry>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for Named(table) in tables {
        if !is_labeled_part(&table.name, &table.label) {
            return Err(ManifestError::Invalid("settings"));
        }
        let effect = match table.effect.as_str() {
            "inert" => Effect::Inert,
            "ordinary" => Effect::Ordinary,
            "access" => Effect::Access,
            _ => return Err(ManifestError::Invalid("settings")),
        };
        let policy = Policy {
            effect,
            workbench: table.workbench,
            project: table.project,
            readable: table.readable,
        };
        let setting = match (table.default, table.min, table.max, table.choices) {
            (SettingDefault::Number(n), Some(min), Some(max), None) => {
                Setting::limit(table.name, n, min..=max, policy)
            }
            (SettingDefault::Switch(value), None, None, None) => {
                Setting::switch(table.name, value, policy)
            }
            (SettingDefault::Text(text), None, None, Some(choices)) => {
                Setting::choice(table.name, text, choices, policy)
            }
            (SettingDefault::Text(text), None, None, None) if is_line(&text, MAX_TEXT_CHARS) => {
                Setting::text(table.name, text, policy)
            }
            _ => return Err(ManifestError::Invalid("settings")),
        }
        .map_err(ManifestError::Setting)?;
        items.push(SettingEntry {
            label: table.label,
            setting,
        });
    }
    if !unique(items.iter().map(|item| item.setting.name())) {
        return Err(ManifestError::Invalid("settings"));
    }
    Ok(items)
}

fn is_file_type(text: &str) -> bool {
    text.len() <= 64
        && !text.ends_with('.')
        && text.bytes().any(|byte| byte.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'+'))
}

fn views(tables: Vec<Named<ViewTable>>) -> Result<Vec<View>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for Named(ViewTable {
        id,
        label,
        file_types,
    }) in tables
    {
        if !is_labeled_part(&id, &label)
            || file_types.is_empty()
            || !file_types.iter().all(|name| is_file_type(name))
            || !unique(file_types.iter().map(String::as_str))
        {
            return Err(ManifestError::Invalid("views"));
        }
        items.push(View {
            id,
            label,
            file_types,
        });
    }
    if !unique(items.iter().map(|item| item.id.as_str())) {
        return Err(ManifestError::Invalid("views"));
    }
    Ok(items)
}

fn tool_windows(tables: Vec<Named<WindowTable>>) -> Result<Vec<Entry>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for Named(WindowTable { id, label }) in tables {
        if !is_labeled_part(&id, &label) {
            return Err(ManifestError::Invalid("tool-windows"));
        }
        items.push(Entry { id, label });
    }
    if !unique(items.iter().map(|item| item.id.as_str())) {
        return Err(ManifestError::Invalid("tool-windows"));
    }
    Ok(items)
}

fn command_refs(items: Vec<String>, key: &'static str) -> Result<Vec<CommandRef>, ManifestError> {
    if !unique(items.iter().map(String::as_str)) {
        return Err(ManifestError::Invalid(key));
    }
    items
        .iter()
        .map(|item| {
            let (module, command) = item.rsplit_once('.').ok_or(ManifestError::Invalid(key))?;
            if !is_part(command) {
                return Err(ManifestError::Invalid(key));
            }
            Ok(CommandRef {
                module: module.parse().map_err(|_| ManifestError::Invalid(key))?,
                command: command.to_owned(),
            })
        })
        .collect()
}
