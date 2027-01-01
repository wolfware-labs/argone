//! Ask running modules what they would lose on a change.

use super::loop_wait::LOOP_WAIT;
use super::support::{
    COMMANDS, Caller, FINISH, Files, LOOP, PING, PREPARE, Reports, TABS, WAIT, command,
    lifecycle_interface, open, report_while_ticking, routes::renamed, service, wait,
    without_caller,
};
use super::table::{hold, hold_first_load, one_per_peer};
use crate::host::{
    Asked, Call, Change, Ended, Host, Limits, RequestError, Source, Unsaved, engine,
    engine_with_manual_ticks,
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

fn ask(host: &Host, id: &ModuleId, change: &Change) -> Asked {
    let (asked, answer) = host.prepare_change(id, change).unwrap();
    assert_eq!(wait(answer), Ok(Unsaved::default()));
    asked
}

#[test]
fn no_run_means_no_question_and_no_start() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let change = Change::Modules(vec![id.clone()]);
    let absent = |module| {
        assert!(host.prepare_change(module, &change).is_none());
        assert!(host.running().is_empty());
    };
    let unknown = "test.unknown".parse().unwrap();
    absent(&unknown);
    absent(&id);
    assert_eq!(last(&host, &id), "none");
    let asked = ask(&host, &id, &change);
    host.stop(&id);
    absent(&id);
    assert_eq!(
        wait(host.finish_change(&asked, true)),
        Err(RequestError::Unavailable)
    );
    assert!(host.running().is_empty());
}

#[test]
fn a_restart_keeps_the_finish_out_of_the_new_run() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    assert_eq!(run(&host, &id, "open"), Err("1".into()));
    let load = host.running()[&id].0;
    for change in [
        Change::Tab { load, id: 1 },
        Change::Modules(vec![id.clone()]),
    ] {
        let asked = ask(&host, &id, &change);
        host.restart(&id);
        assert_eq!(last(&host, &id), "none");
        assert_eq!(
            wait(host.finish_change(&asked, true)),
            Err(RequestError::Unavailable)
        );
        assert_eq!(last(&host, &id), "none");
    }
}

#[test]
fn a_finish_cannot_follow_a_restart_even_without_the_hook() {
    let mut files = Files::new();
    let id = files.add("plain", PING);
    let (host, _) = open(&files);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let asked = ask(&host, &id, &Change::Modules(vec![]));
    host.restart(&id);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(
        wait(host.finish_change(&asked, false)),
        Err(RequestError::Unavailable)
    );
}

#[test]
fn the_queue_rejects_a_request_for_a_replaced_run() {
    let mut files = Files::new();
    let id = files.add("plain", PING);
    let (host, _) = open(&files);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let old = host.running()[&id].0;
    host.restart(&id);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let answer = host.request::<()>(
        &id,
        Source::Running(old),
        0,
        Box::new(|_, _, _| unreachable!()),
    );
    assert_eq!(wait(answer), Err(RequestError::Unavailable));
    assert_eq!(wait(command(&host, &id)), Ok(42));
}

#[test]
fn a_busy_finish_can_be_repeated_with_the_same_question() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = files.open(engine().unwrap(), one_per_peer(), |_| Ok(()));
    assert_eq!(last(&host, &id), "none");
    let asked = ask(&host, &id, &Change::Modules(vec![id.clone()]));
    let (started, running) = mpsc::channel();
    let held = host.request(&id, Source::Core, 0, hold(started));
    let release = running.recv_timeout(WAIT).unwrap();
    assert_eq!(
        wait(host.finish_change(&asked, true)),
        Err(RequestError::Busy)
    );
    release.send(()).unwrap();
    assert_eq!(wait(held), Ok(()));
    assert_eq!(wait(host.finish_change(&asked, true)), Ok(()));
    assert_eq!(last(&host, &id), "finish modules test.tabs true");
}

