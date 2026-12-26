//! Contract routing other-guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use exports::argone::routing::notes::{Caller, FindError, Note, Piece, Refusal};
use wit_bindgen::rt::async_support::StreamReader;

struct Module;

impl Guest for Module {
    async fn scenario(name: String) -> String {
        assert_eq!(name, "ping");
        "alive".into()
    }
}

impl exports::argone::routing::notes::Guest for Module {
    async fn find(_caller: Caller, prefix: String) -> Result<Vec<String>, FindError> {
        if prefix.is_empty() {
            return Err(FindError::EmptyPrefix);
        }
        assert_ne!(prefix, "stop");
        Ok(vec![prefix])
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
