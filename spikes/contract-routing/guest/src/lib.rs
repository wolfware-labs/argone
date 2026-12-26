//! Contract routing guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use argone::routing::{core as host, notes};
use exports::argone::routing::notes::{Caller, FindError, Note, Piece, Refusal};
use wit_bindgen::rt::async_support::StreamReader;

struct Module;

impl Guest for Module {
    async fn scenario(name: String) -> String {
        match name.as_str() {
            "find" | "empty" | "stop" => {
                let prefix = match name.as_str() {
                    "empty" => "",
                    "stop" => "stop",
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
            "read" => match notes::read(host::begin(), 1).await {
                Ok(mut stream) => format!("{:?}", stream.next().await),
                Err(error) => format!("{error:?}"),
            },
            "watch" => match notes::watch(host::begin()).await {
                Ok(_) => "watching".into(),
                Err(error) => format!("{error:?}"),
            },
            "ping" => "alive".into(),
            _ => panic!("unknown scenario"),
        }
    }
}

impl exports::argone::routing::notes::Guest for Module {
    async fn find(_caller: Caller, prefix: String) -> Result<Vec<Note>, FindError> {
        if prefix.is_empty() {
            return Err(FindError::EmptyPrefix);
        }
        assert_ne!(prefix, "stop");
        Ok(vec![Note {
            id: 42,
            title: prefix + "st",
            tags: vec!["one".into(), "two".into()],
        }])
    }

    async fn read(_caller: Caller, _size: u64) -> Result<StreamReader<u8>, Refusal> {
        Ok(wit_stream::new().1)
    }

    async fn write(_caller: Caller, mut data: StreamReader<u8>) -> Result<u64, Refusal> {
        let mut size = 0;
        while data.next().await.is_some() {
            size += 1;
        }
        Ok(size)
    }

    async fn pieces(_caller: Caller, _document: u64) -> Result<StreamReader<Piece>, Refusal> {
        Ok(wit_stream::new().1)
    }

    async fn watch(_caller: Caller) -> Result<StreamReader<Note>, Refusal> {
        Ok(wit_stream::new().1)
    }
}

export!(Module);