#[test]
fn an_unanswered_question_to_a_computing_module_is_an_error() {
    let mut files = Files::new();
    let prepare = service(PREPARE, "i32 i32 i64 i32");
    let finish = service(FINISH, "i32 i32 i64 i32 i32");
    let id = files.add(
        "loop",
        &lifecycle_interface(LOOP, "0.1.0", &prepare, &finish),
    );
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
    let (_, answer) = host
        .prepare_change(&id, &Change::Modules(vec![id.clone()]))
        .unwrap();
    assert_eq!(
        report_while_ticking(&reports, LOOP_WAIT, tick),
        Ok((id, Ended::Overran))
    );
    assert_eq!(wait(work), Err(RequestError::Interrupted));
    assert_eq!(wait(answer), Err(RequestError::Unavailable));
}

#[test]
fn a_question_waits_for_a_loading_module_and_begins_its_own_chain() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _, loading, resume) = hold_first_load(&files, engine().unwrap(), Limits::default());
    host.restart(&id);
    loading.recv_timeout(WAIT).unwrap();
    let (_, question) = host
        .prepare_change(&id, &Change::Modules(vec![id.clone()]))
        .unwrap();
    resume.send(()).unwrap();
    assert_eq!(wait(question), Ok(Unsaved::default()));
    assert_eq!(last(&host, &id), "prepare modules test.tabs");
    let caller = Caller::from_request(&host, &id, Source::Running(host.running()[&id].0));
    let modules = caller.chain.modules();
    assert_eq!(modules.len(), 1);
    assert_eq!(modules[0].id(), &id);
}

fn one_caller() -> Limits {
    Limits {
        callers: 1,
        ..Limits::default()
    }
}

#[test]
fn a_loading_module_without_the_hook_releases_the_queued_callers() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, _, loading, resume) = hold_first_load(&files, engine().unwrap(), one_caller());
    host.restart(&id);
    loading.recv_timeout(WAIT).unwrap();
    let change = Change::Modules(vec![]);
    let (asked, mut question) = host.prepare_change(&id, &change).unwrap();
    let mut finish = host.finish_change(&asked, false);
    assert!(question.as_mut().now_or_never().is_none());
    assert!(finish.as_mut().now_or_never().is_none());
    resume.send(()).unwrap();
    assert_eq!(wait(question), Ok(Unsaved::default()));
    assert_eq!(wait(finish), Ok(()));
    assert_eq!(run(&host, &id, "count"), Err("1".into()));
}

fn ready_despite_a_full_limit(host: &Host, id: &ModuleId) {
    assert_eq!(wait(command(host, id)), Err(RequestError::Busy));
    let change = Change::Modules(vec![]);
    let asked = ask(host, id, &change);
    assert_eq!(wait(host.finish_change(&asked, false)), Ok(()));
}

#[test]
fn a_module_without_the_hook_is_ready_with_a_full_request_limit() {
    let mut files = Files::new();
    let id = files.add("ping", PING);
    let one_unfinished = Limits {
        unfinished: 1,
        ..Limits::default()
    };
    for limits in [one_per_peer(), one_unfinished] {
        let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
        assert_eq!(wait(command(&host, &id)), Ok(42));
        let (started, running) = mpsc::channel();
        let answer = host.request(&id, Source::Core, 0, hold(started));
        let release = running.recv_timeout(WAIT).unwrap();
        ready_despite_a_full_limit(&host, &id);
        release.send(()).unwrap();
        assert_eq!(wait(answer), Ok(()));
    }
}

#[test]
fn a_module_without_the_hook_is_ready_with_a_full_caller_table() {
    let mut files = Files::new();
    let id = files.add("ping", PING);
    let (host, _) = files.open(engine().unwrap(), one_caller(), |_| Ok(()));
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let keep: Call<()> = Box::new(|_, _, _| Box::pin(async { Ok(((), 0)) }));
    assert_eq!(wait(host.request(&id, Source::User, 0, keep)), Ok(()));
    ready_despite_a_full_limit(&host, &id);
}

#[test]
fn a_busy_module_without_the_hook_is_ready_at_once() {
    let mut files = Files::new();
    let id = files.add("ping", PING);
    let (host, _) = open(&files);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let change = Change::Modules(vec![]);
    let (prepare, finish) = while_blocked(&host, &id, || {
        let (asked, answer) = host.prepare_change(&id, &change).unwrap();
        (
            answer.now_or_never(),
            host.finish_change(&asked, false).now_or_never(),
        )
    });
    assert_eq!(prepare, Some(Ok(Unsaved::default())));
    assert_eq!(finish, Some(Ok(())));
}

