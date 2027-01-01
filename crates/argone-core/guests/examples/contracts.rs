//! Exercise contract calls, caller handles and byte streams in a Rust guest.

use argone_plugin::{
    ByteStream, Caller, Commands, Reader, Refusal, Size, State, Stopped, check_size, send, size,
};
use bindings::argone::test::copies;
use bindings::argone::test::notes::{self, Entry, Kind};
use bindings::argone::test::values::{self, Change, Failure, Note, Shade};
use bindings::exports::argone::test::notes as provider;

mod streams;

#[expect(unsafe_code, reason = "wit-bindgen generates the exports")]
mod bindings {
    wit_bindgen::generate!({
        path: ["../../../sdk/argone-plugin/wit/core", "wit"],
        world: "argone:test/contracts",
        additional_derives: [PartialEq],
        with: {
            "argone:core/callers@0.1.0": argone_plugin::bindings::argone::core::callers,
            "argone:core/contracts@0.1.0": argone_plugin::bindings::argone::core::contracts,
        },
    });
    use super::Guest;
    export!(Guest with_types_in self);
}

struct Guest;

static KEPT: State<Option<Caller>> = State::new(|| None);

impl provider::Guest for Guest {
    async fn upload(
        who: Caller,
        mode: String,
        size: u32,
        bytes: ByteStream,
    ) -> Result<(), Refusal> {
        let done = (mode == "stop-relay").then(|| who.copy());
        streams::read(who, &mode, size, bytes).await;
        if let Some(caller) = done {
            bindings::observed(caller).await;
        }
        Ok(())
    }

    async fn download(who: Caller, mode: String, size: u32) -> Result<ByteStream, Refusal> {
        Ok(streams::write(who, &mode, size))
    }

    async fn count(_: Caller, _: Vec<u32>) -> Result<(), Refusal> {
        Ok(())
    }

    async fn entries(_: Caller, _: Vec<provider::Entry>) -> Result<(), Refusal> {
        Ok(())
    }

    async fn read(who: Caller, size: u32) -> Result<ByteStream, Refusal> {
        Ok(send(async move |mut writer| {
            writer.write(vec![7; size as usize]).await?;
            notes::count(who, vec![1]).await.map_err(|_| Stopped)
        }))
    }

    async fn write(_: Caller, bytes: ByteStream) -> Result<u32, Refusal> {
        let data = Reader::from(bytes)
            .read_to_end(1 << 20)
            .await
            .map_err(|_| Refusal::Interrupted)?;
        Ok(data.len() as u32)
    }

    async fn keep(who: Caller) -> Result<(), Refusal> {
        KEPT.with(|slot| *slot = Some(who));
        Ok(())
    }
}

size!(variant Kind { Nnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnn });
size!(record Entry {
    aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa,
    bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb,
    cccccccccccccccccccccccccccccccccccccccc,
    dddddddddddddddddddddddddddddddddddddddd,
    eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee,
    ffffffffffffffffffffffffffffffffffffffff,
    gggggggggggggggggggggggggggggggggggggggg,
    hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh,
});

fn entry() -> Entry {
    let kind = Kind::Nnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnn;
    Entry {
        aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa: kind,
        bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb: kind,
        cccccccccccccccccccccccccccccccccccccccc: kind,
        dddddddddddddddddddddddddddddddddddddddd: kind,
        eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee: kind,
        ffffffffffffffffffffffffffffffffffffffff: kind,
        gggggggggggggggggggggggggggggggggggggggg: kind,
        hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh: kind,
    }
}

size!(record Note { id, title });
size!(variant Shade { Light, Dark });
size!(variant Change { Clear, Rename(text) });

async fn round_trip(who: Caller) -> Result<(), Refusal> {
    macro_rules! check {
        ($name:ident, $value:expr) => {{
            let value = $value;
            check_size(&[&value])?;
            let answer = values::$name(who.copy(), value.clone()).await;
            check_size(&[&answer])?;
            println!("{} {}", value.size(), answer.size());
            assert_eq!(answer?, value);
        }};
    }
    check!(boolean, true);
    check!(number, 42_u32);
    check!(large, u64::MAX);
    check!(signed, -123_i32);
    check!(negative, i64::MIN);
    check!(ratio, 1.25_f64);
    check!(text, "café".to_owned());
    check!(strings, vec!["a".to_owned(), "b".to_owned()]);
    check!(maybe, Some("note".to_owned()));
    check!(outcome, Err::<String, u32>(7));
    check!(
        item,
        Note {
            id: 7,
            title: "new".into()
        }
    );
    check!(color, Shade::Dark);
    check!(edit, Change::Rename("draft".into()));
    check!(
        many,
        vec![Note {
            id: 5,
            title: "memo".into()
        }]
    );
    check!(maybe, None::<String>);
    check!(outcome, Ok::<String, u32>("ok".into()));
    check!(edit, Change::Clear);
    Ok(())
}

