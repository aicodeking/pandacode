//! PCSPEECH. The parent owns the process lifetime, cancellation and timeouts.
//! A GPU failure needs a *fresh* child with TRANSCRIBE_BACKENDS=cpu.
//!
//! Wire format, both directions, after the child's 8-byte `PCSPEECH` hello on stdout:
//! `u32 LE length | u8 kind | compact JSON header | '\n' | f32 LE PCM (rest, may be empty)`.
//! Requests: 1 load `{path, backend: "auto"|"cpu"}`, 2 transcribe `{language?, task?, vadPath?,
//! filterSilence, chunkSamples?}` + 16 kHz mono PCM, 3 reset `{}`, 4 shutdown `{}` (no reply).
//! Replies: 0x81 ok `{backend, languages, supportsStreaming, supportsLongForm,
//! supportsTranslation}` (load), 0x82 text `{text}` (transcribe, reset → ""), 0x83 err `{message}`.
use crate::framing::{self, invalid, too_large};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};
#[cfg(any(test, debug_assertions))]
use std::time::Duration;

pub const KIND_LOAD: u8 = 1;
pub const KIND_TRANSCRIBE: u8 = 2;
pub const KIND_RESET: u8 = 3;
pub const KIND_SHUTDOWN: u8 = 4;
pub const KIND_OK: u8 = 0x81;
pub const KIND_TEXT: u8 = 0x82;
pub const KIND_ERR: u8 = 0x83;
pub const HELLO: &[u8; 8] = b"PCSPEECH";
/// 120 s of 16 kHz f32 is 7.7 MB; anything far beyond is a corrupt stream.
pub const MAX_FRAME: usize = 64 * 1024 * 1024;
/// Stray bytes the parent skips while waiting for the hello (e.g. a test harness banner).
const MAX_PREAMBLE: usize = 64 * 1024;
/// Read by ggml at backend init: the CPU-only retry after a GPU load failure.
pub const CPU_ONLY_ENV: (&str, &str) = ("TRANSCRIBE_BACKENDS", "cpu");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Auto,
    Cpu,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadRequest {
    pub path: String,
    pub backend: Backend,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscribeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// `"transcribe"` (default) or `"translate"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vad_path: Option<String>,
    #[serde(default)]
    pub filter_silence: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_samples: Option<usize>,
    /// Parent only (never sent): the model's benchmark pace, which sets the timeout.
    #[serde(skip)]
    pub seconds_per30s: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    pub backend: String,
    pub languages: Vec<String>,
    pub supports_streaming: bool,
    pub supports_long_form: bool,
    pub supports_translation: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Text {
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorReply {
    pub message: String,
}

#[derive(Debug)]
pub struct Frame {
    pub kind: u8,
    pub header: Vec<u8>,
    pub pcm: Vec<f32>,
}

impl Frame {
    pub fn parse<T: DeserializeOwned>(&self) -> io::Result<T> {
        serde_json::from_slice(&self.header)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

pub fn encode(kind: u8, header: &impl Serialize, pcm: &[f32]) -> io::Result<Vec<u8>> {
    if pcm.len() > MAX_FRAME / 4 {
        return Err(too_large());
    }
    framing::encode(MAX_FRAME, |out| {
        out.write_all(&[kind])?;
        framing::write_json(out, header)?;
        out.write_all(b"\n")?;
        for sample in pcm {
            out.write_all(&sample.to_le_bytes())?;
        }
        Ok(())
    })
}

pub fn read_frame(input: &mut impl Read) -> io::Result<Option<Frame>> {
    let Some(body) = framing::read_frame(input, MAX_FRAME)? else {
        return Ok(None);
    };
    let (&kind, data) = body.split_first().ok_or_else(|| invalid("missing kind"))?;
    let newline = data
        .iter()
        .position(|&b| b == b'\n')
        .ok_or_else(|| invalid("frame header unterminated"))?;
    let (samples, rest) = data[newline + 1..].as_chunks::<4>();
    if !rest.is_empty() {
        return Err(invalid("frame audio misaligned"));
    }
    Ok(Some(Frame {
        kind,
        header: data[..newline].to_vec(),
        pcm: samples.iter().map(|v| f32::from_le_bytes(*v)).collect(),
    }))
}

/// What the child does with each request; the real one wraps transcribe-cpp (engine.rs).
pub trait Handler {
    fn load(&mut self, request: LoadRequest) -> Result<Loaded, String>;
    fn transcribe(&mut self, request: TranscribeRequest, pcm: Vec<f32>) -> Result<String, String>;
    fn reset(&mut self);
}

/// Child side: one request at a time until stdin closes.
pub fn serve(
    mut input: impl Read,
    mut output: impl Write,
    handler: &mut dyn Handler,
) -> io::Result<()> {
    output.write_all(HELLO)?;
    output.flush()?;
    while let Some(frame) = read_frame(&mut input)? {
        let reply = match frame.kind {
            KIND_LOAD => frame
                .parse::<LoadRequest>()
                .map_err(|e| e.to_string())
                .and_then(|r| handler.load(r))
                .map(|ok| encode(KIND_OK, &ok, &[])),
            KIND_TRANSCRIBE => frame
                .parse::<TranscribeRequest>()
                .map_err(|e| e.to_string())
                .and_then(|r| handler.transcribe(r, frame.pcm))
                .map(|text| encode(KIND_TEXT, &Text { text }, &[])),
            KIND_RESET => {
                handler.reset();
                Ok(encode(
                    KIND_TEXT,
                    &Text {
                        text: String::new(),
                    },
                    &[],
                ))
            }
            KIND_SHUTDOWN => return Ok(()),
            _ => Err("Unknown speech worker request.".to_owned()),
        };
        let bytes = match reply {
            Ok(bytes) => bytes?,
            Err(message) => encode(KIND_ERR, &ErrorReply { message }, &[])?,
        };
        output.write_all(&bytes)?;
        output.flush()?;
    }
    Ok(())
}

/// Protocol-only stand-in for tests (`pandacode-speech --echo`): no model, deterministic replies.
/// Language `__hang` never answers; `__exit` dies mid-request; `__fail_auto` fails `auto` loads;
/// `__hang_auto` never answers an `auto` load. Test and debug builds only.
#[cfg(any(test, debug_assertions))]
pub struct Echo;
#[cfg(any(test, debug_assertions))]
impl Handler for Echo {
    fn load(&mut self, request: LoadRequest) -> Result<Loaded, String> {
        if request.path.ends_with("__fail_auto") && request.backend == Backend::Auto {
            return Err("GPU init failed".into());
        }
        if request.path.ends_with("__hang_auto") && request.backend == Backend::Auto {
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        let cpu_env = std::env::var(CPU_ONLY_ENV.0).is_ok_and(|v| v == CPU_ONLY_ENV.1);
        Ok(Loaded {
            backend: format!(
                "echo-{:?}{}",
                request.backend,
                if cpu_env { "-env" } else { "" }
            )
            .to_lowercase(),
            languages: vec!["en".into()],
            ..Loaded::default()
        })
    }
    fn transcribe(&mut self, request: TranscribeRequest, pcm: Vec<f32>) -> Result<String, String> {
        match request.language.as_deref() {
            Some("__hang") => loop {
                std::thread::sleep(Duration::from_secs(3600));
            },
            Some("__exit") => std::process::exit(3),
            Some(l) if l.starts_with("__sleep_ms=") => {
                std::thread::sleep(Duration::from_millis(
                    l["__sleep_ms=".len()..].parse().unwrap_or(0),
                ));
                Ok(format!("{} samples", pcm.len()))
            }
            _ => Ok(format!("{} samples", pcm.len())),
        }
    }
    fn reset(&mut self) {}
}

pub fn skip_to_hello(input: &mut impl Read) -> io::Result<()> {
    let mut window = [0u8; 8];
    let mut seen = 0usize;
    let mut byte = [0u8; 1];
    while seen < MAX_PREAMBLE + HELLO.len() {
        input.read_exact(&mut byte)?;
        window.rotate_left(1);
        window[7] = byte[0];
        seen += 1;
        if seen >= 8 && &window == HELLO {
            return Ok(());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "speech worker never said hello",
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    TimedOut,
    Cancelled,
    /// The child exited or broke the protocol.
    Died,
    /// The engine answered with an error.
    Engine(String),
}

impl Failure {
    pub fn message(&self) -> String {
        match self {
            Self::TimedOut => "The local speech model took too long and was stopped. Retry, or choose a smaller model.".into(),
            Self::Cancelled => "Voice input was cancelled.".into(),
            Self::Died => "The local speech engine stopped unexpectedly. Retry, or use a speech service if it keeps happening.".into(),
            Self::Engine(message) => format!("The local speech model failed: {message}"),
        }
    }
}

/// For the parent: each attempt spawns its own process. Set CPU_ONLY_ENV on the CPU
/// attempt before spawn (ggml reads it at initialization). Never retry cancellation.
pub fn load_with_fallback<T>(
    mut attempt: impl FnMut(Backend) -> Result<T, Failure>,
) -> Result<T, Failure> {
    match attempt(Backend::Auto) {
        Err(Failure::Cancelled) => Err(Failure::Cancelled),
        Err(_) => attempt(Backend::Cpu),
        ok => ok,
    }
}
