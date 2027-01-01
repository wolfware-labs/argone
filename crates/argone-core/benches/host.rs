//! Exercise the public host interface with small modules on disk.

use argone_core::host;
use argone_core::host::{
    Ended, Host, Limits, RequestError, Source, TimedEngine, engine, engine_with_manual_ticks,
};
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::folder::{self, Contents};
use argone_policy::module::ModuleId;
use argone_policy::module_file::FileError;
use argone_policy::registry::{LoadId, Selection};
use futures_executor::block_on;
use futures_util::FutureExt;
use futures_util::future::join_all;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::hint::black_box;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};
use support::{
    ASYNC, BARE_PING, CALLERS, Files, LOOP, NESTED_PING, PING, PING_NAME, PING_WITH_TYPES, Reports,
    WAIT, command, contract, in_background, no_tick_limit, ping_call, ping_with_exports, provider,
    swap_call, wait, while_changing, without_caller,
};

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../src/host/tests/support/guest.rs"]
mod guest;
#[path = "../src/host/tests/support/notes.rs"]
mod notes;
#[path = "../src/host/refusal.rs"]
mod refusal;
#[path = "../src/host/tests/support/routes.rs"]
mod routes;
#[path = "../src/host/tests/support/host.rs"]
mod support;

type Running = (Host, ModuleId, Reports);

fn main() -> io::Result<()> {
    let engine = engine().unwrap();
    let mut files = Files::new();
    let id = files.add("small", PING);
    let launch = || start_small(&files, &engine, &id);
    let (idle, first) = launch();
    assert_eq!(first, 42);
    bench::measure("host.start.small", 20, launch)?;

    let call = || block_on(command(black_box(&idle.0), &id)).unwrap();
    assert_eq!(call(), 42);
    bench::measure("host.request.running", 10_000, call)?;
    stop(idle);
    measure_stop("host.stop.idle", launch().0)?;

    let disable = |(host, id, reports): Running| {
        host.select(&Selection::default());
        assert_eq!(reports.recv_timeout(WAIT), Ok((id, Ended::Stopped)));
    };
    disable(launch().0);
    let mut prepared = Some(launch().0);
    bench::measure("host.disable", 1, || {
        disable(black_box(prepared.take().unwrap()))
    })?;

    let restart = |(host, id, reports): &Running| {
        host.restart(id);
        assert_eq!(block_on(command(host, id)), Ok(42));
        assert_eq!(reports.recv_timeout(WAIT), Ok((id.clone(), Ended::Stopped)));
    };
    let prepared = launch().0;
    restart(&prepared);
    bench::measure("host.restart", 20, || restart(black_box(&prepared)))?;
    stop(prepared);

    failing_payload(launch().0);
    let mut prepared = Some(launch().0);
    bench::measure("host.call.panic", 1, || {
        failing_payload(black_box(prepared.take().unwrap()))
    })?;

    cached_starts(&engine)?;
    system_interfaces(&engine)?;
    output(&engine)?;
    open(&engine)?;
    contracts(&engine)?;
    load_failure(&engine)?;
    full_budget(&engine)?;
    full_subscriber(&engine)?;
    stop_waiting(&engine)?;
    shared(&engine)?;
    callers(&engine)?;
    commands(&engine)?;
    tabs(&engine)?;
    lifecycle(&engine)?;
    sdk_contracts(&engine)?;
    route_calls()?;
    native_calls(&engine)?;
    native_activity(&engine)?;
    between(&engine)?;
    publish(&engine)?;
    guest_events(&engine)?;
    guarded_events(&engine)?;
    activity(&engine)?;
    text()?;
    memory()?;
    computation()
}

fn start_small(files: &Files, engine: &TimedEngine, id: &ModuleId) -> (Running, u32) {
    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let answer = block_on(command(&host, id)).unwrap();
    ((host, id.clone(), reports), answer)
}

fn cached_starts(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("small", PING);
    let root = files.paths[&id].parent().unwrap().to_owned();
    let prepare = |name: &str| -> io::Result<PathBuf> {
        let folder = root.join(name);
        folder::create(&folder, Contents::Rebuilt)?;
        Ok(folder)
    };
    let names = |folder: &Path| -> io::Result<BTreeSet<OsString>> {
        fs::read_dir(folder)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect()
    };
    let check = |files: &Files| {
        let (running, answer) = start_small(files, engine, &id);
        assert_eq!(answer, 42);
        stop(running);
        names(files.code.as_ref().unwrap())
    };

    files.code = Some(prepare("stored")?);
    let mut expected = check(&files)?;
    assert_eq!(expected.len(), 2);
    assert_eq!(expected.first().unwrap().len(), 64);
    assert_eq!(expected.last().unwrap(), "lock");
    let mut folders = (0..20)
        .map(|n| prepare(&format!("stored-{n}")))
        .collect::<io::Result<Vec<_>>>()?
        .into_iter();
    bench::measure("host.start.stored", folders.len() as u64, || {
        files.code = Some(folders.next().unwrap());
        start_small(&files, engine, &id)
    })?;

    assert_eq!(check(&files)?, expected);
    bench::measure("host.start.cached", 20, || start_small(&files, engine, &id))?;

    files.code = Some(full_cache(prepare("trim-check")?)?);
    expected.extend((256..511).map(|n| OsString::from(format!("{n:064x}"))));
    assert_eq!(check(&files)?, expected);
    files.code = Some(full_cache(prepare("trim")?)?);
    bench::measure("host.start.trim", 1, || start_small(&files, engine, &id))?;

    let locked = prepare("locked")?;
    let lock = File::create_new(locked.join("lock"))?;
    lock.try_lock().unwrap();
    files.code = Some(locked.clone());
    bench::measure("host.start.locked", 20, || {
        assert_eq!(start_small(&files, engine, &id).1, 42);
    })?;
    assert_eq!(names(&locked)?, BTreeSet::from([OsString::from("lock")]));
    lock.unlock()?;

    for i in 1..8 {
        files.add(&format!("module{i}"), PING);
    }
    let folders = (0..20)
        .map(|n| prepare(&format!("shared-{n}")))
        .collect::<io::Result<Vec<_>>>()?;
    let mut next = folders.iter();
    bench::measure("host.start.stored.8", folders.len() as u64, || {
        files.code = Some(next.next().unwrap().clone());
        let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
        let answers = files.paths.keys().map(|id| command(&host, id));
        assert_eq!(block_on(join_all(answers)), [Ok(42); 8]);
    })?;
    for folder in folders {
        let mut entries = names(&folder)?;
        assert!(entries.remove(OsStr::new("lock")));
        assert_eq!(entries.len(), 8);
        assert!(entries.iter().all(|name| name.len() == 64));
    }
    Ok(())
}

