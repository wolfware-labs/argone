//! Send bytes between modules and check that the transfer finished.

use crate::bindings::{wit_future, wit_stream};
use crate::{ByteStream, Refusal};
use std::fmt;
use wit_bindgen::{StreamResult, StreamWriter, spawn_local};

/// Start a byte stream inside an exported async call. The writer can keep
/// running after the call answers. Returning [`Stopped`] interrupts the stream.
///
/// Send the stream to another module. If the sender reads its own stream
/// to the end, the runtime stops the module.
///
/// # Panics
///
/// Panics outside an exported async call.
pub fn send<F>(write: impl FnOnce(Writer) -> F + 'static) -> ByteStream
where
    F: Future<Output = Result<(), Stopped>> + 'static,
{
    let (writer, reader) = wit_stream::new();
    let (finish, result) = wit_future::new(|| Err(Refusal::Interrupted));
    drop(spawn_local(async move {
        let status = write(Writer(writer))
            .await
            .map_err(|Stopped| Refusal::Interrupted);
        let _ = finish.write(status).await;
    }));
    (reader, result)
}

/// The write end of a stream created by [`send`].
pub struct Writer(StreamWriter<u8>);

/// The reader left or the writer could not finish.
#[derive(Debug, Eq, PartialEq)]
pub struct Stopped;

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the stream stopped before all its bytes arrived")
    }
}

impl std::error::Error for Stopped {}

impl Writer {
    /// Wait until there is room for all the bytes or the reader leaves.
    /// A completed write can leave bytes in the buffer for the reader.
    /// Dropping a pending write can lose bytes. If you drop one, the closure
    /// passed to [`send`] must return `Err(Stopped)`.
    pub async fn write(&mut self, bytes: Vec<u8>) -> Result<(), Stopped> {
        if self.0.write_all(bytes).await.is_empty() {
            Ok(())
        } else {
            Err(Stopped)
        }
    }
}

/// Read bytes and check their final result.
pub struct Reader {
    stream: Option<ByteStream>,
    result: Result<(), Refusal>,
}

impl From<ByteStream> for Reader {
    fn from(stream: ByteStream) -> Self {
        Self {
            stream: Some(stream),
            result: Err(Refusal::Interrupted),
        }
    }
}

impl Reader {
    /// Read up to 64 KiB. Only `Ok(None)` confirms that all the bytes arrived.
    /// Later calls repeat the final result. Dropping a pending read can lose bytes.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, Refusal> {
        if let Some((reader, _)) = &mut self.stream {
            loop {
                let (status, mut bytes) = reader.read(Vec::with_capacity(64 << 10)).await;
                match status {
                    StreamResult::Complete(_) if !bytes.is_empty() => {
                        bytes.shrink_to_fit();
                        return Ok(Some(bytes));
                    }
                    StreamResult::Complete(_) | StreamResult::Cancelled => continue,
                    StreamResult::Dropped => break,
                }
            }
            let (_, finish) = self.stream.take().unwrap();
            self.result = finish.await;
        }
        self.result.map(|()| None)
    }

    /// Return all remaining bytes only if they fit and the writer finished.
    pub async fn read_to_end(mut self, limit: usize) -> Result<Vec<u8>, Refusal> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next().await? {
            if chunk.len() > limit - bytes.len() {
                return Err(Refusal::TooLarge);
            }
            bytes.extend(chunk);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::Stopped;

    #[test]
    fn a_stopped_stream_explains_what_went_wrong() {
        let error: Box<dyn std::error::Error> = Stopped.into();
        assert_eq!(
            error.to_string(),
            "the stream stopped before all its bytes arrived"
        );
    }
}
