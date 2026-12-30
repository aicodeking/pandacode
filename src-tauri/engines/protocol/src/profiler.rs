//! PCPROF1. The child writes HELLO once. Requests are framed JSON. Each request
//! except Shutdown gets one framed reply: a kind byte followed by nothing (Loaded),
//! LE f64 rows (Profiles), LE u32s (TokenIds) or JSON (Error). Binary rows keep
//! every bit of a single-task prediction, regardless of serde_json float features.
use crate::framing::{self, invalid};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const HELLO: &[u8; 7] = b"PCPROF1";
pub const MAX_FRAME: usize = 1024 * 1024;
pub const MAX_TEXTS: usize = 128;
pub const MAX_TOKENS: usize = 512;
pub const PROFILE_WIDTH: usize = 13 + 10 + 10 * 11 + 7 + 24 + 1;
const ROW_BYTES: usize = PROFILE_WIDTH * size_of::<f64>();
const LOADED: u8 = 0x81;
const PROFILES: u8 = 0x82;
const TOKEN_IDS: u8 = 0x83;
const ERROR: u8 = 0x84;

/// The downloader and the helper must agree on the pinned PandaOrchestrator v4 artifacts.
pub const ASSETS: &[(&str, &str)] = &[
    (
        "model.int8.onnx",
        "b52d463905808efd892c91917e3010985359e259fe7a514ae083967c98fa2216",
    ),
    (
        "tokenizer.json",
        "ca870c678352403d107496dc78899fa666ed0f56fef63e88ae398fafe5d78c45",
    ),
];
const MAX_ASSET_BYTES: u64 = 128 * 1024 * 1024;

/// ONNX Runtime 1.31.0 for x86_64 Linux, where `ort` loads it at runtime (`load-dynamic`):
/// Microsoft's official release archive. The app checks the archive, extracts only the shared
/// library and the helper checks that library again before it loads it.
pub const ONNXRUNTIME_URL: &str =
    "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-x64-1.31.0.tgz";
pub const ONNXRUNTIME_ARCHIVE_SHA256: &str =
    "cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57";
pub const ONNXRUNTIME_ARCHIVE_MEMBER: &str =
    "onnxruntime-linux-x64-1.31.0/lib/libonnxruntime.so.1.31.0";
