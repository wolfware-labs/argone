//! Read and write the top-level `argone:manifest` section of a component.
//!
//! Use [`ModuleFile`](crate::module_file::ModuleFile) to check a module before
//! running it. Tools that only inspect declarations can call [`read`] alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::component::{Malformed, custom_sections, write_length};
use crate::module::{Identity, ModuleError, ModuleId, Owner, is_part};
use crate::signature;
use crate::signer::Signer;

const SECTION_NAME: &[u8] = b"argone:manifest";

/// Maximum size of the TOML text, in bytes.
pub const MAX_BYTES: usize = 64 * 1024;
/// Maximum number of items across all six lists together.
pub const MAX_ITEMS: usize = 256;

/// What a module declares before it runs.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Manifest {
    /// The module ID claimed by this file. [`identify`] checks reserved IDs.
    pub id: ModuleId,
    /// Display name of up to 60 characters.
    pub name: String,
    /// This module's own version.
    pub version: Version,
    /// The version of the Argone interface the module expects.
    pub interface: Version,
    /// A single line of up to 200 characters, empty if omitted.
    pub description: String,
    /// Opaque service names. Compare the whole name, including any version.
    pub services: Vec<String>,
    /// Opaque event names. Compare the whole name, including any version.
    pub subscriptions: Vec<String>,
    /// Commands this module provides.
    pub commands: Vec<Entry>,
    /// Tool windows this module provides.
    pub tool_windows: Vec<Entry>,
    /// Menu commands in the order the module requests.
    pub menu: Vec<CommandRef>,
    /// Toolbar commands in the order the module requests.
    pub toolbar: Vec<CommandRef>,
}

/// The interface this host implements.
pub const INTERFACE: Version = Version {
    major: 0,
    minor: 1,
    patch: 0,
};

impl Manifest {
    /// A patch release keeps the same interface.
    pub fn is_supported(&self) -> bool {
        self.interface.major == INTERFACE.major && self.interface.minor == INTERFACE.minor
    }
}

/// A command or tool window and the label the core displays for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    pub id: String,
    pub label: String,
}

/// A command named by a menu or toolbar item.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandRef {
    pub module: ModuleId,
    pub command: String,
}

/// Three decimal numbers in major.minor.patch order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = ManifestError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut parts = text.split('.');
        let mut number = || {
            parts
                .next()
                .and_then(|part| part.parse().ok())
                .ok_or(ManifestError::Invalid("version"))
        };
        let version = Self {
            major: number()?,
            minor: number()?,
            patch: number()?,
        };
        if version.to_string() != text {
            return Err(ManifestError::Invalid("version"));
        }
        Ok(version)
    }
}

