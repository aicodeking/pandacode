use super::*;
use crate::workspace::GitFile;
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::process::Command;

#[path = "git_source_tests/busy_checkouts.rs"]
mod busy_checkouts;
#[path = "git_source_tests/checkout_moves.rs"]
mod checkout_moves;
#[path = "git_source_tests/ordering.rs"]
mod ordering;
#[path = "git_source_tests/source_scans.rs"]
mod source_scans;

fn file(path: &str, index: &str, working: &str) -> GitFile {
    GitFile { path: path.into(), index: index.into(), working: working.into(), orig_path: None }
}

fn parse(name: &str, params: Value) -> Result<String> {
    let method = METHODS.iter().find(|m| m.name == name).unwrap();
    (method.parse)(&params).map(|call| format!("{call:?}"))
}

#[test]
fn repository_hooks_run_only_with_the_full_access_switch_on() {
    assert_eq!(Trust::phone(true).hooks(), crate::workspace::Hooks::Run);
    assert_eq!(Trust::phone(false).hooks(), crate::workspace::Hooks::Skip);
    assert_eq!(Trust::Desktop.hooks(), crate::workspace::Hooks::Run);
}

#[test]
fn scopes_match_the_risk_of_each_method() {
    let access = |name: &str| METHODS.iter().find(|m| m.name == name).unwrap();
    for name in ["git.status", "git.branches", "worktree.status", "turn.summary", "turn.diff"] {
        assert_eq!(access(name).access, Access::View, "{name}");
        assert!(access(name).read_only, "{name}");
    }
    assert_eq!(access("git.stage").access, Access::Control);
    assert_eq!(access("git.discard").access, Access::Control);
    assert!(!access("git.discard").read_only);
    for name in ["git.commit", "git.push", "git.switchBranch", "worktree.merge", "worktree.remove", "worktree.create", "pull.create"] {
        assert_eq!(access(name).access, Access::Full, "{name}");
        assert!(!access(name).read_only, "{name}");
    }
}

#[test]
fn a_push_drops_the_cached_pull() {
    let source = include_str!("git.rs");
    let commit = &source[source.find("async fn commit(").unwrap()..source.find("fn parse_commit").unwrap()];
    assert!(commit.find("Ok(pushed)").unwrap() < commit.find("invalidate_pull_cache(&this.session_id)").unwrap(), "only after a push that worked");
    let push_run = &source[source.find("impl Run for Push").unwrap()..source.find("impl Push").unwrap()];
    assert!(push_run.find("self.push(").unwrap() < push_run.find("invalidate_pull_cache(&self.session_id)").unwrap(), "only after Push::push succeeds");
    let push_impl = &source[source.find("impl Push").unwrap()..source.find("fn parse_push").unwrap()];
    assert!(push_impl.contains("crate::workspace::git_push(&root, trust)"));
}

#[test]
fn every_method_needs_a_valid_session() {
    for method in METHODS {
        assert!((method.parse)(&json!({})).is_err(), "{}", method.name);
        assert!((method.parse)(&json!({"sessionId": "has space"})).is_err(), "{}", method.name);
    }
}

#[test]
fn stage_takes_safe_paths_or_all() {
    assert!(parse("git.stage", json!({"sessionId": "s", "paths": ["src/a.rs", "b.md"]})).is_ok());
    assert!(parse("git.stage", json!({"sessionId": "s", "all": true, "unstage": true})).unwrap().contains("unstage: true"));
    for bad in [json!({"sessionId": "s"}), json!({"sessionId": "s", "paths": []}), json!({"sessionId": "s", "paths": ["../etc/passwd"]}), json!({"sessionId": "s", "paths": ["/abs"]}), json!({"sessionId": "s", "paths": [".git/config"]}), json!({"sessionId": "s", "paths": [3]}), json!({"sessionId": "s", "all": true, "paths": ["a"]}), json!({"sessionId": "s", "paths": ["a"], "unstage": "yes"})] {
        assert!(parse("git.stage", bad.clone()).is_err(), "{bad}");
    }
    let many: Vec<String> = (0..=MAX_STAGE_PATHS).map(|i| format!("f{i}")).collect();
    assert!(parse("git.stage", json!({"sessionId": "s", "paths": many})).is_err());
}

#[test]
fn commit_refuses_an_empty_or_oversized_message() {
    assert!(parse("git.commit", json!({"sessionId": "s", "message": "  "})).is_err());
    assert!(parse("git.commit", json!({"sessionId": "s"})).is_err());
    assert!(parse("git.commit", json!({"sessionId": "s", "message": "x".repeat(MAX_COMMIT_MESSAGE + 1)})).is_err());
    assert!(parse("git.commit", json!({"sessionId": "s", "message": "a\0b"})).is_err());
    let ok = parse("git.commit", json!({"sessionId": "s", "message": "  Fix it \n", "push": true})).unwrap();
    assert!(ok.contains("message: \"Fix it\"") && ok.contains("push: true"), "{ok}");
}

