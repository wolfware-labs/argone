//! Read and write the top-level `argone:manifest` section of a component.
//!
//! Use [`ModuleFile`](crate::module_file::ModuleFile) to check a module before
//! running it. Tools that only inspect declarations can call [`read`] alone.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use sha2::{Digest, Sha256};

use crate::capability::Capability;
use crate::component::{Malformed, custom_sections, write_length};
use crate::contract::ContractName;
use crate::module::{Identity, ModuleError, ModuleId, Owner};
use crate::settings::{Setting, SettingError};
use crate::signature;
use crate::signer::Signer;
use crate::version::Version;

mod document;
pub use document::parse;

const SECTION_NAME: &[u8] = b"argone:manifest";

/// Maximum size of the TOML text, in bytes.
pub const MAX_BYTES: usize = 64 * 1024;
/// Maximum number of items across all top-level lists together.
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
    /// Permissions the module requests.
    pub capabilities: BTreeSet<Capability>,
    /// Services this module provides.
    pub services: Vec<Contract>,
    /// Events this module publishes.
    pub events: Vec<Contract>,
    /// Events this module listens for. None is also one of its services.
    pub subscriptions: Vec<ContractName>,
    /// Commands this module provides.
    pub commands: Vec<Command>,
    /// Settings to register under the verified module identity.
    pub settings: Vec<SettingEntry>,
    /// Views this module provides for opening files.
    pub views: Vec<View>,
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
        is_compatible(&self.interface)
    }

    /// Compare services and commands with the full WIT names of exported interfaces.
    /// A subscription may have an export but does not require one.
    ///
    /// # Errors
    /// Reports invalid or repeated names in export order, then missing services
    /// in manifest order, then the first undeclared contract by short name.
    /// Reports a missing or undeclared commands interface last.
    pub fn check_exports<'a>(
        &self,
        contracts: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ExportError> {
        let mut exports = BTreeMap::new();
        let mut commands = None;
        let mut lifecycle = None;
        for name in contracts {
            let previous = if is_commands(name) {
                commands.replace(name)
            } else if is_lifecycle(name) {
                lifecycle.replace(name)
            } else {
                let short = ContractName::from_interface(name)
                    .map_err(|_| ExportError::Name(name.to_owned()))?;
                exports.insert(short, name)
            };
            if let Some(first) = previous {
                return Err(ExportError::Repeated {
                    first: first.to_owned(),
                    second: name.to_owned(),
                });
            }
        }
        for service in &self.services {
            if exports.remove(&service.name).is_none() {
                return Err(ExportError::Missing(service.name.clone()));
            }
        }
        for subscription in &self.subscriptions {
            exports.remove(subscription);
        }
        if let Some((name, _)) = exports.pop_first() {
            return Err(ExportError::Undeclared(name));
        }
        match (commands, self.commands.is_empty()) {
            (None, false) => Err(ExportError::MissingCommands),
            (Some(name), true) => Err(ExportError::UndeclaredCommands(name.to_owned())),
            _ => Ok(()),
        }
    }
}

fn is_compatible(version: &Version) -> bool {
    version.major == INTERFACE.major && version.minor == INTERFACE.minor
}

/// Accept the full name of the core's commands interface at a version this host supports.
pub fn is_commands(name: &str) -> bool {
    core_interface(name, "argone:core/commands@")
}

/// Accept the full name of the lifecycle interface at a version this host supports.
pub fn is_lifecycle(name: &str) -> bool {
    core_interface(name, "argone:core/lifecycle@")
}

/// Accept the full name of the core's callers interface at a version this host supports.
pub fn is_callers(name: &str) -> bool {
    core_interface(name, "argone:core/callers@")
}

fn core_interface(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|version| version.parse::<Version>().ok())
        .is_some_and(|version| is_compatible(&version))
}

/// Why a component's exported contracts do not match its manifest.
#[derive(Debug, Eq, PartialEq)]
pub enum ExportError {
    /// The full interface name has no valid short name.
    Name(String),
    /// Two exports have the same short name.
    Repeated { first: String, second: String },
    /// A declared service has no matching export.
    Missing(ContractName),
    /// No service or subscription declares this export.
    Undeclared(ContractName),
    /// The manifest declares commands but the component has no commands interface.
    MissingCommands,
    /// The component exports a commands interface without declaring any commands.
    UndeclaredCommands(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => {
                write!(f, "the module exports {name}, which is not a contract name")
            }
            Self::Repeated { first, second } => {
                write!(f, "the module exports both {first} and {second}")
            }
            Self::Missing(name) => write!(f, "the module declares {name} but does not export it"),
            Self::Undeclared(name) => {
                write!(f, "the module exports {name} but does not declare it")
            }
            Self::MissingCommands => write!(
                f,
                "the module declares commands but does not export argone:core/commands@{}.{}",
                INTERFACE.major, INTERFACE.minor
            ),
            Self::UndeclaredCommands(name) => {
                write!(f, "the module exports {name} but declares no commands")
            }
        }
    }
}

impl std::error::Error for ExportError {}

/// A service or event and its declared permissions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contract {
    /// Short contract name with the compatible version, at most 128 bytes.
    pub name: ContractName,
    /// Capabilities needed to handle a call or publish an event.
    pub requires: BTreeSet<Capability>,
    /// Capabilities needed to receive the result or event.
    pub reveals: BTreeSet<Capability>,
}

/// A command, its display label and its declared permissions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Command {
    /// One ID part of at most 64 bytes, unique among the module's commands.
    pub id: String,
    /// One line of at most 60 characters with at least one letter or digit.
    pub label: String,
    /// Capabilities needed to run the command.
    pub requires: BTreeSet<Capability>,
    /// Capabilities needed to receive the result.
    pub reveals: BTreeSet<Capability>,
}

/// A setting and the label the core displays for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingEntry {
    pub label: String,
    pub setting: Setting,
}

/// A view and the files it can open.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct View {
    /// One ID part of at most 64 bytes, unique among the module's views.
    pub id: String,
    /// One line of at most 60 characters with at least one letter or digit.
    pub label: String,
    /// A leading dot matches a file name ending. Other entries match
    /// the whole file name. Both comparisons ignore ASCII case.
    pub file_types: Vec<String>,
}

/// A tool window and the label the core displays for it.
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
    /// The top-level lists together exceed [`MAX_ITEMS`].
    TooManyItems,
    /// A publisher or unsigned module claimed an ID reserved for Argone.
    ReservedId,
    /// Invalid format or document. The reason is escaped and may be truncated.
    Malformed(String),
    /// The named key has a value outside the manifest rules.
    Invalid(&'static str),
    /// The setting name is valid but the declaration was refused.
    Setting(SettingError),
    /// A service, event or subscription used a full version.
    FullVersion {
        key: &'static str,
        short: ContractName,
    },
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
            Self::Setting(error) => error.fmt(f),
            Self::FullVersion { key, short } => {
                write!(f, "use {short} in {key} instead of a full version")
            }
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
