//! PandaOrchestrator v4 int8 Ettin inference and calibrated head decoding.
use std::{path::Path, sync::OnceLock};

use ort::{session::Session, value::Tensor};
use pandacode_engine_protocol::profiler::{read_assets, ErrorReply, Profile, Profiler, MAX_TOKENS};
use serde::Deserialize;
use tokenizers::{Tokenizer, TruncationDirection, TruncationParams, TruncationStrategy};

const INTRA_THREADS: usize = 2;
const N_DIFFICULTY: usize = 10;
const N_SKILL_LEVELS: usize = 11;
const N_CHECKLIST: usize = 24;

#[derive(Deserialize)]
struct Heads {
    taxonomy_version: String,
    max_len: usize,
    temperatures: Temperatures,
}

#[derive(Deserialize)]
struct Temperatures {
    category: f64,
    difficulty: f64,
    skills: [f64; 10],
    flags: f64,
    checklist: f64,
}

fn heads() -> Result<Heads, ErrorReply> {
    let heads: Heads = serde_json::from_str(include_str!("../data/heads.json"))
        .map_err(|e| ErrorReply::engine(format!("embedded heads.json: {e}")))?;
    if heads.taxonomy_version != "1.0.0" || heads.max_len != MAX_TOKENS {
        return Err(ErrorReply::engine("incompatible embedded heads.json"));
    }
    Ok(heads)
}

// ONNX Runtime allows one environment per process. Keep it across model reloads.
static ENVIRONMENT: OnceLock<Result<ort::environment::Environment, ErrorReply>> = OnceLock::new();

/// x86_64 Linux loads the downloaded Microsoft library (`ort`'s `load-dynamic`); it sits beside the
/// model files and is checked against its pinned hash before `ort` opens it.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn runtime_library(dir: &Path) -> Result<std::path::PathBuf, ErrorReply> {
    use pandacode_engine_protocol::profiler::{verify_runtime, ONNXRUNTIME_FILE};
    let library = dir.join(ONNXRUNTIME_FILE);
    verify_runtime(&library)?;
    Ok(library)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn build_environment(dir: &Path) -> Result<ort::environment::Environment, ErrorReply> {
    let library = runtime_library(dir)?;
    ort::init_from(&library)
        .map_err(|e| ErrorReply::engine(format!("onnx runtime: {e}")))?
        .with_name("panda-router")
        .with_telemetry(false)
        .build()
        .map_err(|e| ErrorReply::engine(format!("onnx runtime: {e}")))
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn build_environment(_dir: &Path) -> Result<ort::environment::Environment, ErrorReply> {
    ort::init()
        .with_name("panda-router")
        .with_telemetry(false)
        .build()
        .map_err(|e| ErrorReply::engine(format!("onnx runtime: {e}")))
}

fn environment(dir: &Path) -> Result<&'static ort::environment::Environment, ErrorReply> {
    ENVIRONMENT
        .get_or_init(|| build_environment(dir))
        .as_ref()
        .map_err(Clone::clone)
}

pub(super) struct OnnxProfiler {
    tokenizer: Tokenizer,
    session: Session,
    temperatures: Temperatures,
}

impl OnnxProfiler {
    /// `read_assets` checked the hashes of these bytes, so no failure here is `CorruptAsset`:
    /// that would delete good files and download the same ones again. `dir` holds the downloaded
    /// ONNX Runtime library on x86_64 Linux.
    fn from_verified(model: &[u8], tokenizer: &[u8], dir: &Path) -> Result<Self, ErrorReply> {
        let heads = heads()?;
        let mut tokenizer = Tokenizer::from_bytes(tokenizer)
            .map_err(|e| ErrorReply::engine(format!("tokenizer.json: {e}")))?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: heads.max_len,
                strategy: TruncationStrategy::LongestFirst,
                direction: TruncationDirection::Right,
                stride: 0,
            }))
            .map_err(|e| ErrorReply::engine(format!("tokenizer truncation: {e}")))?;
        tokenizer.with_padding(None);
        if tokenizer.token_to_id("[PAD]").is_none() {
            return Err(ErrorReply::engine("tokenizer.json has no [PAD] token"));
        }
        let env = environment(dir)?;
        // No memory pattern or arena: freed tensors return to the system.
        let mut builder = Session::builder(env)
            .and_then(|b| Ok(b.with_intra_threads(INTRA_THREADS)?))
            .and_then(|b| Ok(b.with_memory_pattern(false)?))
            .and_then(|b| {
                Ok(b.with_execution_providers([ort::ep::CPU::default()
                    .with_arena_allocator(false)
                    .build()])?)
            })
            .map_err(|e| ErrorReply::engine(format!("onnx session: {e}")))?;
        let session = builder
            .commit_from_memory(model)
            .map_err(|e| ErrorReply::engine(format!("cannot load model.int8.onnx: {e}")))?;
        Ok(Self {
            tokenizer,
            session,
            temperatures: heads.temperatures,
        })
    }
}

impl Profiler for OnnxProfiler {
    fn load(model_path: &Path, tokenizer_path: &Path) -> Result<Self, ErrorReply> {
        let (model, tokenizer) = read_assets(model_path, tokenizer_path)?;
        let dir = model_path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Self::from_verified(&model, &tokenizer, dir)
    }

