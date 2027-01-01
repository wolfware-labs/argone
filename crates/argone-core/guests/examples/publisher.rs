//! Publish changes from commands through an imported contract.

use argone_plugin::{Caller, Commands, Size, check_size, size};
use bindings::argone::test::changed::{self, Edit};

mod bindings {
    wit_bindgen::generate!({
        path: ["../../../sdk/argone-plugin/wit/core", "wit"],
        world: "argone:test/publisher",
        with: {
            "argone:core/callers@0.1.0": argone_plugin::bindings::argone::core::callers,
            "argone:core/contracts@0.1.0": argone_plugin::bindings::argone::core::contracts,
        },
    });
}

struct Guest;

size!(record Edit { id, title });

impl Commands for Guest {
    async fn run(who: Caller, command: String) -> Result<(), String> {
        match command.as_str() {
            "edit" | "hold" => {
                let edit = Edit {
                    id: if command == "hold" { 8 } else { 7 },
                    title: "Notebook".into(),
                };
                changed::edited(who, edit).await
            }
            "close" => changed::closed(who, 7).await,
            "refuse" => changed::closed(who, 8).await,
            "trap" => changed::closed(who, 9).await,
            "exact" | "over" => {
                let mut edit = Edit {
                    id: 9,
                    title: String::new(),
                };
                let bytes = 4 * 1024 * 1024 + usize::from(command == "over");
                edit.title = "x".repeat(bytes - edit.size() as usize);
                check_size(&[&edit]).unwrap();
                changed::edited(who, edit).await
            }
            "list" => {
                let items = (0..10_000)
                    .map(|id| Edit {
                        id,
                        title: format!("Note {id}"),
                    })
                    .collect::<Vec<_>>();
                check_size(&[&items]).unwrap();
                changed::listed(who, items).await
            }
            _ => unreachable!(),
        }
        .map_err(|reason| format!("{reason:?}"))
    }
}

argone_plugin::commands!(Guest);
