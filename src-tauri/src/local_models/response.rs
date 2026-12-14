use super::*;

/// Reads a bounded line at a time from a streaming HTTP response, including CRLF and
/// a final record without a newline. The response is dropped when an operation stops.
pub(super) struct ResponseLines {
    pub(super) response: reqwest::Response,
    pub(super) pending: Vec<u8>,
}

impl ResponseLines {
    pub(super) fn new(response: reqwest::Response) -> Self {
        Self {
            response,
            pending: Vec::new(),
        }
    }

    pub(super) async fn read_chunk(&mut self) -> Result<bool> {
        while let Some(chunk) = self.response.chunk().await.map_err(|_| "The model stream was interrupted.")? {
            if !chunk.is_empty() {
                self.pending.extend_from_slice(&chunk);
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) async fn next(&mut self) -> Result<Option<String>> {
        const MAX_LINE: usize = 1024 * 1024;
        loop {
            if let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
                if end > MAX_LINE {
                    return Err("The model endpoint sent an oversized stream frame.".into());
                }
                let mut line: Vec<_> = self.pending.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return String::from_utf8(line)
                    .map(Some)
                    .map_err(|_| "The model endpoint returned invalid UTF-8.".into());
            }
            if self.pending.len() > MAX_LINE {
                return Err("The model endpoint sent an oversized stream frame.".into());
            }
            if !self.read_chunk().await? {
                return if self.pending.is_empty() {
                    Ok(None)
                } else {
                    String::from_utf8(std::mem::take(&mut self.pending))
                        .map(Some)
                        .map_err(|_| "The model endpoint returned invalid UTF-8.".into())
                };
            }
        }
    }
}