#[test]
fn only_the_current_open_tab_needs_preparation_but_close_still_finishes() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = files.open(engine().unwrap(), one_caller(), |_| Ok(()));
    let command = |name| run(&host, &id, name);
    assert_eq!(command("open"), Err("1".into()));
    let load = host.running()[&id].0;
    let change = Change::Tab { load, id: 1 };
    let prepare = |change| ask(&host, &id, change);
    let finish = |asked, canceled| wait(host.finish_change(asked, canceled));
    command("close").unwrap();
    let first = prepare(&change);
    prepare(&change);
    assert_eq!(last(&host, &id), "none");
    assert_eq!(command("open"), Err("2".into()));
    host.close_tab(&id, load, 2);
    let second = Change::Tab { load, id: 2 };
    let second = prepare(&second);
    assert_eq!(last(&host, &id), "none");
    finish(&second, false).unwrap();
    assert_eq!(last(&host, &id), "finish tab 2 false");
    host.restart(&id);
    assert_eq!(command("open"), Err("1".into()));
    assert!(host.prepare_change(&id, &change).is_none());
    assert_eq!(finish(&first, true), Err(RequestError::Unavailable));
    assert_eq!(last(&host, &id), "none");
    let current = Change::Tab {
        load: host.running()[&id].0,
        id: 1,
    };
    let current = prepare(&current);
    assert_eq!(last(&host, &id), "prepare tab 1");
    finish(&current, true).unwrap();
    assert_eq!(last(&host, &id), "finish tab 1 true");
    let modules = prepare(&Change::Modules(vec![
        id.clone(),
        "test.other".parse().unwrap(),
    ]));
    finish(&modules, false).unwrap();
    assert_eq!(
        last(&host, &id),
        "finish modules test.tabs,test.other false"
    );
}

fn while_blocked<T>(host: &Host, id: &ModuleId, work: impl FnOnce() -> T) -> T {
    let (started, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let answer = host.request(
        id,
        Source::User,
        0,
        without_caller(Box::new(move |_, _| {
            started.send(()).unwrap();
            held.recv_timeout(WAIT).unwrap();
            Box::pin(async { Ok(((), 0)) })
        })),
    );
    running.recv_timeout(WAIT).unwrap();
    let result = work();
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
    result
}

#[test]
fn a_tab_closed_while_its_question_waits_skips_prepare() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    assert_eq!(run(&host, &id, "open"), Err("1".into()));
    let load = host.running()[&id].0;
    let question = while_blocked(&host, &id, || {
        let (_, question) = host
            .prepare_change(&id, &Change::Tab { load, id: 1 })
            .unwrap();
        host.close_tab(&id, load, 1);
        question
    });
    assert_eq!(wait(question), Ok(Unsaved::default()));
    assert_eq!(last(&host, &id), "none");
}

#[test]
fn prepare_finds_a_later_patch_of_the_lifecycle_interface() {
    let mut files = Files::new();
    let bytes = renamed(
        "tabs",
        "argone:core/lifecycle@0.1.0",
        "argone:core/lifecycle@0.1.3",
    );
    let id = files.add_component("tabs-patch", &bytes, TABS);
    let (host, _) = open(&files);
    run(&host, &id, "hundred").unwrap();
    let (_, question) = host.prepare_change(&id, &Change::Modules(vec![])).unwrap();
    assert_eq!(wait(question).unwrap().names.len(), 100);
}

#[test]
fn cleans_names_and_counts_only_the_ones_left_out() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    let change = Change::Modules(vec![]);
    let name = format!(" {}…{} ", "x".repeat(29), "x".repeat(28));
    assert_eq!(last(&host, &id), "none");
    ask(&host, &id, &change);
    for (command, more) in [("hundred", 0), ("extra", 1)] {
        run(&host, &id, command).unwrap();
        let (_, answer) = host.prepare_change(&id, &change).unwrap();
        let reply = wait(answer).unwrap();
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
        let (_, question) = host.prepare_change(&id, &Change::Modules(vec![])).unwrap();
        let answer = wait(question);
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
    let asked = ask(&host, &id, &change);
    assert_eq!(
        wait(host.finish_change(&asked, true)),
        Err(RequestError::TooLarge)
    );
    let tab = Change::Tab {
        load: host.running()[&id].0,
        id: 1,
    };
    let asked = ask(&host, &id, &tab);
    assert_eq!(wait(host.finish_change(&asked, true)), Ok(()));
    let longer = Change::Modules(vec!["test.longer".parse().unwrap()]);
    assert_eq!(
        wait(host.prepare_change(&id, &longer).unwrap().1),
        Err(RequestError::TooLarge)
    );
}

