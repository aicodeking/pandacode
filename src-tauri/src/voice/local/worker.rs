//! The speech engine runs in a killable child: the `pandacode-speech` helper beside PandaCode's
//! own executable. A hung or crashed model never takes the app down; timeouts and cancels kill
//! the child, and the next request starts a fresh one. The wire format is
//! `pandacode_engine_protocol::speech`.
pub use pandacode_engine_protocol::speech::*;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const PROGRAM: &str = "pandacode-speech";
/// Base model-load limit; `LOAD_PER_GB` is added per GB of model file.
pub const LOAD_TIMEOUT: Duration = Duration::from_secs(120);
const LOAD_PER_GB: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(25);

#[derive(Clone, Debug)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl WorkerCommand {
    /// An unresolved helper leaves `program` empty, which `Child::spawn` refuses.
    pub fn current() -> Self {
        let program = crate::engine_helper(PROGRAM)
            .inspect_err(|error| eprintln!("Could not find {PROGRAM}: {error}"))
            .unwrap_or_default();
        Self {
            program,
            args: Vec::new(),
            env: Vec::new(),
        }
    }
}

struct Child {
    process: std::process::Child,
    /// Ends the helper if PandaCode dies: a hung one would keep its executable locked.
    #[cfg(windows)]
    _job: Option<crate::providers::windows_job::Job>,
    writer: mpsc::Sender<Vec<u8>>,
    frames: mpsc::Receiver<io::Result<Frame>>,
    loaded: Option<(PathBuf, Loaded)>,
    /// Runs on the CPU (the fallback child, or a load that found no GPU).
    cpu: bool,
    last_used: Instant,
}

impl Child {
    fn spawn<'a>(slot: &'a mut Option<Self>, command: &WorkerCommand, cpu_only: bool) -> Result<&'a mut Self, Failure> {
        // The caller holds the engine lock, so `Worker::unload` stops a child that just got past this.
        if crate::app_updates::engines_held() {
            return Err(Failure::Died);
        }
        // A relative program would be looked up on `PATH`.
        if !command.program.is_absolute() {
            eprintln!(
                "Could not start {PROGRAM}: no absolute path ({:?})",
                command.program
            );
            return Err(Failure::Died);
        }
        let mut process = command_for(command, cpu_only)
            .spawn()
            .inspect_err(|error| {
                eprintln!("Could not start {}: {error}", command.program.display())
            })
            .map_err(|_| Failure::Died)?;
        #[cfg(windows)]
        let job = crate::providers::windows_job::Job::attach(process.id());
        #[cfg(windows)]
        if job.is_none() {
            eprintln!("Could not place {PROGRAM} in a Windows job object");
        }
        // Register before setting up the pipes. Even a thread creation failure
        // must leave an unkillable process reachable by the next unload.
        let pipes = process.stdin.take().zip(process.stdout.take());
        let (writer, outgoing) = mpsc::channel();
        let (incoming, frames) = mpsc::channel();
        *slot = Some(Self {
            process,
            #[cfg(windows)]
            _job: job,
            writer,
            frames,
            loaded: None,
            cpu: cpu_only,
            last_used: Instant::now(),
        });
        let connected = pipes.ok_or(Failure::Died).and_then(|(stdin, stdout)| {
            spawn_writer(stdin, outgoing)?;
            spawn_reader(stdout, incoming)
        });
        if let Err(error) = connected {
            Self::stop(slot, std::process::Child::kill);
            return Err(error);
        }
        slot.as_mut().ok_or(Failure::Died)
    }

    fn stop(slot: &mut Option<Self>, kill: fn(&mut std::process::Child) -> io::Result<()>) -> bool {
        if let Some(child) = slot {
            // Never reuse a cancelled or partially loaded engine.
            child.loaded = None;
            if !crate::app_updates::stop_child(&mut child.process, kill) {
                return false;
            }
            *slot = None;
        }
        true
    }

    fn request(
        &mut self,
        bytes: Vec<u8>,
        expected_kind: u8,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Frame, Failure> {
        self.writer.send(bytes).map_err(|_| Failure::Died)?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled() {
                return Err(Failure::Cancelled);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Failure::TimedOut);
            }
            match self.frames.recv_timeout(POLL.min(deadline - now)) {
                Ok(Ok(frame)) => {
                    self.last_used = Instant::now();
                    return match frame.kind {
                        KIND_ERR if frame.pcm.is_empty() => Err(Failure::Engine(
                            frame
                                .parse::<ErrorReply>()
                                .map(|e| e.message)
                                .map_err(|_| Failure::Died)?,
                        )),
                        kind if kind == expected_kind && frame.pcm.is_empty() => Ok(frame),
                        _ => Err(Failure::Died),
                    };
                }
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Failure::Died)
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }
}

