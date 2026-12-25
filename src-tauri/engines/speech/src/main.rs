//! Killable on-device speech engine. Run directly with piped stdin/stdout.
#![forbid(unsafe_code)]

mod audio;
mod engine;

use filedescriptor::{FileDescriptor, StdioDescriptor};
use pandacode_engine_protocol::speech;
use std::io::{self, BufWriter};

fn main() -> io::Result<()> {
    // Send later stdout writes to stderr so native library chatter cannot enter a frame. On Windows
    // this only changes the process's standard handle (Rust's stdout): a C runtime that already
    // opened its own stdout still writes to the pipe, so native logging must stay off there.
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
