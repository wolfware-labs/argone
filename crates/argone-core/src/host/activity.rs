//! Snapshot a module's outstanding work without waiting for its thread.

use super::engine::TICK_MILLIS;
use super::module::Mailbox;
use super::native::Linked;
use super::request::Caller;
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

/// A reading for one run. The modules keep working during the snapshot.
#[derive(Debug)]
pub struct Activity {
    /// Module being loaded or run.
    pub module: ModuleId,
    /// Still loading or starting. A restart repeats the load and may compile the module again.
    pub loading: bool,
    /// Age of the oldest request that someone still waits for.
    pub oldest_unanswered: Option<Duration>,
    /// Occupied places, including events and work that continues after an answer.
    pub unfinished: usize,
    /// The module cannot take another request or event until a place opens.
    pub at_limit: bool,
    /// Time spent computing since the module started, including its current poll.
    pub computing: Duration,
    /// Modules that have not answered this one yet, in ID order.
    /// A linked provider can appear here but has no reading of its own
    /// and cannot be restarted.
    pub waiting_for: Vec<ModuleId>,
}

pub(super) struct Running {
    pub load: LoadId,
    pub loading: bool,
    pub mailbox: Mailbox,
}

pub(super) fn snapshot(
    running: BTreeMap<ModuleId, Running>,
    native: &BTreeMap<ModuleId, Arc<Linked>>,
    limit: usize,
    now: u64,
) -> Vec<Activity> {
    let mut activity = Vec::with_capacity(running.len());
    let mut waiting: BTreeMap<ModuleId, BTreeSet<ModuleId>> = BTreeMap::new();
    let mut record = |module: &ModuleId, id: ModuleId, load: LoadId| {
        if running.get(&id).is_none_or(|source| source.load != load) {
            return false;
        }
        waiting.entry(id).or_default().insert(module.clone());
        true
    };
    for (module, provider) in native {
        for (id, load) in provider.pending_senders() {
            record(module, id, load);
        }
    }
    for (module, run) in &running {
        let mailbox = &run.mailbox;
        let mut oldest = None;
        for (since, caller) in mailbox.requests.unanswered() {
            if let Caller::Module(id, load) = caller
                && !record(module, id, load)
            {
                continue;
            }
            oldest = Some(oldest.map_or(since, |first: u64| first.min(since)));
        }
        let available = mailbox.requests.available();
        activity.push(Activity {
            module: module.clone(),
            loading: run.loading,
            oldest_unanswered: oldest.map(|since| {
                Duration::from_millis(now.saturating_sub(since).saturating_mul(TICK_MILLIS))
            }),
            unfinished: limit - available,
            at_limit: available == 0,
            computing: mailbox.watch.elapsed(),
            waiting_for: Vec::new(),
        });
    }
    for entry in &mut activity {
        if let Some(modules) = waiting.remove(&entry.module) {
            entry.waiting_for.extend(modules);
        }
    }
    activity
}
