//! JSONL framing for Pi's RPC stdout (DESIGN 7.5): records end at LF only,
//! a CR before the LF is dropped, and U+2028/U+2029 inside a record are
//! ordinary characters. A record longer than the limit is an error; the
//! client then kills the child.

use tokio::io::{AsyncRead, AsyncReadExt};

/// The largest stdout record accepted: 4 MiB, without its line ending.
pub const MAX_RECORD: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JsonlError {
    #[error("protocol_record_too_large")]
    TooLarge,
    #[error("stdout could not be read")]
    Io,
}

/// Reads records from a byte stream.
pub struct JsonlReader<R> {
    inner: R,
    buf: Vec<u8>,
    /// Bytes of `buf` already searched for LF.
    scanned: usize,
    limit: usize,
    eof: bool,
}

impl<R: AsyncRead + Unpin> JsonlReader<R> {
    pub fn new(inner: R) -> JsonlReader<R> {
        JsonlReader::with_limit(inner, MAX_RECORD)
    }

    pub fn with_limit(inner: R, limit: usize) -> JsonlReader<R> {
        JsonlReader {
            inner,
            buf: Vec::new(),
            scanned: 0,
            limit,
            eof: false,
        }
    }

    /// The next record, without its line ending; `None` at the end of the
    /// stream. A last record without a final LF is returned as well.
    pub async fn next_record(&mut self) -> Result<Option<Vec<u8>>, JsonlError> {
        loop {
            if let Some(i) = self.buf[self.scanned..].iter().position(|&b| b == b'\n') {
                let end = self.scanned + i;
                let mut line: Vec<u8> = self.buf.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                self.scanned = 0;
                if line.len() > self.limit {
                    return Err(JsonlError::TooLarge);
                }
                return Ok(Some(line));
            }
            self.scanned = self.buf.len();
            // A CR may still precede the LF, so one byte over is allowed
            // until the LF is seen.
            if self.buf.len() > self.limit + 1 {
                return Err(JsonlError::TooLarge);
            }
            if self.eof {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                // No LF follows, so a final CR is part of the record
                // (review P40-C8).
                let line = std::mem::take(&mut self.buf);
                self.scanned = 0;
                if line.len() > self.limit {
                    return Err(JsonlError::TooLarge);
                }
                return Ok(Some(line));
            }
            let mut chunk = [0u8; 64 * 1024];
            let n = self
                .inner
                .read(&mut chunk)
                .await
                .map_err(|_| JsonlError::Io)?;
            if n == 0 {
                self.eof = true;
            } else {
                self.buf.extend_from_slice(&chunk[..n]);
            }
        }
    }
}
