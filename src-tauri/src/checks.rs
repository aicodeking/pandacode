//! Optional turn-end project checks: one fast command the checkout itself
//! declares through its manifests, run once by the app after a clean turn
//! when the user turned checks on in Settings → Agents. Bounded like every
//! external tool; a failure goes back to the agent through the ordinary
//! message queue, where the user can edit or cancel the repair request.
use serde_json::{json, Value};
use std::{path::Path, process::Command, time::Duration};

use crate::{checkout_busy::{has_pending_exit_in_checkout, Reservation, RUN_SHUTTING_DOWN}, workspace::run_process};

const OUTPUT_LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
/// How much of a failed check's output rides back to the agent.
const TAIL_BYTES: usize = 4000;

const NO_PLAN: &str = "This project declares no fast check (no npm test script and no Cargo.toml).";

/// One fast check a checkout declares through its own manifests.
pub(crate) struct Plan {
    pub name: String,
    program: String,
    args: Vec<String>,
}

/// The npm `test` script when package.json declares a real one (not `npm init`'s
/// `no test specified` placeholder), otherwise `cargo check` for a Rust checkout.
/// Nothing is invented beyond the manifests.
pub(crate) fn plan(root: &Path) -> Option<Plan> {
    if let Some(package) = read_manifest(&root.join("package.json")) {
        let declares_test = serde_json::from_str::<Value>(&package)
            .ok()
            .is_some_and(|package| {
                package["scripts"]["test"]
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|script| !script.is_empty() && !is_npm_placeholder_test(script))
            });
        if declares_test {
            return Some(Plan { name: "npm test".into(), program: "npm".into(), args: vec!["test".into(), "--silent".into()] });
        }
    }
    if root.join("Cargo.toml").is_file() {
        return Some(Plan { name: "cargo check".into(), program: "cargo".into(), args: vec!["check".into()] });
    }
    None
}

/// `npm init` seeds `scripts.test` with `echo "Error: no test specified" && exit 1`,
/// which always fails and is not a real check plan.
fn is_npm_placeholder_test(script: &str) -> bool {
    let lower = script.trim().to_ascii_lowercase();
    lower.contains("no test specified") && has_exit_one(&lower)
}

fn has_exit_one(script: &str) -> bool {
    for (idx, _) in script.match_indices("exit") {
        if idx > 0
            && (script.as_bytes()[idx - 1].is_ascii_alphanumeric()
                || script.as_bytes()[idx - 1] == b'_')
        {
            continue;
        }
        let after_exit = &script[idx + "exit".len()..];
        let rest = after_exit.trim_start();
        if rest.len() == after_exit.len() {
            continue;
        }
        if rest
            .strip_prefix('1')
            .is_some_and(|after_one| !after_one.starts_with(|c: char| c.is_ascii_alphanumeric()))
        {
            return true;
        }
    }
    false
}

/// Largest package.json [`plan`] reads.
const MANIFEST_LIMIT: u64 = 1024 * 1024;

