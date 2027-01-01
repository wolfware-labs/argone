//! Keep the tabs of a module with the run that opened them.

use super::{Host, LoadId, ModuleId, State};
use argone_policy::text::shorten;
use std::collections::BTreeMap;
use wasmtime::component::Linker;

/// A plain tab in the main area of the window.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tab {
    /// The module that opened the tab.
    pub module: ModuleId,
    /// The run that owns the tab.
    pub load: LoadId,
    /// The tab number within this run.
    pub id: u64,
    /// One line of plain text.
    pub title: String,
    /// Whether to show the unsaved changes mark.
    pub changed: bool,
}

struct Label {
    title: String,
    changed: bool,
}

pub(super) struct Tabs {
    limit: usize,
    last: u64,
    open: BTreeMap<u64, Label>,
}

impl Tabs {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            last: 0,
            open: BTreeMap::new(),
        }
    }

    fn open(&mut self, title: String) -> Option<u64> {
        if self.open.len() >= self.limit {
            return None;
        }
        self.last = self.last.checked_add(1)?;
        self.open.insert(
            self.last,
            Label {
                title,
                changed: false,
            },
        );
        Some(self.last)
    }
}

impl Host {
    fn with_tabs<T>(
        &self,
        module: &ModuleId,
        load: LoadId,
        f: impl FnOnce(&mut Tabs) -> T,
    ) -> Option<T> {
        let mut table = self.0.table.lock().unwrap();
        Some(f(&mut table.run_mut(module, load)?.tabs))
    }

    /// List the open tabs of all current runs in module ID order, then by tab number.
    pub fn tabs(&self) -> Vec<Tab> {
        let table = self.0.table.lock().unwrap();
        let mut tabs = Vec::new();
        for (module, entry) in &table.entries {
            let Some(run) = &entry.run else { continue };
            for (&id, label) in &run.tabs.open {
                tabs.push(Tab {
                    module: module.clone(),
                    load: run.load,
                    id,
                    title: label.title.clone(),
                    changed: label.changed,
                });
            }
        }
        tabs
    }

    /// Close this tab without asking about unsaved work. Ignore an earlier run.
    pub fn close_tab(&self, module: &ModuleId, load: LoadId, tab: u64) {
        self.with_tabs(module, load, |tabs| tabs.open.remove(&tab));
    }
}

impl State {
    pub(in crate::host) fn has_tab(&self, id: u64) -> bool {
        self.with_tabs(|tabs| tabs.open.contains_key(&id))
            .unwrap_or(false)
    }

    fn with_tabs<T>(&self, f: impl FnOnce(&mut Tabs) -> T) -> Option<T> {
        self.host()?.with_tabs(self.identity().id(), self.load(), f)
    }
}

pub(in crate::host) fn link_tabs(linker: &mut Linker<State>) -> wasmtime::Result<()> {
    let mut interface = linker.instance("argone:core/tabs@0.1.0")?;
    interface.func_wrap("open", |cx, (title,): (String,)| {
        let title = shorten(&title);
        Ok((cx.data().with_tabs(|tabs| tabs.open(title)).flatten(),))
    })?;
    interface.func_wrap("set-title", |cx, (id, title): (u64, String)| {
        let title = shorten(&title);
        cx.data().with_tabs(|tabs| {
            if let Some(label) = tabs.open.get_mut(&id) {
                label.title = title;
            }
        });
        Ok(())
    })?;
    interface.func_wrap("set-changed", |cx, (id, changed): (u64, bool)| {
        cx.data().with_tabs(|tabs| {
            if let Some(label) = tabs.open.get_mut(&id) {
                label.changed = changed;
            }
        });
        Ok(())
    })?;
    interface.func_wrap("close", |cx, (id,): (u64,)| {
        cx.data().with_tabs(|tabs| tabs.open.remove(&id));
        Ok(())
    })
}
