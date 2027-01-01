//! Inspect streams, accounts and module runs in host tests.

use super::Host;
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default)]
pub(super) struct Probe {
    streams: Mutex<(usize, usize)>,
    buffers: Mutex<Vec<Weak<AtomicUsize>>>,
    results: Arc<()>,
}

impl Host {
    pub(in crate::host) fn track_pipe(&self) -> (Arc<AtomicUsize>, Arc<()>) {
        let held = Arc::new(AtomicUsize::new(0));
        let mut buffers = self.0.probe.buffers.lock().unwrap();
        buffers.retain(|buffer| buffer.strong_count() > 0);
        buffers.push(Arc::downgrade(&held));
        (held, self.0.probe.results.clone())
    }

    pub(in crate::host) fn open_pipes(&self) -> (Vec<usize>, usize) {
        let buffers = self
            .0
            .probe
            .buffers
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .map(|held| held.load(Ordering::Relaxed))
            .collect();
        (buffers, Arc::strong_count(&self.0.probe.results) - 1)
    }

    pub(in crate::host) fn stream_stats(&self) -> (usize, usize) {
        *self.0.probe.streams.lock().unwrap()
    }

    pub(in crate::host) fn buffered(&self, bytes: usize) {
        let mut stats = self.0.probe.streams.lock().unwrap();
        stats.0 = stats.0.max(bytes);
    }

    pub(in crate::host) fn checked_stream(&self) {
        self.0.probe.streams.lock().unwrap().1 += 1;
    }

    pub(in crate::host) fn usage(&self, id: &ModuleId) -> (usize, usize, usize) {
        self.0.table.lock().unwrap().entries[id].account.usage()
    }

    pub(in crate::host) fn inbox_usage(&self, id: &ModuleId) -> (usize, usize, usize) {
        self.0.table.lock().unwrap().entries[id].inbox.usage()
    }

    pub(in crate::host) fn available(&self, id: &ModuleId) -> usize {
        let table = self.0.table.lock().unwrap();
        table.entries[id]
            .run
            .as_ref()
            .unwrap()
            .module
            .mailbox
            .requests
            .available()
    }

    pub(in crate::host) fn running(&self) -> BTreeMap<ModuleId, (LoadId, bool)> {
        let table = self.0.table.lock().unwrap();
        table
            .entries
            .iter()
            .filter_map(|(id, entry)| {
                let run = entry.run.as_ref()?;
                Some((id.clone(), (run.load, table.registry.is_active(id))))
            })
            .collect()
    }
}