fn count_notes() -> Result<u32, Refusal> {
    static NOTES: State<Vec<Note>> = State::new(|| {
        (0..10_000)
            .map(|id| Note {
                id,
                title: format!("Note {id}"),
            })
            .collect()
    });
    static RUNS: State<u32> = State::new(|| 0);
    NOTES.with(|notes| check_size(&[notes]))?;
    Ok(RUNS.with(|runs| {
        *runs += 1;
        *runs
    }))
}

async fn write(who: Caller, command: &str) -> Result<(), Refusal> {
    let interrupt = command == "interrupt";
    let large = command == "large-write";
    let stream = send(async move |mut writer| {
        if large {
            return writer.write(vec![7; 1 << 20]).await;
        }
        for number in 1..=3 {
            if let Err(stopped) = writer.write(vec![number; 70_000]).await {
                println!("{stopped:?}");
                return Err(stopped);
            }
            if interrupt {
                return Err(Stopped);
            }
        }
        Ok(())
    });
    assert_eq!(stream.size(), 192);
    check_size(&[&stream])?;
    notes::write(who, stream).await?;
    if large {
        assert_eq!(
            Stopped.to_string(),
            "the stream stopped before all its bytes arrived"
        );
    }
    Ok(())
}

async fn read(who: Caller, command: &str) -> Result<(), Refusal> {
    let size = match command {
        "read" => 210_000,
        "empty" | "withheld-empty" => 0,
        "short" => 100,
        "over-limit" => 70_001,
        "large-read" => (1 << 20) + 100,
        "at-limit" | "withheld" | "withheld-end" | "resume" => 70_000,
        _ => unreachable!(),
    };
    let mut reader = Reader::from(notes::read(who, size).await?);
    match command {
        "short" => {
            let piece = reader.next().await?.unwrap();
            assert_eq!(piece.len(), 100);
            assert!(piece.capacity() < 200);
            assert_eq!(reader.next().await, Ok(None));
        }
        "resume" => {
            let mut first = reader.next().await?.unwrap();
            let rest = reader.read_to_end(70_000 - first.len()).await?;
            assert!(!rest.is_empty());
            first.extend(rest);
            assert_eq!(first, vec![7; 70_000]);
        }
        "at-limit" => assert_eq!(reader.read_to_end(70_000).await?, vec![7; 70_000]),
        "over-limit" => assert_eq!(reader.read_to_end(70_000).await, Err(Refusal::TooLarge)),
        "withheld-end" => assert_eq!(reader.read_to_end(70_000).await, Err(Refusal::Withheld)),
        "large-read" => {
            let limit = size as usize;
            assert_eq!(reader.read_to_end(limit).await?.len(), limit);
        }
        _ => {
            let mut bytes = Vec::new();
            let end = loop {
                match reader.next().await {
                    Ok(Some(chunk)) => {
                        assert!((1..=65_536).contains(&chunk.len()));
                        bytes.extend(chunk);
                    }
                    other => break other,
                }
            };
            assert_eq!(bytes, vec![7; size as usize]);
            let expected = if matches!(command, "withheld" | "withheld-empty") {
                Err(Refusal::Withheld)
            } else {
                Ok(None)
            };
            assert_eq!(end, expected);
            assert_eq!(reader.next().await, expected);
        }
    }
    Ok(())
}

