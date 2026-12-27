//! Contract routing guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use argone::routing::{core as host, notes};
use exports::argone::routing::notes::{Caller, FindError, Note, Piece, Refusal};
use std::sync::Mutex;
use wit_bindgen::rt::async_support::{FutureReader, StreamReader};

type Completion = Result<(), Refusal>;
type Transfer<T> = (StreamReader<T>, FutureReader<Completion>);

static KEPT: Mutex<Option<Caller>> = Mutex::new(None);
static RECEIVED: Mutex<Option<String>> = Mutex::new(None);
static HELD: Mutex<Option<Transfer<u8>>> = Mutex::new(None);
static LEFT: Mutex<Option<usize>> = Mutex::new(None);

struct Module;

const SIZE: usize = 2 * 65536 + 17;

fn bytes(size: usize, cut: bool) -> Transfer<u8> {
    let (mut writer, reader) = wit_stream::new();
    let (finish, done) = wit_future::new(|| Err(Refusal::Interrupted));
    *LEFT.lock().unwrap() = None;
    drop(wit_bindgen::spawn_local(async move {
        let left = writer.write_all((0..size).map(|n| n as u8).collect()).await;
        *LEFT.lock().unwrap() = Some(left.len());
        assert!(!cut);
        drop(writer);
        if left.is_empty() {
            let _ = finish.write(Ok(())).await;
        }
    }));
    (reader, done)
}

fn status(result: Completion) -> &'static str {
    match result {
        Ok(()) => "complete",
        Err(Refusal::Interrupted) => "Interrupted",
        Err(reason) => reason.name(),
    }
}

async fn count((data, done): Transfer<u8>) -> (u64, Completion) {
    let payload = data.collect().await;
    assert!(payload.iter().enumerate().all(|(i, &b)| b == i as u8));
    (payload.len() as u64, done.await)
}

async fn report(stream: Transfer<u8>) -> String {
    let (len, result) = count(stream).await;
    format!("{len} bytes, {}", status(result))
}

impl Guest for Module {
    async fn scenario(name: String) -> String {
        match name.as_str() {
            "size" => {
                let prefix = String::from("résumé");
                let bytes = abi::request_bytes(&[abi::Value::Text(prefix.clone())]);
                let found = notes::find(host::begin(), prefix).await.unwrap();
                assert_eq!(found.len(), 1);
                bytes.to_string()
            }
            "hundred" => {
                let found = notes::find(host::begin(), name).await.unwrap();
                assert!(
                    found
                        .iter()
                        .enumerate()
                        .all(|(i, note)| note.id == i as u32)
                );
                format!("{} notes", found.len())
            }
            "large" => {
                let stream = notes::read(host::begin(), 16 * 1024 * 1024).await.unwrap();
                report(stream).await
            }
            "find" | "empty" | "stop" | "defer" | "wrong" | "swapped" => {
                let prefix = match name.as_str() {
                    "empty" => "",
                    "stop" | "defer" | "wrong" | "swapped" => &name,
                    _ => "ru",
                };
                let found = match notes::find(host::begin(), prefix.into()).await {
                    Ok(found) => found,
                    Err(error) => return format!("{error:?}"),
                };
                let [note] = found.as_slice() else {
                    return "unexpected count".into();
                };
                format!("{}:{}:{}", note.id, note.title, note.tags.join(","))
            }
            "hold" | "read" => match notes::read(host::begin(), SIZE as u64).await {
                Ok(stream) if name == "hold" => {
                    *HELD.lock().unwrap() = Some(stream);
                    "holding".into()
                }
                Ok(stream) => report(stream).await,
                Err(error) => format!("{error:?}"),
            },
            "resume" => {
                let stream = HELD.lock().unwrap().take().unwrap();
                report(stream).await
            }
            "status" => match *LEFT.lock().unwrap() {
                Some(left) => format!("{left} left"),
                None => "writing".into(),
            },
            "received" => RECEIVED.lock().unwrap().take().unwrap(),
            "cut" | "write" => match notes::write(
                host::begin(),
                if name == "cut" {
                    bytes(65536, true)
                } else {
                    bytes(SIZE, false)
                },
            )
            .await
            {
                Ok(size) => format!("{size} bytes"),
                Err(error) => format!("{error:?}"),
            },
            "pieces" => match notes::pieces(host::begin(), 17).await {
                Ok((stream, done)) => {
                    let text = stream
                        .collect()
                        .await
                        .into_iter()
                        .map(|p| format!("{}:{}", p.document, String::from_utf8(p.bytes).unwrap()))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!("{text}, {}", status(done.await))
                }
                Err(error) => format!("{error:?}"),
            },
            "watch" => match notes::watch(host::begin()).await {
                Ok(_) => "watching".into(),
                Err(error) => format!("{error:?}"),
            },
            "bare-answer" => match notes::bare_answer(host::begin()).await {
                Ok(_) => "accepted".into(),
                Err(reason) => reason.name().into(),
            },
            "bare-argument" => match notes::bare_argument(host::begin(), wit_stream::new().1).await
            {
                Ok(()) => "accepted".into(),
                Err(reason) => reason.name().into(),
            },
            "other-result" => match notes::other_result(host::begin()).await {
                Ok(_) => "accepted".into(),
                Err(reason) => reason.name().into(),
            },
            "string-error" => match notes::string_error(host::begin()).await {
                Ok(_) => "accepted".into(),
                Err(reason) => reason.name().into(),
            },
            "success-value" => match notes::success_value(host::begin()).await {
                Ok(_) => "accepted".into(),
                Err(reason) => reason.name().into(),
            },
            "later" => {
                let Some(caller) = KEPT.lock().unwrap().take() else {
                    return "none".into();
                };
                let copy = caller.copy();
                drop(caller);
                drop(copy);
                "copied".into()
            }
            "ping" => "alive".into(),
            _ => panic!("unknown scenario"),
        }
    }
}

