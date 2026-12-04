use super::claude_policy::*;
use crate::claude_roots::*;
use super::*;

#[path = "policy_tests.rs"]
mod policy_tests;
#[path = "host_tests/settings_read_rules.rs"]
mod settings_read_rules;
#[path = "host_tests/worktree_read_rules.rs"]
mod worktree_read_rules;
#[path = "host_tests/edit_approval.rs"]
mod edit_approval;
#[path = "host_tests/native_writes.rs"]
mod native_writes;

fn assert_reported_path_spelling(begin_path: &str, complete_path: &str) {
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("src/ours.txt", "before batch\n");
    let mut tracker = Tracker::start(f.root.clone(), f.cache.clone());
    let begun = tracker
        .report(json!({"action":"begin","paths":[begin_path]}))
        .unwrap();
    f.write("src/ours.txt", "before batch\nour edit\n");
    tracker
        .report(json!({"action":"complete","captureId":begun["captureId"],"paths":[complete_path]}))
        .unwrap();
    let captured = tracker.finish().unwrap();
    assert_eq!(captured.summary.files.len(), 1);
    assert_eq!(captured.summary.files[0].path, "src/ours.txt");
    assert_eq!((captured.summary.additions, captured.summary.deletions), (1, 0));
    assert!(!captured.summary.truncated);
    assert!(captured.details[0].patch.contains("+our edit"));
}

#[test]
fn reported_paths_normalize_repeated_separators_at_begin_and_complete() {
    for (begin, complete) in [
        ("src//ours.txt", "src/ours.txt"),
        ("src/ours.txt", "src//ours.txt"),
        ("src//ours.txt", "src//ours.txt"),
    ] {
        assert_reported_path_spelling(begin, complete);
    }
}

#[cfg(windows)]
#[test]
fn reported_windows_paths_normalize_backslashes_at_begin_and_complete() {
    for (begin, complete) in [
        (r"src\ours.txt", "src/ours.txt"),
        ("src/ours.txt", r"src\ours.txt"),
        (r"src\ours.txt", r"src\ours.txt"),
    ] {
        assert_reported_path_spelling(begin, complete);
    }
}

#[tokio::test]
async fn reported_shell_batch_is_scoped_frozen_and_cannot_be_reused_by_another_task() {
    let f = crate::turn_changes::tests::Fixture::new(false);
    f.write("ours.txt", "dirty before batch\n");
    let tracker = Arc::new(Mutex::new(Tracker::start(f.root.clone(), f.cache.clone())));
    let stopped = Arc::new(AtomicBool::new(false));
    let host = with_host(None, Some(tracker.clone()), stopped.clone());
    let begun = (host.handler)(TOOL.into(), json!({"action":"begin","paths":["ours.txt"]}))
        .await
        .unwrap();
    // A native edit within an acknowledged batch must not replace its
    // earlier baseline, even if the notification arrives after the write.
    f.write("ours.txt", "dirty before batch\nour script edit\n");
    let native = ToolActivity {
        id: "native".into(),
        name: "Write".into(),
        status: "running".into(),
        input: String::new(),
        output: String::new(),
        write_paths: Some(vec!["ours.txt".into()]),
    };
    tracker.lock().unwrap().observe_tool("native", &native);
    tracker.lock().unwrap().observe_tool(
        "native",
        &ToolActivity {
            status: "completed".into(),
            ..native
        },
    );
    f.write("external.txt", "someone else\n");
    let other = with_host(
        None,
        Some(Arc::new(Mutex::new(Tracker::start(
            f.root.clone(),
            f.cache.clone(),
        )))),
        stopped.clone(),
    );
    let completed =
        json!({"action":"complete","captureId":begun["captureId"],"paths":["ours.txt"]});
    assert!((other.handler)(TOOL.into(), completed.clone())
        .await
        .is_err());
    assert!((host.handler)(
        TOOL.into(),
        json!({"action":"complete","captureId":begun["captureId"],"paths":["external.txt"]})
    )
    .await
    .is_err());
    (host.handler)(TOOL.into(), completed.clone())
        .await
        .unwrap();
    assert!((host.handler)(TOOL.into(), completed).await.is_err());
    f.write("ours.txt", "later editor change\n");
    let captured = tracker.lock().unwrap().finish().unwrap();
    assert_eq!(captured.summary.files.len(), 1);
    assert_eq!(captured.summary.files[0].path, "ours.txt");
    assert_eq!(
        (captured.summary.additions, captured.summary.deletions),
        (1, 0)
    );
    assert!(captured.details[0].patch.contains("+our script edit"));
    assert!(!captured.details[0].patch.contains("later editor change"));
}

#[tokio::test]
async fn report_tool_rejects_traversal_and_stopped_tasks_and_preserves_base_tools() {
    let f = crate::turn_changes::tests::Fixture::new(false);
    let tracker = Arc::new(Mutex::new(Tracker::start(f.root.clone(), f.cache.clone())));
    let stopped = Arc::new(AtomicBool::new(false));
    let base = ToolHost {
        tools: vec![],
        approval_tools: ["other".into()].into(),
        handler: Arc::new(|name, args| {
            Box::pin(async move { Ok(json!({"name":name,"args":args})) })
        }),
    };
    let host = with_host(Some(base), Some(tracker), stopped.clone());
    assert!(host.approval_tools.contains("other"));
    assert_eq!(
        (host.handler)("other".into(), json!({"hello":true}))
            .await
            .unwrap()["args"]["hello"],
        true
    );
    for path in ["../outside", "src/../outside", ".git/config", ".GIT/config", "src//.git/config", "/tmp/absolute"] {
        assert!(
            (host.handler)(TOOL.into(), json!({"action":"begin","paths":[path]}))
                .await
                .is_err()
        );
    }
    stopped.store(true, Ordering::SeqCst);
    assert!(
        (host.handler)(TOOL.into(), json!({"action":"begin","paths":["file.txt"]}))
            .await
            .is_err()
    );
}