async fn run(who: Caller, command: &str) -> Result<(), Refusal> {
    if let Some((direction @ ("upload" | "download"), mode)) = command.split_once('-') {
        let who = match mode {
            "withdraw" | "continue" => KEPT.with(Option::take).unwrap(),
            _ => who,
        };
        let route = mode;
        let mode = route.strip_prefix("forward-").unwrap_or(route);
        let sizes: &[u32] = match mode {
            "sizes" => &[0, 1, 65_536, 65_537, 1 << 20],
            "slow" => &[16 << 20],
            "tiny" | "gather" => &[65_536],
            "transfer" => &[1 << 20],
            "withdraw" | "continue" => &[131_073],
            "writer-cancel" => &[65_546],
            "leave" => &[3 << 20],
            "release" => &[1],
            "release-full" => &[170_000],
            "stop-relay" => &[100_000],
            "charge" | "lost" | "refused" | "withdraw-first" | "stop-writer" | "stop-reader" => {
                &[1]
            }
            "refused-large" | "lost-large" | "stop-writer-large" | "stop-reader-large" => &[65_537],
            _ => &[1, 65_537],
        };
        for &size in sizes {
            if direction == "upload" {
                let stream = streams::write(who.copy(), mode, size);
                values::upload(who.copy(), route.into(), size, stream).await?;
            } else {
                let stream = values::download(who.copy(), route.into(), size).await?;
                streams::read(who.copy(), mode, size, stream).await;
            }
        }
        return Ok(());
    }
    match command {
        "four" => {
            let empty = || send(|_| async { Ok(()) });
            values::four(who, empty(), empty(), empty(), empty()).await
        }
        "wrong-stream" => copies::download(who).await.map(drop),
        "alive" => Ok(()),
        "cancel-number" => {
            let mut call = Box::pin(values::number(who.copy(), 42));
            std::future::poll_fn(|cx| {
                assert!(call.as_mut().poll(cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
            bindings::observed(who).await;
            drop(call);
            Ok(())
        }
        "patch" => {
            assert_eq!(copies::number(who, 21).await?, 21);
            Ok(())
        }
        "wrong-name" => copies::signed(who, -1).await.map(drop),
        "wrong-caller" => copies::negative(who, -2).await.map(drop),
        "wrong-param" => copies::large(who, 42).await.map(drop),
        "wrong-result" => copies::text(who, "test".into()).await.map(drop),
        "absent" => copies::absent(who).await,
        "small" => {
            assert_eq!(values::number(who, 42).await?, 42);
            Ok(())
        }
        "inspect" => {
            assert_eq!(values::inspect(who, 42).await?, 43);
            Ok(())
        }
        "bounce" => values::bounce(who).await,
        "values" => round_trip(who).await,
        "many" => {
            let notes: Vec<_> = (0..10_000)
                .map(|id| Note {
                    id,
                    title: format!("Note {id}"),
                })
                .collect();
            let returned = values::many(who, notes).await?;
            assert_eq!(returned.len(), 10_000);
            assert_eq!(returned[9999].title, "Note 9999");
            Ok(())
        }
        "unchecked" => notes::count(who, vec![0; 524_288]).await,
        "oversize" => notes::count(who, vec![0; 2_000_000]).await,
        "refuse" => values::refuse(who).await,
        "data" => {
            assert_eq!(values::data(who).await?, Refusal::Busy);
            Ok(())
        }
        "count" | "too-many" => {
            let numbers = vec![0; if command == "count" { 524_287 } else { 524_288 }];
            check_size(&[&numbers])?;
            notes::count(who, numbers).await
        }
        "entries" | "extra-entry" => {
            let items = vec![entry(); if command == "entries" { 58_254 } else { 58_255 }];
            check_size(&[&items])?;
            notes::entries(who, items).await
        }
        "size" => notes::count(who, vec![count_notes()?]).await,
        "use-kept" => notes::count(KEPT.with(Option::take).unwrap(), vec![1]).await,
        "own-limit" => {
            let stream = send(async move |mut writer| {
                let result = writer.write(vec![7; 70_000]).await;
                if let Err(Stopped) = result {
                    notes::count(who, vec![1]).await.map_err(|_| Stopped)?;
                }
                result
            });
            assert_eq!(
                Reader::from(stream).read_to_end(999).await,
                Err(Refusal::TooLarge)
            );
            Ok(())
        }
        "write" | "interrupt" | "large-write" => write(who, command).await,
        _ => read(who, command).await,
    }
}

impl Commands for Guest {
    async fn run(who: Caller, command: String) -> Result<(), String> {
        if let Some(mode) = ["message", "first", "second"]
            .iter()
            .position(|&name| name == command)
        {
            return values::fail(who, mode as u32)
                .await
                .map_err(|error| match error {
                    Failure::Message(text) => text,
                    Failure::First(reason) => format!("first {reason:?}"),
                    Failure::Second(reason) => format!("second {reason:?}"),
                });
        }
        run(who, &command).await.map_err(|reason| match reason {
            Refusal::TooLarge => "too-large".into(),
            other => format!("{other:?}"),
        })
    }
}

argone_plugin::commands!(Guest);