fn full_cache(folder: PathBuf) -> io::Result<PathBuf> {
    let now = SystemTime::now();
    let day = Duration::from_secs(24 * 60 * 60);
    for n in 0..512 {
        let file = File::create_new(folder.join(format!("{n:064x}")))?;
        if n < 256 {
            file.set_modified(now - 31 * day)?;
        } else if n == 511 {
            file.set_len(512 << 20)?;
            file.set_modified(now - 29 * day)?;
        }
    }
    Ok(folder)
}

fn open(engine: &TimedEngine) -> io::Result<()> {
    let ping = contract("ping");
    let component = provider(&[PING_NAME]);
    let mut files = Files::new();
    for i in 0..8 {
        files.add_provider(&format!("module{i}"), &component);
    }
    let open = || files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let (host, _) = open();
    assert_eq!(host.manifests().len(), 8);
    assert_eq!(host.providers(&ping).len(), 8);
    assert_eq!(host.conflicts(), std::slice::from_ref(&ping));
    bench::measure("host.open.8", 100, open)?;
    bench::measure("host.manifests.8", 1000, || black_box(&host).manifests())?;
    bench::measure("host.providers.8", 1000, || {
        black_box(&host).providers(&ping)
    })?;
    bench::measure("host.conflicts.8", 1000, || black_box(&host).conflicts())?;
    let id = files.paths.keys().next().unwrap();
    let first = |host: Host| block_on(host.request(id, Source::Core, 0, ping_call())).unwrap();
    assert_eq!(first(host), 42);
    let mut prepared = Some(open().0);
    bench::measure("host.request.first", 1, || {
        first(black_box(prepared.take().unwrap()))
    })
}

fn contracts(engine: &TimedEngine) -> io::Result<()> {
    use support::{
        ALL_TYPES, ALL_VALUES, CONTRACT_TYPES, EVENT, STREAM_EVENT, event_export, event_import,
        service,
    };

    let measure_start = |row: &str, files: &Files, id: &ModuleId| {
        let launch = || start_small(files, engine, id);
        let (running, answer) = launch();
        assert_eq!(answer, 42);
        stop(running);
        bench::measure(row, 20, launch)
    };
    let mut files = Files::new();
    let ping = service(ALL_VALUES, "i32");
    let typed = ping_with_exports(&format!(
        "{CONTRACT_TYPES}{ALL_TYPES}{ping}{PING_WITH_TYPES}"
    ));
    let id = files.add_provider("typed", &typed);
    measure_start("host.start.contract", &files, &id)?;

    let mut files = Files::new();
    let id = files.add("caller", &support::resource_imports());
    measure_start("host.start.import", &files, &id)?;

    let mut files = Files::new();
    let publish = event_import(EVENT);
    let receive = event_export(EVENT, "i32");
    let event = ping_with_exports(&format!("{CONTRACT_TYPES}{publish}{receive}"));
    let id = files.add_with_subscriptions("event", &event, &["changed"]);
    measure_start("host.start.event", &files, &id)?;

    let mut files = Files::new();
    let sync = support::command_interface(r#"(export "run" (func $ping))"#);
    let lifecycle = support::command_interface(r#"(export "prepare" (func $run))"#)
        .replace("argone:core/commands", "argone:core/lifecycle");
    let invalid = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "{PING_NAME}" (instance (export "ping" (func async
            (param "who" (own $caller)) (param "bytes" (list u8))
            (result (result (error $refusal)))))))"#
    ));
    let stream = ping_with_exports(&format!("{CONTRACT_TYPES}{}", event_import(STREAM_EVENT)));
    let ids = [
        files.add_provider("both", &provider(&[PING_NAME, "argone:test/ping@0.1.3"])),
        files.add("bare", &ping_with_exports(BARE_PING)),
        files.add("nested", &support::contract_ping(NESTED_PING)),
        files.add_packed(&wat::parse_str(sync).unwrap(), guest::COMMANDS),
        files.add("invalid", &invalid),
        files.add("resources", &support::imported_resources(64)),
        files.add("lifecycle", &lifecycle),
        files.add("stream", &stream),
    ];
    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let load = || {
        ids.each_ref().map(|id| {
            let result = block_on(command(black_box(&host), id));
            let report = reports.recv_timeout(WAIT).unwrap();
            (result, report)
        })
    };
    let messages = [
        "the module exports both argone:test/ping@0.1.0 and argone:test/ping@0.1.3",
        "the module exports argone:test/ping@0.1.0, which is not an interface",
        "the module exports argone:test/ping@0.1.0, where inner is not a function or a type",
        "the module exports argone:core/commands@0.1.0, where run is not async",
        "argone:test/ping@0.1.0 ping uses a type that cannot cross between modules: list<u8>",
        "the module imports more than 64 resources",
        "the module exports argone:core/lifecycle@0.1.0, where prepare is missing or has another type",
        "argone:test/changed@0.1.0 edited is an event but takes a byte stream",
    ];
    for ((id, message), (result, report)) in ids.iter().zip(messages).zip(load()) {
        assert_eq!(result, Err(RequestError::Unavailable));
        assert_eq!(report, (id.clone(), Ended::Failed(message.into())));
    }
    bench::measure("host.load.contract", 20, load)
}

fn load_failure(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("changed", PING);
    let refuse = || {
        Host::new(
            engine.clone(),
            black_box(files.modules(BTreeSet::from([id.clone()]))),
            Limits {
                file: 1,
                ..Limits::default()
            },
            None,
            |_| Ok(()),
            |_, _| {},
        )
    };
    let (empty, errors) = refuse();
    assert!(empty.manifests().is_empty());
    assert!(matches!(errors.as_slice(), [(module, FileError::TooLarge)] if *module == id));
    bench::measure("host.open.refused", 100, refuse)?;

    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    files.add("changed", &PING.replace("42", "43"));
    let load = || {
        let result = block_on(command(black_box(&host), &id));
        let report = reports.recv_timeout(WAIT).unwrap();
        (result, report)
    };
    assert_eq!(
        load(),
        (
            Err(RequestError::Unavailable),
            (id.clone(), Ended::Failed("the module file changed".into()))
        )
    );
    bench::measure("host.load.changed", 20, load)?;
    let down = || block_on(black_box(&host).request(&id, Source::Core, 0, ping_call()));
    assert_eq!(down(), Err(RequestError::Unavailable));
    bench::measure("host.request.down", 1000, down)
}

