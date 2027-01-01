//! Open and update plain tabs from a plugin.

use argone_plugin::{Caller, Commands, tabs};

struct Guest;

fn open() -> Option<u64> {
    tabs::open(&format!("\n{}\u{202e}", "x".repeat(59)))
}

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