#[test]
fn branch_names_cannot_be_options_or_ranges() {
    assert!(parse("git.switchBranch", json!({"sessionId": "s", "branch": "feature/x"})).is_ok());
    for bad in ["-f", "--orphan=x", "a..b", "has space", ""] {
        assert!(parse("git.switchBranch", json!({"sessionId": "s", "branch": bad})).is_err(), "{bad}");
    }
    assert!(parse("git.switchBranch", json!({"sessionId": "s"})).is_err());
}

#[test]
fn pull_create_validates_title_body_base_and_draft() {
    let ok = parse("pull.create", json!({"sessionId": "s", "title": "Add it", "body": "", "base": "main", "draft": true})).unwrap();
    assert!(ok.contains("draft: true") && ok.contains("Some(\"main\")"), "{ok}");
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "Add it"})).unwrap().contains("base: None"));
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "Add it", "sendId": "abc-1"})).unwrap().contains("send_id: Some(\"abc-1\")"));
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "Add it", "sendId": "a b"})).is_err());
    assert!(parse("pull.create", json!({"sessionId": "s", "title": " "})).is_err());
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "é".repeat(MAX_PULL_TITLE + 1)})).is_err());
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "t", "body": "x".repeat(MAX_PULL_BODY + 1)})).is_err());
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "t", "base": "--x"})).is_err());
    assert!(parse("pull.create", json!({"sessionId": "s", "title": "t", "draft": 1})).is_err());
}

#[test]
fn turn_methods_need_a_message_and_a_safe_path() {
    assert!(parse("turn.summary", json!({"sessionId": "s", "messageId": 4})).is_ok());
    assert!(parse("turn.summary", json!({"sessionId": "s", "messageId": 0})).is_err());
    assert!(parse("turn.summary", json!({"sessionId": "s", "messageId": "4"})).is_err());
    assert!(parse("turn.diff", json!({"sessionId": "s", "messageId": 4, "path": "src/a.rs"})).is_ok());
    assert!(parse("turn.diff", json!({"sessionId": "s", "messageId": 4})).is_err());
    assert!(parse("turn.diff", json!({"sessionId": "s", "messageId": 4, "path": "../x"})).is_err());
}

#[test]
fn classify_splits_staged_unstaged_and_untracked() {
    let (staged, unstaged, untracked) = classify(vec![file("a", "M", " "), file("b", " ", "M"), file("c", "M", "M"), file("d", "?", "?"), file("e", "A", " ")]);
    assert_eq!(staged, vec![json!({"path": "a", "status": "M"}), json!({"path": "c", "status": "M"}), json!({"path": "e", "status": "A"})]);
    assert_eq!(unstaged, vec![json!({"path": "b", "status": "M"}), json!({"path": "c", "status": "M"})]);
    assert_eq!(untracked, vec![json!("d")]);
}

#[test]
fn all_paths_picks_the_files_that_can_move() {
    let files = || vec![file("a", "M", " "), file("b", " ", "M"), file("c", "M", "M"), file("d", "?", "?")];
    assert_eq!(all_paths(files(), false), ["b", "c", "d"]);
    assert_eq!(all_paths(files(), true), ["a", "c"]);
}

#[test]
fn counts_parse_strictly() {
    assert_eq!(parse_counts("2\t3"), Some((2, 3)));
    assert_eq!(parse_counts("2"), None);
    assert_eq!(parse_counts("2 3 4"), None);
    assert_eq!(parse_counts("x 3"), None);
}

#[test]
fn lists_and_patches_fit_the_page_budget() {
    let mut big: Vec<Value> = (0..20_000).map(|i| json!({"path": format!("src/file-{i}.rs"), "status": "M"})).collect();
    let (mut a, mut b) = (Vec::new(), vec![json!("x")]);
    assert!(fit_lists([&mut big, &mut a, &mut b]));
    assert!(json!(big).to_string().len() < PAGE_BUDGET / 3);
    let mut summary = json!({"files": (0..20_000).map(|i| json!({"path": format!("f{i}")})).collect::<Vec<_>>(), "truncated": false});
    fit_summary(&mut summary);
    assert_eq!(summary["truncated"], true);
    assert!(summary.to_string().len() <= PAGE_BUDGET);
    let mut diff = json!({"patch": "+".repeat(PAGE_BUDGET * 2), "truncated": false});
    fit_patch(&mut diff);
    assert_eq!(diff["truncated"], true);
    assert!(diff.to_string().len() <= PAGE_BUDGET);
}