fn full_budget(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let caller = files.add("caller", PING);
    let receiver = files.add("receiver", PING);
    let limits = Limits {
        total_bytes: 24,
        ..Limits::default()
    };
    let (host, _) = files.open(engine.clone(), limits, |_| Ok(()));
    let (load, chain) = source(&host, &caller);
    let sender = Source::Module {
        caller: &caller,
        load,
        chain: &chain,
    };
    // One module uses its four bytes and all twelve shared bytes.
    let held = host.request::<()>(
        &receiver,
        sender,
        16,
        without_caller(Box::new(|_, _| Box::pin(std::future::pending()))),
    );
    let ask =
        |bytes| block_on(black_box(&host).request(&receiver, Source::User, bytes, ping_call()));
    assert_eq!(ask(5), Err(RequestError::Busy));
    bench::measure("host.request.busy", 1000, || ask(5))?;
    assert_eq!(ask(17), Err(RequestError::TooLarge));
    bench::measure("host.request.large", 1000, || ask(17))?;
    assert_eq!(ask(1), Err(RequestError::AnswerDropped));
    bench::measure("host.answer.dropped", 1000, || ask(1))?;
    assert_eq!(ask(0), Ok(42));

    host.stop(&caller);
    assert_eq!(held.now_or_never(), Some(Err(RequestError::Interrupted)));
    let stale = || block_on(black_box(&host).request(&receiver, sender, 0, ping_call()));
    assert_eq!(stale(), Err(RequestError::Unavailable));
    bench::measure("host.request.stale", 1000, stale)
}

