use super::*;

#[tokio::test]
async fn workspace_tools_refuse_traversal_and_only_edit_unique_matches() {
    use crate::local_models::tools::{workspace_path, Tool};
    use serde_json::json;
    let temp = Temp::new();
    for path in [
        "../escape",
        "/etc/passwd",
        "C:/outside",
        "a/../../file",
        "a\\..\\b",
        "a:stream",
    ] {
        assert!(workspace_path(&temp.0, path, true).is_err(), "{path}");
    }
    execute(
        &temp.0,
        Tool::Write,
        &json!({"path":"file.txt","content":"old old"}),
    )
    .await
    .unwrap();
    let edit = |old: &str| json!({"path":"file.txt","oldText":old,"newText":"new"});
    assert!(execute(&temp.0, Tool::Edit, &edit("old")).await.is_err());
    execute(&temp.0, Tool::Edit, &edit("old old"))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(temp.0.join("file.txt")).unwrap(),
        "new"
    );
}

#[cfg(unix)]
#[test]
fn workspace_tools_refuse_symlink_escape_for_existing_and_new_paths() {
    let workspace = Temp::new();
    let outside = Temp::new();
    std::fs::write(outside.0.join("other"), "outside").unwrap();
    std::os::unix::fs::symlink(&outside.0, workspace.0.join("linked")).unwrap();
    std::os::unix::fs::symlink(outside.0.join("other"), workspace.0.join("file")).unwrap();
    for (path, create) in [
        ("linked/other", false),
        ("linked/new", true),
        ("file", false),
    ] {
        assert!(crate::local_models::tools::workspace_path(&workspace.0, path, create).is_err());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn shell_sandbox_confines_writes_and_reads_to_workspace() {
    use crate::local_models::tools::Tool;
    use serde_json::json;
    let workspace = Temp::new();
    let outside = Temp::new();
    let private = outside.0.join("private");
    std::fs::write(&private, "outside").unwrap();
    execute(
        &workspace.0,
        Tool::Command,
        &json!({"command":"printf local > inside && cat inside"}),
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(workspace.0.join("inside")).unwrap(),
        "local"
    );
    let command = format!("cat '{}' || exit 2", private.display());
    assert!(
        execute(&workspace.0, Tool::Command, &json!({"command":command}))
            .await
            .is_err()
    );
    let command = format!("printf changed > '{}'", private.display());
    assert!(
        execute(&workspace.0, Tool::Command, &json!({"command":command}))
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&private).unwrap(), "outside");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_blocks_git_directory_and_worktree_pointer_writes() {
    let workspace = Temp::new();
    let git = workspace.0.join(".git");
    std::fs::create_dir(&git).unwrap();
    assert!(
        run_command(&workspace.0, &workspace.0, "touch .git/blocked")
            .await
            .is_err()
    );
    assert!(!git.join("blocked").exists());
    run_command(&workspace.0, &workspace.0, "touch allowed.txt")
        .await
        .unwrap();
    assert!(workspace.0.join("allowed.txt").is_file());
    std::fs::rename(&git, workspace.0.join("repo-metadata")).unwrap();
    std::fs::write(&git, "gitdir: repo-metadata\n").unwrap();
    assert!(
        run_command(&workspace.0, &workspace.0, "touch repo-metadata/blocked")
            .await
            .is_err()
    );
    assert!(
        run_command(&workspace.0, &workspace.0, "echo overwrite > .git")
            .await
            .is_err()
    );
    assert!(!workspace.0.join("repo-metadata/blocked").exists());
}

#[tokio::test]
async fn git_metadata_writes_are_blocked_and_hook_files_require_auto_approval() {
    use crate::local_models::tools::Tool;
    let workspace = Temp::new();
    for path in [".git", "nested/.GIT/config", ".Git/hooks/pre-commit"] {
        for tool in [Tool::Write, Tool::Edit] {
            let error = execute(&workspace.0, tool, &serde_json::json!({"path":path}))
                .await
                .unwrap_err();
            assert!(error.contains("Permission denied"), "{error}");
        }
    }
    for path in [
        ".gitattributes",
        "nest/.GITMODULES",
        ".gitconfig",
        ".husky/pre-commit",
        "nest/.GITHOOKS/check",
    ] {
        assert!(requires_approval(&workspace.0, "auto", Tool::Write, path));
        assert!(requires_approval(&workspace.0, "auto", Tool::Edit, path));
    }
    assert!(!requires_approval(
        &workspace.0,
        "auto",
        Tool::Edit,
        "src/file"
    ));
}

#[test]
fn custom_git_hooks_directory_requires_auto_approval() {
    use crate::local_models::tools::Tool;
    let workspace = Temp::new();
    for args in [
        &["init", "-q"][..],
        &["config", "--local", "core.hooksPath", "custom-hooks"],
    ] {
        assert!(std::process::Command::new("git")
            .current_dir(&workspace.0)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    assert!(requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "custom-hooks/pre-commit"
    ));
    assert!(requires_approval(
        &workspace.0,
        "auto",
        Tool::Edit,
        "custom-hooks/pre-commit"
    ));
    assert!(!requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "custom-hooks-other/pre-commit"
    ));
}

#[cfg(windows)]
#[tokio::test]
async fn windows_file_tools_reject_hard_links_before_read_or_write() {
    use crate::local_models::tools::Tool;
    let root = Temp::new();
    let original = root.0.join("original");
    std::fs::write(&original, "original").unwrap();
    std::fs::hard_link(&original, root.0.join("alias")).unwrap();
    for tool in [Tool::Read, Tool::Write, Tool::Edit] {
        let args = serde_json::json!({"path":"alias","oldText":"original","newText":"updated","content":"updated"});
        let result = execute(&root.0, tool, &args).await;
        assert!(result.unwrap_err().contains("hard link"));
    }
    assert_eq!(std::fs::read_to_string(original).unwrap(), "original");
}

#[test]
fn shell_approval_validates_and_preserves_the_entire_command_and_resolved_cwd() {
    let workspace = Temp::new();
    std::fs::create_dir(workspace.0.join("sub")).unwrap();
    let command = format!("{}\nprintf done", "x".repeat(8180));
    assert_eq!(command.len(), 8192);
    let args = serde_json::json!({"command":command,"cwd":"./sub"});
    let (cwd, script) = crate::local_models::tools::prepare_command(&workspace.0, &args).unwrap();
    let (text, payload) = crate::local_models::runner::command_approval(&cwd, script);
    assert_eq!(payload["action"], command);
    assert_eq!(payload["cwd"], workspace.0.join("sub").to_str().unwrap());
    assert!(text.contains(&command) && text.contains(&format!("cwd: {}", cwd.display())));
    let oversized = serde_json::json!({"command":format!("{command}x")});
    assert!(crate::local_models::tools::prepare_command(&workspace.0, &oversized).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn mlx_cleanup_unlinks_nested_symlinks_and_rejects_linked_ancestors() {
    let dir = Temp::new();
    let models = dir.0.join("mlx-models");
    let stage = models.join(".downloads/model");
    let outside = dir.0.join("outside");
    std::fs::create_dir_all(&stage).unwrap();
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep"), "keep").unwrap();
    std::os::unix::fs::symlink(&outside, stage.join("linked")).unwrap();
    assert_eq!(
        crate::local_models::installer::cleanup_mlx(&models, &stage, None).await,
        None
    );
    assert!(!stage.exists());
    assert!(outside.join("keep").is_file());
    std::fs::create_dir(outside.join("model")).unwrap();
    std::os::unix::fs::symlink(&outside, models.join("alias")).unwrap();
    assert!(matches!(
        crate::local_models::installer::cleanup_mlx(&models, &models.join("alias/model"), None).await,
        Some(Err(_))
    ));
    assert!(outside.join("model").is_dir());
}

#[tokio::test]
async fn nested_and_separate_git_metadata_is_protected_and_nested_hooks_require_approval() {
    use crate::local_models::tools::Tool;
    use serde_json::json;
    let workspace = Temp::new();
    let nested = workspace.0.join("nested");
    std::fs::create_dir(&nested).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "--local", "core.hooksPath", "custom-hooks"],
    ] {
        assert!(std::process::Command::new("git")
            .current_dir(&nested)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let separate = workspace.0.join("repo-metadata");
    std::fs::create_dir_all(separate.join("objects")).unwrap();
    std::fs::create_dir_all(separate.join("refs")).unwrap();
    std::fs::write(separate.join("HEAD"), "ref: refs/heads/main").unwrap();
    std::fs::write(
        separate.join("config"),
        "[core]\nrepositoryformatversion = 0\n",
    )
    .unwrap();
    for path in ["nested/.git/config", "repo-metadata/config"] {
        for tool in [Tool::Write, Tool::Edit] {
            let result = execute(
                &workspace.0,
                tool,
                &json!({"path":path,"content":"blocked","oldText":"[core]","newText":"blocked"}),
            )
            .await;
            assert!(result.unwrap_err().contains("Permission denied"), "{path}");
        }
    }
    assert!(requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "nested/custom-hooks/pre-commit"
    ));
    assert!(!requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "nested/custom-hooks-other/pre-commit"
    ));
}

#[test]
fn separate_git_dir_hooks_require_auto_approval_and_unreadable_git_dir_fails_closed() {
    use crate::local_models::tools::Tool;
    let workspace = Temp::new();
    let external = Temp::new();
    let git_dir = external.0.join("metadata");
    assert!(std::process::Command::new("git")
        .current_dir(&workspace.0)
        .args(["init", "-q", "--separate-git-dir"])
        .arg(&git_dir)
        .status()
        .unwrap()
        .success());
    assert!(std::process::Command::new("git")
        .current_dir(&workspace.0)
        .args(["config", "--local", "core.hooksPath", "custom-hooks"])
        .status()
        .unwrap()
        .success());
    assert!(requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "custom-hooks/pre-commit"
    ));
    assert!(!requires_approval(
        &workspace.0,
        "auto",
        Tool::Write,
        "src/main.rs"
    ));
    std::fs::remove_dir_all(git_dir).unwrap();
    assert!(requires_approval(
        &workspace.0,
        "auto",
        Tool::Edit,
        "scripts/pre-commit"
    ));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn workspace_shell_refuses_hard_linked_private_credentials() {
    let workspace = Temp::new();
    let private = Temp::new();
    let secret = private.0.join("secrets.json");
    std::fs::write(&secret, "fixture").unwrap();
    std::fs::hard_link(secret, workspace.0.join("alias")).unwrap();
    let error = crate::local_models::tools::run_command(&workspace.0, &private.0, &workspace.0, "true", &[])
        .await
        .unwrap_err();
    assert!(error.contains("hard link"), "{error}");
}

#[tokio::test]
async fn disabling_host_at_full_mode_write_dispatch_aborts_the_write() {
    use crate::providers::Sink;
    use std::{
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        time::Duration,
    };

    let (dir, state, listener, host) = runner_fixture(LocalRuntime::Openai, Some(8192)).await;
    let config = run_config(&dir, model_key(&host.id, "fixture"));
    let (_keep_open, input) = tokio::sync::mpsc::unbounded_channel();
    let reached_write = Arc::new(AtomicBool::new(false));
    let sink: Sink = Arc::new({
        let state = state.clone();
        let reached_write = reached_write.clone();
        move |event| {
            if event
                .tool
                .is_some_and(|tool| tool.name == "Write" && tool.status == "running")
            {
                reached_write.store(true, Ordering::SeqCst);
                mutate_turn_host(&state, &host, true);
            }
        }
    });
    let server = async {
        let (mut socket, path, _) = mock_request(&listener).await;
        assert_eq!(path, "/v1/chat/completions");
        mock_reply(&mut socket, "200 OK", concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"write\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\":\\\"unexpected.txt\\\",\\\"content\\\":\\\"do not write\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        )).await;
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            crate::local_models::runner::run(config, sink, input, vec![], state.clone(), None),
            server
        )
    })
    .await
    .unwrap();
    assert!(reached_write.load(Ordering::SeqCst));
    assert!(result
        .unwrap_err()
        .contains("Host settings changed or host was disabled"));
    assert!(!dir.0.join("unexpected.txt").exists());
    assert!(crate::local_models::lock(&state.active_turns).is_empty());
}

#[cfg(windows)]
#[tokio::test]
async fn windows_directory_listing_rejects_reparse_targets_and_hides_reparse_entries() {
    use crate::local_models::tools::Tool;
    use serde_json::json;

    let workspace = Temp::new();
    let outside = Temp::new();
    std::fs::write(workspace.0.join("visible.txt"), "fixture").unwrap();
    std::fs::write(outside.0.join("outside.txt"), "fixture").unwrap();
    // Junction creation does not require the symlink privilege.
    assert!(std::process::Command::new("cmd.exe")
        .current_dir(&workspace.0)
        .args(["/C", "mklink", "/J", "junction"])
        .arg(&outside.0)
        .status()
        .unwrap()
        .success());
    let output = execute(&workspace.0, Tool::List, &json!({"path":"."}))
        .await
        .unwrap();
    assert!(output.contains("visible.txt"));
    assert!(!output.contains("junction"));
    assert!(
        execute(&workspace.0, Tool::List, &json!({"path":"junction"}))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn full_mode_writes_cannot_change_hooks_or_included_git_configuration() {
    use crate::local_models::tools::Tool;
    let root = Temp::new();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git").current_dir(&root.0)
            .args(args).output().unwrap();
        assert!(status.status.success(), "{:?}", status.stderr);
    };
    git(&["init", "-q"]);
    git(&["config", "--local", "core.hooksPath", ".husky/_"]);
    git(&["config", "--local", "include.path", "../workspace.cfg"]);
    git(&["config", "--local", "includeIf.onbranch:unused.path", "../conditional.cfg"]);
    for hint in [".husky/_/hook", ".husky/pre-commit", ".githooks/check", ".gitattributes",
        ".gitmodules", "workspace.cfg", "conditional.cfg"] {
        let path = root.0.join(hint);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        for tool in [Tool::Write, Tool::Edit] {
            assert!(!requires_approval(&root.0, "full", tool, hint));
            let args = serde_json::json!({"path":hint, "content":"change", "oldText":"old", "newText":"change"});
            assert!(execute(&root.0, tool, &args).await.unwrap_err().contains("Permission denied"), "{hint}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
        }
    }
    git(&["config", "--local", "core.hooksPath", "custom-hooks"]);
    std::fs::create_dir(root.0.join("custom-hooks")).unwrap();
    let args = serde_json::json!({"path":"custom-hooks/pre-commit","content":"change"});
    assert!(execute(&root.0, Tool::Write, &args).await.unwrap_err().contains("Permission denied"));
}
