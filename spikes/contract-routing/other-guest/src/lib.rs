//! Contract routing other-guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use exports::argone::routing::notes::{Caller, Note, Piece};
use wit_bindgen::rt::async_support::StreamReader;

struct Module;

impl Guest for Module {
    async fn scenario(name: String) -> String {
        assert_eq!(name, "ping");
        "alive".into()
    }
}

impl exports::argone::routing::notes::Guest for Module {
    async fn find(_caller: Caller, prefix: String) -> Vec<String> {
        vec![prefix]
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
