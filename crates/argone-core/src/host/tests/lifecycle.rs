//! Ask running modules what they would lose on a change.

use super::loop_wait::LOOP_WAIT;
use super::support::{
    COMMANDS, Caller, Files, LOOP, TABS, WAIT, command, open, report_while_ticking, wait,
};
use super::table::hold_first_load;
use crate::host::{
    Change, Ended, Host, Limits, RequestError, Source, Unsaved, engine, engine_with_manual_ticks,
};
use argone_abi::VALUE_BYTES;
use argone_policy::module::ModuleId;
use futures_util::FutureExt;
use std::sync::mpsc;

fn run(host: &Host, id: &ModuleId, name: &str) -> Result<(), String> {
    wait(host.run_command(id, name)).unwrap()
}

fn last(host: &Host, id: &ModuleId) -> String {
    run(host, id, "last").unwrap_err()
}

#[test]
fn no_run_means_no_question_and_no_start() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let change = Change::Modules(vec![id.clone()]);
    let absent = |module| {
        assert!(host.prepare_change(module, &change).is_none());
        assert_eq!(
            wait(host.finish_change(module, &change, true)),
            Err(RequestError::Unavailable)
        );
        assert!(host.running().is_empty());
    };
    let unknown = "test.unknown".parse().unwrap();
    absent(&unknown);
    absent(&id);
    assert_eq!(last(&host, &id), "none");
    host.stop(&id);
    absent(&id);
}

#[test]
fn an_unanswered_question_to_a_computing_module_is_an_error() {
    let mut files = Files::new();
    let id = files.add("loop", LOOP);
    let (clock, tick) = engine_with_manual_ticks().unwrap();
    let (entered, running) = mpsc::channel();
    let (host, reports) = files.open(clock, Limits::default(), move |linker| {
        let entered = entered.clone();
        linker.root().func_wrap("started", move |_, ()| {
            entered.send(()).unwrap();
            Ok(())
        })
    });
    let work = command(&host, &id);
    running.recv_timeout(WAIT).unwrap();
    let answer = host.prepare_change(&id, &Change::Modules(vec![id.clone()]));
    assert_eq!(
        report_while_ticking(&reports, LOOP_WAIT, tick),
        Ok((id, Ended::Overran))
    );
    assert_eq!(wait(work), Err(RequestError::Interrupted));
    assert_eq!(wait(answer.unwrap()), Err(RequestError::Unavailable));
}

#[test]
fn a_question_waits_for_a_loading_module_and_begins_its_own_chain() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _, loading, resume) = hold_first_load(&files, engine().unwrap());
    host.restart(&id);
    loading.recv_timeout(WAIT).unwrap();
    let question = host
        .prepare_change(&id, &Change::Modules(vec![id.clone()]))
        .unwrap();
    resume.send(()).unwrap();
    assert_eq!(wait(question), Ok(Unsaved::default()));
    assert_eq!(last(&host, &id), "prepare modules test.tabs");
    let caller = Caller::from_request(&host, &id, Source::Running);
    let modules = caller.chain.modules();
    assert_eq!(modules.len(), 1);
    assert_eq!(modules[0].id(), &id);
}

#[test]
fn a_module_without_the_hook_is_ready_and_releases_every_caller() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let limits = Limits {
        callers: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(run(&host, &id, "count"), Err("1".into()));
    let change = Change::Modules(vec![]);
    for _ in 0..2 {
        assert_eq!(
            wait(host.prepare_change(&id, &change).unwrap()),
            Ok(Unsaved::default())
        );
        assert_eq!(wait(host.finish_change(&id, &change, false)), Ok(()));
    }
}

