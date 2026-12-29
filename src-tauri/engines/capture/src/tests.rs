use super::*;

mod alsa_names;

#[test]
fn voice_pcm_downmix_meter_and_wav_use_negotiated_rate() {
    let mut pcm = Pcm::new(48_000, 2).unwrap();
    pcm.push(&[0.5f32, 0.5, 1.0, -1.0, f32::NAN, 0.0]);
    assert_eq!(pcm.samples, vec![16_384, 0, 0]);
    assert!(pcm.level > 0.0 && pcm.level <= 1.0);
    let wav = pcm.wav().unwrap();
    assert_eq!(&wav[..4], b"RIFF");
    assert_eq!(&wav[8..12], b"WAVE");
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 48_000);
    assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
    assert_eq!(wav.len(), 44 + 6);
}

#[test]
fn voice_pcm_limits_and_integer_formats() {
    let mut pcm = Pcm::new(1, 1).unwrap();
    pcm.push(&[u16::MAX, 32_768, 0]);
    assert_eq!(pcm.samples, vec![32_767, 0, -32_768]);
    pcm.push(&vec![0i16; 150]);
    assert_eq!(pcm.samples.len(), 120);
    assert!(pcm.full());
    let mut pcm = Pcm::new(192_000, 1).unwrap();
    pcm.push(&vec![0f32; MAX_AUDIO_BYTES]);
    assert!(pcm.wav().unwrap().len() <= MAX_AUDIO_BYTES);
    assert!(pcm.full());
    assert!(Pcm::new(0, 1).is_err());
    assert!(Pcm::new(48_000, 0).is_err());
}

/// The mic test's recording loop reports the live input level about 10 times a second and
/// stops reporting on Stop and at its cap.
#[test]
fn voice_probe_recording_reports_live_levels_until_stop_or_cap() {
    let pcm = Mutex::new(Pcm::new(16_000, 1).unwrap());
    pcm.lock().unwrap().push(&[0.5f32; 160]);
    let failed = AtomicBool::new(false);
    let levels = Mutex::new(Vec::<f32>::new());
    let meter = |level: f32| levels.lock().unwrap().push(level);
    // Cap: returns by itself.
    let (_stop, stopped) = std::sync::mpsc::channel::<()>();
    let started = Instant::now();
    record(&pcm, &failed, &stopped, Duration::from_millis(350), &meter);
    assert!(started.elapsed() < Duration::from_secs(2));
    let seen = std::mem::take(&mut *levels.lock().unwrap());
    assert!((2..=6).contains(&seen.len()), "about 10 Hz: {seen:?}");
    assert!((seen[0] - 0.5).abs() < 1e-3, "the measured level: {seen:?}");
    assert!(seen.iter().all(|l| (0.0..=1.0).contains(l)));
    // Stop: returns promptly, and nothing is reported afterwards.
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    stop.send(()).unwrap();
    let started = Instant::now();
    record(&pcm, &failed, &stopped, Duration::from_secs(10), &meter);
    assert!(started.elapsed() < Duration::from_millis(500));
    assert!(levels.lock().unwrap().len() <= 1);
    // Stale input (no callback for a while) reads as silence.
    std::thread::sleep(Duration::from_millis(350));
    let (_stop, stopped) = std::sync::mpsc::channel::<()>();
    record(&pcm, &failed, &stopped, Duration::from_millis(120), &meter);
    assert!(levels.lock().unwrap().iter().skip(1).all(|l| *l == 0.0));
}

#[test]
fn automatic_stop_messages_name_the_shown_button() {
    // The card's button reads Transcribe recording until a transcription was attempted.
    for message in [MIC_STOPPED, LIMIT_REACHED] {
        assert!(message.contains("Transcribe recording"), "{message}");
        assert!(!message.contains("Retry"), "{message}");
    }
}

#[test]
fn saved_windows_ids_stay_the_friendly_name() {
    let builder = || cpal::DeviceDescriptionBuilder::new("Microphone");
    let differing = builder().add_extended_line("Microphone (USB Audio)").build();
    assert_eq!(friendly_name(&differing), "Microphone (USB Audio)");
    assert_eq!(friendly_name(&builder().build()), "Microphone");
}

#[test]
fn pcm_resamples_to_16k() {
    let mut pcm = Pcm::new(48_000, 1).unwrap();
    let tone: Vec<f32> = (0..48_000).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5).collect();
    pcm.push(&tone);
    let out = pcm.mono_f32_16k().unwrap();
    assert!((out.len() as i64 - 16_000).abs() <= 16, "{}", out.len());
    assert!(out.iter().all(|s| (-1.0..=1.0).contains(s)));
    let peak = out[2000..14_000].iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((0.4..0.6).contains(&peak), "{peak}");
    // The WAV round trip used by Retry keeps rate and samples.
    let back = Pcm::from_wav(&pcm.wav().unwrap()).unwrap();
    assert_eq!(back.samples, pcm.samples);
    assert_eq!(back.duration_ms(), 1000);
    assert!(Pcm::from_wav(b"RIFF").is_err());
}
