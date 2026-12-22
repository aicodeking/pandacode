//! Killable on-device speech engine. Run directly with piped stdin/stdout.
#![forbid(unsafe_code)]

mod audio;
mod engine;

use filedescriptor::{FileDescriptor, StdioDescriptor};
use pandacode_engine_protocol::speech;
use std::io::{self, BufWriter};

fn main() -> io::Result<()> {
    // Keep the original pipe private so native library chatter cannot enter a frame.
    let pipe = FileDescriptor::redirect_stdio(&io::stderr(), StdioDescriptor::Stdout)
        .map_err(io::Error::other)?;
    let input = io::stdin().lock();
    let output = BufWriter::new(pipe);
    #[cfg(debug_assertions)]
    if std::env::args_os().skip(1).any(|a| a == "--echo") {
        return speech::serve(input, output, &mut speech::Echo);
    }
    transcribe_cpp::disable_logging();
    speech::serve(input, output, &mut engine::Engine::default())
}
