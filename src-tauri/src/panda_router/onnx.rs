//! Client for the `pandacode-profiler` helper beside PandaCode's own executable: tokenizer and int8
//! Ettin model run there (engines/profiler), so the app never links ONNX Runtime. The helper stays
//! loaded for as long as this client lives (`model_routing` drops it when idle).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;

use pandacode_engine_protocol::profiler::{read_hello, Profile, Request, Response, ASSETS};

use super::{profile::TaskProfile, ErrorReply};

const PROGRAM: &str = "pandacode-profiler";
/// Hashing the files and building the session take a second or two; a slow disk gets far longer.
const LOAD_TIMEOUT: Duration = Duration::from_secs(120);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

type Process = Arc<Mutex<Child>>;
type Reply = Result<Response, ErrorReply>;

/// Every running helper, so `stop_all` reaches one that is loading or answering.
static RUNNING: Mutex<Vec<Process>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keep strong registrations even when the client drops after a failed kill.
pub(crate) fn stop_all() -> bool {
    stop_registered(&RUNNING, || {}, Child::kill)
}

fn stop_registered(
    registry: &Mutex<Vec<Process>>,
    taken: impl FnOnce(),
    kill: fn(&mut Child) -> std::io::Result<()>,
) -> bool {
    // Serialize registration, drops and concurrent stops through reaping.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let mut registered = loop {
        match registry.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(_) if std::time::Instant::now() >= deadline => return false,
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    taken();
    registered.retain(|process| !crate::app_updates::stop_child(&mut lock(process), kill));
    registered.is_empty()
}

struct Helper {
    process: Process,
    /// Ends the helper if PandaCode dies: a hung one would keep its executable locked.
    #[cfg(windows)]
    _job: Option<crate::providers::windows_job::Job>,
    requests: mpsc::Sender<(Request, mpsc::Sender<Reply>)>,
}

impl Helper {
    fn start(program: &Path) -> Result<Self, ErrorReply> {
        // A relative program would be looked up on `PATH`.
        if !program.is_absolute() {
            return Err(ErrorReply::engine(format!("{PROGRAM} has no absolute path: {}", program.display())));
        }
        let mut command = Command::new(program);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        // Held from the check to the registration, so `stop_all` never misses a helper.
        let mut running = lock(&RUNNING);
        if crate::app_updates::engines_held() {
            return Err(ErrorReply::engine("PandaCode is installing an update."));
        }
        let mut child = command.spawn().map_err(|e| ErrorReply::engine(format!("cannot start {PROGRAM}: {e}")))?;
        #[cfg(windows)]
        let job = crate::providers::windows_job::Job::attach(child.id());
        #[cfg(windows)]
        if job.is_none() {
            eprintln!("Could not place {PROGRAM} in a Windows job object");
        }
        let pipes = child.stdin.take().zip(child.stdout.take());
        let process: Process = Arc::new(Mutex::new(child));
        running.push(process.clone());
        drop(running);
        let (requests, queue) = mpsc::channel::<(Request, mpsc::Sender<Reply>)>();
        let helper = Self {
            process,
            #[cfg(windows)]
            _job: job,
            requests,
        };
        let (mut input, mut output) = pipes.ok_or_else(|| ErrorReply::engine("the profiler has no pipes"))?;
        // Pipe reads cannot time out: this thread blocks on them, and killing the child ends it.
        std::thread::Builder::new().name(PROGRAM.into()).spawn(move || {
            let mut hello = read_hello(&mut output);
            for (request, answer) in queue {
                let reply = std::mem::replace(&mut hello, Ok(()))
                    .and_then(|()| input.write_all(&request.encode()?))
                    .and_then(|()| input.flush())
                    .map_err(ErrorReply::from)
                    .and_then(|()| request.read_response(&mut output));
                if answer.send(reply).is_err() {
                    break;
                }
            }
        })?;
        Ok(helper)
    }

    fn request(&self, request: Request, timeout: Duration) -> Reply {
        let stopped = || ErrorReply::engine("the profiler stopped");
        let (answer, reply) = mpsc::channel();
        self.requests.send((request, answer)).map_err(|_| stopped())?;
        reply.recv_timeout(timeout).map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => ErrorReply::engine("the profiler took too long"),
            mpsc::RecvTimeoutError::Disconnected => stopped(),
        })?
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let mut running = lock(&RUNNING);
        if crate::app_updates::stop_child(&mut lock(&self.process), Child::kill) {
            running.retain(|other| !Arc::ptr_eq(other, &self.process));
        }
    }
}