/// A manifest's text, only when it is a regular file of at most [`MANIFEST_LIMIT`]. Round 23:
/// the phone's `checks.plan` (View) reads it, and a FIFO named package.json once hung that read,
/// so the open never blocks (`O_NONBLOCK`) and the type is checked on the opened handle.
fn read_manifest(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MANIFEST_LIMIT {
        return None;
    }
    let mut text = String::new();
    file.take(MANIFEST_LIMIT).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Runs the checkout's declared check and reports the outcome as data for the
/// composer queue. A missing plan is a result, not an error.
pub(crate) fn turn_report(root: &Path) -> Value {
    let Some(plan) = plan(root) else {
        return json!({"checked": false, "reason": NO_PLAN});
    };
    match run(root, &plan) {
        Ok(report) => report,
        // A check that cannot start (say, npm is missing) or finish in time is
        // not the agent's doing: it is skipped, never reported as a failure.
        Err(error) => json!({"checked": false, "reason": error}),
    }
}

/// Keep `reason` for existing callers. `skipped` asks the desktop to surface the checkout refusal.
pub(crate) fn skipped_report(reason: String) -> Value {
    json!({"checked": false, "reason": reason, "skipped": reason})
}

/// Run the check on a blocking thread while holding the checkout reservation from
/// `prepare_checkout_for_checks`, which already performed the single bounded exit wait.
/// If a late exit registered for `session_id` or `root`'s checkout after preparation, skip
/// immediately with [`RUN_SHUTTING_DOWN`] instead of waiting a second time.
pub(crate) async fn turn_report_after_exit_guarded(
    session_id: &str,
    root: std::path::PathBuf,
    reservation: Reservation,
) -> Value {
    turn_report_after_exit_with(session_id, root, Some(reservation), turn_report).await
}

async fn turn_report_after_exit_with(
    session_id: &str,
    root: std::path::PathBuf,
    reservation: Option<Reservation>,
    check: impl FnOnce(&Path) -> Value + Send + 'static,
) -> Value {
    let session = session_id.to_owned();
    tokio::task::spawn_blocking(move || {
        // The script can outlive a cancelled desktop or Connect request.
        let _reservation = reservation;
        if has_pending_exit_in_checkout(&session, &root) {
            return skipped_report(RUN_SHUTTING_DOWN.to_owned());
        }
        check(&root)
    })
    .await
    .unwrap_or_else(|error| json!({"checked": false, "reason": format!("The check did not finish: {error}")}))
}

fn run(root: &Path, plan: &Plan) -> Result<Value, String> {
    // npm is npm.cmd on Windows, which std cannot exec directly.
    let mut command = if cfg!(windows) {
        let mut command = Command::new("cmd");
        command.arg("/C").arg(&plan.program).args(&plan.args);
        command
    } else {
        let mut command = Command::new(&plan.program);
        command.args(&plan.args);
        command
    };
    command.current_dir(root);
    let output = run_process(command, &plan.name, OUTPUT_LIMIT, TIMEOUT)?;
    let ok = output.status.success();
    let stdout = String::from_utf8_lossy(&output.stdout.bytes);
    let combined = if stdout.trim().is_empty() {
        String::from_utf8_lossy(&output.stderr.bytes).into_owned()
    } else {
        stdout.into_owned()
    };
    Ok(json!({
        "checked": true,
        "name": plan.name,
        "ok": ok,
        "output": if ok { String::new() } else { tail(&combined) },
        "truncated": output.stdout.truncated || output.stderr.truncated,
    }))
}

/// The last `TAIL_BYTES` bytes of a failed check's output, cut at a char
/// boundary: summaries and error counts sit at the end.
fn tail(text: &str) -> String {
    let text = text.trim();
    if text.len() <= TAIL_BYTES {
        return text.to_owned();
    }
    let mut start = text.len() - TAIL_BYTES;
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    text[start..].to_owned()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("pandacode-turn-checks-{name}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fake(path: &Path, body: &str) {
        fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_checkout_manifests_decide_the_check() {
        let temp = Scratch::new("plan");
        let root = temp.path();
        fs::write(root.join("package.json"), r#"{"scripts":{"test":"vitest run"}}"#).unwrap();
        let found = plan(root).unwrap();
        assert_eq!(found.name, "npm test");
        assert_eq!(found.args, vec!["test", "--silent"]);

        // An empty or malformed test script counts as no script at all.
        fs::write(root.join("package.json"), r#"{"scripts":{"test":""}}"#).unwrap();
        assert!(plan(root).is_none());
        fs::write(root.join("package.json"), "not json").unwrap();
        assert!(plan(root).is_none());

        // A Rust checkout falls back to cargo check.
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let found = plan(root).unwrap();
        assert_eq!(found.name, "cargo check");
    }

    #[test]
    fn npm_init_placeholder_test_script_is_not_a_plan() {
        let temp = Scratch::new("npm-placeholder");
        let root = temp.path();

        // Default `npm init` placeholder -> no plan.
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        )
        .unwrap();
        assert!(plan(root).is_none());
        let report = turn_report(root);
        assert_eq!(report["checked"], false);
        assert!(report["reason"].as_str().unwrap().contains("no fast check"));

        // Trimmed/quote/case variants of the placeholder -> no plan.
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"  echo 'Error: No test specified' && exit 1  "}}"#,
        )
        .unwrap();
        assert!(plan(root).is_none());

        // Real `node --test` script -> plan.
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"node --test"}}"#,
        )
        .unwrap();
        let found = plan(root).expect("real node --test script is a plan");
        assert_eq!(found.name, "npm test");
        assert_eq!(found.args, vec!["test", "--silent"]);

        // Merely mentioning "no test specified" without `exit 1` is still a plan.
        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"echo \"no test specified\""}}"#,
        )
        .unwrap();
        let found = plan(root).expect("script without exit 1 is still a plan");
        assert_eq!(found.name, "npm test");

        fs::write(
            root.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 0"}}"#,
        )
        .unwrap();
        let found = plan(root).expect("exit 0 is still a plan");
        assert_eq!(found.name, "npm test");
    }

    #[test]
    fn a_failing_check_carries_a_bounded_tail_and_a_passing_one_nothing() {
        let temp = Scratch::new("run");
        let root = temp.path();
        fs::write(root.join("package.json"), r#"{"scripts":{"test":"noop"}}"#).unwrap();
        let failing = root.join("npm");
        fake(&failing, "echo '  3 tests failed  ' >&2\nexit 1");
        let plan = Plan { name: "npm test".into(), program: failing.to_str().unwrap().into(), args: vec![] };
        let report = run(root, &plan).unwrap();
        assert_eq!(report["checked"], true);
        assert_eq!(report["ok"], false);
        assert_eq!(report["output"], "3 tests failed");

        fake(&failing, "echo 'all quiet on stdout'\nexit 0");
        let report = run(root, &plan).unwrap();
        assert_eq!(report["ok"], true);
        assert_eq!(report["output"], "");

        let long = "x".repeat(TAIL_BYTES + 500);
        fake(&failing, &format!("printf '%s' '{long}'\nexit 1"));
        let report = run(root, &plan).unwrap();
        assert_eq!(report["output"].as_str().unwrap().len(), TAIL_BYTES);
    }

    #[test]
    fn a_check_that_cannot_run_is_skipped_not_failed() {
        let temp = Scratch::new("spawn");
        let report = turn_report(temp.path());
        assert_eq!(report["checked"], false);
        assert!(report["reason"].as_str().unwrap().contains("no fast check"));
        assert!(report.get("skipped").is_none());

        let plan = Plan { name: "npm test".into(), program: "/nonexistent/pandacode-npm".into(), args: vec![] };
        let report = run(temp.path(), &plan).unwrap_err();
        assert!(report.contains("Could not start"), "{report}");
    }

    /// Round 23: a FIFO (or folder) named package.json is skipped, never read, so `checks.plan`
    /// cannot hang on it.
    #[test]
    fn a_fifo_manifest_is_skipped_without_blocking() {
        let temp = Scratch::new("fifo");
        let root = temp.path();
        let fifo = root.join("package.json");
        let path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let (done, wait) = std::sync::mpsc::channel();
        let scan = root.to_path_buf();
        std::thread::spawn(move || {
            let _ = done.send(plan(&scan).map(|plan| plan.name));
        });
        assert_eq!(wait.recv_timeout(Duration::from_secs(5)).expect("plan did not hang"), None);
        fs::write(root.join("Cargo.toml"), "[package]\n").unwrap();
        assert_eq!(plan(root).map(|plan| plan.name).as_deref(), Some("cargo check"), "falls through to Cargo.toml");
        fs::remove_file(&fifo).unwrap();
        fs::create_dir(&fifo).unwrap();
        assert!(read_manifest(&fifo).is_none(), "a folder is not a manifest");
    }

    #[tokio::test]
    async fn a_session_that_has_not_exited_skips_the_check() {
        let session = format!("turn-check-not-exited-{}", uuid::Uuid::new_v4().simple());
        let hold = crate::providers::hold_exit_for_test(&session);
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = ran.clone();
        let report = tokio::time::timeout(
            Duration::from_secs(1),
            turn_report_after_exit_with(
                &session,
                PathBuf::from("."),
                None,
                move |_| {
                    seen.store(true, std::sync::atomic::Ordering::SeqCst);
                    json!({"checked": true})
                },
            ),
        )
        .await
        .expect("late exit skips immediately without starting a second wait");
        drop(hold);
        crate::providers::await_exit(&session).await.unwrap();
        assert_eq!(report["checked"], false);
        assert_eq!(report["reason"], RUN_SHUTTING_DOWN);
        assert_eq!(report["skipped"], RUN_SHUTTING_DOWN);
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The check waits once in `prepare_checkout_for_checks` while an exit is registered for the
    /// session, and runs once it ends.
    #[tokio::test]
    async fn the_check_waits_for_the_registered_exit_of_its_session() {
        use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
        let checkout = crate::checkout_busy::test_support::Checkout::new();
        let state = crate::AppState {
            store: Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        };
        let session = format!("turn-check-waits-for-exit-{}", uuid::Uuid::new_v4().simple());
        let hold = crate::providers::hold_exit_for_test(&session);
        let ran = Arc::new(AtomicBool::new(false));
        let seen = ran.clone();
        let root = checkout.root.clone();
        let session_for_task = session.clone();
        let waiting = tokio::spawn(async move {
            let reservation = crate::checkout_busy::prepare_checkout_for_checks(&state, &session_for_task, &root)
                .await
                .unwrap();
            turn_report_after_exit_with(&session_for_task, root, Some(reservation), move |_| {
                seen.store(true, Ordering::SeqCst);
                json!({"checked": true})
            })
            .await
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!ran.load(Ordering::SeqCst), "the check ran while the session's process was still exiting");
        assert!(!waiting.is_finished());
        drop(hold);
        let report = tokio::time::timeout(Duration::from_secs(5), waiting).await.unwrap().unwrap();
        assert_eq!(report["checked"], true);
        assert!(ran.load(Ordering::SeqCst));
    }

    #[test]
    fn tails_cut_at_char_boundaries() {
        let text = "ж".repeat(TAIL_BYTES); // 2 bytes each, so the cut lands mid-character
        let cut = tail(&text);
        assert_eq!(cut.chars().count(), TAIL_BYTES / 2);
        assert_eq!(tail("done"), "done");
    }
}

#[cfg(test)]
mod exit_wait_tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_the_caller_keeps_the_checkout_reserved_until_the_check_finishes() {
        use crate::checkout_busy::{any_checkout_reserved, reserve_for_test};
        let root = std::env::temp_dir().join(format!("pandacode-checks-cancel-{}", uuid::Uuid::new_v4()));
        let reservation = reserve_for_test(vec![root.clone()]);
        let (started, running) = tokio::sync::oneshot::channel();
        let (allow_finish, finish) = std::sync::mpsc::channel::<()>();
        let waiter = tokio::spawn(turn_report_after_exit_with(
            "checks",
            root.clone(),
            Some(reservation),
            move |_| {
                let _ = started.send(());
                let _ = finish.recv();
                json!({"checked": true})
            },
        ));
        tokio::time::timeout(Duration::from_secs(2), running)
            .await
            .expect("the blocking check started")
            .unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(any_checkout_reserved(&root));

        drop(allow_finish);
        tokio::time::timeout(Duration::from_secs(2), async {
            while any_checkout_reserved(&root) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the script released its checkout when it finished");
    }

    /// Pending exits are awaited once in `prepare_checkout_for_checks`; a late exit registered
    /// after preparation skips immediately with `RUN_SHUTTING_DOWN` instead of waiting a second
    /// `EXIT_HARD_CAP`, while an unrelated nested-worktree exit never blocks the check.
    #[tokio::test]
    async fn turn_report_after_exit_waits_once_and_skips_late_exit_without_a_second_wait() {
        use std::sync::{Arc, Mutex};
        let checkout = crate::checkout_busy::test_support::Checkout::new();
        let state = crate::AppState {
            store: Arc::new(Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap())),
            agents: Default::default(),
            terminals: Default::default(),
            shutdown: Default::default(),
        };
        let self_id = format!("checks-self-{}", uuid::Uuid::new_v4().simple());
        let sibling_id = format!("checks-sibling-{}", uuid::Uuid::new_v4().simple());
        let late_sibling_id = format!("checks-late-sibling-{}", uuid::Uuid::new_v4().simple());
        let other_id = format!("checks-other-{}", uuid::Uuid::new_v4().simple());

        let hold_other =
            crate::providers::hold_exit_in_cwd_for_test(&other_id, checkout.nested.clone());
        let hold_sibling =
            crate::providers::hold_exit_in_cwd_for_test(&sibling_id, checkout.pkg_b.clone());

        // Single wait happens during preparation.
        let preparing = tokio::spawn({
            let state = crate::AppState {
                store: state.store.clone(),
                agents: state.agents.clone(),
                terminals: state.terminals.clone(),
                shutdown: Default::default(),
            };
            let self_id = self_id.clone();
            let root = checkout.pkg_a.clone();
            async move { crate::checkout_busy::prepare_checkout_for_checks(&state, &self_id, &root).await }
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let waited_for_sibling = !preparing.is_finished();

        drop(hold_sibling);
        let reservation = tokio::time::timeout(Duration::from_secs(2), preparing)
            .await
            .expect("preparation should finish once the sibling exit clears")
            .unwrap()
            .unwrap();
        assert!(
            waited_for_sibling,
            "checks must wait while a sibling exit is pending in the same checkout"
        );

        // A late sibling exit in the same checkout after preparation skips at once (no second wait).
        let hold_late_sibling =
            crate::providers::hold_exit_in_cwd_for_test(&late_sibling_id, checkout.pkg_b.clone());
        let skipped = tokio::time::timeout(
            Duration::from_secs(1),
            turn_report_after_exit_guarded(&self_id, checkout.pkg_a.clone(), reservation),
        )
        .await
        .expect("a late sibling exit must skip immediately without a second EXIT_HARD_CAP wait");
        assert_eq!(skipped["checked"], false);
        assert_eq!(skipped["reason"], RUN_SHUTTING_DOWN);
        assert_eq!(skipped["skipped"], RUN_SHUTTING_DOWN);
        drop(hold_late_sibling);
        crate::providers::await_exit(&late_sibling_id).await.unwrap();

        // Once clear (even with the nested worktree exit still held), the guarded check runs.
        let reservation = crate::checkout_busy::prepare_checkout_for_checks(&state, &self_id, &checkout.pkg_a)
            .await
            .unwrap();
        let report = tokio::time::timeout(
            Duration::from_secs(2),
            turn_report_after_exit_guarded(&self_id, checkout.pkg_a.clone(), reservation),
        )
        .await
        .expect("nested worktree exit must not block checks");
        drop(hold_other);
        for id in [&sibling_id, &other_id] {
            crate::providers::await_exit(id).await.unwrap();
        }
        assert_eq!(report["checked"], false);
        assert!(report["reason"].as_str().unwrap().contains("no fast check"));
    }
}
