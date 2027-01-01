//! Keep plain tabs local to one run of a module.

use super::support::{Files, TABS, WAIT, open, wait};
use crate::host::{Ended, Host, Limits, RequestError, Tab, engine};
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;

fn run(host: &Host, module: &ModuleId, command: &str) -> Result<(), String> {
    wait(host.run_command(module, command)).unwrap()
}

#[test]
fn titles_and_marks_belong_to_one_tab_in_one_module() {
    let mut files = Files::new();
    let a = files.add_plugin("tabs", TABS);
    let b = files.add_plugin("tabs", &TABS.replace("test.tabs", "test.other"));
    let (host, _) = open(&files);
    let command = |name| run(&host, &a, name);
    assert_eq!(command("open"), Err("1".into()));
    let mut first = Tab {
        module: a.clone(),
        load: host.running()[&a].0,
        id: 1,
        title: format!(" {}…{} ", "x".repeat(29), "x".repeat(28)),
        changed: false,
    };
    assert_eq!(host.tabs(), [first.clone()]);
    assert_eq!(command("open"), Err("2".into()));
    assert_eq!(run(&host, &b, "open"), Err("1".into()));
    let mut others = host.tabs();
    others.retain(|tab| tab.module != a || tab.id != 1);
    assert_eq!(others.len(), 2);
    let check = |expected: &Tab| {
        let mut tabs = host.tabs();
        assert!(tabs.contains(expected));
        tabs.retain(|tab| tab != expected);
        assert_eq!(tabs, others);
    };
    command("rename").unwrap();
    command("mark").unwrap();
    first.title = "new title".into();
    first.changed = true;
    check(&first);
    command("unmark").unwrap();
    first.changed = false;
    command("unknown").unwrap();
    check(&first);
    command("close").unwrap();
    command("rename").unwrap();
    command("mark").unwrap();
    command("close").unwrap();
    assert_eq!(host.tabs(), others);
}

#[test]
fn closing_makes_room_without_reusing_a_number() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let limits = Limits {
        tabs: 2,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let command = |name| run(&host, &id, name);
    assert_eq!(command("open"), Err("1".into()));
    assert_eq!(command("open"), Err("2".into()));
    assert_eq!(command("open"), Err("full".into()));
    command("close").unwrap();
    assert_eq!(command("open"), Err("3".into()));
    assert_eq!(
        host.tabs().iter().map(|tab| tab.id).collect::<Vec<_>>(),
        [2, 3]
    );
}

#[test]
fn a_close_for_an_earlier_run_cannot_close_the_new_tab() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let open_tab = || {
        assert_eq!(run(&host, &id, "open"), Err("1".into()));
        host.running()[&id].0
    };
    let old = open_tab();
    host.restart(&id);
    assert!(host.tabs().is_empty());
    let current = open_tab();
    host.close_tab(&id, old, 1);
    assert_eq!(host.tabs()[0].load, current);
    host.close_tab(&id, current, 1);
    run(&host, &id, "rename").unwrap();
    assert!(host.tabs().is_empty());
}

#[test]
fn stopping_disabling_or_crashing_a_module_closes_its_tabs() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, reports) = open(&files);
    let open_tab = || {
        assert_eq!(run(&host, &id, "open"), Err("1".into()));
        assert_eq!(host.tabs().len(), 1);
    };
    open_tab();
    host.stop(&id);
    assert!(host.tabs().is_empty());
    assert_eq!(
        reports.recv_timeout(WAIT).unwrap(),
        (id.clone(), Ended::Stopped)
    );
    open_tab();
    assert_eq!(
        wait(host.run_command(&id, "panic")),
        Err(RequestError::Interrupted)
    );
    assert!(matches!(
        reports.recv_timeout(WAIT).unwrap().1,
        Ended::Failed(_)
    ));
    assert!(host.tabs().is_empty());
    open_tab();
    host.select(&Selection::default());
    assert!(host.tabs().is_empty());
}