pub(super) struct OnnxProfiler {
    program: PathBuf,
    dir: PathBuf,
    helper: Mutex<Option<Helper>>,
}

impl OnnxProfiler {
    pub(super) fn load(dir: &Path) -> Result<Self, ErrorReply> {
        Self::load_with(crate::engine_helper(PROGRAM)?, dir)
    }

    fn load_with(program: PathBuf, dir: &Path) -> Result<Self, ErrorReply> {
        let profiler = Self { program, dir: dir.to_path_buf(), helper: Mutex::new(None) };
        let helper = profiler.connect()?;
        *lock(&profiler.helper) = Some(helper);
        Ok(profiler)
    }

    fn connect(&self) -> Result<Helper, ErrorReply> {
        let [model, tokenizer] = [0, 1].map(|i| self.dir.join(ASSETS[i].0));
        let helper = Helper::start(&self.program)?;
        helper.request(Request::Load { model_path: model, tokenizer_path: tokenizer }, LOAD_TIMEOUT)?;
        Ok(helper)
    }

    /// Asks the running helper; one that died or failed is replaced once. A helper that fails is
    /// dropped (killed), so the next request starts clean.
    fn request(&self, request: impl Fn() -> Request) -> Result<Response, String> {
        let mut slot = lock(&self.helper);
        if let Some(helper) = slot.take() {
            match helper.request(request(), REQUEST_TIMEOUT) {
                Ok(response) => {
                    *slot = Some(helper);
                    return Ok(response);
                }
                Err(error) => eprintln!("Restarting the task profiler: {error}"),
            }
        }
        let helper = self.connect().map_err(|e| e.message)?;
        let response = helper.request(request(), REQUEST_TIMEOUT).map_err(|e| e.message)?;
        *slot = Some(helper);
        Ok(response)
    }

    #[cfg(test)]
    pub(super) fn token_ids(&self, text: &str) -> Result<Vec<u32>, String> {
        match self.request(|| Request::TokenIds { text: text.to_owned() })? {
            Response::TokenIds(ids) => Ok(ids),
            other => Err(format!("unexpected profiler reply {other:?}")),
        }
    }

    pub(super) fn profile_batch(&self, texts: &[String]) -> Result<Vec<TaskProfile>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        match self.request(|| Request::Profile { texts: texts.to_vec() })? {
            Response::Profiles(rows) => Ok(rows.into_iter().map(TaskProfile::from).collect()),
            _ => Err("unexpected profiler reply".into()),
        }
    }
}

