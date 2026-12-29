//! Exercise commands and caller handles in the host.

use argone_plugin::{Caller, Commands};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

struct Guest;

impl Commands for Guest {
    async fn run(caller: Caller, command: String) -> Result<(), String> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        static KEPT: Mutex<Option<Caller>> = Mutex::new(None);

        match command.as_str() {
            "count" => return Err(NEXT.fetch_add(1, Ordering::Relaxed).to_string()),
            "fail" => return Err(format!("a\n{}", "x".repeat(1998))),
            "panic" => panic!("command panic"),
            "keep" => *KEPT.lock().unwrap() = Some(caller),
            "use-kept" => {
                let kept = KEPT.lock().unwrap().take().unwrap();
                drop(kept.copy());
            }
            "copy" => drop(caller.copy()),
            "begin" => drop(argone_plugin::begin()),
            _ => return Err(format!("unknown command {command}")),
        }
        Ok(())
    }
}

argone_plugin::commands!(Guest);
