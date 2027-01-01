//! Answer calls from the contracts guest and count how many reached this module.

use argone_plugin::{ByteStream, Caller, Commands, Refusal, State};
use bindings::argone::test::notes;
use bindings::exports::argone::test::{notes as service, values};
use values::{Change, Failure, Note, Shade};

mod streams;

#[expect(unsafe_code, reason = "wit-bindgen generates the exports")]
mod bindings {
    wit_bindgen::generate!({
        path: ["../../../sdk/argone-plugin/wit/core", "wit"],
        world: "argone:test/provider",
        with: {
            "argone:core/callers@0.1.0": argone_plugin::bindings::argone::core::callers,
            "argone:core/contracts@0.1.0": argone_plugin::bindings::argone::core::contracts,
        },
    });
    use super::Guest;
    export!(Guest with_types_in self);
}

struct Guest;

static CALLS: State<u32> = State::new(|| 0);

fn called() {
    CALLS.with(|count| *count += 1);
}

impl Commands for Guest {
    async fn run(_: Caller, command: String) -> Result<(), String> {
        assert_eq!(command, "calls");
        Err(CALLS.with(|count| count.to_string()))
    }
}

argone_plugin::commands!(Guest);

impl service::Guest for Guest {
    async fn upload(
        who: Caller,
        mode: String,
        size: u32,
        bytes: ByteStream,
    ) -> Result<(), Refusal> {
        called();
        streams::read(who, &mode, size, bytes).await;
        Ok(())
    }

    async fn download(who: Caller, mode: String, size: u32) -> Result<ByteStream, Refusal> {
        called();
        Ok(streams::write(who, &mode, size))
    }

    async fn count(who: Caller, numbers: Vec<u32>) -> Result<(), Refusal> {
        called();
        if numbers.len() == 1 {
            bindings::observed(who).await;
        }
        Ok(())
    }

    async fn entries(_: Caller, _: Vec<service::Entry>) -> Result<(), Refusal> {
        called();
        Ok(())
    }

    async fn read(_: Caller, _: u32) -> Result<ByteStream, Refusal> {
        called();
        Err(Refusal::UnsupportedType)
    }

    async fn write(_: Caller, _: ByteStream) -> Result<u32, Refusal> {
        called();
        Err(Refusal::UnsupportedType)
    }

    async fn keep(_: Caller) -> Result<(), Refusal> {
        called();
        Ok(())
    }
}

macro_rules! echo {
    ($name:ident, $ty:ty) => {
        async fn $name(_: Caller, value: $ty) -> Result<$ty, Refusal> {
            called();
            Ok(value)
        }
    };
}

impl values::Guest for Guest {
    echo!(boolean, bool);
    echo!(number, u32);
    echo!(large, u64);
    echo!(signed, i32);
    echo!(negative, i64);
    echo!(ratio, f64);
    echo!(text, String);
    echo!(strings, Vec<String>);
    echo!(maybe, Option<String>);
    echo!(outcome, Result<String, u32>);
    echo!(item, Note);
    echo!(color, Shade);
    echo!(edit, Change);
    echo!(many, Vec<Note>);

    async fn inspect(who: Caller, value: u32) -> Result<u32, Refusal> {
        called();
        bindings::observed(who).await;
        Ok(value + 1)
    }

    async fn bounce(who: Caller) -> Result<(), Refusal> {
        called();
        notes::count(who, vec![42]).await
    }

    async fn refuse(_: Caller) -> Result<(), Refusal> {
        called();
        Err(Refusal::TooLarge)
    }

    async fn fail(_: Caller, mode: u32) -> Result<(), Failure> {
        called();
        Err(match mode {
            1 => Failure::First(Refusal::Busy),
            2 => Failure::Second(Refusal::Unavailable),
            _ => Failure::Message("a plain error".into()),
        })
    }

    async fn data(_: Caller) -> Result<Refusal, Refusal> {
        called();
        Ok(Refusal::Busy)
    }

    async fn upload(
        who: Caller,
        mode: String,
        size: u32,
        bytes: ByteStream,
    ) -> Result<(), Refusal> {
        if let Some(mode) = mode.strip_prefix("forward-") {
            called();
            return notes::upload(who, mode.into(), size, bytes).await;
        }
        <Self as service::Guest>::upload(who, mode, size, bytes).await
    }

    async fn download(who: Caller, mode: String, size: u32) -> Result<ByteStream, Refusal> {
        called();
        if let Some(mode) = mode.strip_prefix("forward-") {
            return notes::download(who, mode.into(), size).await;
        }
        match mode.as_str() {
            "error" => return Err(Refusal::Busy),
            "charge" => bindings::observed(who.copy()).await,
            _ => {}
        }
        Ok(streams::write(who, &mode, size))
    }

    async fn four(
        who: Caller,
        _: ByteStream,
        _: ByteStream,
        _: ByteStream,
        _: ByteStream,
    ) -> Result<(), Refusal> {
        called();
        bindings::observed(who).await;
        Ok(())
    }
}