pub(super) fn command_for(command: &WorkerCommand, cpu_only: bool) -> Command {
    let mut cmd = Command::new(&command.program);
    cmd.args(&command.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    for (k, v) in &command.env {
        cmd.env(k, v);
    }
    // A ggml abort must not run whatever `gdb` or `lldb` is on `PATH` for a backtrace.
    cmd.env("GGML_NO_BACKTRACE", "1");
    if cpu_only {
        cmd.env(CPU_ONLY_ENV.0, CPU_ONLY_ENV.1);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Feeds queued frames to the child's stdin until either side closes.
fn spawn_writer(mut stdin: std::process::ChildStdin, outgoing: mpsc::Receiver<Vec<u8>>) -> Result<(), Failure> {
    std::thread::Builder::new()
        .name("speech-worker-in".into())
        .spawn(move || {
            for bytes in outgoing {
                if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        })
        .map_err(|_| Failure::Died)?;
    Ok(())
}

/// Waits for the hello, then forwards each reply frame (or the first read error).
fn spawn_reader(
    mut stdout: std::process::ChildStdout,
    incoming: mpsc::Sender<io::Result<Frame>>,
) -> Result<(), Failure> {
    std::thread::Builder::new()
        .name("speech-worker-out".into())
        .spawn(move || {
            if let Err(e) = skip_to_hello(&mut stdout) {
                let _ = incoming.send(Err(e));
                return;
            }
            loop {
                match read_frame(&mut stdout) {
                    Ok(Some(frame)) => {
                        if incoming.send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = incoming.send(Err(e));
                        break;
                    }
                }
            }
        })
        .map_err(|_| Failure::Died)?;
    Ok(())
}

/// Headroom over a model's benchmark pace (`secondsPer30s`, measured on a GPU).
const BENCHMARK_HEADROOM: f64 = 3.0;
/// Least allowance per second of audio for a benchmarked model.
const MIN_PER_AUDIO: f64 = 2.0;
/// Allowance per second of audio for a model too large to benchmark.
const UNBENCHMARKED_PER_AUDIO: f64 = 10.0;
/// How much slower the CPU fallback may be than the benchmark.
const CPU_SLOWDOWN: f64 = 4.0;

/// Transcription limit after any load: `floor` plus the audio scaled by the model's pace
/// (3x its benchmark, at least 2x the audio; 10x when unbenchmarked), 4x that on the CPU.
pub fn transcribe_timeout(
    floor: Duration,
    audio: Duration,
    seconds_per30s: Option<f64>,
    cpu: bool,
) -> Duration {
    let per_audio = seconds_per30s
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map_or(UNBENCHMARKED_PER_AUDIO, |s| {
            (s / 30.0 * BENCHMARK_HEADROOM).max(MIN_PER_AUDIO)
        });
    floor
        + audio.mul_f64(if cpu {
            per_audio * CPU_SLOWDOWN
        } else {
            per_audio
        })
}

/// Parent side: at most one child, one request at a time (the mutex is held for the request).
pub struct Worker {
    command: WorkerCommand,
    child: Mutex<Option<Child>>,
    busy: AtomicBool,
    /// Ticket of the newest request; each request takes the next one before waiting for the lock.
    issued: AtomicU64,
    /// `unload` cancels every request whose ticket is at most this, never one issued after it.
    cancel_through: AtomicU64,
    /// Transcription allowance before audio length (15 s; see `transcribe_timeout`), and the
    /// base load limit (120 s).
    floor: Duration,
    load_timeout: Duration,
    /// Whether an update or exit is stopping the helpers (`engines_held`; tests replace it).
    held: fn() -> bool,
}

impl Worker {
    pub fn new(command: WorkerCommand) -> Arc<Self> {
        Self::with_timeouts(command, Duration::from_secs(15), LOAD_TIMEOUT)
    }

    pub fn with_timeouts(
        command: WorkerCommand,
        floor: Duration,
        load_timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            command,
            child: Mutex::new(None),
            busy: AtomicBool::new(false),
            issued: AtomicU64::new(0),
            cancel_through: AtomicU64::new(0),
            floor,
            load_timeout,
            held: crate::app_updates::engines_held,
        })
    }

    /// The load limit plus 30 s per GB of model file (a missing file adds nothing).
    pub fn load_timeout_for(&self, model: &Path) -> Duration {
        let bytes = std::fs::metadata(model).map_or(0, |m| m.len());
        self.load_timeout + LOAD_PER_GB.mul_f64(bytes as f64 / 1e9)
    }

    #[cfg(test)]
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Child>> {
        self.child.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Path of the loaded model; a busy worker reports `busy = true` instead of waiting.
    #[cfg(test)]
    pub fn status(&self) -> (Option<PathBuf>, bool) {
        match self.child.try_lock() {
            Ok(guard) => (
                guard
                    .as_ref()
                    .and_then(|c| c.loaded.as_ref().map(|l| l.0.clone())),
                false,
            ),
            Err(_) => (None, true),
        }
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    /// Spawns and loads `model` unless it is already loaded; falls back to a CPU-only child
    /// when the automatic (GPU) load fails or crashes.
    fn ensure_loaded(
        &self,
        slot: &mut Option<Child>,
        model: &Path,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Loaded, Failure> {
        // A loaded helper is about to be stopped too: refuse new work as `Child::spawn` does.
        if (self.held)() {
            return Err(Failure::Died);
        }
        if let Some(loaded) = slot
            .as_ref()
            .and_then(|c| c.loaded.as_ref())
            .filter(|l| l.0 == model)
        {
            return Ok(loaded.1.clone());
        }
        // A cancelled (queued) request never unloads the model in memory.
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        if !Child::stop(slot, std::process::Child::kill) {
            return Err(Failure::Died);
        }
        let path = model.to_string_lossy().into_owned();
        let timeout = self.load_timeout_for(model);
        let mut last = Failure::Died;
        for (backend, cpu_only) in [(Backend::Auto, false), (Backend::Cpu, true)] {
            let bytes = encode(
                KIND_LOAD,
                &LoadRequest {
                    path: path.clone(),
                    backend,
                },
                &[],
            )
            .map_err(|_| Failure::Died)?;
            let child = Child::spawn(slot, &self.command, cpu_only)?;
            match child
                .request(bytes, KIND_OK, timeout, cancelled)
                .and_then(|f| f.parse::<Loaded>().map_err(|_| Failure::Died))
            {
                Ok(loaded) => {
                    child.cpu |= loaded.backend.to_ascii_lowercase().contains("cpu");
                    child.loaded = Some((model.to_path_buf(), loaded.clone()));
                    return Ok(loaded);
                }
                Err(failure) => {
                    if !Child::stop(slot, std::process::Child::kill) {
                        return Err(failure);
                    }
                    // A GPU load that failed, crashed or timed out still gets one CPU attempt.
                    if failure == Failure::Cancelled {
                        return Err(failure);
                    }
                    last = failure;
                }
            }
        }
        Err(last)
    }

    fn with_child<T>(
        &self,
        model: &Path,
        cancelled: &dyn Fn() -> bool,
        work: impl FnOnce(&mut Child, &dyn Fn() -> bool) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let ticket = self.issued.fetch_add(1, Ordering::AcqRel) + 1;
        let stop = || cancelled() || self.cancel_through.load(Ordering::Acquire) >= ticket;
        let mut slot = self.lock_unless(&stop)?;
        if stop() {
            return Err(Failure::Cancelled);
        }
        self.busy.store(true, Ordering::Release);
        // A failed load leaves the slot as it was (or empty); only a failed request kills.
        let result = self.ensure_loaded(&mut slot, model, &stop).and_then(|_| {
            let result = work(slot.as_mut().ok_or(Failure::Died)?, &stop);
            if result
                .as_ref()
                .is_err_and(|f| !matches!(f, Failure::Engine(_)))
            {
                Child::stop(&mut slot, std::process::Child::kill);
            }
            result
        });
        self.busy.store(false, Ordering::Release);
        result
    }

    /// Waits for the engine lock, giving up when `stop` turns true.
    fn lock_unless(
        &self,
        stop: &dyn Fn() -> bool,
    ) -> Result<std::sync::MutexGuard<'_, Option<Child>>, Failure> {
        loop {
            match self.child.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(std::sync::TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) if stop() => {
                    return Err(Failure::Cancelled)
                }
                Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(POLL),
            }
        }
    }

    /// Loads (see `load_timeout_for`) and reports the engine's capabilities.
    #[cfg(test)]
    pub fn load(&self, model: &Path, cancelled: &dyn Fn() -> bool) -> Result<Loaded, Failure> {
        self.with_child(model, cancelled, |child, _| {
            child
                .loaded
                .as_ref()
                .map(|l| l.1.clone())
                .ok_or(Failure::Died)
        })
    }

    /// Timeout: see `transcribe_timeout` (the request's benchmark pace and the child's backend).
    pub fn transcribe(
        &self,
        model: &Path,
        request: &TranscribeRequest,
        pcm: &[f32],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, Failure> {
        let bytes = encode(KIND_TRANSCRIBE, request, pcm).map_err(|_| Failure::Died)?;
        let audio = super::audio::duration(pcm.len());
        self.with_child(model, cancelled, |child, stop| {
            let timeout = transcribe_timeout(self.floor, audio, request.seconds_per30s, child.cpu);
            child
                .request(bytes, KIND_TEXT, timeout, stop)?
                .parse::<Text>()
                .map(|t| t.text)
                .map_err(|_| Failure::Died)
        })
    }

    /// Kills the child; requests issued before this call are cancelled first (later ones run).
    pub fn unload(&self) -> bool {
        self.unload_with(std::process::Child::kill)
    }

    fn unload_with(&self, kill: fn(&mut std::process::Child) -> io::Result<()>) -> bool {
        self.cancel_through
            .fetch_max(self.issued.load(Ordering::Acquire), Ordering::AcqRel);
        let deadline = Instant::now() + Duration::from_secs(3);
        self.lock_unless(&|| Instant::now() >= deadline)
            .is_ok_and(|mut slot| Child::stop(&mut slot, kill))
    }

    /// Delete: runs `then` holding the idle engine (`None`, without running it, while a request
    /// holds the engine), then unloads `model` if it is loaded. The check and the unload share
    /// the engine lock, so nothing is cancelled: a request for another model that queues
    /// meanwhile runs after it.
    pub fn unload_for_delete<T>(&self, model: &Path, then: impl FnOnce() -> T) -> Option<T> {
        let mut slot = match self.child.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        let result = then();
        if slot
            .as_ref()
            .and_then(|c| c.loaded.as_ref())
            .is_some_and(|l| l.0 == model)
        {
            Child::stop(&mut slot, std::process::Child::kill);
        }
        Some(result)
    }

    /// "Unload immediately" after a dictation: kills an idle child, leaves a busy one alone.
    pub fn unload_idle(&self) {
        self.unload_if_idle(Duration::ZERO);
    }

    /// Unloads when idle for `after`; never waits on an in-flight request.
    pub fn unload_if_idle(&self, after: Duration) {
        if let Ok(mut slot) = self.child.try_lock() {
            if slot
                .as_ref()
                .is_some_and(|c| c.last_used.elapsed() >= after)
            {
                Child::stop(&mut slot, std::process::Child::kill);
            }
        }
    }

    #[cfg(test)]
    pub fn child_pid(&self) -> Option<u32> {
        self.lock().as_ref().map(|c| c.process.id())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        Child::stop(self.child.get_mut().unwrap_or_else(|e| e.into_inner()), std::process::Child::kill);
    }
}

#[cfg(test)]
mod reply_tests {
    use super::*;

    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn failed_kill_keeps_speech_registered_without_waiting() {
        let worker = Worker::new(WorkerCommand {
            args: vec!["--echo".into()],
            ..WorkerCommand::current()
        });
        worker.load(Path::new("a.gguf"), &|| false).unwrap();
        let pid = worker.child_pid().unwrap();
        let start = Instant::now();
        assert!(!worker.unload_with(|_| Err(io::ErrorKind::PermissionDenied.into())));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(worker.child_pid(), Some(pid));
        assert!(worker.unload());
        assert_eq!(worker.child_pid(), None);
    }

    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn an_engine_hold_refuses_a_loaded_helper_until_released() {
        static HELD: AtomicBool = AtomicBool::new(false);
        let mut worker = Worker::new(WorkerCommand {
            args: vec!["--echo".into()],
            ..WorkerCommand::current()
        });
        Arc::get_mut(&mut worker).unwrap().held = || HELD.load(Ordering::SeqCst);
        let model = Path::new("a.gguf");
        let transcribe =
            || worker.transcribe(model, &TranscribeRequest::default(), &[0.0], &|| false);
        assert_eq!(transcribe().unwrap(), "1 samples");
        let pid = worker.child_pid();

        HELD.store(true, Ordering::SeqCst);
        assert_eq!(transcribe(), Err(Failure::Died));
        assert_eq!(worker.child_pid(), pid, "left for unload to stop");
        HELD.store(false, Ordering::SeqCst);
        assert_eq!(transcribe().unwrap(), "1 samples");
        assert_eq!(worker.child_pid(), pid);

        // A request already running when the hold is taken ends only when unload cancels it.
        let (started, running) = mpsc::channel();
        std::thread::scope(|scope| {
            let request = scope.spawn(|| {
                worker.with_child(model, &|| false, |_, stop| -> Result<(), Failure> {
                    started.send(()).unwrap();
                    while !stop() {
                        std::thread::yield_now();
                    }
                    Err(Failure::Cancelled)
                })
            });
            running.recv().unwrap();
            HELD.store(true, Ordering::SeqCst);
            assert!(worker.is_busy());
            assert!(worker.unload());
            assert_eq!(request.join().unwrap(), Err(Failure::Cancelled));
        });
        assert_eq!(worker.child_pid(), None);
        assert_eq!(transcribe(), Err(Failure::Died));
        assert_eq!(worker.child_pid(), None);
        HELD.store(false, Ordering::SeqCst);
        assert_eq!(transcribe().unwrap(), "1 samples");
    }

    #[cfg(windows)]
    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn closing_the_job_ends_the_speech_helper() {
        let worker = Worker::new(WorkerCommand {
            args: vec!["--echo".into()],
            ..WorkerCommand::current()
        });
        worker.load(Path::new("a.gguf"), &|| false).unwrap();
        let mut slot = worker.lock();
        let child = slot.as_mut().unwrap();
        drop(child._job.take().expect("the helper is in a job"));
        // stdin stays open in `writer`, so only the job can end it.
        child.process.wait().unwrap();
    }

    fn reject_and_recover(kind: u8, pcm: Vec<f32>) {
        let worker = Worker::new(WorkerCommand {
            args: vec!["--echo".into()],
            ..WorkerCommand::current()
        });
        let model = Path::new("a.gguf");
        worker.load(model, &|| false).unwrap();

        // Substitute only the incoming channel so the real child and its teardown stay in play.
        let (sender, frames) = mpsc::channel();
        worker.lock().as_mut().unwrap().frames = frames;
        sender
            .send(Ok(Frame {
                kind,
                header: if kind == KIND_ERR {
                    br#"{"message":"engine error"}"#.to_vec()
                } else {
                    br#"{"text":"incorrect"}"#.to_vec()
                },
                pcm,
            }))
            .unwrap();
        let transcribe =
            || worker.transcribe(model, &TranscribeRequest::default(), &[0.0], &|| false);
        assert_eq!(transcribe(), Err(Failure::Died));
        assert_eq!(worker.child_pid(), None);
        assert_eq!(transcribe().unwrap(), "1 samples");
    }

    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn rejects_wrong_kind() {
        reject_and_recover(KIND_OK, vec![]);
        reject_and_recover(0xff, vec![]);
    }

    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn rejects_text_with_pcm() {
        reject_and_recover(KIND_TEXT, vec![0.5]);
    }

    #[test]
    #[cfg_attr(not(debug_assertions), ignore = "needs the debug helper's --echo")]
    fn rejects_error_with_pcm() {
        reject_and_recover(KIND_ERR, vec![0.5]);
    }
}
