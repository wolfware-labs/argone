//! Record changes and let the host pause a delivery.

use argone_plugin::{Caller, Commands, Refusal, State};
use bindings::exports::argone::test::changed::{self, Edit};

#[expect(unsafe_code, reason = "wit-bindgen generates the exports")]
mod bindings {
    wit_bindgen::generate!({
        path: ["../../../sdk/argone-plugin/wit/core", "wit"],
        world: "argone:test/subscriber",
        with: {
            "argone:core/callers@0.1.0": argone_plugin::bindings::argone::core::callers,
            "argone:core/contracts@0.1.0": argone_plugin::bindings::argone::core::contracts,
        },
    });
    use super::Guest;
    export!(Guest with_types_in self);
}

struct Guest;

static RECEIVED: State<Vec<String>> = State::new(Vec::new);

impl Commands for Guest {
    async fn run(_: Caller, command: String) -> Result<(), String> {
        assert_eq!(command, "received");
        Err(RECEIVED.with(std::mem::take).join(", "))
    }
}

argone_plugin::commands!(Guest);

impl changed::Guest for Guest {
    async fn edited(who: Caller, edit: Edit) -> Result<(), Refusal> {
        let title = if edit.id == 9 {
            edit.title.len().to_string()
        } else {
            edit.title
        };
        RECEIVED.with(|events| events.push(format!("edit {} {title}", edit.id)));
        if edit.id == 8 {
            bindings::observed(who).await;
        }
        Ok(())
    }

    async fn closed(_: Caller, id: u64) -> Result<(), Refusal> {
        RECEIVED.with(|events| events.push(format!("close {id}")));
        match id {
            8 => Err(Refusal::NotAllowed),
            9 => panic!("subscriber trapped"),
            _ => Ok(()),
        }
    }

    async fn listed(who: Caller, items: Vec<Edit>) -> Result<(), Refusal> {
        let last = items.last().unwrap();
        RECEIVED.with(|events| {
            events.push(format!("list {} {} {}", items.len(), last.id, last.title));
        });
        bindings::observed(who).await;
        Ok(())
    }
}
