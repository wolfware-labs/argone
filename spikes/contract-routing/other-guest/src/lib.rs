//! Contract routing other-guest.

include!(concat!(env!("OUT_DIR"), "/bindings.rs"));

use exports::argone::routing::notes::{Caller, FindError, Note, Piece, Refusal};
use wit_bindgen::rt::async_support::{FutureReader, StreamReader};

type Transfer<T> = (StreamReader<T>, FutureReader<Result<(), Refusal>>);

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

    async fn write(_caller: Caller, (mut data, done): Transfer<u8>) -> Result<u64, Refusal> {
        let mut size = 0;
        while data.next().await.is_some() {
            size += 1;
        }
        done.await?;
        Ok(size)
    }

    async fn pieces(_caller: Caller, _document: u32) -> Result<Transfer<Piece>, Refusal> {
        Err(Refusal::Unavailable)
    }

    async fn watch(_caller: Caller) -> Result<Transfer<Note>, Refusal> {
        Err(Refusal::Unavailable)
    }
}

export!(Module);