fn full_subscriber(engine: &TimedEngine) -> io::Result<()> {
    let changed = contract("changed");
    let mut files = Files::new();
    let publisher = files.add("publisher", PING);
    let id = files.add_with_subscriptions("listener", PING, &["changed"]);
    let mut inbox = Limits::default();
    inbox.events.requests = 1;
    let receiver = Limits {
        unfinished: 1,
        ..Limits::default()
    };
    for (limits, name) in [
        (inbox, "host.publish.inbox"),
        (receiver, "host.publish.receiver"),
    ] {
        let (host, _) = files.open(engine.clone(), limits, |_| Ok(()));
        let (load, chain) = source(&host, &publisher);
        let (started, running) = mpsc::channel();
        host.publish(&changed, &publisher, load, &chain, 1, move |missed| {
            assert!(!missed);
            let started = started.clone();
            without_caller(Box::new(move |_, _| {
                started.send(()).unwrap();
                Box::pin(std::future::pending())
            }))
        })
        .unwrap();
        running.recv_timeout(WAIT).unwrap();
        let skip = || {
            black_box(&host)
                .publish(&changed, &publisher, load, &chain, 1, |_| {
                    panic!("delivered to a full subscriber")
                })
                .unwrap()
        };
        skip();
        let progress = host
            .activity()
            .into_iter()
            .find(|entry| entry.module == id)
            .unwrap();
        assert_eq!(progress.unfinished, 1);
        assert_eq!(progress.at_limit, limits.unfinished == 1);
        bench::measure(name, 1000, skip)?;
    }

    let limits = Limits {
        callers: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(engine.clone(), limits, |_| Ok(()));
    let (load, chain) = source(&host, &publisher);
    // Leave the only caller handle in the store.
    wait(host.request(
        &id,
        Source::User,
        0,
        Box::new(|_, _, _| Box::pin(async { Ok(((), 0)) })),
    ))
    .unwrap();
    let refuse = || {
        let (send, dropped) = mpsc::channel();
        black_box(&host)
            .publish(&changed, &publisher, load, &chain, 1, move |_| {
                let _ = send.send(());
                without_caller(Box::new(|_, _| Box::pin(async { Ok(((), 0)) })))
            })
            .unwrap();
        assert_eq!(
            dropped.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    };
    refuse();
    bench::measure("host.publish.caller", 1000, refuse)?;

    let skip = |size| {
        black_box(&host).publish(&changed, &publisher, load, &chain, size, |_| {
            panic!("delivered a refused event")
        })
    };
    assert_eq!(skip(usize::MAX), Err(RequestError::TooLarge));
    bench::measure("host.publish.large", 1000, || skip(usize::MAX))?;
    host.stop(&publisher);
    assert_eq!(skip(1), Err(RequestError::Unavailable));
    bench::measure("host.publish.stale", 1000, || skip(1))
}

fn stop_waiting(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let caller = files.add("caller", PING);
    let receiver = files.add("receiver", PING);
    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let prepare = || {
        let (load, chain) = source(&host, &caller);
        let sender = Source::Module {
            caller: &caller,
            load,
            chain: &chain,
        };
        let (started, running) = mpsc::channel();
        let held = host.request::<()>(
            &receiver,
            sender,
            0,
            without_caller(Box::new(move |_, _| {
                started.send(()).unwrap();
                Box::pin(std::future::pending())
            })),
        );
        running.recv_timeout(WAIT).unwrap();
        held
    };
    let stop = |answer: host::Answer<()>| {
        black_box(&host).stop(&caller);
        assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
        assert_eq!(
            reports.recv_timeout(WAIT),
            Ok((caller.clone(), Ended::Stopped))
        );
    };
    stop(prepare());
    let mut pending = Some(prepare());
    bench::measure("host.stop.waiting", 1, || stop(pending.take().unwrap()))
}

fn shared(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("shared", PING);
    let limits = Limits {
        total_bytes: 64,
        ..Limits::default()
    };
    let (host, reports) = files.open(engine.clone(), limits, |_| Ok(()));
    // Charge one byte above the core's 16-byte part, then the four-byte answer.
    let call = || block_on(black_box(&host).request(&id, Source::User, 17, ping_call())).unwrap();
    assert_eq!(call(), 42);
    bench::measure("host.request.shared", 10_000, call)?;
    stop((host, id, reports));
    Ok(())
}

fn callers(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("callers", CALLERS);
    let open = |callers| {
        let limits = Limits {
            callers,
            ..Limits::default()
        };
        files.open(engine.clone(), limits, |_| Ok(()))
    };
    let (host, reports) = open(1);
    let begin = || block_on(command(black_box(&host), &id)).unwrap();
    assert_eq!(begin(), 42);
    bench::measure("host.caller.begin", 1000, begin)?;
    stop((host, id.clone(), reports));

    let (host, reports) = open(2);
    let copy = || block_on(black_box(&host).request(&id, Source::User, 0, swap_call())).unwrap();
    assert_eq!(copy().modules()[0].id(), &id);
    bench::measure("host.caller.copy", 1000, copy)?;
    stop((host, id.clone(), reports));

    let (host, reports) = open(0);
    let refuse = || block_on(command(black_box(&host), &id)).unwrap_err();
    assert_eq!(refuse(), RequestError::Busy);
    bench::measure("host.caller.full", 1000, refuse)?;
    stop((host, id, reports));
    Ok(())
}

fn commands(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", guest::COMMANDS);
    let launch = || {
        let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
        block_on(host.run_command(&id, "copy")).unwrap().unwrap();
        (host, id.clone(), reports)
    };
    let running = launch();
    bench::measure("host.start.plugin", 20, launch)?;

    let run = |command| block_on(black_box(&running.0).run_command(&id, command));
    let copy = || run("copy").unwrap().unwrap();
    copy();
    bench::measure("host.command.run", 1000, copy)?;
    let error = || run("fail").unwrap().unwrap_err();
    assert_eq!(error(), format!("a {}", "x".repeat(1022)));
    bench::measure("host.command.error", 1000, error)?;
    let refused = || run("unknown").unwrap_err();
    assert_eq!(refused(), RequestError::Unavailable);
    bench::measure("host.command.undeclared", 10_000, refused)?;
    stop(running);
    Ok(())
}

fn tabs(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let ids = [0, 1, 2, 3, 4, 5, 6, 7].map(|i| {
        files.add_plugin(
            "tabs",
            &guest::TABS.replace("test.tabs", &format!("test.tabs{i}")),
        )
    });
    let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let id = &ids[0];
    let run = |command| block_on(black_box(&host).run_command(id, command)).unwrap();
    assert_eq!(run("open"), Err("1".into()));
    let load = host.tabs()[0].load;
    host.close_tab(id, load, 1);
    let update = || {
        run("update").unwrap();
        let number = run("open").unwrap_err().parse().unwrap();
        host.close_tab(id, load, number);
    };
    update();
    assert!(host.tabs().is_empty());
    bench::measure("host.tab.update", 1000, update)?;

    for id in &ids {
        block_on(host.run_command(id, "fill")).unwrap().unwrap();
    }
    let list = || black_box(&host).tabs();
    assert_eq!(list().len(), ids.len() * 256);
    bench::measure("host.tabs.8", 100, list)
}

fn lifecycle(engine: &TimedEngine) -> io::Result<()> {
    use host::{Change, Unsaved};

    let mut files = Files::new();
    let id = files.add_plugin("tabs", guest::TABS);
    let launch = || {
        let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
        block_on(host.run_command(&id, "many")).unwrap().unwrap();
        (host, id.clone(), reports)
    };
    let running = launch();
    bench::measure("host.start.lifecycle", 20, launch)?;
    let host = &running.0;
    assert_eq!(block_on(host.run_command(&id, "open")), Ok(Err("1".into())));
    let tab = Change::Tab {
        load: host.tabs()[0].load,
        id: 1,
    };
    let prepare = || block_on(black_box(host).prepare_change(&id, &tab).unwrap().1).unwrap();
    let reply = prepare();
    assert_eq!(reply.names.len(), 100);
    assert_eq!(reply.names[0].chars().count(), 60);
    assert_eq!(reply.more, 2);
    bench::measure("host.lifecycle.prepare", 1000, prepare)?;
    let modules = Change::Modules(vec![id.clone()]);
    let (asked, answer) = host.prepare_change(&id, &modules).unwrap();
    block_on(answer).unwrap();
    let finish = || block_on(black_box(host).finish_change(&asked, true)).unwrap();
    finish();
    bench::measure("host.lifecycle.finish", 1000, finish)?;
    stop(running);

    let mut files = Files::new();
    let other = files.add("plain", PING);
    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let down = || black_box(&host).prepare_change(&other, &modules);
    assert!(down().is_none());
    bench::measure("host.lifecycle.down", 10_000, down)?;
    assert_eq!(block_on(command(&host, &other)), Ok(42));
    let absent = || {
        let (asked, answer) = black_box(&host).prepare_change(&other, &modules).unwrap();
        (asked, block_on(answer).unwrap())
    };
    let (asked, reply) = absent();
    assert_eq!(reply, Unsaved::default());
    bench::measure("host.lifecycle.absent", 1000, absent)?;
    let finish_plain = || black_box(&host).finish_change(&asked, true);
    let finish = || block_on(finish_plain());
    assert_eq!(finish_plain().now_or_never(), Some(Ok(())));
    bench::measure("host.lifecycle.finish.absent", 10_000, finish)?;
    stop((host.clone(), other.clone(), reports));
    assert_eq!(finish(), Err(RequestError::Unavailable));
    assert!(down().is_none());
    bench::measure("host.lifecycle.finish.down", 10_000, finish)?;
    assert!(down().is_none());
    Ok(())
}

fn sdk_contracts(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add_plugin("contracts", notes::MANIFEST);
    let (send, calls) = mpsc::channel();
    let (host, reports) = files.open(
        engine.clone(),
        Limits::default(),
        notes::link_notes(send, notes::Options::default()),
    );
    let run = |command| {
        block_on(black_box(&host).run_command(&id, command))
            .unwrap()
            .unwrap();
        calls.try_recv().unwrap().1
    };
    let size = || run("size");
    assert_eq!(size(), notes::Action::Count(1));
    bench::measure("host.contract.size", 1000, size)?;
    let write = || run("large-write");
    assert_eq!(write(), notes::Action::Write(vec![7; 1 << 20], Ok(())));
    bench::measure("host.contract.write", 100, write)?;
    let read = || run("large-read");
    assert_eq!(read(), notes::Action::Read((1 << 20) + 100));
    bench::measure("host.contract.read", 100, read)?;
    stop((host, id, reports));
    Ok(())
}

fn route_calls() -> io::Result<()> {
    use routes::{NO_NEEDS, Pair};
    let run = |pair: &Pair, name| {
        block_on(black_box(&pair.host).run_command(&pair.sender, name)).unwrap()
    };
    let pair = Pair::with_services(NO_NEEDS, NO_NEEDS, no_tick_limit());
    let small = || run(&pair, "small").unwrap();
    small();
    bench::measure("host.route.call", 1000, small)?;
    let values = || run(&pair, "many").unwrap();
    values();
    bench::measure("host.route.values", 20, values)?;

    let needs = (true, true);
    let guarded = Pair::with_services(needs, needs, no_tick_limit());
    let mismatch = Pair::version("argone:test/values@0.1.3", "argone:test/values@0.1.0");
    let refused = || {
        [
            run(&guarded, "small").unwrap_err(),
            run(&pair, "patch").unwrap_err(),
            run(&mismatch, "wrong-param").unwrap_err(),
        ]
    };
    assert_eq!(
        refused(),
        [
            "Refusal::NotAllowed",
            "Refusal::Unavailable",
            "Refusal::DifferentType"
        ]
    );
    bench::measure("host.route.refused", 1000, refused)?;

    guarded.grant_all();
    let granted = || run(&guarded, "small").unwrap();
    granted();
    bench::measure("host.route.granted", 1000, granted)?;

    let transfer = |pair| {
        run(pair, "upload-transfer").unwrap();
        run(pair, "download-transfer").unwrap();
    };
    bench::measure("host.route.stream", 20, || transfer(&pair))?;
    let route = Pair::new(false, false);
    route.select_sender();
    let passed = || {
        run(&route, "upload-forward-transfer").unwrap();
        run(&route, "download-forward-transfer").unwrap();
    };
    passed();
    bench::measure("host.route.stream.passed", 20, passed)?;
    bench::measure("host.route.stream.granted", 20, || transfer(&guarded))?;
    guarded.large_grants();
    bench::measure("host.route.stream.tiny.plain", 1, || {
        run(&pair, "upload-tiny").unwrap()
    })?;
    bench::measure("host.route.stream.tiny", 1, || {
        run(&guarded, "upload-tiny").unwrap()
    })
}

struct Echo;

struct Block(Option<Vec<u8>>);

impl argone_abi::Bytes for Block {
    fn poll_next(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<Option<Vec<u8>>, argone_abi::Stopped>> {
        std::task::Poll::Ready(Ok(self.0.take()))
    }
}

impl argone_abi::Provider for Echo {
    fn call(
        &self,
        _: argone_abi::Caller,
        _: argone_abi::Hold,
        interface: &str,
        function: &str,
        mut arguments: Vec<argone_abi::Value>,
    ) -> futures_util::future::BoxFuture<'static, argone_abi::Answer> {
        use argone_abi::{Answer, Value};
        let name = ContractName::from_interface(interface).unwrap();
        assert_eq!(name.as_str(), routes::VALUES);
        if matches!(function, "number" | "many") {
            return Box::pin(std::future::ready(Answer::Done(Ok(arguments.pop()))));
        }
        let [Value::Text(mode), Value::U32(size), ..] = &arguments[..] else {
            unreachable!()
        };
        assert_eq!(mode, "transfer");
        assert_eq!(*size, 1 << 20);
        let data: Vec<u8> = (0..*size).map(|n| (n % 251) as u8).collect();
        if function == "download" {
            let bytes = Value::Bytes(Box::new(Block(Some(data))));
            return Box::pin(std::future::ready(Answer::Done(Ok(Some(bytes)))));
        }
        assert_eq!(function, "upload");
        let Some(Value::Bytes(mut bytes)) = arguments.pop() else {
            unreachable!()
        };
        Box::pin(async move {
            let mut offset = 0;
            while let Some(piece) = std::future::poll_fn(|cx| bytes.poll_next(cx))
                .await
                .unwrap()
            {
                let end = offset + piece.len();
                assert_eq!(piece, &data[offset..end]);
                offset = end;
            }
            assert_eq!(offset, data.len());
            Answer::Done(Ok(None))
        })
    }
}

fn native_modules(
    files: &Files,
    sender: &ModuleId,
    linked: &ModuleId,
    provider: impl argone_abi::Provider + 'static,
) -> host::Modules {
    use argone_policy::manifest::Contract;
    let mut modules = files.modules([sender.clone(), linked.clone()].into());
    let service = Contract {
        name: routes::VALUES.parse().unwrap(),
        requires: BTreeSet::new(),
        reveals: BTreeSet::new(),
    };
    modules
        .native
        .insert(linked.clone(), host::Native::new([service], provider));
    modules
}

fn native_calls(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let sender = routes::sender(&mut files);
    let linked: ModuleId = "linked".parse().unwrap();
    let modules = || native_modules(&files, &sender, &linked, Echo);
    let values: ContractName = routes::VALUES.parse().unwrap();
    let collision = || {
        let mut modules = modules();
        modules
            .files
            .insert(linked.clone(), files.paths[&sender].clone());
        let (host, errors) = Host::new(
            engine.clone(),
            black_box(modules),
            Limits::default(),
            None,
            |_| Ok(()),
            |_, _| {},
        );
        assert!(matches!(&errors[..], [(id, FileError::BuiltInId)] if id == &linked));
        assert_eq!(host.providers(&values), std::slice::from_ref(&linked));
        errors[0].1.to_string()
    };
    assert_eq!(collision(), "the module ID belongs to a built-in module");
    bench::measure("host.native.open", 20, collision)?;
    let (host, reports) = files.open_with_modules(
        engine.clone(),
        Limits::default(),
        modules(),
        routes::link_observed(mpsc::channel().0),
    );
    let run = |name| {
        block_on(black_box(&host).run_command(&sender, name))
            .unwrap()
            .unwrap()
    };
    let call = || run("small");
    call();
    bench::measure("host.native.call", 1000, call)?;
    let many = || run("many");
    many();
    bench::measure("host.native.values", 20, many)?;
    let transfer = || {
        run("upload-transfer");
        run("download-transfer");
    };
    transfer();
    bench::measure("host.native.stream", 20, transfer)?;
    stop((host, sender, reports));
    Ok(())
}

struct Silent(mpsc::Sender<()>);

impl argone_abi::Provider for Silent {
    fn call(
        &self,
        _: argone_abi::Caller,
        _: argone_abi::Hold,
        _: &str,
        _: &str,
        _: Vec<argone_abi::Value>,
    ) -> futures_util::future::BoxFuture<'static, argone_abi::Answer> {
        self.0.send(()).unwrap();
        Box::pin(std::future::pending())
    }
}

fn native_activity(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let sender = routes::sender(&mut files);
    let linked = "linked".parse().unwrap();
    let (send, started) = mpsc::channel();
    let (host, reports) = files.open_with_modules(
        engine.clone(),
        Limits::default(),
        native_modules(&files, &sender, &linked, Silent(send)),
        routes::link_observed(mpsc::channel().0),
    );
    let calls: Vec<_> = (0..64)
        .map(|_| host.run_command(&sender, "small"))
        .collect();
    for _ in &calls {
        started.recv_timeout(WAIT).unwrap();
    }
    let snapshot = || black_box(&host).activity();
    let current = snapshot();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].module, sender);
    assert_eq!(current[0].unfinished, 64);
    assert_eq!(current[0].waiting_for, [linked]);
    bench::measure("host.activity.native", 1000, snapshot)?;
    drop(calls);
    stop((host, sender, reports));
    Ok(())
}

