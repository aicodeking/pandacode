use super::host::{catalog_text, host, specs, Ctx, CATALOG_BYTES};
use super::*;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{atomic::AtomicBool, Arc},
};

mod catalog;
mod scripts;
mod stats;
// Unix permission tests only; on Windows the module would hold just an unused import.
#[cfg(unix)]
mod unreadable;

pub(crate) struct Temp(pub PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
pub(crate) fn temp() -> Temp {
    let dir = std::env::temp_dir().join(format!("pc-custom-tools-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    Temp(dir)
}

pub(super) fn author(session: &str) -> Author {
    Author { session_id: session.into(), harness: "claude".into(), model: "m".into() }
}

pub(super) fn draft(name: &str, script: &str, params: Vec<Param>) -> Draft {
    Draft { name: name.into(), description: "Prints a thing".into(), when: format!("when {name} fits"), params, script: script.into(), timeout_secs: None }
}

pub(super) fn param(name: &str, required: bool) -> Param {
    Param { name: name.into(), description: String::new(), required }
}

pub(super) fn tool(name: &str, script: &str) -> Tool {
    save(&temp().0, draft(name, script, Vec::new()), author("s"), 1).unwrap()
}

#[cfg(unix)]
async fn start_cancellable_script(root: &Path, stopped: Arc<AtomicBool>) -> (tokio::task::JoinHandle<run::Outcome>, i32) {
    use std::time::Duration;

    let script = tool(
        "cancellable-script",
        r#"
trap '' TERM
printf '%s\n' "$$" > starting
mv starting first.pid
sleep 30 &
wait
"#,
    );
    let call = tokio::spawn(run::execute_async(root.to_path_buf(), script, Value::Null, stopped));
    let marker = root.join("first.pid");
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&marker) {
                break pid.trim().parse().unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await;
    match pid {
        Ok(pid) => (call, pid),
        Err(error) => {
            call.abort();
            let _ = call.await;
            panic!("the first saved tool never started: {error}");
        }
    }
}

/// Whether a live process is left in the group `id`. Signal 0 also counts zombies:
/// Linux may keep an orphan's entry until init reaps it, after SIGKILL and pipe EOF.
#[cfg(unix)]
fn group_alive(id: i32) -> bool {
    let output = std::process::Command::new("ps").args(["-axo", "pgid=,stat="]).output().unwrap();
    assert!(output.status.success(), "ps failed: {}", String::from_utf8_lossy(&output.stderr));
    let processes = String::from_utf8(output.stdout).unwrap();
    processes.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next().and_then(|pgid| pgid.parse::<i32>().ok()) == Some(id)
            && fields.next().is_some_and(|state| !state.starts_with('Z'))
    })
}

#[cfg(windows)]
#[test]
fn stop_kills_an_immediate_detached_descendant() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::{Duration, Instant};
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };

    let dir = temp();
    let marker = dir.0.join("descendant");
    let mut script = tool("immediate-job", r#"PANDACODE_WINDOWS_JOB_FIXTURE="$PC_MARKER" "$PC_TEST_EXE" --exact providers::windows_job::tests::descendant_fixture"#);
    script.params = vec![param("marker", true), param("test_exe", true)];
    let stopped = Arc::new(AtomicBool::new(false));
    let flag = stopped.clone();
    let setter = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&marker).ok()
                .and_then(|text| text.strip_suffix('\n')?.parse::<u32>().ok())
            {
                break pid;
            }
            if Instant::now() >= deadline {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                panic!("Immediate detached descendant did not start");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        // Keep a process handle before stopping, so PID reuse cannot satisfy the check.
        let descendant = unsafe {
            OwnedHandle::from_raw_handle(OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap().0)
        };
        let alive = unsafe { WaitForSingleObject(HANDLE(descendant.as_raw_handle()), 0) };
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(alive, WAIT_TIMEOUT);
        descendant
    });
    let args = json!({"marker": dir.0.join("descendant"), "test_exe": std::env::current_exe().unwrap()});
    let outcome = run::execute(&dir.0, &script, &args, &stopped);
    let descendant = setter.join().unwrap();
    assert_eq!(outcome.reply.unwrap_err(), "Task has stopped.");
    assert_eq!(
        unsafe { WaitForSingleObject(HANDLE(descendant.as_raw_handle()), 5000) },
        WAIT_OBJECT_0,
        "the immediate detached descendant outlived Stop"
    );
}

pub(super) fn ctx(base: &Temp, root: &Temp, session: &str) -> Ctx {
    Ctx { base: base.0.clone(), project: "p1".into(), root: root.0.clone(), author: author(session), full: false, changed: Box::new(|| {}) }
}

/// A task in Full access: runs need no approval.
fn full_ctx(base: &Temp, root: &Temp, session: &str) -> Ctx {
    Ctx { full: true, ..ctx(base, root, session) }
}

#[cfg(unix)]
struct RestoreMode {
    path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
impl RestoreMode {
    fn set(path: PathBuf, mode: u32, restore: u32) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        Self { path, mode: restore }
    }
}

#[cfg(unix)]
impl Drop for RestoreMode {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.mode));
    }
}