pub const ONNXRUNTIME_FILE: &str = "libonnxruntime.so";
pub const ONNXRUNTIME_SHA256: &str =
    "469849977cb60744ea160927e1a3a0643fd4c55c0aff743251c6d293402e334e";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorKind {
    CorruptAsset,
    EngineFailure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorReply {
    pub kind: ErrorKind,
    pub message: String,
}

impl ErrorReply {
    pub fn corrupt(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::CorruptAsset,
            message: message.into(),
        }
    }

    pub fn engine(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::EngineFailure,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ErrorReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ErrorReply {}

/// Includes unexpected EOF on a helper crash, partial frames and protocol errors.
/// A transport error is never evidence that the model files need replacing.
impl From<io::Error> for ErrorReply {
    fn from(error: io::Error) -> Self {
        Self::engine(error.to_string())
    }
}

fn read_verified(path: &Path, (name, expected): (&str, &str)) -> Result<Vec<u8>, ErrorReply> {
    let file = File::open(path).map_err(|e| {
        let message = format!("cannot read {name}: {e}");
        if e.kind() == io::ErrorKind::NotFound {
            ErrorReply::corrupt(message)
        } else {
            ErrorReply::engine(message)
        }
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_ASSET_BYTES {
        return Err(ErrorReply::corrupt(format!("invalid {name} file or size")));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_ASSET_BYTES + 1).read_to_end(&mut bytes)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if bytes.len() as u64 > MAX_ASSET_BYTES || digest != expected {
        return Err(ErrorReply::corrupt(format!(
            "{name} has sha256 {digest}, expected {expected}"
        )));
    }
    Ok(bytes)
}

/// Pass these exact verified bytes to the runtime. Never re-open by path after hashing.
pub fn read_assets(model: &Path, tokenizer: &Path) -> Result<(Vec<u8>, Vec<u8>), ErrorReply> {
    Ok((
        read_verified(model, ASSETS[0])?,
        read_verified(tokenizer, ASSETS[1])?,
    ))
}

/// Checks the downloaded ONNX Runtime library before `ort` loads it by path.
pub fn verify_runtime(path: &Path) -> Result<(), ErrorReply> {
    read_verified(path, (ONNXRUNTIME_FILE, ONNXRUNTIME_SHA256)).map(|_| ())
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Request {
    Load {
        model_path: PathBuf,
        tokenizer_path: PathBuf,
    },
    Profile {
        texts: Vec<String>,
    },
    TokenIds {
        text: String,
    },
    Shutdown,
}

impl Request {
    fn validate(&self) -> io::Result<()> {
        if matches!(self, Self::Profile { texts } if texts.len() > MAX_TEXTS) {
            return Err(invalid("too many profiler inputs"));
        }
        Ok(())
    }

    pub fn encode(&self) -> io::Result<Vec<u8>> {
        self.validate()?;
        framing::encode(MAX_FRAME, |out| framing::write_json(out, self))
    }

    /// A response must match this request, including the exact number of tasks.
    pub fn read_response(&self, input: &mut impl Read) -> Result<Response, ErrorReply> {
        self.validate()?;
        let frame = framing::read_frame(input, MAX_FRAME)?
            .ok_or_else(|| ErrorReply::engine("profiler stopped before replying"))?;
        let (&kind, data) = frame
            .split_first()
            .ok_or_else(|| invalid("empty profiler reply"))?;
        match (self, kind) {
            (Self::Load { .. }, LOADED) if data.is_empty() => Ok(Response::Loaded),
            (Self::Profile { texts }, PROFILES) if data.len() == texts.len() * ROW_BYTES => {
                let rows = data
                    .as_chunks::<ROW_BYTES>()
                    .0
                    .iter()
                    .map(|row| Profile::read(row))
                    .collect::<io::Result<_>>()?;
                Ok(Response::Profiles(rows))
            }
            (Self::TokenIds { .. }, TOKEN_IDS) => {
                let (ids, tail) = data.as_chunks::<4>();
                if !tail.is_empty() || ids.len() > MAX_TOKENS {
                    return Err(invalid("invalid profiler token ids").into());
                }
                Ok(Response::TokenIds(
                    ids.iter().map(|id| u32::from_le_bytes(*id)).collect(),
                ))
            }
            (_, ERROR) => {
                let error: ErrorReply =
                    serde_json::from_slice(data).map_err(|_| invalid("invalid profiler error"))?;
                // Only a Load can establish corruption, never an inference or transport failure.
                if error.kind == ErrorKind::CorruptAsset && !matches!(self, Self::Load { .. }) {
                    return Err(invalid("unexpected profiler asset error").into());
                }
                Err(error)
            }
            _ => Err(invalid("unexpected profiler response kind or length").into()),
        }
    }
}

pub fn read_hello(input: &mut impl Read) -> io::Result<()> {
    let mut hello = [0; HELLO.len()];
    input.read_exact(&mut hello)?;
    if &hello != HELLO {
        return Err(invalid("wrong profiler protocol version"));
    }
    Ok(())
}

pub fn read_request(input: &mut impl Read) -> io::Result<Option<Request>> {
    let Some(bytes) = framing::read_frame(input, MAX_FRAME)? else {
        return Ok(None);
    };
    let request: Request =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid profiler request"))?;
    request.validate()?;
    Ok(Some(request))
}

#[derive(Debug, PartialEq)]
pub enum Response {
    Loaded,
    Profiles(Vec<Profile>),
    TokenIds(Vec<u32>),
}

/// In the same order and dimensions as panda_router::profile::TaskProfile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Profile {
    pub category: [f64; 13],
    pub difficulty: [f64; 10],
    pub skills: [[f64; 11]; 10],
    pub flags: [f64; 7],
    pub checklist: [f64; 24],
    pub out_p50: f64,
}

impl Profile {
    fn validate(&self) -> io::Result<()> {
        let distributions = [self.category.as_slice(), self.difficulty.as_slice()]
            .into_iter()
            .chain(self.skills.iter().map(|row| row.as_slice()));
        let probability = |p: &f64| (0.0..=1.0).contains(p);
        if !self.out_p50.is_finite()
            || !self.flags.iter().chain(&self.checklist).all(probability)
            || !distributions.into_iter().all(|row| {
                row.iter().all(probability) && (row.iter().sum::<f64>() - 1.0).abs() <= 1e-6
            })
        {
            return Err(invalid("invalid profiler scores"));
        }
        Ok(())
    }

    // Visit each double in wire order in both directions.
    fn values(&mut self) -> impl Iterator<Item = &mut f64> {
        self.category
            .iter_mut()
            .chain(&mut self.difficulty)
            .chain(self.skills.iter_mut().flatten())
            .chain(&mut self.flags)
            .chain(&mut self.checklist)
            .chain(std::iter::once(&mut self.out_p50))
    }

    fn read(mut row: &[u8]) -> io::Result<Self> {
        let mut profile = Self::default();
        for value in profile.values() {
            let mut bytes = [0; 8];
            row.read_exact(&mut bytes)?;
            *value = f64::from_le_bytes(bytes);
        }
        profile.validate()?;
        Ok(profile)
    }
}

fn encode_response(response: Result<Response, ErrorReply>) -> io::Result<Vec<u8>> {
    framing::encode(MAX_FRAME, |out| {
        match response {
            Ok(Response::Loaded) => out.write_all(&[LOADED])?,
            Ok(Response::Profiles(rows)) => {
                out.write_all(&[PROFILES])?;
                for mut row in rows {
                    row.validate()?;
                    for value in row.values() {
                        out.write_all(&value.to_le_bytes())?;
                    }
                }
            }
            Ok(Response::TokenIds(ids)) => {
                out.write_all(&[TOKEN_IDS])?;
                for id in ids {
                    out.write_all(&id.to_le_bytes())?;
                }
            }
            Err(error) => {
                out.write_all(&[ERROR])?;
                framing::write_json(out, &error)?;
            }
        }
        Ok(())
    })
}

pub trait Profiler: Sized {
    fn load(model_path: &Path, tokenizer_path: &Path) -> Result<Self, ErrorReply>;
    fn profile(&mut self, text: &str) -> Result<Profile, ErrorReply>;
    fn token_ids(&self, text: &str) -> Result<Vec<u32>, ErrorReply>;
}

/// Single flight. Run one text per inference: padding a batch changes int8 activation scaling.
pub fn serve<P: Profiler>(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    output.write_all(HELLO)?;
    output.flush()?;
    let mut engine: Option<P> = None;
    while let Some(request) = read_request(&mut input)? {
        let reply = match (request, engine.as_mut()) {
            (Request::Shutdown, _) => break,
            (
                Request::Load {
                    model_path,
                    tokenizer_path,
                },
                _,
            ) => {
                engine = None;
                P::load(&model_path, &tokenizer_path).map(|profiler| {
                    engine = Some(profiler);
                    Response::Loaded
                })
            }
            (_, None) => Err(ErrorReply::engine("No profiler is loaded.")),
            (Request::Profile { texts }, Some(profiler)) => texts
                .iter()
                .map(|text| profiler.profile(text))
                .collect::<Result<_, _>>()
                .map(Response::Profiles),
            (Request::TokenIds { text }, Some(profiler)) => {
                profiler.token_ids(&text).map(Response::TokenIds)
            }
        };
        output.write_all(&encode_response(reply)?)?;
        output.flush()?;
    }
    Ok(())
}
