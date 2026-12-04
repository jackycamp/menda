use std::io;
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt};
#[cfg(any(feature = "desktop", test))]
use tokio::io::{AsyncWrite, AsyncWriteExt};

#[cfg(any(feature = "desktop", test))]
use super::protocol::{MAX_RESPONSE, Response};

pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(any(feature = "desktop", test))]
pub(crate) const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) async fn read_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Option<Vec<u8>>> {
    let mut frame = Vec::new();
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            return if frame.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "JSON frame must end with a newline",
                ))
            };
        }
        let newline = bytes.iter().position(|b| *b == b'\n');
        let count = newline.map_or(bytes.len(), |i| i + 1);
        if frame.len() + count > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "JSON frame exceeds the size limit",
            ));
        }
        frame.extend_from_slice(&bytes[..count]);
        reader.consume(count);
        if newline.is_some() {
            return Ok(Some(frame));
        }
    }
}

#[cfg(any(feature = "desktop", test))]
pub(crate) async fn write_response<W: AsyncWrite + Unpin>(
    writer: &mut W,
    response: &Response,
) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(response)?;
    if bytes.len() + 1 > MAX_RESPONSE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "response exceeds 1 MiB; request a smaller result",
        ));
    }
    bytes.push(b'\n');
    tokio::time::timeout(IO_TIMEOUT, writer.write_all(&bytes)).await??;
    Ok(())
}