#[test]
fn changes_to_one_checkout_take_turns() {
    tauri::async_runtime::block_on(async {
        let root = std::env::temp_dir().join(format!("pandacode-lock-{}", uuid::Uuid::new_v4()));
        let other = root.with_extension("other");
        let first = lock_checkouts(vec![root.clone()]).await;
        // A second call on the same checkout waits; one on another checkout does not.
        let waiting = tokio::spawn(lock_checkouts(vec![root.clone()]));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished(), "a second change to one checkout waits for the first");
        let elsewhere = tokio::time::timeout(Duration::from_secs(1), lock_checkouts(vec![other.clone()])).await;
        assert!(elsewhere.is_ok(), "another checkout is free");
        // A merge holds both its worktree and the project checkout, in a fixed order.
        let both = tokio::time::timeout(Duration::from_millis(50), lock_checkouts(vec![other.clone(), root.clone()])).await;
        assert!(both.is_err(), "the merge waits too");
        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(1), waiting).await.expect("it goes once the first is done").unwrap();
        drop(second);
        drop(elsewhere);
        let both = tokio::time::timeout(Duration::from_secs(1), lock_checkouts(vec![other.clone(), root.clone(), root.clone()])).await;
        assert_eq!(both.expect("free again").0.len(), 2, "one lock per checkout");
    });
    // Locks nobody holds are dropped from the table.
    drop(tauri::async_runtime::block_on(lock_checkouts(Vec::new())));
    assert!(checkout_locks().lock().unwrap().values().all(|lock| lock.strong_count() > 0));
}

#[test]
fn turn_diffs_of_secret_files_need_full() {
    assert_eq!(allow_secret_diff(None, &[Some(".env")], false).unwrap_err(), super::super::files::SECRET_REFUSED);
    assert!(allow_secret_diff(None, &[Some("src/main.rs"), Some(".aws/credentials")], false).is_err(), "a rename from a secret");
    assert!(allow_secret_diff(None, &[Some("config/prod.tfvars"), None], false).is_err());
    assert!(allow_secret_diff(None, &[Some("src/main.rs"), None], false).is_ok());
    assert!(allow_secret_diff(None, &[Some(".env"), Some(".envrc")], true).is_ok());
    let source = include_str!("git.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Run for TurnDiff").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    assert!(body.contains("allow_secret_diff(root.as_deref(), &[Some(&detail.path), detail.old_path.as_deref()], full)?"));
    assert!(body.contains("allow_captured(&detail)?"));
}