impl From<Profile> for TaskProfile {
    fn from(p: Profile) -> Self {
        Self {
            category: p.category,
            difficulty: p.difficulty,
            skills: p.skills,
            flags: p.flags,
            checklist: p.checklist,
            out_p50: p.out_p50,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panda_router::ErrorKind;

    #[cfg(unix)]
    #[test]
    fn failed_kill_keeps_profiler_registered_without_waiting() {
        let child = Command::new("/bin/cat").stdin(Stdio::piped()).spawn().unwrap();
        let registry = Mutex::new(vec![Arc::new(Mutex::new(child))]);
        let start = std::time::Instant::now();
        assert!(!stop_registered(&registry, || {}, |_| Err(std::io::ErrorKind::PermissionDenied.into())));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(lock(&registry).len(), 1);
        assert!(stop_registered(&registry, || {}, Child::kill));
        assert!(lock(&registry).is_empty());
    }

    #[test]
    fn a_missing_or_crashing_helper_never_reads_as_corrupt_files() {
        let _tests = crate::app_updates::test_lock();
        let dir = std::env::temp_dir().join(format!("panda-router-helper-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // `true` exits at once without a hello.
        let exits = ["/usr/bin/true", "/bin/true"].map(PathBuf::from).into_iter().find(|p| cfg!(unix) && p.is_file());
        assert_eq!(exits.is_some(), cfg!(unix));
        for program in std::iter::once(dir.join("missing-helper")).chain(exits) {
            let error = OnnxProfiler::load_with(program.clone(), &dir).err().unwrap();
            assert_eq!(error.kind, ErrorKind::EngineFailure, "{}: {error}", program.display());
        }
        // The real helper, asked for files that are not there, is the one that may say so.
        let error = OnnxProfiler::load(&dir).err().unwrap();
        assert_eq!(error.kind, ErrorKind::CorruptAsset, "{error}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `stop_all` ends every helper of its process, so it runs in a process of its own: the tests
    /// beside this one keep their helpers.
    #[cfg(unix)]
    #[test]
    fn stop_all_ends_a_helper_that_is_still_loading() {
        use std::io::{BufRead, BufReader, Read};
        const CHILD: &str = "PANDACODE_TEST_STOP_ALL";
        const LOADING: &str = "helper is loading";
        if std::env::var_os(CHILD).is_some() {
            return stop_all_while_loading(|| {
                println!("{LOADING}");
                std::io::stdin().read_line(&mut String::new()).unwrap();
            });
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg(concat!(module_path!(), "::stop_all_ends_a_helper_that_is_still_loading").trim_start_matches("pandacode_lib::"))
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        assert!(output.by_ref().lines().map_while(Result::ok).any(|line| line.contains(LOADING)), "the child got to its helper");
        // Registered after the child's helper and before its `stop_all`.
        let bystander = Helper::start(Path::new("/bin/cat")).unwrap();
        child.stdin.take().unwrap().write_all(b"\n").unwrap();
        let mut rest = String::new();
        output.read_to_string(&mut rest).unwrap();
        assert!(child.wait().unwrap().success() && rest.contains("1 passed"), "{rest}");
        assert!(lock(&bystander.process).try_wait().unwrap().is_none(), "another test's helper survives");
    }

    #[cfg(unix)]
    fn stop_all_while_loading(before_stop: impl FnOnce()) {
        // `cat` says nothing until it is written to, so the load waits for its hello.
        let helper = Helper::start(Path::new("/bin/cat")).unwrap();
        let process = helper.process.clone();
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || {
            let load = Request::Load { model_path: "/model".into(), tokenizer_path: "/tokenizer".into() };
            let _ = done.send(helper.request(load, LOAD_TIMEOUT));
        });
        assert!(result.recv_timeout(Duration::from_millis(100)).is_err(), "still loading");
        assert!(lock(&process).try_wait().unwrap().is_none(), "still running");
        before_stop();
        assert!(stop_all());
        assert!(lock(&process).try_wait().unwrap().is_some(), "gone when stop_all returns");
        let error = result.recv_timeout(Duration::from_secs(10)).expect("the load ends with its helper").unwrap_err();
        assert_eq!(error.kind, ErrorKind::EngineFailure, "{error}");
    }

    #[test]
    fn a_helper_that_dies_between_requests_is_replaced() {
        let Some(dir) = crate::panda_router::tests::assets() else { return };
        let profiler = OnnxProfiler::load(&dir).unwrap();
        let ids = profiler.token_ids("Fix the bug").unwrap();
        // Only this client's own helper: `stop_all` would end those of the tests beside it.
        let process = lock(&profiler.helper).as_ref().unwrap().process.clone();
        assert!(crate::app_updates::stop_child(&mut lock(&process), Child::kill));
        assert_eq!(profiler.token_ids("Fix the bug").unwrap(), ids);
        assert!(!Arc::ptr_eq(&process, &lock(&profiler.helper).as_ref().unwrap().process));
    }

    #[test]
    fn a_relative_helper_path_is_never_started() {
        // `cargo` is on `PATH` here, so only the check can refuse it.
        for program in ["", PROGRAM, "cargo", "./cargo"] {
            let error = OnnxProfiler::load_with(program.into(), Path::new("/")).err().unwrap();
            assert_eq!(error.kind, ErrorKind::EngineFailure);
            assert!(error.message.contains("no absolute path"), "{program:?}: {error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn concurrent_stops_wait_for_the_same_child() {
        let child = Command::new("/bin/cat").stdin(Stdio::piped()).spawn().unwrap();
        let process = Arc::new(Mutex::new(child));
        let registry = Mutex::new(vec![process.clone()]);
        let (taken, paused) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        let (started, ready) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        std::thread::scope(|scope| {
            let registry = &registry;
            scope.spawn(move || stop_registered(registry, || {
                taken.send(()).unwrap();
                wait.recv().unwrap();
            }, Child::kill));
            paused.recv().unwrap();
            scope.spawn(move || {
                started.send(()).unwrap();
                stop_registered(registry, || {}, Child::kill);
                done.send(()).unwrap();
            });
            ready.recv().unwrap();
            let early = finished.recv_timeout(Duration::from_millis(100));
            resume.send(()).unwrap();
            assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
            finished.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(lock(&process).try_wait().unwrap().is_some());
        });
    }
}