/// Why a manifest could not be read, written or attributed to a signer.
#[derive(Debug, Eq, PartialEq)]
pub enum ManifestError {
    /// The component header or a section boundary is invalid.
    NotAComponent,
    /// No top-level section holds a manifest.
    Missing,
    /// The component has or would gain a second manifest section.
    Repeated,
    /// A signature section prevents embedding a manifest.
    Signed,
    /// The format byte requires a newer Argone.
    NewerFormat,
    /// The TOML text exceeds [`MAX_BYTES`].
    TooLarge,
    /// The six lists together exceed [`MAX_ITEMS`].
    TooManyItems,
    /// A publisher or unsigned module claimed an ID reserved for Argone.
    ReservedId,
    /// Invalid format or document. The reason is escaped and may be truncated.
    Malformed(String),
    /// The named key has a value outside the manifest rules.
    Invalid(&'static str),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAComponent => f.write_str("invalid WebAssembly component"),
            Self::Missing => f.write_str("no manifest section"),
            Self::Repeated => f.write_str("more than one manifest section"),
            Self::Signed => f.write_str("cannot embed a manifest in a signed module"),
            Self::NewerFormat => f.write_str("the module needs a newer Argone"),
            Self::TooLarge => write!(f, "manifest exceeds {MAX_BYTES} bytes"),
            Self::TooManyItems => write!(f, "manifest lists exceed {MAX_ITEMS} items in total"),
            Self::ReservedId => ModuleError::ReservedId.fmt(f),
            Self::Malformed(reason) => write!(f, "malformed manifest: {reason}"),
            Self::Invalid(key) => write!(f, "invalid manifest value for {key}"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl From<Malformed> for ManifestError {
    fn from(_: Malformed) -> Self {
        Self::NotAComponent
    }
}

/// Read the declarations without checking the signer or the right to use the ID.
pub fn read(file: &[u8]) -> Result<Manifest, ManifestError> {
    let mut data = None;
    for section in custom_sections(file)? {
        let section = section?;
        if section.name == SECTION_NAME && data.replace(section.data).is_some() {
            return Err(ManifestError::Repeated);
        }
    }
    match data.ok_or(ManifestError::Missing)? {
        [1, text @ ..] => parse(text),
        [] | [0, ..] => Err(ManifestError::Malformed(
            "missing or zero format byte".into(),
        )),
        _ => Err(ManifestError::NewerFormat),
    }
}

/// Pair the module's ID with its owner. Pass the signer verified for this file.
pub fn identify(file: &[u8], signer: Signer) -> Result<(Identity, Manifest), ManifestError> {
    let manifest = read(file)?;
    let owner = match signer {
        Signer::Argone => Owner::Argone,
        Signer::Publisher(key) => Owner::Publisher(key),
        Signer::Unsigned => Owner::Content(Sha256::digest(file).into()),
    };
    let identity =
        Identity::new(manifest.id.clone(), owner).map_err(|_| ManifestError::ReservedId)?;
    Ok((identity, manifest))
}

/// Append the original TOML bytes to an unsigned component with no manifest.
pub fn embed(file: &[u8], text: &[u8]) -> Result<Vec<u8>, ManifestError> {
    parse(text)?;
    let mut found = false;
    for section in custom_sections(file)? {
        let section = section?;
        if section.name == signature::SECTION_NAME {
            return Err(ManifestError::Signed);
        }
        found |= section.name == SECTION_NAME;
    }
    if found {
        return Err(ManifestError::Repeated);
    }

    let mut bytes = file.to_vec();
    bytes.push(0);
    let size = 1 + SECTION_NAME.len() + 1 + text.len();
    write_length(&mut bytes, size as u32);
    write_length(&mut bytes, SECTION_NAME.len() as u32);
    bytes.extend_from_slice(SECTION_NAME);
    bytes.push(1);
    bytes.extend_from_slice(text);
    Ok(bytes)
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
    services: Vec<String>,
    #[serde(default)]
    subscriptions: Vec<String>,
    /// Maps require named fields. A derived struct also accepts `['greet', 'Say hello']`.
    #[serde(default)]
    commands: Vec<BTreeMap<String, String>>,
    /// Maps reject positional arrays for tool windows just as they do for commands.
    #[serde(default)]
    tool_windows: Vec<BTreeMap<String, String>>,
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
        const MAX_MESSAGE_CHARS: usize = 200;
        let mut escaped = error.message().escape_debug();
        let mut reason: String = escaped.by_ref().take(MAX_MESSAGE_CHARS).collect();
        if escaped.next().is_some() {
            reason.push_str("...");
        }
        ManifestError::Malformed(reason)
    })?;
    if doc.services.len()
        + doc.subscriptions.len()
        + doc.commands.len()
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
    if !is_line(&doc.description, 200) {
        return Err(ManifestError::Invalid("description"));
    }
    let manifest = Manifest {
        id: doc.id.parse().map_err(|_| ManifestError::Invalid("id"))?,
        name: doc.name,
        version: doc.version.parse()?,
        interface: doc
            .interface
            .parse()
            .map_err(|_| ManifestError::Invalid("interface"))?,
        description: doc.description,
        services: contract_names(doc.services, "services")?,
        subscriptions: contract_names(doc.subscriptions, "subscriptions")?,
        commands: entries(doc.commands, "commands")?,
        tool_windows: entries(doc.tool_windows, "tool-windows")?,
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
    Ok(manifest)
}

fn is_label(text: &str) -> bool {
    is_line(text, 60)
        && text.chars().any(|c| {
            // Unicode classifies these four blank Hangul fillers as letters.
            c.is_alphanumeric() && !matches!(c, '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}')
        })
}

fn is_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit
        && text.chars().all(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{2028}' | '\u{2029}' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                        | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
                )
        })
}

fn is_contract_name(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b':' | b'/' | b'@'))
}

fn unique<'a>(mut items: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    items.all(|item| seen.insert(item))
}

fn contract_names(names: Vec<String>, key: &'static str) -> Result<Vec<String>, ManifestError> {
    if !names.iter().all(|name| is_contract_name(name)) || !unique(names.iter().map(String::as_str))
    {
        return Err(ManifestError::Invalid(key));
    }
    Ok(names)
}

fn entries(
    tables: Vec<BTreeMap<String, String>>,
    key: &'static str,
) -> Result<Vec<Entry>, ManifestError> {
    let mut items = Vec::with_capacity(tables.len());
    for mut table in tables {
        let (Some(id), Some(label)) = (table.remove("id"), table.remove("label")) else {
            return Err(ManifestError::Malformed(format!(
                "{key} requires id and label"
            )));
        };
        if !table.is_empty() {
            return Err(ManifestError::Malformed(format!("unknown key in {key}")));
        }
        if !is_part(&id) || !is_label(&label) {
            return Err(ManifestError::Invalid(key));
        }
        items.push(Entry { id, label });
    }
    if !unique(items.iter().map(|entry| entry.id.as_str())) {
        return Err(ManifestError::Invalid(key));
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