    fn token_ids(&self, text: &str) -> Result<Vec<u32>, ErrorReply> {
        let enc = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| ErrorReply::engine(format!("tokenize: {e}")))?;
        Ok(enc.get_ids().to_vec())
    }

    fn profile(&mut self, text: &str) -> Result<Profile, ErrorReply> {
        let ids = self.token_ids(text)?;
        let seq = ids.len();
        let shape = [1, seq as i64];
        let input: Vec<i64> = ids.into_iter().map(i64::from).collect();
        let input =
            Tensor::from_array((shape, input)).map_err(|e| ErrorReply::engine(e.to_string()))?;
        let mask = Tensor::from_array((shape, vec![1i64; seq]))
            .map_err(|e| ErrorReply::engine(e.to_string()))?;
        let out = self
            .session
            .run(ort::inputs!["input_ids" => input, "attention_mask" => mask])
            .map_err(|e| ErrorReply::engine(format!("onnx run: {e}")))?;
        let head = |name: &str, width: usize| -> Result<Vec<f64>, ErrorReply> {
            let value = out
                .get(name)
                .ok_or_else(|| ErrorReply::engine(format!("model has no output {name}")))?;
            let (_, data) = value
                .try_extract_tensor::<f32>()
                .map_err(|e| ErrorReply::engine(format!("{name}: {e}")))?;
            if data.len() != width || !data.iter().all(|x| x.is_finite()) {
                return Err(ErrorReply::engine(format!(
                    "{name}: expected {width} finite scores"
                )));
            }
            Ok(data.iter().map(|v| f64::from(*v)).collect())
        };
        Ok(decode(
            &self.temperatures,
            &head("category", 13)?,
            &head("difficulty", N_DIFFICULTY - 1)?,
            &head("skills", 100)?,
            &head("flags", 7)?,
            &head("checklist", N_CHECKLIST)?,
            head("out_tokens", 3)?[1],
        ))
    }
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// CORN conditional logits (K-1) -> level distribution (K).
fn corn<const K: usize>(logits: &[f64], temp: f64) -> [f64; K] {
    let mut probs = [0.0; K];
    let (mut upper, mut total) = (1.0, 0.0);
    for (k, p) in probs.iter_mut().enumerate() {
        let lower = if k + 1 < K {
            upper * sigmoid(logits[k] / temp)
        } else {
            0.0
        };
        *p = (upper - lower).max(0.0);
        total += *p;
        upper = lower;
    }
    probs.map(|p| p / total)
}

fn decode(
    t: &Temperatures,
    category: &[f64],
    difficulty: &[f64],
    skills: &[f64],
    flags: &[f64],
    checklist: &[f64],
    out_p50: f64,
) -> Profile {
    let scaled: Vec<f64> = category.iter().map(|x| x / t.category).collect();
    let max = scaled.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = scaled.iter().map(|x| (x - max).exp()).collect();
    let z: f64 = exps.iter().sum();
    Profile {
        category: std::array::from_fn(|i| exps[i] / z),
        difficulty: corn::<N_DIFFICULTY>(difficulty, t.difficulty),
        skills: std::array::from_fn(|k| {
            corn::<N_SKILL_LEVELS>(&skills[k * 10..][..10], t.skills[k])
        }),
        flags: std::array::from_fn(|i| sigmoid(flags[i] / t.flags)),
        checklist: std::array::from_fn(|i| sigmoid(checklist[i] / t.checklist)),
        out_p50,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandacode_engine_protocol::profiler::ErrorKind;

    #[test]
    fn only_unverified_files_are_corrupt() {
        let missing = Path::new("/nonexistent/model.int8.onnx");
        let error = OnnxProfiler::load(missing, missing).err().unwrap();
        assert_eq!(error.kind, ErrorKind::CorruptAsset, "{}", error.message);

        // Bytes past the hash check that still do not load are the engine's failure.
        let tokenizer = |token: &str| {
            format!(r#"{{"model":{{"type":"WordLevel","vocab":{{"{token}":0}},"unk_token":"{token}"}}}}"#)
        };
        for (tokenizer, expected) in [
            ("not json".to_owned(), "tokenizer.json: "),
            (tokenizer("[UNK]"), "no [PAD] token"),
        ] {
            let error = OnnxProfiler::from_verified(b"not a model", tokenizer.as_bytes(), Path::new("."))
                .err()
                .unwrap();
            assert_eq!(error.kind, ErrorKind::EngineFailure, "{}", error.message);
            assert!(error.message.contains(expected), "{}", error.message);
        }
        // x86_64 Linux loads its runtime library before the session; that check is below.
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        {
            let error = OnnxProfiler::from_verified(b"not a model", tokenizer("[PAD]").as_bytes(), Path::new("."))
                .err()
                .unwrap();
            assert_eq!(error.kind, ErrorKind::EngineFailure, "{}", error.message);
            assert!(error.message.contains("cannot load model.int8.onnx"), "{}", error.message);
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn the_downloaded_runtime_is_checked_before_it_loads() {
        let dir = std::env::temp_dir().join(format!("pandacode-profiler-runtime-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let error = runtime_library(&dir).unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptAsset, "{error}");
        assert!(error.message.contains("cannot read libonnxruntime.so"), "{error}");
        std::fs::write(dir.join(pandacode_engine_protocol::profiler::ONNXRUNTIME_FILE), b"not onnxruntime").unwrap();
        let error = runtime_library(&dir).unwrap_err();
        assert_eq!(error.kind, ErrorKind::CorruptAsset, "{error}");
        assert!(error.message.contains("sha256"), "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn embedded_calibration_decodes_all_heads() {
        let profile = decode(
            &heads().unwrap().temperatures,
            &[0.0; 13],
            &[0.0; 9],
            &[0.0; 100],
            &[0.0; 7],
            &[0.0; 24],
            42.0,
        );
        assert_eq!(profile.category, [1.0 / 13.0; 13]);
        assert_eq!(profile.difficulty[0], 0.5);
        assert_eq!(profile.skills[9][10], 1.0 / 1024.0);
        assert_eq!(profile.flags, [0.5; 7]);
        assert_eq!(profile.checklist, [0.5; 24]);
        assert_eq!(profile.out_p50, 42.0);
    }
}
