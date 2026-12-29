//! Exercise contract calls, caller handles and byte streams in a Rust guest.

use argone_plugin::{
    ByteStream, Caller, Commands, Reader, Refusal, Size, State, Stopped, check_size, send, size,
};
use bindings::argone::test::notes::{self, Entry, Kind};
use bindings::exports::argone::test::notes as provider;

#[expect(unsafe_code, reason = "wit-bindgen generates the exports")]
mod bindings {
    wit_bindgen::generate!({
        path: ["../../../wit/core", "wit"],
        world: "argone:test/contracts",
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

struct Note {
    id: u32,
    title: String,
}

size!(record Note { id, title });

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
    match command {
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
        run(who, &command).await.map_err(|reason| match reason {
            Refusal::TooLarge => "too-large".into(),
            other => format!("{other:?}"),
        })
    }
}

argone_plugin::commands!(Guest);
