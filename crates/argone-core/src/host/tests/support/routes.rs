//! Two Rust guests that call each other through the workbench.

use super::guest::guest;
use super::notes::MANIFEST;
use super::{Files, PING, Reports};
use crate::host::{Host, Limits, engine};
use argone_policy::access::Access;
use argone_policy::chain::Chain;
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use std::sync::mpsc::{self, Receiver};
use wasmtime::component::Resource;

pub const VALUES: &str = "argone:test/values@0.1";
pub const NOTES: &str = "argone:test/notes@0.1";
pub const NETWORK: &str = "network:api.example.org";
pub const NO_NEEDS: (bool, bool) = (false, false);

/// On a busy machine, one long poll can reach the default computing limit.
pub fn no_tick_limit() -> Limits {
    Limits {
        ticks: u64::MAX,
        ..Limits::default()
    }
}

pub struct Pair {
    pub host: Host,
    pub sender: ModuleId,
    pub provider: ModuleId,
    pub grants: Access,
    pub files: Files,
}

pub type Observed = (Chain, oneshot::Sender<()>);

pub fn link_observed(
    send: mpsc::Sender<Observed>,
) -> impl Fn(&mut wasmtime::component::Linker<crate::host::State>) -> wasmtime::Result<()> + Send + Sync
{
    move |linker| {
        let send = send.clone();
        linker
            .root()
            .func_wrap_concurrent("observed", move |cx, (who,): (Resource<Chain>,)| {
                let send = send.clone();
                Box::pin(async move {
                    let chain = cx.with(|mut store| store.data_mut().take_caller(who))?;
                    let (resume, pause) = oneshot::channel();
                    if send.send((chain, resume)).is_ok() {
                        let _ = pause.await;
                    }
                    Ok(())
                })
            })
    }
}

pub fn sender(files: &mut Files) -> ModuleId {
    files.add_plugin(
        "contracts",
        &format!("capabilities = ['{NETWORK}']\n{MANIFEST}"),
    )
}

pub fn with_network(files: &mut Files, name: &str, declarations: &str) -> ModuleId {
    let manifest = format!(
        "id='test.{name}'\nname='Test'\nversion='1.0.0'\ninterface='0.1.0'\ncapabilities=['{NETWORK}']\n{declarations}"
    );
    files.add_packed(&wat::parse_str(PING).unwrap(), &manifest)
}

fn renamed(name: &str, from: &str, to: &str) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let mut bytes = guest(name);
    let mut changed = false;
    for start in 0..=bytes.len() - from.len() {
        let part = &mut bytes[start..start + from.len()];
        if part == from.as_bytes() {
            part.copy_from_slice(to.as_bytes());
            changed = true;
        }
    }
    assert!(changed);
    bytes
}

pub fn provider(
    files: &mut Files,
    name: &str,
    notes: (bool, bool),
    values: (bool, bool),
) -> ModuleId {
    provider_at(files, name, notes, values, &guest("provider"))
}

fn provider_at(
    files: &mut Files,
    name: &str,
    notes: (bool, bool),
    values: (bool, bool),
    bytes: &[u8],
) -> ModuleId {
    let needed = |check| {
        if check {
            format!("['{NETWORK}']")
        } else {
            "[]".into()
        }
    };
    let service = |name: &str, (requires, reveals)| {
        format!(
            r#"{{ name = "{name}", requires = {}, reveals = {} }}"#,
            needed(requires),
            needed(reveals)
        )
    };
    let notes = service(NOTES, notes);
    let values = service(VALUES, values);
    let manifest = format!(
        r#"
id = "{name}"
name = "Provider"
version = "1.0.0"
interface = "0.1.0"
capabilities = ['{NETWORK}']
services = [{notes}, {values}]
commands = [{{ id = "calls", label = "Calls", requires = [], reveals = [] }}]
"#
    );
    files.add_component("provider", bytes, &manifest)
}

pub fn versioned_sender(files: &mut Files, import: &str) -> ModuleId {
    files.add_component(
        "contracts",
        &renamed("contracts", "argone:test/copies@0.1.0", import),
        MANIFEST,
    )
}

impl Pair {
    pub fn version(import: &str, export: &str) -> Self {
        let mut files = Files::new();
        let sender = versioned_sender(&mut files, import);
        let provider = provider_at(
            &mut files,
            "test.provider",
            NO_NEEDS,
            NO_NEEDS,
            &renamed("provider", "argone:test/values@0.1.0", export),
        );
        Self::open(files, sender, provider, Limits::default()).0
    }

    pub fn new(requires: bool, reveals: bool) -> Self {
        let needs = (requires, reveals);
        Self::with_services(needs, needs, Limits::default())
    }

    pub fn with_services(notes: (bool, bool), values: (bool, bool), limits: Limits) -> Self {
        let mut files = Files::new();
        let sender = sender(&mut files);
        let provider = provider(&mut files, "test.provider", notes, values);
        Self::open(files, sender, provider, limits).0
    }

    pub fn open(
        files: Files,
        sender: ModuleId,
        provider: ModuleId,
        limits: Limits,
    ) -> (Self, Receiver<Observed>) {
        let (pair, observed, _) = Self::open_with_reports(files, sender, provider, limits);
        (pair, observed)
    }

    pub fn open_with_reports(
        files: Files,
        sender: ModuleId,
        provider: ModuleId,
        limits: Limits,
    ) -> (Self, Receiver<Observed>, Reports) {
        let (send, observed) = mpsc::channel();
        let (host, reports) = files.open(engine().unwrap(), limits, link_observed(send));
        let grants = files.grants(&host);
        let pair = Self {
            host,
            sender,
            provider,
            grants,
            files,
        };
        let mut selection = pair.selection();
        selection
            .providers
            .insert(NOTES.parse().unwrap(), pair.provider.clone());
        pair.host.select(&selection);
        (pair, observed, reports)
    }

    pub fn selection(&self) -> Selection {
        Selection {
            enabled: self.files.paths.keys().cloned().collect(),
            ..Selection::default()
        }
    }

    pub fn select_sender(&self) {
        let mut selection = self.selection();
        selection
            .providers
            .insert(NOTES.parse().unwrap(), self.sender.clone());
        self.host.select(&selection);
    }

    pub fn grant_all(&self) {
        for (identity, manifest) in self.host.manifests() {
            self.grants
                .grant(&identity, &manifest.capabilities)
                .unwrap();
        }
    }

    pub fn large_grants(&self) {
        self.grant_all();
        self.files.pad_grants();
    }
}