// Read-restriction tests use injected launch inputs, never the machine's own settings.
fn read_launch(args: &[&str], env: &[(&str, &str)]) -> crate::connections::Launch {
    crate::connections::Launch {
        executable: None,
        args: args.iter().map(|arg| (*arg).into()).collect(),
        env: env.iter().map(|(key, value)| ((*key).into(), (*value).into())).collect(),
        secrets: vec![],
    }
}

fn restricts_reads(settings: &Settings, provider: &str, connection: Option<crate::connections::Launch>) -> bool {
    let provider_env = vec![("CLAUDE_CONFIG_DIR".to_owned(), settings.base.join("config").display().to_string())];
    restricts_reads_over(settings, provider, provider_env, connection)
}

// The real merge: the saved provider environment first, then the connection's. PandaCode's
// own CLAUDE_CONFIG_DIR (set in every agent session) is injected as absent.
fn restricts_reads_over(settings: &Settings, provider: &str, provider_env: Vec<(String, String)>,
    connection: Option<crate::connections::Launch>) -> bool {
    let cwd = settings.base.join("project");
    claude_restricts_reads_with(provider, &cwd, || [Ok(connection)], || false,
        |env| launch_config_dir_with(provider_env.clone(), env, None, &cwd))
}

fn linked_checkout(settings: &Settings, bare: bool, relative: bool) -> (PathBuf, PathBuf, PathBuf) {
    let main = settings.base.join("main");
    let common = if bare { settings.base.join("repo.git") } else { main.join(".git") };
    let gitdir = common.join("worktrees/wt");
    let worktree = settings.base.join("wt");
    std::fs::create_dir_all(&gitdir).unwrap();
    std::fs::write(common.join("config"), format!("[core]\n bare = {bare}\n")).unwrap();
    std::fs::create_dir_all(main.join(".claude")).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    let pointer = if relative {
        if bare { "../repo.git/worktrees/wt".into() } else { "../main/.git/worktrees/wt".into() }
    } else { gitdir.to_str().unwrap().to_owned() };
    std::fs::write(worktree.join(".git"), format!("gitdir: {pointer}\n")).unwrap();
    (main, worktree, gitdir)
}

fn nonstandard_linked_checkout(settings: &Settings) -> (PathBuf, PathBuf, PathBuf) {
    let main = settings.base.join("super/sub");
    let common = settings.base.join("super/.git/modules/sub");
    let gitdir = common.join("worktrees/wt");
    let worktree = settings.base.join("wt");
    std::fs::create_dir_all(main.join(".claude")).unwrap();
    std::fs::create_dir_all(&gitdir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(worktree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    (main, worktree, common)
}

fn linked_reads_restricted(settings: &Settings, worktree: &Path) -> bool {
    claude_restricts_reads_with("claude", worktree, || [Ok(None)], || false,
        |_| Some(settings.base.join("config")))
}

fn dot_git_separate_checkout(settings: &Settings, bare: bool, relative: bool) -> (PathBuf, PathBuf, PathBuf) {
    let main = settings.base.join("actual");
    let common = settings.base.join("metadata/.git");
    let gitdir = common.join("worktrees/linked");
    let worktree = settings.base.join("linked");
    std::fs::create_dir_all(&main).unwrap();
    std::fs::create_dir_all(&gitdir).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let value = if relative { "../../actual".to_owned() } else {
        main.to_str().unwrap().replace('\\', "\\\\")
    };
    std::fs::write(common.join("config"), format!("[core]\n bare = {bare}\n worktree = \"{value}\"\n")).unwrap();
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(worktree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    assert!(!common.parent().unwrap().join(".claude").exists());
    (main, worktree, common)
}

fn native(id: &str, status: &str, paths: &[&str]) -> ToolActivity {
    ToolActivity {
        id: id.into(),
        name: "Edit".into(),
        status: status.into(),
        input: String::new(),
        output: String::new(),
        write_paths: Some(paths.iter().map(|p| (*p).into()).collect()),
    }
}

/// A temporary Claude config folder and project; removed on drop.
struct Settings {
    base: std::path::PathBuf,
}
impl Settings {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("pandacode-claude-settings-{}", crate::storage::id()));
        std::fs::create_dir_all(base.join("config")).unwrap();
        std::fs::create_dir_all(base.join("project/.claude")).unwrap();
        Self { base }
    }
    fn user(&self, name: &str, text: impl AsRef<[u8]>) -> &Self {
        std::fs::write(self.base.join("config").join(name), text).unwrap();
        self
    }
    fn project(&self, name: &str, text: impl AsRef<[u8]>) -> &Self {
        std::fs::write(self.base.join("project/.claude").join(name), text).unwrap();
        self
    }
    fn allows(&self) -> bool {
        edit_allow_rules(&self.base.join("config"), &self.base.join("project"))
    }
}
impl Drop for Settings {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// A Windows policy location as `windows_managed_settings_paths` joins it.
fn windows_policy(root: &str, name: &str) -> PathBuf {
    PathBuf::from(root).join("ClaudeCode").join(name)
}
