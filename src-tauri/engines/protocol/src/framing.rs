//! One little-endian u32 byte count followed by exactly that many bytes.
//! The count excludes itself. No allocation is derived from an unchecked length.
use std::io::{self, Read, Write};

const PREFIX: usize = 4;
const HARD_LIMIT: usize = 64 * 1024 * 1024;

pub(crate) fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

pub(crate) fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "frame too large")
}

/// EOF is clean only before the first byte of a new prefix.
pub fn read_frame(input: &mut impl Read, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0; PREFIX];
    match input.read_exact(&mut prefix[..1]) {
        Ok(()) => (),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    input.read_exact(&mut prefix[1..])?;
    let len = u32::from_le_bytes(prefix) as usize;
    if !(1..=limit.min(HARD_LIMIT)).contains(&len) {
        return Err(invalid("bad frame length"));
    }
    let mut body = vec![0; len];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

// Bound serialization itself, including expansion of escaped strings in JSON.
struct FrameWriter {
    bytes: Vec<u8>,
    remaining: usize,
}

impl Write for FrameWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.remaining = self
            .remaining
            .checked_sub(buf.len())
            .ok_or_else(too_large)?;
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The caller gets a complete, size-checked frame or an error, never a partial write to the pipe.
pub fn encode(
    limit: usize,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let mut frame = FrameWriter {
        bytes: vec![0; PREFIX],
        remaining: limit.min(HARD_LIMIT),
    };
    write(&mut frame)?;
    let len = frame.bytes.len() - PREFIX;
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty frame"));
    }
    frame.bytes[..PREFIX].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(frame.bytes)
}

pub(crate) fn write_json(out: &mut dyn Write, value: &impl serde::Serialize) -> io::Result<()> {
    serde_json::to_writer(out, value).map_err(io::Error::from)
}