fn between(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let receiver = files.add("receiver", PING);
    let caller = files.add("caller", ASYNC);
    let (host, reports) = files.open(engine.clone(), Limits::default(), move |linker| {
        let receiver = receiver.clone();
        linker.root().func_wrap_concurrent("record", move |cx, ()| {
            let reply = cx.with(|mut cx| {
                let state = cx.data_mut();
                let source = Source::Module {
                    caller: state.identity().id(),
                    load: state.load(),
                    chain: &Chain::begin(state.identity()),
                };
                state
                    .host()
                    .unwrap()
                    .request(&receiver, source, 0, ping_call())
            });
            Box::pin(async move {
                wasmtime::ensure!(reply.await == Ok(42), "unexpected answer");
                Ok(())
            })
        })
    });
    assert_eq!(wait(command(&host, &caller)), Ok(42));
    bench::measure("host.request.between", 1000, || {
        block_on(command(black_box(&host), &caller)).unwrap()
    })?;
    stop((host, caller, reports));
    Ok(())
}

fn source(host: &Host, id: &ModuleId) -> (LoadId, Chain) {
    wait(host.request(
        id,
        Source::User,
        0,
        Box::new(|cx, _, caller| {
            Box::pin(async move {
                let source = cx.with(|mut cx| {
                    let state = cx.data_mut();
                    (state.load(), state.take_caller(caller).unwrap())
                });
                Ok((source, 0))
            })
        }),
    ))
    .unwrap()
}

