//! Drives a dictation session's recording; the microphone code itself is the `pandacode-capture` crate.
use super::*;
pub(super) use pandacode_capture::*;
use std::sync::atomic::Ordering;

pub(super) struct Worker {
    pub voice: Voice,
    pub app: tauri::AppHandle,
    pub id: String,
    pub stop: std::sync::mpsc::Receiver<()>,
    pub cancel: watch::Receiver<bool>,
    pub done: watch::Sender<Option<Result<Arc<Vec<u8>>>>>,
    pub ready: tokio::sync::oneshot::Sender<Result<()>>,
    /// Preferred input device name; the OS default when absent or unplugged.
    pub device: Option<String>,
}

pub(super) fn run(worker: Worker) {
    let Worker {
        voice,
        app,
        id,
        stop,
        cancel,
        done,
        ready,
        device,
    } = worker;
    let setup: Result<_> = (|| {
        if *cancel.borrow() {
            return Err(CANCELLED.into());
        }
        let (stream, pcm, failed) = open(device.as_deref(), false)?;
        // Commit to Recording before play: a cancel that won the race never hears the microphone.
        if *cancel.borrow() || !voice.recording(&id) {
            return Err(CANCELLED.into());
        }
        play(&stream)?;
        Ok((stream, pcm, failed))
    })();
    let (stream, pcm, failed) = match setup {
        Ok(setup) => setup,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            let _ = done.send(Some(Err(error)));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let started = Instant::now();
    let mut last_meter = Instant::now() - Duration::from_millis(100);
    let mut automatic_error = None;
    loop {
        if *cancel.borrow() {
            break;
        }
        if failed.load(Ordering::Acquire) {
            automatic_error = Some(MIC_STOPPED);
            break;
        }
        if started.elapsed() >= Duration::from_secs(MAX_SECONDS)
            || pcm.lock().map(|p| p.full()).unwrap_or(true)
        {
            automatic_error = Some(LIMIT_REACHED);
            break;
        }
        if last_meter.elapsed() >= METER_EVERY {
            let level = pcm.lock().map(|p| p.live_level()).unwrap_or(0.0);
            voice.emit(&app, &id, "recording", level, None);
            last_meter = Instant::now();
        }
        match stop.recv_timeout(Duration::from_millis(25)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    // Drop first: no callback may append to the finished WAV or outlive Cancel.
    drop(stream);
    if *cancel.borrow() {
        return;
    }
    let audio = pcm
        .lock()
        .map_err(|_| "Could not finish microphone audio. Discard and record again.".to_owned())
        .and_then(|p| p.wav())
        .map(Arc::new);
    let _ = done.send(Some(audio));
    if let Some(error) = automatic_error {
        voice.capture_failed(&app, &id, error);
    }
}
