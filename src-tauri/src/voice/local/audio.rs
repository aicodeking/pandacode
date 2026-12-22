//! Audio facts the app needs about the local engine; chunking and silence removal run in the
//! `pandacode-speech` helper (engines/speech/src/audio.rs).

/// 16 kHz mono: what every catalog model consumes.
pub const SAMPLE_RATE: usize = 16_000;
/// The helper never splits audio shorter than this (0.25 s); see its audio.rs.
pub const MIN_SPLIT_SAMPLES: usize = 4_000;

/// Seconds of audio, rounded up, for timeouts.
pub fn duration(samples: usize) -> std::time::Duration {
    std::time::Duration::from_millis((samples as u64 * 1000).div_ceil(SAMPLE_RATE as u64))
}