fn activity(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let ids: Vec<_> = (0..8)
        .map(|i| files.add(&format!("module{i}"), PING))
        .collect();
    let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let mut held = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let (load, chain) = source(&host, id);
        let sender = Source::Module {
            caller: id,
            load,
            chain: &chain,
        };
        let receiver = &ids[(i + 1) % ids.len()];
        for _ in 0..64 {
            held.push(host.request::<()>(
                receiver,
                sender,
                0,
                without_caller(Box::new(|_, _| Box::pin(std::future::pending()))),
            ));
        }
    }
    let snapshot = || black_box(&host).activity();
    let current = snapshot();
    assert_eq!(current.len(), 8);
    for (i, entry) in current.iter().enumerate() {
        assert_eq!(entry.module, ids[i]);
        assert_eq!(entry.unfinished, 64);
        assert!(entry.oldest_unanswered.is_some());
        assert_eq!(
            entry.waiting_for,
            std::slice::from_ref(&ids[(i + 1) % ids.len()])
        );
    }
    bench::measure("host.activity.8", 1000, snapshot)?;
    drop(held);
    assert!(snapshot().iter().all(|entry| entry.unfinished == 64
        && entry.oldest_unanswered.is_none()
        && entry.waiting_for.is_empty()));
    bench::measure("host.activity.canceled", 1000, snapshot)
}

fn publish(engine: &TimedEngine) -> io::Result<()> {
    let changed = contract("changed");
    let mut files = Files::new();
    let publisher = files.add("publisher", PING);
    let subscribers: BTreeSet<_> = (0..8)
        .map(|i| files.add_with_subscriptions(&format!("listener{i}"), PING, &["changed"]))
        .collect();
    let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let subscriptions = || black_box(&host).subscriptions(&changed);
    let listed: BTreeSet<_> = subscriptions()
        .into_iter()
        .map(|chain| chain.modules()[0].id().clone())
        .collect();
    assert_eq!(listed, subscribers);
    bench::measure("host.subscriptions.8", 1000, subscriptions)?;

    let deliver = deliver_to_eight(&host, &publisher, &changed);
    assert_eq!(BTreeSet::from(deliver()), subscribers);
    bench::measure("host.publish.8", 1000, deliver)
}

fn guest_events(engine: &TimedEngine) -> io::Result<()> {
    use guest::{publisher, subscriber};
    use support::{CONTRACT_TYPES, EVENT, event_export};

    let run = |host: &Host, id, name| block_on(black_box(host).run_command(id, name)).unwrap();
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(false));
    let (alone, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let listeners: Vec<_> = (0..8)
        .map(|i| files.add_plugin("subscriber", &subscriber(&format!("listener{i}"), false)))
        .collect();
    let (host, _) = files.open(
        engine.clone(),
        Limits::default(),
        routes::link_observed(mpsc::channel().0),
    );
    let deliver = |name, expected: &str| {
        run(&host, &sender, name).unwrap();
        for id in &listeners {
            assert_eq!(run(&host, id, "received").unwrap_err(), expected);
        }
    };
    let edit = || deliver("edit", "edit 7 Notebook");
    edit();
    bench::measure("host.publish.guest.8", 100, edit)?;
    let list = || deliver("list", "list 10000 9999 Note 9999");
    list();
    bench::measure("host.publish.guest.values", 5, list)?;

    let mut other = Files::new();
    let second = other.add_plugin("publisher", &publisher(false));
    let edited = event_export(EVENT, "i32");
    let component = ping_with_exports(&format!("{CONTRACT_TYPES}{edited}"));
    let different = other.add_with_subscriptions("different", &component, &["changed"]);
    let (mismatch, _) = other.open(engine.clone(), Limits::default(), |_| Ok(()));
    let skipped = || {
        run(&alone, &sender, "edit").unwrap();
        run(&mismatch, &second, "edit").unwrap();
        block_on(command(&mismatch, &different)).unwrap()
    };
    assert_eq!(skipped(), 42);
    bench::measure("host.publish.guest.skipped", 100, skipped)?;

    let mut guarded = Files::new();
    let denied = guarded.add_plugin("publisher", &publisher(true));
    let (host, _) = guarded.open(engine.clone(), Limits::default(), |_| Ok(()));
    let refused = || run(&host, &denied, "edit").unwrap_err();
    assert_eq!(refused(), "Refusal::NotAllowed");
    bench::measure("host.publish.guest.refused", 100, refused)
}