fn interrupted(host: &Host, reports: &Reports, id: &ModuleId) {
    assert_eq!(
        wait(host.prepare_change(id, &Change::Modules(vec![])).unwrap().1),
        Err(RequestError::Interrupted)
    );
    assert!(matches!(
        reports.recv_timeout(WAIT).unwrap().1,
        Ended::Failed(_)
    ));
}

#[test]
fn a_panic_during_prepare_interrupts_the_question() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, reports) = open(&files);
    run(&host, &id, "crash").unwrap();
    interrupted(&host, &reports, &id);
}

#[test]
fn an_unreadable_list_of_names_interrupts_the_question() {
    let finish = service(FINISH, "i32 i32 i64 i32 i32");
    for (pointer, name, valid) in [(8, "x", true), (8, r"\ff", false), (65536, "x", false)] {
        let prepare = format!(
            r#"(core module $reply
                (memory (export "memory") 1)
                (data (i32.const 4) "\01")
                (data (i32.const 8) "\10")
                (data (i32.const 12) "\01")
                (data (i32.const 16) "{name}")
                (func (export "realloc") (param i32 i32 i32 i32) (result i32) i32.const 32)
                (func (export "prepare") (param i32 i32 i64 i32) (result i32)
                    (i32.store (i32.const 0) (i32.const {pointer}))
                    i32.const 0))
            (core instance $reply (instantiate $reply))
            (func $prepare {PREPARE}
                (canon lift (core func $reply "prepare")
                    (memory (core memory $reply "memory"))
                    (realloc (core func $reply "realloc"))))"#
        );
        let mut files = Files::new();
        let id = files.add(
            "reply",
            &lifecycle_interface(PING, "0.1.0", &prepare, &finish),
        );
        let (host, reports) = open(&files);
        assert_eq!(wait(command(&host, &id)), Ok(42));
        if valid {
            let (_, question) = host.prepare_change(&id, &Change::Modules(vec![])).unwrap();
            assert_eq!(wait(question).unwrap().names, ["x"]);
        } else {
            interrupted(&host, &reports, &id);
        }
    }
}

#[test]
fn a_reply_over_the_copy_limit_interrupts_the_question() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let mut limits = Limits::default();
    limits.requests.bytes_per_peer = 1000;
    let (host, reports) = files.open(engine().unwrap(), limits, |_| Ok(()));
    run(&host, &id, "many").unwrap();
    interrupted(&host, &reports, &id);
}

#[test]
fn a_waiting_prepare_can_be_woken_by_another_command() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    run(&host, &id, "hold").unwrap();
    let (_, mut question) = host
        .prepare_change(&id, &Change::Modules(vec![id.clone()]))
        .unwrap();
    assert_eq!(last(&host, &id), "prepare modules test.tabs");
    assert!(question.as_mut().now_or_never().is_none());
    run(&host, &id, "wake").unwrap();
    assert_eq!(wait(question).unwrap().names, ["saved later"]);
}

#[test]
fn a_canceled_change_finishes_after_dropping_the_question() {
    let mut files = Files::new();
    let id = files.add_plugin("tabs", TABS);
    let (host, _) = open(&files);
    run(&host, &id, "hold").unwrap();
    let change = Change::Modules(vec![id.clone()]);
    let (asked, question) = host.prepare_change(&id, &change).unwrap();
    assert_eq!(last(&host, &id), "prepare modules test.tabs");
    drop(question);
    assert_eq!(wait(host.finish_change(&asked, true)), Ok(()));
    assert_eq!(last(&host, &id), "finish modules test.tabs true");
}
