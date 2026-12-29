//! Exercise both ends of the same transfer in either guest.

use crate::bindings::observed;
use argone_plugin::bindings::{wit_future, wit_stream};
use argone_plugin::{ByteStream, Caller, Reader, Refusal, Stopped, send};
use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

fn data(size: u32) -> Vec<u8> {
    (0..size).map(|n| (n % 251) as u8).collect()
}

pub fn write(who: Caller, mode: &str, size: u32) -> ByteStream {
    if mode == "busy" {
        let (mut writer, reader) = wit_stream::new();
        let (finish, result) = wit_future::new(|| Err(Refusal::Interrupted));
        drop(wit_bindgen::spawn_local(async move {
            assert!(writer.write_all(data(size)).await.is_empty());
            drop(writer);
            let _ = finish.write(Err(Refusal::Busy)).await;
        }));
        return (reader, result);
    }
    let mode = mode.to_owned();
    send(async move |mut writer| {
        let mut bytes = data(size);
        match mode.as_str() {
            "tiny" | "gather" => {
                for byte in bytes {
                    writer.write(vec![byte]).await?;
                }
                if mode == "gather" {
                    observed(who).await;
                }
            }
            "drop" | "stop-reader" | "stop-reader-large" | "lost" | "refused" | "lost-large"
            | "refused-large" => {
                if writer.write(bytes).await.is_ok() {
                    assert_eq!(writer.write(vec![1; 65_537]).await, Err(Stopped));
                }
                observed(who).await;
                return Err(Stopped);
            }
            "withdraw" => {
                let last = bytes.split_off(131_072);
                writer.write(bytes).await?;
                observed(who).await;
                assert_eq!(writer.write(last).await, Err(Stopped));
                return Err(Stopped);
            }
            _ => {
                if mode == "cancel" {
                    observed(who.copy()).await;
                }
                writer.write(bytes).await?;
                if mode == "interrupt" {
                    return Err(Stopped);
                }
                if mode.starts_with("stop-writer") || mode == "withdraw-first" {
                    observed(who).await;
                }
            }
        }
        Ok(())
    })
}

pub async fn read(who: Caller, mode: &str, size: u32, mut stream: ByteStream) {
    match mode {
        "drop" => return,
        "stop-reader" | "stop-reader-large" | "slow" | "gather" | "charge" => {
            observed(who.copy()).await;
        }
        "cancel" => {
            let mut read = pin!(stream.0.read(Vec::with_capacity(100)));
            poll_fn(|cx| {
                assert!(read.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            assert_eq!(
                read.as_mut().cancel().0,
                wit_bindgen::StreamResult::Cancelled
            );
            observed(who.copy()).await;
        }
        _ => {}
    }
    let mut reader = Reader::from(stream);
    let expected = data(size);
    if matches!(mode, "tiny" | "transfer" | "sizes" | "slow") {
        assert_eq!(reader.read_to_end(expected.len()).await.unwrap(), expected);
        return;
    }
    if matches!(mode, "withdraw" | "withdraw-first") {
        if mode == "withdraw" {
            assert_eq!(reader.next().await.unwrap().unwrap(), &expected[..65_536]);
        }
        observed(who).await;
        assert_eq!(reader.next().await, Err(Refusal::Withheld));
        return;
    }
    let mut read = 0;
    loop {
        match reader.next().await {
            Ok(Some(piece)) => {
                assert_eq!(piece, &expected[read..read + piece.len()]);
                read += piece.len();
                if mode == "gather" {
                    assert_eq!(read, 65_536);
                }
            }
            end => {
                assert_eq!(read, expected.len());
                if matches!(mode, "busy" | "interrupt") || mode.starts_with("stop-writer") {
                    assert_eq!(end, Err(Refusal::Interrupted));
                } else {
                    assert_eq!(end, Ok(None));
                }
                if mode.starts_with("stop-writer") {
                    observed(who).await;
                }
                break;
            }
        }
    }
}