#[test]
fn only_the_current_open_tab_needs_preparation_but_close_still_finishes() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let command = |name| run(&host, &id, name);
    assert_eq!(command("open"), Err("1".into()));
    let load = host.running()[&id].0;
    let change = Change::Tab { load, id: 1 };
    let prepare = |change| wait(host.prepare_change(&id, change).unwrap()).unwrap();
    let finish = |change, canceled| wait(host.finish_change(&id, change, canceled)).unwrap();
    command("close").unwrap();
    assert_eq!(prepare(&change), Unsaved::default());
    assert_eq!(last(&host, &id), "none");
    assert_eq!(command("open"), Err("2".into()));
    host.close_tab(&id, load, 2);
    let second = Change::Tab { load, id: 2 };
    assert_eq!(prepare(&second), Unsaved::default());
    assert_eq!(last(&host, &id), "none");
    finish(&second, false);
    assert_eq!(last(&host, &id), "finish tab 2 false");
    host.restart(&id);
    assert_eq!(command("open"), Err("1".into()));
    assert_eq!(prepare(&change), Unsaved::default());
    finish(&change, true);
    assert_eq!(last(&host, &id), "none");
    let current = Change::Tab {
        load: host.running()[&id].0,
        id: 1,
    };
    assert_eq!(prepare(&current), Unsaved::default());
    assert_eq!(last(&host, &id), "prepare tab 1");
    finish(&current, true);
    assert_eq!(last(&host, &id), "finish tab 1 true");
    finish(
        &Change::Modules(vec![id.clone(), "test.other".parse().unwrap()]),
        false,
    );
    assert_eq!(
        last(&host, &id),
        "finish modules test.tabs,test.other false"
    );
}

#[test]
fn cleans_names_and_counts_only_the_ones_left_out() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let change = Change::Modules(vec![]);
    let name = format!(" {}…{} ", "x".repeat(29), "x".repeat(28));
    assert_eq!(last(&host, &id), "none");
    assert_eq!(
        wait(host.prepare_change(&id, &change).unwrap()),
        Ok(Unsaved::default())
    );
    for (command, more) in [("hundred", 0), ("extra", 1)] {
        run(&host, &id, command).unwrap();
        let reply = wait(host.prepare_change(&id, &change).unwrap()).unwrap();
        assert_eq!(reply.names, vec![name.clone(); 100]);
        assert_eq!(reply.more, more);
    }
}

#[test]
fn the_charge_includes_the_entire_list_before_either_cut() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let mut limits = Limits::default();
    let bytes = VALUE_BYTES + 101 * (VALUE_BYTES + 63);
    for capacity in [bytes - 1, bytes] {
        limits.requests.bytes_per_peer = capacity;
        let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
        run(&host, &id, "extra").unwrap();
        let answer = wait(host.prepare_change(&id, &Change::Modules(vec![])).unwrap());
        if capacity < bytes {
            assert_eq!(answer, Err(RequestError::AnswerDropped));
        } else {
            assert_eq!(answer.unwrap().more, 1);
        }
        assert_eq!(last(&host, &id), "prepare modules ");
    }
}

#[test]
fn each_request_charges_the_variant_payload_and_cancel_flag() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let mut limits = Limits::default();
    limits.requests.bytes_per_peer = 3 * VALUE_BYTES + id.as_str().len();
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(run(&host, &id, "open"), Err("1".into()));
    let change = Change::Modules(vec![id.clone()]);
    assert_eq!(
        wait(host.prepare_change(&id, &change).unwrap()),
        Ok(Unsaved::default())
    );
    assert_eq!(
        wait(host.finish_change(&id, &change, true)),
        Err(RequestError::TooLarge)
    );
    let tab = Change::Tab {
        load: host.running()[&id].0,
        id: 1,
    };
    assert_eq!(wait(host.finish_change(&id, &tab, true)), Ok(()));
    let longer = Change::Modules(vec!["test.longer".parse().unwrap()]);
    assert_eq!(
        wait(host.prepare_change(&id, &longer).unwrap()),
        Err(RequestError::TooLarge)
    );
}

#[test]
fn a_panic_during_prepare_interrupts_the_question() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, reports) = open(&files);
    run(&host, &id, "crash").unwrap();
    assert_eq!(
        wait(host.prepare_change(&id, &Change::Modules(vec![])).unwrap()),
        Err(RequestError::Interrupted)
    );
    assert!(matches!(
        reports.recv_timeout(WAIT).unwrap().1,
        Ended::Failed(_)
    ));
}

#[test]
fn a_waiting_prepare_can_be_woken_by_another_command() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    run(&host, &id, "hold").unwrap();
    let mut question = host
        .prepare_change(&id, &Change::Modules(vec![id.clone()]))
        .unwrap();
    assert_eq!(last(&host, &id), "prepare modules test.tabs");
    assert!(question.as_mut().now_or_never().is_none());
    run(&host, &id, "wake").unwrap();
    assert_eq!(wait(question).unwrap().names, ["saved later"]);
}
