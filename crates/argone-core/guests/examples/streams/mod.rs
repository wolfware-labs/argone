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

fn ends_late(mode: &str) -> bool {
    matches!(mode, "exact-late" | "exact-more" | "exact-empty")
}

fn write_exact(who: Caller, mode: &str, size: u32) -> ByteStream {
    let (mut writer, reader) = wit_stream::new();
    let (finish, result) = wit_future::new(|| Err(Refusal::Interrupted));
    let mode = mode.to_owned();
    drop(wit_bindgen::spawn_local(async move {
        assert!(writer.write_all(data(size)).await.is_empty());
        if ends_late(&mode) {
            observed(who).await;
            match mode.as_str() {
                "exact-more" => {
                    let _ = writer.write(vec![1]).await;
                }
                "exact-empty" => {
                    let _ = writer.write(Vec::new()).await;
                }
                _ => {}
            }
            drop(writer);
        } else {
            drop(writer);
            observed(who).await;
        }
        let _ = finish.write(Ok(())).await;
    }));
    (reader, result)
}

pub fn write(who: Caller, mode: &str, size: u32) -> ByteStream {
    if mode.starts_with("exact") {
        return write_exact(who, mode, size);
    }
    if mode == "writer-cancel" {
        let (mut writer, reader) = wit_stream::new();
        let (finish, result) = wit_future::new(|| Err(Refusal::Interrupted));
        drop(wit_bindgen::spawn_local(async move {
            let mut bytes = data(size);
            let retry = bytes.split_off(65_536);
            assert!(writer.write_all(bytes).await.is_empty());
            {
                let mut write = pin!(writer.write(vec![255; 10]));
                poll_fn(|cx| {
                    assert!(write.as_mut().poll(cx).is_pending());
                    Poll::Ready(())
                })
                .await;
                let (status, left) = write.as_mut().cancel();
                assert_eq!(status, wit_bindgen::StreamResult::Cancelled);
                assert_eq!(left.remaining(), 10);
            }
            observed(who).await;
            assert!(writer.write_all(retry).await.is_empty());
            drop(writer);
            let _ = finish.write(Ok(())).await;
        }));
        return (reader, result);
    }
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
            "leave" => {
                assert_eq!(writer.write(bytes).await, Err(Stopped));
                assert_eq!(writer.write(vec![1]).await, Err(Stopped));
                observed(who).await;
                return Err(Stopped);
            }
            "withdraw" | "continue" => {
                let last = bytes.split_off(131_072);
                writer.write(bytes).await?;
                observed(who).await;
                if mode == "continue" {
                    return writer.write(last).await;
                }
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
                if mode.starts_with("stop-writer")
                    || matches!(mode.as_str(), "withdraw-first" | "release" | "release-full")
                {
                    observed(who).await;
                }
            }
        }
        Ok(())
    })
}

async fn take(bytes: &mut wit_bindgen::StreamReader<u8>, mut expected: &[u8]) {
    while !expected.is_empty() {
        let (status, piece) = bytes.read(Vec::with_capacity(expected.len())).await;
        assert!(matches!(status, wit_bindgen::StreamResult::Complete(_)));
        assert!(!piece.is_empty());
        assert_eq!(piece, &expected[..piece.len()]);
        expected = &expected[piece.len()..];
    }
}

async fn read_exact(who: Caller, mode: &str, size: u32, (mut bytes, finish): ByteStream) {
    let expected = data(size);
    if ends_late(mode) {
        take(&mut bytes, &expected).await;
        drop(bytes);
        observed(who).await;
    } else {
        let (first, last) = expected.split_at(expected.len() - 1);
        take(&mut bytes, first).await;
        observed(who.copy()).await;
        if mode != "exact-unread" {
            take(&mut bytes, last).await;
        }
        if mode == "exact-held" {
            assert_eq!(finish.await, Ok(()));
            observed(who).await;
            drop(bytes);
            return;
        }
        drop(bytes);
    }
    let result = if matches!(mode, "exact-more" | "exact-unread") {
        Err(Refusal::Interrupted)
    } else {
        Ok(())
    };
    assert_eq!(finish.await, result, "{mode} {size}");
}

pub async fn read(who: Caller, mode: &str, size: u32, mut stream: ByteStream) {
    match mode {
        mode if mode.starts_with("exact") => return read_exact(who, mode, size, stream).await,
        "stop-relay" => {
            observed(who).await;
            take(&mut stream.0, &data(size)[..65_536]).await;
            let mut reader = Reader::from(stream);
            assert_eq!(reader.next().await, Err(Refusal::Interrupted));
            return;
        }
        "release" | "release-full" => {
            if mode == "release" {
                take(&mut stream.0, &data(size)).await;
            }
            observed(who).await;
            drop(stream);
            return;
        }
        "drop" => return,
        "stop-reader" | "stop-reader-large" | "slow" | "gather" | "charge" | "writer-cancel" => {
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
    if mode == "leave" {
        let piece = reader.next().await.unwrap().unwrap();
        assert_eq!(piece, &expected[..piece.len()]);
        return;
    }
    if matches!(mode, "withdraw" | "withdraw-first" | "continue") {
        if mode != "withdraw-first" {
            assert_eq!(reader.next().await.unwrap().unwrap(), &expected[..65_536]);
        }
        observed(who).await;
        if mode == "continue" {
            assert_eq!(
                reader.read_to_end(expected.len() - 65_536).await.unwrap(),
                &expected[65_536..]
            );
        } else {
            assert_eq!(reader.next().await, Err(Refusal::Withheld));
        }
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