fn guarded_events(engine: &TimedEngine) -> io::Result<()> {
    use routes::{NETWORK, with_network};

    let changed = contract("changed");
    let unlisted = contract("unlisted");
    let mut files = Files::new();
    let event =
        format!("events=[{{name='{changed}',requires=['{NETWORK}'],reveals=['{NETWORK}']}}]");
    let publisher = with_network(&mut files, "publisher", &event);
    let subscription = format!("subscriptions=['{changed}']");
    let subscribers: BTreeSet<_> = (0..8)
        .map(|i| with_network(&mut files, &format!("listener{i}"), &subscription))
        .collect();
    let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let (load, chain) = source(&host, &publisher);
    let skip = |event: &ContractName| {
        black_box(&host).publish(event, &publisher, load, &chain, 64, |_| {
            panic!("delivered an event without a grant")
        })
    };
    let refused = || [skip(&unlisted), skip(&changed)];
    assert_eq!(refused(), [Err(RequestError::NotAllowed); 2]);
    bench::measure("host.publish.refused", 1000, refused)?;

    let grants = files.grants(&host);
    let manifests = host.manifests();
    let grant = |id: &ModuleId| {
        let (identity, manifest) = manifests
            .iter()
            .find(|(owner, _)| owner.id() == id)
            .unwrap();
        grants.grant(identity, &manifest.capabilities).unwrap();
    };
    grant(&publisher);
    bench::measure("host.publish.ungranted.8", 1000, || skip(&changed).unwrap())?;
    let active = host.activity();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].module, publisher);

    subscribers.iter().for_each(grant);
    let deliver = deliver_to_eight(&host, &publisher, &changed);
    assert_eq!(BTreeSet::from(deliver()), subscribers);
    bench::measure("host.publish.granted.8", 1000, &deliver)?;
    files.pad_grants();
    assert_eq!(BTreeSet::from(deliver()), subscribers);
    bench::measure("host.publish.granted.8.1mib", 20, deliver)
}

fn deliver_to_eight(
    host: &Host,
    publisher: &ModuleId,
    changed: &ContractName,
) -> impl Fn() -> [ModuleId; 8] {
    let (load, chain) = source(host, publisher);
    let (send, received) = mpsc::channel();
    move || {
        let send = send.clone();
        black_box(host)
            .publish(changed, publisher, load, &chain, 64, move |missed| {
                assert!(!missed);
                let send = send.clone();
                without_caller(Box::new(move |cx, _| {
                    let id = cx.with(|mut cx| cx.data_mut().identity().id().clone());
                    Box::pin(async move {
                        send.send(id).unwrap();
                        Ok(((), 0))
                    })
                }))
            })
            .unwrap();
        [(); 8].map(|_| received.recv_timeout(WAIT).unwrap())
    }
}

fn stop((host, id, reports): Running) {
    host.stop(&id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id, Ended::Stopped)));
}

fn measure_stop(name: &str, running: Running) -> io::Result<()> {
    let mut prepared = Some(running);
    bench::measure(name, 1, || stop(black_box(prepared.take().unwrap())))
}

fn failing_payload((host, id, reports): Running) {
    use std::panic::resume_unwind;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Payload(Arc<AtomicBool>);

    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            resume_unwind(Box::new(()));
        }
    }

    let dropped = Arc::new(AtomicBool::new(false));
    let flag = dropped.clone();
    let answer = host.request::<()>(
        &id,
        Source::User,
        0,
        without_caller(Box::new(move |_, _| resume_unwind(Box::new(Payload(flag))))),
    );
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((id, Ended::Failed("A host function panicked.".into())))
    );
    assert!(dropped.load(Ordering::Relaxed));
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
}

fn memory() -> io::Result<()> {
    let text = PING
        .replace("(core module $m", "(core module $m (memory 1)")
        .replace("i32.const 42", "i32.const 1 memory.grow");
    let mut files = Files::new();
    let id = files.add("grow", &text);
    let (guest, reports) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let grow = || block_on(command(black_box(&guest), &id)).unwrap();
    assert_eq!(grow(), 1);
    bench::measure("host.memory.grow", 256, grow)?;
    assert_eq!(grow(), 258);
    stop((guest, id, reports));
    Ok(())
}

const ECHO: &str = r#"(component
    (core module $m
        (memory (export "memory") 17)
        (func (export "alloc") (param i32 i32 i32 i32) (result i32) i32.const 16)
        (func (export "echo") (param i32 i32) (result i32)
            (i32.store (i32.const 0) (local.get 0))
            (i32.store (i32.const 4) (local.get 1))
            i32.const 0))
    (core instance $i (instantiate $m))
    (alias core export $i "memory" (core memory $memory))
    (alias core export $i "alloc" (core func $alloc))
    (func (export "echo") (param "value" string) (result string)
        (canon lift (core func $i "echo") (memory $memory) (realloc $alloc))))"#;

fn text() -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("echo", ECHO);
    let (guest, reports) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let input: Arc<str> = "ä".repeat(1 << 19).into();
    let echo = || {
        let value = black_box(input.clone());
        block_on(guest.request(
            &id,
            Source::User,
            value.len(),
            without_caller(Box::new(move |cx, instance| {
                Box::pin(async move {
                    let echo = cx.with(|ctx| {
                        instance.get_typed_func::<(Arc<str>,), (String,)>(ctx, "echo")
                    })?;
                    let (answer,) = echo.call_concurrent(cx, (value,)).await?;
                    let size = answer.len();
                    Ok((answer, size))
                })
            })),
        ))
        .unwrap()
    };
    assert_eq!(echo(), &*input);
    bench::measure("host.call.text.1mib", 100, echo)?;
    stop((guest, id, reports));
    Ok(())
}

fn computing(engine: &TimedEngine, ticks: u64) -> Running {
    let (started, running) = mpsc::channel();
    let mut files = Files::new();
    let id = files.add("loop", LOOP);
    let (guest, reports) = files.open(
        engine.clone(),
        Limits {
            ticks,
            ..Limits::default()
        },
        move |linker| {
            let started = started.clone();
            linker.root().func_wrap("started", move |_, ()| {
                started.send(()).unwrap();
                Ok(())
            })
        },
    );
    drop(command(&guest, &id));
    running.recv_timeout(WAIT).unwrap();
    (guest, id, reports)
}

fn computation() -> io::Result<()> {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let (_guest, id, reports) = computing(&engine, 1);
    tick();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), (id, Ended::Overran));
    let (host, id, reports) = computing(&engine, u64::MAX);
    bench::measure("host.tick", 10_000, || black_box(&tick)())?;
    host.stop(&id);
    assert_eq!(
        support::report_while_ticking(&reports, WAIT, tick),
        Ok((id, Ended::Stopped))
    );
    measure_stop("host.stop.computing", computing(&engine, u64::MAX))
}