#[cfg(unix)]
#[test]
fn turn_diffs_resolve_symlinks_to_secrets() {
    let dir = std::env::temp_dir().join(format!("pandacode-turn-secret-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    std::fs::write(dir.join("repo/.env"), "TOKEN=1").unwrap();
    std::os::unix::fs::symlink(".env", dir.join("repo/notes.txt")).unwrap();
    std::fs::write(dir.join("repo/plain.txt"), "x").unwrap();
    let root = dir.join("repo");
    assert_eq!(allow_secret_diff(Some(&root), &[Some("notes.txt")], false).unwrap_err(), super::super::files::SECRET_REFUSED);
    assert!(allow_secret_diff(Some(&root), &[Some("plain.txt"), Some("notes.txt")], false).is_err(), "a rename from a link too");
    assert!(allow_secret_diff(Some(&root), &[Some("notes.txt")], true).is_ok(), "Full reads it");
    assert!(allow_secret_diff(Some(&root), &[Some("plain.txt"), Some("gone.txt")], false).is_ok());
    assert!(allow_secret_diff(None, &[Some("notes.txt")], false).is_ok(), "no checkout: names only");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn turn_diffs_captured_from_hard_links_are_refused() {
    let detail = |error: Option<&str>| crate::turn_changes::TurnChangeDiff { path: "notes.txt".into(), old_path: None, patch: String::new(), binary: false, truncated: true, error: error.map(str::to_owned) };
    assert_eq!(allow_captured(&detail(Some(crate::turn_changes::HARD_LINKED_ERROR))).unwrap_err(), super::super::files::HARD_LINK_REFUSED);
    assert!(allow_captured(&detail(None)).is_ok());
    assert!(allow_captured(&detail(Some("Binary content changed. A text diff is unavailable."))).is_ok());
}

/// Unstage all after `git mv`: the index ends at HEAD for both paths, not a staged delete.
#[test]
fn unstage_all_resets_a_staged_rename() {
    let root = discard_repo();
    let git = |args: &[&str]| Command::new("git").args(args).current_dir(&root).output().unwrap();
    assert!(git(&["checkout", "--", "tracked.txt"]).status.success());
    std::fs::remove_file(root.join("new.txt")).unwrap();
    assert!(git(&["mv", "tracked.txt", "moved.txt"]).status.success());
    assert_eq!(stage_all_in(&root, true, Trust::phone(false)).unwrap(), (1, 0), "one row moves");
    let staged = git(&["diff", "--cached", "--name-only", "--no-renames"]);
    assert_eq!(String::from_utf8_lossy(&staged.stdout), "", "nothing staged");
    assert_eq!(String::from_utf8_lossy(&git(&["ls-files", "--cached"]).stdout), "tracked.txt\n");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn a_pull_request_with_the_switch_off_refuses_before_its_status_runs_a_filter() {
    let root = repo();
    let marker = root.parent().unwrap().join("filter-ran");
    std::fs::write(root.join(".gitattributes"), "* filter=x\n").unwrap();
    assert!(Command::new("git").args(["config", "filter.x.clean", &format!("touch '{}'; cat", marker.display())]).current_dir(&root).output().unwrap().status.success());
    let refused = crate::push_and_open_pull(&root, "T", "", "main", false, Trust::phone(false)).unwrap_err();
    assert!(refused.contains("filter.x.clean") && refused.contains("Full access"), "{refused}");
    assert!(!marker.exists(), "no filter ran");
    // The phone's status view switches the filter off instead of refusing.
    let status = status_for(&root, Trust::phone(false)).unwrap();
    assert!(status.is_repo && !marker.exists());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// Round 8: the upstream lookup goes through `workspace::git_inspect`, never a raw Git
/// command, so with the switch off it refuses a config that could run a program.
#[test]
fn upstream_goes_through_the_bounded_untrusted_runner() {
    let root = repo();
    assert!(upstream(&root, Trust::phone(false)).unwrap().is_none(), "no upstream yet");
    assert!(Command::new("git").args(["config", "core.sshCommand", "touch /tmp/never"]).current_dir(&root).output().unwrap().status.success());
    assert!(upstream(&root, Trust::phone(false)).unwrap_err().contains("core.sshcommand"));
    assert!(upstream(&root, Trust::phone(true)).unwrap().is_none(), "the switch on reads as the desktop does");
    let body = [include_str!("git.rs"), include_str!("git_checkout.rs")].concat().replace("\r\n", "\n");
    assert!(!body.contains(concat!("Command::new(", "\"git\")")), "no raw Git command");
    let host = include_str!("../host.rs").replace("\r\n", "\n");
    let host = &host[..host.find("\nmod tests {").unwrap()];
    assert!(!host.contains(concat!("Command::new(", "\"git\")")), "no raw Git command in the host");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn worktree_create_takes_an_optional_valid_branch() {
    assert!(parse("worktree.create", json!({"sessionId": "s"})).unwrap().contains("branch: None"));
    assert!(parse("worktree.create", json!({"sessionId": "s", "branch": "fix/login"})).unwrap().contains("Some(\"fix/login\")"));
    for bad in ["-f", "a..b", "has space", "", "dots.not.allowed", "x".repeat(121).as_str()] {
        assert!(parse("worktree.create", json!({"sessionId": "s", "branch": bad})).is_err(), "{bad}");
    }
    assert_eq!(super::super::lane_for("worktree.create"), Some(super::super::Lane::Background));
}

#[test]
fn suggested_branches_follow_the_desktop() {
    let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
    let base = std::env::temp_dir().join(format!("pandacode-suggest-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    let project = store.add_project(&base).unwrap();
    let mut task = store.create_session(&project.id, "codex", "m", "full").unwrap();
    task.title = "Fix the Login: page, then ship it to everyone everywhere today".into();
    assert_eq!(suggested_branch(&task), "fix-the-login-page-then-ship-it-to");
    task.title = "New conversation".into();
    assert!(suggested_branch(&task).starts_with("task-"));
    let _ = std::fs::remove_dir_all(base);
}

fn repo() -> PathBuf {
    let base = std::env::temp_dir().join(format!("pandacode-wt-create-{}", uuid::Uuid::new_v4()));
    let root = base.join("project");
    std::fs::create_dir_all(&root).unwrap();
    let root = std::fs::canonicalize(root).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "Tests"],
        vec!["config", "user.email", "tests@example.invalid"],
        vec!["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "--allow-empty", "-m", "Initial"],
    ] {
        assert!(Command::new("git").args(&args).current_dir(&root).output().unwrap().status.success(), "{args:?}");
    }
    root
}

struct MovingTask {
    state: crate::AppState,
    session_id: String,
    main: PathBuf,
    worktree: crate::workspace::Worktree,
}

impl MovingTask {
    fn new() -> Self {
        let main = repo();
        let worktree = crate::workspace::create_worktree_for(&main, "moved", None, false, Trust::phone(false)).unwrap();
        let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&main).unwrap();
        let task = store.create_session(&project.id, "codex", "m", "full").unwrap();
        let state = crate::AppState {
            store: Arc::new(StdMutex::new(store)),
            agents: Arc::new(StdMutex::new(HashMap::new())),
            terminals: Arc::new(StdMutex::new(HashMap::new())),
            shutdown: std::sync::atomic::AtomicU8::new(0),
        };
        Self { state, session_id: task.id, main, worktree }
    }

    fn attach(&self) {
        self.state.store.lock().unwrap().attach_worktree(&self.session_id, &self.worktree.path, &self.worktree.branch).unwrap();
    }
}

impl Drop for MovingTask {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.main.parent().unwrap());
    }
}

fn fixture_git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git").args(args).current_dir(root).output().unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
#[cfg(unix)]
#[tokio::test]
async fn connect_branch_switch_reaps_the_checkout_spare_before_git_runs() {
    let _serial = crate::providers::spare_pool_test_lock().lock().await;
    let task = MovingTask::new();
    fixture_git(&task.main, &["branch", "next"]);
    let spare = format!("connect-switch-spare-{}", uuid::Uuid::new_v4());
    let pid = crate::providers::insert_spare_in_cwd_for_test(&spare, task.main.clone(), false);
    let agents = task.state.agents.clone();
    let spare_at_switch = spare.clone();
    let switched = SwitchBranch { session_id: task.session_id.clone(), branch: "next".into() }
        .switch(&task.state, Trust::phone(false), move |root, branch, trust| {
            if !crate::providers::process_gone_for_test(pid) || crate::providers::has_spare_for_test(&spare_at_switch) {
                return Err("The pooled spare must exit before switching branches.".into());
            }
            assert!(crate::checkout_busy::checkout_reserved(&agents, root));
            crate::workspace::git_switch(root, branch, trust)
        }).await;
    crate::providers::quiesce(&spare).await.unwrap();
    assert_eq!(switched.unwrap().current, "next");
}

#[cfg(unix)]
#[test]
fn connect_branch_switch_ends_lingering_agent_before_git_runs() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "remote::methods::git::tests::connect_branch_switch_ends_lingering_agent_before_git_runs_child",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("PANDACODE_CONNECT_SWITCH_LINGERING_CHILD", "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "connect switch lingering test failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "started by connect_branch_switch_ends_lingering_agent_before_git_runs in its own process"]
async fn connect_branch_switch_ends_lingering_agent_before_git_runs_child() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("PANDACODE_CONNECT_SWITCH_LINGERING_CHILD").is_none() {
        return;
    }
    let task = MovingTask::new();
    fixture_git(&task.main, &["branch", "next"]);
    let settings_dir = std::env::temp_dir().join(format!(
        "pandacode-connect-switch-linger-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&settings_dir).unwrap();
    let pid_file = settings_dir.join("agent.pid");
    let exe = settings_dir.join("fake-antigravity");
    const SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$$" > '__PID_FILE__'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s","configOptions":[{"id":"mode","category":"mode","type":"select","currentValue":"default","options":[{"value":"default"}]}]}}'
read -r a
printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
while read -r a; do case "$a" in *session/close*) break;; esac; done
printf '%s\n' '{"jsonrpc":"2.0","id":9,"result":{}}'
exit 0
"#;
    let script = SCRIPT.replace("__PID_FILE__", pid_file.to_str().unwrap());
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = json!({ "executablePaths": { "antigravity": exe } });
    std::fs::write(settings_dir.join("provider-settings.json"), settings.to_string()).unwrap();
    crate::provider_settings::setup(&settings_dir).unwrap();

    let linger_id = format!("connect-switch-linger-{}", uuid::Uuid::new_v4().simple());
    let mut cfg = crate::providers::tests::config("antigravity");
    cfg.session_id = linger_id.clone();
    cfg.cwd = task.main.clone();
    let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
    let sink: crate::providers::Sink = Arc::new(move |_| {
        let _ = &input;
    });
    crate::providers::run(cfg, sink, receiver).await.unwrap();

    let pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        !crate::providers::process_gone_for_test(pid),
        "the lingering agent must still be running before switch"
    );

    let agents = task.state.agents.clone();
    let switched = SwitchBranch { session_id: task.session_id.clone(), branch: "next".into() }
        .switch(&task.state, Trust::phone(false), move |root, branch, trust| {
            if !crate::providers::process_gone_for_test(pid) {
                return Err("The lingering agent must exit before switching branches.".into());
            }
            assert!(crate::checkout_busy::checkout_reserved(&agents, root));
            crate::workspace::git_switch(root, branch, trust)
        })
        .await;
    crate::providers::end_lingering(&linger_id).await;
    let _ = std::fs::remove_dir_all(&settings_dir);
    assert_eq!(switched.unwrap().current, "next");
}

#[test]
fn worktree_create_moves_an_unstarted_task_and_branches_off_a_started_one() {
    let root = repo();
    let store = Arc::new(StdMutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap()));
    let (fresh, started) = {
        let store = store.lock().unwrap();
        let project = store.add_project(&root).unwrap();
        let fresh = store.create_session(&project.id, "codex", "m", "full").unwrap();
        let started = store.create_session(&project.id, "claude", "m2", "full").unwrap();
        store.message(&started.id, "user", "Already talking").unwrap();
        (fresh, started)
    };
    let (moved, same) = create_task_worktree(&store, &fresh.id, &root, "fresh-one", Trust::phone(false)).unwrap();
    assert!(same);
    assert_eq!(moved.id, fresh.id);
    assert_eq!(moved.worktree_branch.as_deref(), Some("pandacode/fresh-one"));
    assert!(Path::new(moved.worktree_path.as_ref().unwrap()).is_dir());
    let again = create_task_worktree(&store, &fresh.id, &root, "fresh-two", Trust::phone(false)).unwrap_err();
    assert!(again.contains("already has a worktree"), "{again}");

    let (created, same) = create_task_worktree(&store, &started.id, &root, "started-one", Trust::Desktop).unwrap();
    assert!(!same);
    assert_ne!(created.id, started.id);
    assert_eq!(created.provider, "claude");
    assert_eq!(created.worktree_branch.as_deref(), Some("pandacode/started-one"));
    assert!(store.lock().unwrap().session(&started.id).unwrap().worktree_path.is_none(), "the source keeps the main checkout");

    let taken = create_task_worktree(&store, &started.id, &root, "started-one", Trust::Desktop).unwrap_err();
    assert!(taken.contains("already exists"), "{taken}");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn worktree_create_applies_the_default_team_only_with_the_switch() {
    let root = repo();
    let store = Arc::new(StdMutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap()));
    let (off, on) = {
        let store = store.lock().unwrap();
        let project = store.add_project(&root).unwrap();
        let library = json!({"enabled": true, "lastSetup": {"architect": {"provider": "codex", "model": "default", "reasoningEffort": null}, "config": {"auto": true, "workers": [], "catalog": [{"id": "a", "name": "A", "provider": "codex", "model": "default", "reasoningEffort": null}], "maxParallel": 0, "maxRounds": 8, "maxAssignments": 24, "workspace": "shared", "summaryLimit": 3072}}, "activeProfileId": null, "profiles": []});
        store.db.execute("INSERT OR REPLACE INTO architect_library(id,content) VALUES(1,?1)", [library.to_string()]).unwrap();
        let off = store.create_session(&project.id, "codex", "default", "full").unwrap();
        let on = store.create_session(&project.id, "codex", "default", "full").unwrap();
        for task in [&off, &on] {
            store.message(&task.id, "user", "Already talking").unwrap();
        }
        (off, on)
    };
    let leads_team = |sid: &str| -> bool { store.lock().unwrap().db.query_row("SELECT EXISTS(SELECT 1 FROM architect_teams WHERE session_id=?1)", [sid], |r| r.get(0)).unwrap() };
    let (created, _) = create_task_worktree(&store, &off.id, &root, "switch-off", Trust::phone(false)).unwrap();
    assert!(!leads_team(&created.id), "no default team without full access for remote tasks");
    let (created, _) = create_task_worktree(&store, &on.id, &root, "switch-on", Trust::phone(true)).unwrap();
    assert!(leads_team(&created.id), "the default team with the switch");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn worktree_create_with_the_switch_off_refuses_a_repository_that_runs_programs() {
    let root = repo();
    assert!(Command::new("git").args(["config", "filter.x.smudge", "touch /tmp/never"]).current_dir(&root).output().unwrap().status.success());
    let store = Arc::new(StdMutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap()));
    let task = {
        let store = store.lock().unwrap();
        let project = store.add_project(&root).unwrap();
        store.create_session(&project.id, "codex", "m", "full").unwrap()
    };
    let refused = create_task_worktree(&store, &task.id, &root, "filtered", Trust::phone(false)).unwrap_err();
    assert!(refused.contains("Full access"), "{refused}");
    assert!(store.lock().unwrap().session(&task.id).unwrap().worktree_path.is_none());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// `git.stage {all}` refuses the whole call when it would stage a hard link, naming it;
/// unstaging everything is unaffected.
#[cfg(unix)]
#[test]
fn stage_all_refuses_a_hard_linked_file_by_name() {
    let root = discard_repo();
    let secret = root.parent().unwrap().join("id_rsa");
    std::fs::write(&secret, "key").unwrap();
    std::fs::hard_link(&secret, root.join("notes.txt")).unwrap();
    let paths = all_paths(status_for(&root, Trust::phone(false)).unwrap().files, false);
    assert!(paths.contains(&"notes.txt".to_string()) && paths.contains(&"new.txt".to_string()), "{paths:?}");
    assert_eq!(refuse_linked_in_all(&root, &paths).unwrap_err(), crate::workspace::hard_link_refused_named("notes.txt", "stage"));
    assert!(refuse_linked_in_all(&root, &["new.txt".into(), "tracked.txt".into()]).is_ok());
    // Before anything is staged.
    assert_eq!(stage_all_in(&root, false, Trust::phone(false)).unwrap_err(), crate::workspace::hard_link_refused_named("notes.txt", "stage"));
    assert!(status_for(&root, Trust::Desktop).unwrap().files.iter().all(|file| file.index == " " || file.index == "?"), "nothing staged");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// An untracked nested repository (`sub/`) and a changed submodule pointer are skipped and
/// counted, not a refusal of the whole `git.stage {all}`.
#[test]
fn stage_all_skips_folder_and_gitlink_rows() {
    let root = discard_repo();
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&root).output().unwrap().status.success(), "{args:?}");
    // A gitlink in HEAD whose checkout now points elsewhere.
    let inner = root.join("module");
    std::fs::create_dir_all(&inner).unwrap();
    let inner_git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&inner).output().unwrap().status.success(), "{args:?}");
    inner_git(&["init", "-q"]);
    inner_git(&["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false", "commit", "-q", "--allow-empty", "-m", "one"]);
    git(&["add", "module"]);
    git(&["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "-q", "-m", "Module"]);
    inner_git(&["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false", "commit", "-q", "--allow-empty", "-m", "two"]);
    // An untracked nested repository.
    let nested = root.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&nested).output().unwrap().status.success());
    std::fs::write(nested.join("x.txt"), "x").unwrap();
    let listed = all_paths(status_for(&root, Trust::Desktop).unwrap().files, false);
    assert!(listed.contains(&"nested/".to_string()) && listed.contains(&"module".to_string()), "{listed:?}");
    assert_eq!(stage_all_in(&root, false, Trust::Desktop).unwrap(), (2, 2));
    let staged: Vec<String> = status_for(&root, Trust::Desktop).unwrap().files.into_iter().filter(|file| file.index != " " && file.index != "?").map(|file| file.path).collect();
    assert_eq!(staged, ["new.txt", "tracked.txt"]);
    assert_eq!(stage_all_in(&root, true, Trust::Desktop).unwrap(), (2, 0));
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// Discard all (`skipFolders`) leaves a nested repository's row alone; naming it alone is refused.
#[test]
fn discard_batch_skips_folder_rows_only_when_asked() {
    let root = discard_repo();
    std::fs::create_dir_all(root.join("nested")).unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(root.join("nested")).output().unwrap().status.success());
    let batch = || vec!["nested/".to_string(), "tracked.txt".to_string(), "new.txt".to_string()];
    assert!(discard_batch_in(&root, batch(), false, Trust::phone(false)).is_err(), "a named folder is refused");
    assert_eq!(discard_batch_in(&root, batch(), true, Trust::phone(false)).unwrap(), (2, 1));
    assert!(root.join("nested/.git").exists() && !root.join("new.txt").exists());
    assert_eq!(discard_batch_in(&root, vec!["nested/".into()], true, Trust::phone(false)).unwrap(), (0, 1));
    let parsed = parse_discard(&json!({"sessionId": "s", "paths": ["a"], "skipFolders": true})).unwrap();
    assert!(format!("{parsed:?}").contains("skip_folders: true"));
    assert!(parse_discard(&json!({"sessionId": "s", "paths": ["a"], "skipFolders": "yes"})).is_err());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

