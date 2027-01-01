//! Open and update plain tabs from a plugin.

use argone_plugin::{Caller, Change, Commands, Lifecycle, State, tabs};
use std::future::poll_fn;
use std::task::{Poll, Waker};

struct Guest;

fn title() -> String {
    format!("\n{}\u{202e}", "x".repeat(59))
}

fn open() -> Option<u64> {
    tabs::open(&title())
}

#[derive(Default)]
struct Work {
    last: Option<String>,
    count: usize,
    crash: bool,
    hold: bool,
    waiting: Option<Waker>,
}

static WORK: State<Work> = State::new(Work::default);

impl Commands for Guest {
    async fn run(_: Caller, command: String) -> Result<(), String> {
        match command.as_str() {
            "open" => return Err(open().map_or_else(|| "full".into(), |id| id.to_string())),
            "rename" => tabs::set_title(1, "new\u{2028}title"),
            "mark" => tabs::set_changed(1, true),
            "unmark" => tabs::set_changed(1, false),
            "close" => tabs::close(1),
            "unknown" => {
                for id in [0, u64::MAX] {
                    tabs::set_title(id, "unknown");
                    tabs::set_changed(id, true);
                    tabs::close(id);
                }
            }
            "panic" => panic!("tab panic"),
            "last" => {
                return Err(WORK.with(|work| work.last.clone().unwrap_or_else(|| "none".into())));
            }
            "hundred" => WORK.with(|work| work.count = 100),
            "extra" => WORK.with(|work| work.count = 101),
            "many" => WORK.with(|work| work.count = 102),
            "crash" => WORK.with(|work| work.crash = true),
            "hold" => WORK.with(|work| work.hold = true),
            "wake" => {
                let waker = WORK.with(|work| {
                    work.hold = false;
                    work.waiting.take().unwrap()
                });
                waker.wake();
            }
            "update" => {
                let id = open().unwrap();
                tabs::set_title(id, "renamed");
                tabs::set_changed(id, true);
                tabs::close(id);
            }
            "fill" => {
                for _ in 0..256 {
                    open().unwrap();
                }
                assert!(open().is_none());
            }
            _ => return Err(format!("unknown command {command}")),
        }
        Ok(())
    }
}

argone_plugin::commands!(Guest);

fn describe(change: Change) -> String {
    match change {
        Change::Tab(id) => format!("tab {id}"),
        Change::Modules(ids) => format!("modules {}", ids.join(",")),
    }
}

impl Lifecycle for Guest {
    async fn prepare(_: Caller, change: Change) -> Vec<String> {
        let (hold, count) = WORK.with(|work| {
            assert!(!work.crash, "prepare panic");
            work.last = Some(format!("prepare {}", describe(change)));
            (work.hold, work.count)
        });
        if hold {
            poll_fn(|cx| {
                WORK.with(|work| {
                    if work.hold {
                        work.waiting = Some(cx.waker().clone());
                        Poll::Pending
                    } else {
                        Poll::Ready(())
                    }
                })
            })
            .await;
            return vec!["saved later".into()];
        }
        vec![title(); count]
    }

    async fn finish(_: Caller, change: Change, canceled: bool) {
        WORK.with(|work| work.last = Some(format!("finish {} {canceled}", describe(change))));
    }
}

argone_plugin::lifecycle!(Guest);