impl exports::argone::routing::notes::Guest for Module {
    async fn find(caller: Caller, prefix: String) -> Result<Vec<Note>, FindError> {
        if prefix.is_empty() {
            return Err(FindError::EmptyPrefix);
        }
        assert_ne!(prefix, "stop");
        if prefix == "hundred" {
            return Ok((0..100)
                .map(|id| Note {
                    id,
                    title: format!("note {id}"),
                    tags: vec!["one".into(), "two".into()],
                })
                .collect());
        }
        if prefix == "defer" {
            *KEPT.lock().unwrap() = Some(caller);
        }
        Ok(vec![Note {
            id: 42,
            title: prefix + "st",
            tags: vec!["one".into(), "two".into()],
        }])
    }

    async fn read(_caller: Caller, size: u64) -> Result<Transfer<u8>, Refusal> {
        Ok(bytes(size.try_into().unwrap(), false))
    }

    async fn write(_caller: Caller, data: Transfer<u8>) -> Result<u64, Refusal> {
        let (len, result) = count(data).await;
        *RECEIVED.lock().unwrap() = Some(format!("{len} bytes, {}", status(result)));
        result.map(|()| len)
    }

    async fn pieces(_caller: Caller, document: u64) -> Result<Transfer<Piece>, Refusal> {
        let (mut writer, reader) = wit_stream::new();
        let (finish, done) = wit_future::new(|| Err(Refusal::Interrupted));
        drop(wit_bindgen::spawn_local(async move {
            let left = writer
                .write_all(vec![
                    Piece {
                        document,
                        bytes: b"one".to_vec(),
                    },
                    Piece {
                        document: document + 4,
                        bytes: b"two".to_vec(),
                    },
                ])
                .await;
            drop(writer);
            if left.is_empty() {
                let _ = finish.write(Ok(())).await;
            }
        }));
        Ok((reader, done))
    }

    async fn watch(_caller: Caller) -> Result<Transfer<Note>, Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn bare_answer(_caller: Caller) -> Result<StreamReader<u8>, Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn bare_argument(_caller: Caller, _data: StreamReader<u8>) -> Result<(), Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn other_result(
        _caller: Caller,
    ) -> Result<(StreamReader<u8>, FutureReader<u32>), Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn string_error(
        _caller: Caller,
    ) -> Result<(StreamReader<u8>, FutureReader<Result<(), String>>), Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn success_value(
        _caller: Caller,
    ) -> Result<(StreamReader<u8>, FutureReader<Result<u32, Refusal>>), Refusal> {
        Err(Refusal::Unavailable)
    }
}

export!(Module);