/// More than 5,000 long-named files stage and unstage in chunks, never one command line.
#[test]
fn stage_all_moves_many_long_paths_in_chunks() {
    let root = discard_repo();
    let folder = root.join("a".repeat(120));
    std::fs::create_dir_all(&folder).unwrap();
    for index in 0..5_200 {
        std::fs::write(folder.join(format!("{}-{index:05}.txt", "b".repeat(100))), "x").unwrap();
    }
    assert_eq!(stage_all_in(&root, false, Trust::phone(false)).unwrap(), (5_202, 0));
    assert!(status_for(&root, Trust::Desktop).is_err(), "too many rows for a list");
    assert_eq!(stage_all_in(&root, true, Trust::phone(false)).unwrap(), (5_202, 0));
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[cfg(unix)]
#[test]
fn turn_diffs_of_hard_linked_files_are_refused() {
    let dir = std::env::temp_dir().join(format!("pandacode-turn-link-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(dir.join("repo")).unwrap();
    std::fs::write(dir.join("id_rsa"), "key").unwrap();
    std::fs::hard_link(dir.join("id_rsa"), dir.join("repo/notes.txt")).unwrap();
    std::fs::write(dir.join("repo/plain.txt"), "x").unwrap();
    let root = dir.join("repo");
    assert_eq!(allow_unlinked(&root, &[Some("notes.txt")]).unwrap_err(), super::super::files::HARD_LINK_REFUSED);
    assert!(allow_unlinked(&root, &[Some("plain.txt"), Some("notes.txt")]).is_err(), "a rename's old path too");
    assert!(allow_unlinked(&root, &[Some("plain.txt"), None, Some("gone.txt")]).is_ok());
    let source = include_str!("git.rs").replace("\r\n", "\n");
    let body = &source[source.find("impl Run for TurnDiff").unwrap()..];
    assert!(body[..body.find("\n}\n").unwrap()].contains("allow_unlinked(root, &[Some(&detail.path), detail.old_path.as_deref()])?"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_staged_rename_carries_its_source() {
    let mut renamed = file("new.txt", "R", " ");
    renamed.orig_path = Some("old.txt".into());
    let (staged, _, _) = classify(vec![renamed, file("a", "M", " ")]);
    assert_eq!(staged, vec![json!({"path": "new.txt", "status": "R", "origPath": "old.txt"}), json!({"path": "a", "status": "M"})]);
}

#[test]
fn discard_takes_safe_paths_only() {
    assert!(parse("git.discard", json!({"sessionId": "s", "paths": ["src/a.rs", "b.md"]})).is_ok());
    for bad in [json!({"sessionId": "s"}), json!({"sessionId": "s", "paths": []}), json!({"sessionId": "s", "paths": ["../etc/passwd"]}), json!({"sessionId": "s", "paths": ["/abs"]}), json!({"sessionId": "s", "paths": [".git/config"]}), json!({"sessionId": "s", "paths": ["a/../../b"]}), json!({"sessionId": "s", "paths": [3]}), json!({"sessionId": "s", "all": true})] {
        assert!(parse("git.discard", bad.clone()).is_err(), "{bad}");
    }
    let many: Vec<String> = (0..=MAX_STAGE_PATHS).map(|i| format!("f{i}")).collect();
    assert!(parse("git.discard", json!({"sessionId": "s", "paths": many})).is_err());
    assert_eq!(super::super::lane_for("git.discard"), None, "the ordered lane, like git.stage");
}

/// A real checkout: `tracked.txt` committed then edited, `new.txt` untracked.
fn discard_repo() -> PathBuf {
    let root = repo();
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&root).output().unwrap().status.success(), "{args:?}");
    std::fs::write(root.join("tracked.txt"), "one\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "commit", "-m", "Tracked"]);
    std::fs::write(root.join("tracked.txt"), "two\n").unwrap();
    std::fs::write(root.join("new.txt"), "new\n").unwrap();
    root
}

#[test]
fn discard_restores_tracked_files_and_removes_named_untracked_ones() {
    let root = discard_repo();
    assert_eq!(discard_in(&root, vec!["tracked.txt".into()], Trust::phone(false)).unwrap(), 1);
    assert_eq!(std::fs::read_to_string(root.join("tracked.txt")).unwrap(), "one\n");
    assert!(root.join("new.txt").exists(), "an untracked file stays unless it is named");
    discard_in(&root, vec!["new.txt".into()], Trust::phone(false)).unwrap();
    assert!(!root.join("new.txt").exists());
    // A retry is a no-op.
    assert_eq!(discard_in(&root, vec!["new.txt".into(), "tracked.txt".into()], Trust::phone(false)).unwrap(), 1);
    assert!(status_for(&root, Trust::Desktop).unwrap().files.is_empty());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn discard_refuses_a_path_outside_the_checkout() {
    let root = discard_repo();
    let outside = root.parent().unwrap().join("outside.txt");
    std::fs::write(&outside, "private").unwrap();
    assert!(parse("git.discard", json!({"sessionId": "s", "paths": ["../outside.txt"]})).is_err());
    assert!(discard_in(&root, vec!["../outside.txt".into()], Trust::phone(true)).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.parent().unwrap(), root.join("escape")).unwrap();
        assert!(discard_in(&root, vec!["escape/outside.txt".into()], Trust::phone(true)).is_err());
    }
    assert!(outside.exists());
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn discard_with_the_switch_off_refuses_a_checkout_whose_config_runs_programs() {
    let root = discard_repo();
    let marker = root.parent().unwrap().join("smudge-ran");
    std::fs::write(root.join(".gitattributes"), "*.txt filter=x\n").unwrap();
    assert!(Command::new("git").args(["config", "filter.x.smudge", &format!("touch '{}'; cat", marker.display())]).current_dir(&root).output().unwrap().status.success());
    let refused = discard_in(&root, vec!["tracked.txt".into()], Trust::phone(false)).unwrap_err();
    assert!(refused.contains("filter.x.smudge") && refused.contains("discard changes"), "{refused}");
    assert!(!marker.exists(), "no filter ran");
    assert_eq!(std::fs::read_to_string(root.join("tracked.txt")).unwrap(), "two\n");
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}


/// A background exit registered for `session_id` that finishes after `after`, as a clean run's
/// reaper does once the CLI has flushed (the run itself has already returned).
fn exit_finishing_after(session_id: &str, after: Duration) -> tokio::task::JoinHandle<()> {
    let hold = crate::providers::hold_exit_for_test(session_id);
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        drop(hold);
    })
}

fn start_live_run(state: &crate::AppState, session_id: &str) {
    let (input, _receiver) = crate::unbounded_channel();
    let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.agents.lock().unwrap().insert(session_id.to_owned(), crate::RunningAgent::new(input, stopped));
}

const EXIT_DELAY: Duration = Duration::from_millis(150);

/// The refusal of a call that must answer without waiting for anything.
async fn refused_at_once<T: std::fmt::Debug>(call: impl Future<Output = Result<T>>) -> String {
    tokio::time::timeout(Duration::from_secs(1), call).await.expect("refuses without waiting").unwrap_err()
}
