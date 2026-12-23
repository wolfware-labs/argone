//! Echo a scalar and report the length and end bytes of a stream or string.

use wit_bindgen::{StreamReader, StreamResult};

wit_bindgen::generate!({
    path: "../wit",
    world: "cost",
});

struct GuestImpl;

impl Guest for GuestImpl {
    async fn ping(value: u32) -> u32 {
        value
    }

    async fn drain(mut bytes: StreamReader<u8>) -> (u32, u8, u8) {
        let mut buffer = Vec::with_capacity(4096);
        let (mut count, mut first, mut last) = (0, 0, 0);
        loop {
            let (status, mut chunk) = bytes.read(buffer).await;
            match status {
                StreamResult::Dropped => return (count, first, last),
                StreamResult::Cancelled => panic!("stream canceled"),
                StreamResult::Complete(n) => {
                    assert!(n > 0 && n <= 4096);
                    if count == 0 {
                        first = chunk[0];
                    }
                    last = chunk[n - 1];
                    count += n as u32;
                    assert!(count <= 65_536);
                    chunk.clear();
                    buffer = chunk;
                }
            }
        }
    }

    async fn inspect(text: String) -> (u32, u8, u8) {
        let bytes = text.as_bytes();
        assert!(bytes.len() <= 10_000_000);
        (
            bytes.len() as u32,
            bytes.first().copied().unwrap_or_default(),
            bytes.last().copied().unwrap_or_default(),
        )
    }
}

export!(GuestImpl);
