//! On-demand Panda Router profiler. No network access or subprocesses.
#![forbid(unsafe_code)]

use filedescriptor::{FileDescriptor, StdioDescriptor};
use pandacode_engine_protocol::profiler;
use std::io::{self, BufWriter};

#[cfg(panda_onnx)]
mod onnx;

#[cfg(not(panda_onnx))]
mod onnx {
    use pandacode_engine_protocol::profiler::{ErrorReply, Profile, Profiler};
    use std::path::Path;

    pub enum OnnxProfiler {}

    impl Profiler for OnnxProfiler {
        fn load(_: &Path, _: &Path) -> Result<Self, ErrorReply> {
            Err(ErrorReply::engine(
                "This build of PandaCode has no ONNX profiler.",
            ))
        }

        fn profile(&mut self, _: &str) -> Result<Profile, ErrorReply> {
            match *self {}
        }

        fn token_ids(&self, _: &str) -> Result<Vec<u32>, ErrorReply> {
            match *self {}
        }
    }
}

fn main() -> io::Result<()> {
    let pipe = FileDescriptor::redirect_stdio(&io::stderr(), StdioDescriptor::Stdout)
        .map_err(io::Error::other)?;
    profiler::serve::<onnx::OnnxProfiler>(io::stdin().lock(), BufWriter::new(pipe))
}
