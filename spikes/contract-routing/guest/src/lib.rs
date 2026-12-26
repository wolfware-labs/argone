//! Contract routing guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use argone::routing::{core as host, notes};
use exports::argone::routing::notes::{Caller, Note, Piece};
use wit_bindgen::rt::async_support::StreamReader;

struct Module;

impl Guest for Module {
    async fn scenario(name: String) -> String {
        match name.as_str() {
            "find" => {
                let found = notes::find(host::begin(), "ru".into()).await;
                let [note] = found.as_slice() else {
                    return "unexpected count".into();
                };
                format!("{}:{}:{}", note.id, note.title, note.tags.join(","))
            }
            "ping" => "alive".into(),
            _ => panic!("unknown scenario"),
        }
    }
}

impl exports::argone::routing::notes::Guest for Module {
    async fn find(_caller: Caller, prefix: String) -> Vec<Note> {
        vec![Note {
            id: 42,
            title: prefix + "st",
            tags: vec!["one".into(), "two".into()],
        }]
    }

    async fn read(_caller: Caller, _size: u64) -> StreamReader<u8> {
        wit_stream::new().1
    }

    async fn write(_caller: Caller, mut data: StreamReader<u8>) -> u64 {
        let mut size = 0;
        while data.next().await.is_some() {
            size += 1;
        }
        size
    }

    async fn pieces(_caller: Caller, _document: u64) -> StreamReader<Piece> {
        wit_stream::new().1
    }

    async fn watch(_caller: Caller) -> StreamReader<Note> {
        wit_stream::new().1
    }
}

export!(Module);