fn system_interfaces(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let ordinary = files.add_guest("ordinary");
    let start = || {
        let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
        block_on(guest::run_guest(&host, &ordinary)).unwrap();
    };
    start();
    bench::measure("host.start.rust", 20, start)?;

    let mut files = Files::new();
    let random = files.add("random", &guest::random_component(65_536));
    let sleep = files.add("sleep", SLEEP);
    let (host, _) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let bytes = || block_on(command(black_box(&host), &random)).unwrap();
    assert_eq!(bytes(), 65_536);
    bench::measure("host.wasi.random", 100, bytes)?;
    let wait = || block_on(command(black_box(&host), &sleep)).unwrap();
    assert_eq!(wait(), 42);
    bench::measure("host.wasi.sleep", 1000, wait)?;

    let (sleeping, pending) = sleeping_module(engine);
    stop(sleeping);
    assert_eq!(pending.now_or_never(), Some(Err(RequestError::Interrupted)));
    let (sleeping, pending) = sleeping_module(engine);
    measure_stop("host.stop.sleeping", sleeping)?;
    assert_eq!(pending.now_or_never(), Some(Err(RequestError::Interrupted)));

    let mut files = Files::new();
    let id = files.add_guest("exit");
    let (host, reports) = files.open(engine.clone(), Limits::default(), |_| Ok(()));
    let exit = || {
        assert_eq!(
            block_on(guest::run_guest(black_box(&host), &id)),
            Err(RequestError::Interrupted)
        );
        assert_eq!(
            reports.recv_timeout(WAIT),
            Ok((id.clone(), Ended::Exited(3)))
        );
    };
    source(&host, &id);
    exit();
    source(&host, &id);
    bench::measure("host.exit", 1, exit)
}

fn output(engine: &TimedEngine) -> io::Result<()> {
    let mut files = Files::new();
    let id = files.add("print", PRINT);
    let limits = Limits::default();
    let (host, reports) = files.open(engine.clone(), limits, |_| Ok(()));
    let print = || block_on(command(black_box(&host), &id)).unwrap();
    let read = || black_box(&host).output(&id).unwrap();
    let line = "hello! \n";
    let lines = limits.log / line.len();
    assert_eq!(
        block_on(command(&host, &id)),
        Ok((line.len() as u32) << 4),
        "{:?}",
        reports.recv_timeout(WAIT)
    );
    assert_eq!(read().text, line);
    bench::measure("host.wasi.print", (lines - 1) as u64, print)?;
    assert_eq!(read().dropped, 0);
    print();
    assert_eq!(read().dropped, line.len() as u64);
    bench::measure("host.wasi.print.full", 1000, print)?;
    let full = read();
    assert_eq!(full.dropped, 1001 * line.len() as u64);
    assert_eq!(full.text, line.repeat(lines));
    bench::measure("host.output.full", 1000, read)
}

const PRINT: &str = r#"(component
    (import "wasi:cli/types@0.3.0" (instance $types
        (type $code (enum "io" "illegal-byte-sequence" "pipe"))
        (export "error-code" (type (eq $code)))))
    (alias export $types "error-code" (type $code))
    (type $stream (stream u8))
    (type $done (future (result (error $code))))
    (import "wasi:cli/stdout@0.3.0" (instance $out
        (export "write-via-stream" (func (param "data" $stream) (result $done)))))
    (alias export $out "write-via-stream" (func $out))
    (core module $data
        (memory (export "memory") 1)
        (data (i32.const 0) "hello!\0d\0a"))
    (core instance $data (instantiate $data))
    (alias core export $data "memory" (core memory $memory))
    (core func $output (canon lower (func $out)))
    (core func $new (canon stream.new $stream))
    (core func $write (canon stream.write $stream async (memory $memory)))
    (core func $close (canon stream.drop-writable $stream))
    (core func $drop (canon future.drop-readable $done))
    (core module $m
        (import "" "output" (func $output (param i32) (result i32)))
        (import "" "new" (func $new (result i64)))
        (import "" "write" (func $write (param i32 i32 i32) (result i32)))
        (import "" "close" (func $close (param i32)))
        (import "" "drop" (func $drop (param i32)))
        (func (export "ping") (result i32) (local $ends i64) (local $writer i32) (local $done i32)
            (local.set $ends (call $new))
            (local.set $writer (i32.wrap_i64 (i64.shr_u (local.get $ends) (i64.const 32))))
            (local.set $done (call $output (i32.wrap_i64 (local.get $ends))))
            (call $write (local.get $writer) (i32.const 0) (i32.const 8))
            (call $close (local.get $writer))
            (call $drop (local.get $done))))
    (core instance $i (instantiate $m (with "" (instance
        (export "output" (func $output))
        (export "new" (func $new))
        (export "write" (func $write))
        (export "close" (func $close))
        (export "drop" (func $drop))))))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

const SLEEP: &str = r#"(component
    (import "wasi:clocks/monotonic-clock@0.3.0" (instance $clock
        (export "wait-for" (func async (param "how-long" u64)))))
    (alias export $clock "wait-for" (func $wait))
    (core func $wait (canon lower (func $wait)))
    (core func $return (canon task.return (result u32)))
    (core module $m
        (import "" "return" (func $return (param i32)))
        (import "" "wait" (func $wait (param i64)))
        (func (export "ping") (result i32)
            (call $wait (i64.const 1))
            i32.const 42 call $return i32.const 0)
        (func (export "callback") (param i32 i32 i32) (result i32) unreachable))
    (core instance $i (instantiate $m (with "" (instance
        (export "return" (func $return)) (export "wait" (func $wait))))))
    (func (export "ping") async (result u32)
        (canon lift (core func $i "ping") async (callback (core func $i "callback")))))"#;

fn sleeping_module(engine: &TimedEngine) -> (Running, host::Answer<u32>) {
    let sleeper = ASYNC
        .replace(
            r#"(import "record" (func $record async))"#,
            r#"
            (import "wasi:clocks/monotonic-clock@0.3.0" (instance $clock
                (export "wait-for" (func async (param "how-long" u64)))))
            (alias export $clock "wait-for" (func $record))
            (import "started" (func $started))
            (core func $started (canon lower (func $started)))"#,
        )
        .replace(
            r#"(import "" "record" (func $record"#,
            r#"(import "" "started" (func $started))
            (import "" "record" (func $record (param i64)"#,
        )
        .replace("(call $record)", "(call $record (i64.const 3600000000000))")
        .replace("(global.set $set", "call $started (global.set $set")
        .replace(
            r#"(export "record" (func $record))"#,
            r#"(export "record" (func $record))
            (export "started" (func $started))"#,
        );
    let mut files = Files::new();
    let id = files.add("sleep", &sleeper);
    let (send, started) = mpsc::channel();
    let (host, reports) = files.open(engine.clone(), Limits::default(), move |linker| {
        let send = send.clone();
        linker.root().func_wrap("started", move |_, ()| {
            send.send(()).unwrap();
            Ok(())
        })
    });
    let answer = command(&host, &id);
    started.recv_timeout(WAIT).unwrap();
    ((host, id, reports), answer)
}
