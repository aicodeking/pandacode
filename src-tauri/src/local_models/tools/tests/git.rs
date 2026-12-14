use super::*;

#[test]
fn auto_requires_approval_for_missing_or_empty_overridden_git_config() {
    let temp = Temp::new();
    let app_data = temp.0.join("app-data");
    for (variable, path) in [
        ("GIT_CONFIG_GLOBAL", "custom-global.cfg"),
        ("GIT_CONFIG_SYSTEM", "custom-system.cfg"),
    ] {
        let override_path = temp.0.join(path);
        let env = |name: &str| match name {
            "GIT_CONFIG_NOSYSTEM" => Some("0".into()),
            name if name == variable => Some(override_path.clone().into_os_string()),
            _ => None,
        };
        assert!(!override_path.exists());
        assert!(requires_approval_with_git_env(&temp.0, &app_data, "auto", Tool::Write, path, env));
        fs::write(&override_path, "").unwrap();
        assert!(requires_approval_with_git_env(&temp.0, &app_data, "auto", Tool::Edit, path, env));
        assert!(!requires_approval_with_git_env(&temp.0, &app_data, "full", Tool::Write, path, env));
    }
}

#[test]
fn missing_git_config_paths_follow_the_existing_parent_case_semantics() {
    assert!(git_suffix_matches(Path::new("Missing/Custom.inc"), Path::new("missing/custom.inc"), true));
    assert!(!git_suffix_matches(Path::new("Missing/Custom.inc"), Path::new("missing/custom.inc"), false));
    assert!(!git_suffix_matches(Path::new("Missing/Custom.inc"), Path::new("Missing"), true));
    #[cfg(any(target_os = "macos", windows))]
    assert!(git_suffix_matches(Path::new("Café.inc"), Path::new("cafe\u{301}.inc"), true));

    let temp = Temp::new();
    let root = &temp.0;
    fs::write(root.join("CaseProbe"), "").unwrap();
    let insensitive = root.join("caseprobe").exists();
    let protects_alternate_case = insensitive || cfg!(not(any(target_os = "macos", windows)));
    let global = root.join("CustomGlobal.inc");
    let get_env = |name: &str| match name {
        "GIT_CONFIG_GLOBAL" => Some(global.clone().into_os_string()),
        "GIT_CONFIG_NOSYSTEM" => Some("true".into()),
        _ => None,
    };
    assert_eq!(
        requires_approval_with_git_env(
            root, &root.join("private"), "auto", Tool::Write, "customglobal.inc", get_env,
        ),
        protects_alternate_case,
    );
    let include = root.join("include.cfg");
    fs::write(&include, "[include]\npath = missing/Custom.inc\n").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    for (name, protected) in [("missing/Custom.inc", true), ("missing/custom.inc", protects_alternate_case)] {
        assert_eq!(
            config_paths_include_target(root, vec![(include.clone(), 0)], &root.join(name), deadline).unwrap(),
            protected,
        );
    }
}

#[test]
fn uncertain_filesystem_matching_protects_prospective_casefolded_and_unicode_paths() {
    assert!(conservative_git_suffix_match(
        Path::new("MISSING/Config.INC"), Path::new("missing/config.inc"),
    ));
    assert!(conservative_git_suffix_match(
        Path::new("missing/Café.inc"), Path::new("missing/cafe\u{301}.inc"),
    ));
    assert!(!conservative_git_suffix_match(
        Path::new("missing/Café.inc"), Path::new("elsewhere/cafe\u{301}.inc"),
    ));
    assert!(!conservative_git_suffix_match(
        Path::new("missing/config.inc"), Path::new("missing/readme.md"),
    ));
}

#[test]
fn auto_respects_hooks_path_from_effective_global_and_system_configs() {
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git").current_dir(&root)
        .args(["init", "-q"]).status().unwrap().success());
    let config = temp.0.join("test-git-config");
    fs::write(&config, "[core]\nhooksPath = custom-hooks\n").unwrap();
    for source in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM"] {
        let env = |name: &str| match name {
            name if name == source => Some(config.clone().into_os_string()),
            "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" => Some("/dev/null".into()),
            "GIT_CONFIG_NOSYSTEM" => Some("false".into()),
            "HOME" | "XDG_CONFIG_HOME" => Some(temp.0.clone().into_os_string()),
            _ => None,
        };
        let requires = |path| requires_approval_with_git_env(
            &root, &temp.0.join("private"), "auto", Tool::Write, path, env,
        );
        assert!(requires("custom-hooks/pre-commit"), "{source}");
        assert!(!requires("plain.txt"), "{source}");
    }
}

#[test]
fn auto_uses_inline_git_config_for_hooks_and_fails_closed_on_malformed_overrides() {
    let dir = Temp::new();
    let root = dir.0.join("workspace");
    fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git").current_dir(&root)
        .args(["init", "-q"]).status().unwrap().success());
    let requires = |path, count: Option<&str>, parameters: Option<&str>| {
        requires_approval_with_git_env(&root, &dir.0.join("private"), "auto", Tool::Write, path, |name| {
            match name {
                "GIT_CONFIG_COUNT" => count.map(Into::into),
                "GIT_CONFIG_PARAMETERS" => parameters.map(Into::into),
                "GIT_CONFIG_KEY_0" => Some("core.hooksPath".into()),
                "GIT_CONFIG_VALUE_0" => Some("custom-hooks".into()),
                "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" => Some("/dev/null".into()),
                "HOME" | "XDG_CONFIG_HOME" => Some(dir.0.clone().into_os_string()),
                _ => None,
            }
        })
    };
    assert!(requires("custom-hooks/pre-commit", Some("1"), None));
    assert!(!requires("plain.txt", Some("1"), None));
    assert!(requires("parameter-hooks/pre-commit", None, Some("'core.hooksPath'='parameter-hooks'")));
    assert!(!requires("plain.txt", None, Some("'core.hooksPath'='parameter-hooks'")));
    assert!(requires("plain.txt", Some("broken"), None));
    assert!(requires("plain.txt", Some("2"), None));
    assert!(requires("plain.txt", None, Some("unterminated '")));
}

#[test]
fn auto_protects_git_hooks_for_both_ambient_and_desktop_config() {
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git").current_dir(&root)
        .args(["init", "-q"]).status().unwrap().success());
    fs::write(root.join(".git/config"), "[core]\n hooksPath = desktop-hooks\n").unwrap();
    let env = |name: &str| match name {
        "GIT_CONFIG_COUNT" => Some("1".into()),
        "GIT_CONFIG_KEY_0" => Some("core.hooksPath".into()),
        "GIT_CONFIG_VALUE_0" => Some("ambient-hooks".into()),
        "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" => Some("/dev/null".into()),
        "HOME" | "XDG_CONFIG_HOME" => Some(temp.0.clone().into_os_string()),
        _ => None,
    };
    let requires = |path| requires_approval_with_git_env(
        &root, &temp.0.join("private"), "auto", Tool::Write, path, env,
    );
    assert!(requires("ambient-hooks/pre-commit"));
    assert!(requires("desktop-hooks/pre-commit"));
    assert!(requires(".git/hooks/pre-commit"));
    assert!(!requires("ordinary.txt"));
}

#[cfg(unix)]
#[test]
fn desktop_git_includes_remain_protected_under_an_ambient_global_override() {
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    let private = temp.0.join("private");
    fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("git").current_dir(&root).args(["init", "-q"]).status().unwrap().success());
    fs::write(temp.0.join(".gitconfig"), "[include]\n path = workspace/desktop.inc\n").unwrap();
    fs::write(root.join("desktop.inc"), "[user]\n name = Fixture\n").unwrap();
    fs::hard_link(root.join("desktop.inc"), root.join("ordinary-alias.txt")).unwrap();
    let env = |name: &str| match name {
        "GIT_CONFIG_GLOBAL" | "GIT_CONFIG_SYSTEM" => Some("/dev/null".into()),
        "HOME" | "XDG_CONFIG_HOME" => Some(temp.0.clone().into_os_string()),
        _ => None,
    };
    assert!(requires_approval_with_git_env(&root, &private, "auto", Tool::Write, "desktop.inc", env));
    assert!(!requires_approval_with_git_env(&root, &private, "auto", Tool::Write, "unrelated.txt", env));
    let git = GitMetadata::scan(&root, &private).unwrap();
    for bubblewrap in [false, true] {
        let error = workspace_sandbox_preflight_with_git_env(&root, &private, &git, bubblewrap, &env).unwrap_err();
        assert!(error.contains("hard link to protected Git"));
    }
}

#[test]
fn file_reviews_show_the_operation_exact_target_and_proposed_change() {
    let temp = Temp::new();
    let root = temp.0.join("workspace");
    let private = temp.0.join("private");
    fs::create_dir(&root).unwrap();
    let write = json!({"path":"review.txt","content":"new file contents"});
    let change = review_file_change(&root, &private, Tool::Write, &write).unwrap();
    let (_, payload) = change.approval();
    assert_eq!(payload["toolName"], "Create file");
    assert_eq!(payload["path"], root.join("review.txt").to_string_lossy().as_ref());
    assert!(payload["action"].as_str().unwrap().contains("new file contents"));
    fs::write(root.join("review.txt"), "an independent edit").unwrap();
    assert!(change.apply(&root, &private).is_err());
    let change = review_file_change(&root, &private, Tool::Write, &write).unwrap();
    let (prompt, payload) = change.approval();
    assert_eq!(payload["toolName"], "Overwrite file");
    assert!(prompt.contains("-an independent edit\n\\ No newline at end of file\n+new file contents\n\\ No newline at end of file\n"));

    let edit = json!({"path":"review.txt","oldText":"independent","newText":"reviewed"});
    let change = review_file_change(&root, &private, Tool::Edit, &edit).unwrap();
    let (prompt, payload) = change.approval();
    assert_eq!(payload["toolName"], "Edit file");
    assert!(prompt.contains("-an independent edit\n\\ No newline at end of file\n+an reviewed edit\n\\ No newline at end of file\n"));
    assert_eq!(payload["action"], prompt);
    change.apply(&root, &private).unwrap();
    assert_eq!(fs::read_to_string(root.join("review.txt")).unwrap(), "an reviewed edit");

    let too_large = json!({"path":"review.txt","content":"x".repeat(64 * 1024)});
    let error = review_file_change(&root, &private, Tool::Write, &too_large).err().unwrap();
    assert!(error.contains("exceeds the approval review limit"));
}

#[test]
fn git_global_config_protects_workspace_includes() {
    let temp = crate::local_models::tests::Temp::new();
    let workspace = temp.0.join("workspace");
    fs::create_dir(&workspace).unwrap();
    let config = temp.0.join("global");
    let target = workspace.join(".gitconfig");
    fs::write(&target, "[user]\nname = Fixture\n").unwrap();
    fs::write(&config, "[include]\npath = workspace/.gitconfig\n").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut git = config_command(&workspace, &|name| std::env::var_os(name)).unwrap();
    git.env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_CONFIG_NOSYSTEM", "1");
    let origins = config_origins(git, &workspace, deadline).unwrap();
    assert!(config_paths_include_target(
        &workspace,
        origins.into_iter().map(|p| (p, 1)).collect(),
        &target,
        deadline
    )
    .unwrap());
}

#[cfg(unix)]
#[test]
fn git_include_uses_the_lexical_parent_of_a_symlinked_config() {
    let temp = crate::local_models::tests::Temp::new();
    let workspace = temp.0.join("workspace");
    fs::create_dir(&workspace).unwrap();
    let outside = temp.0.join("outside");
    fs::write(&outside, "[include]\npath = target.config\n").unwrap();
    let link = workspace.join("linked.config");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let target = workspace.join("target.config");
    fs::write(&target, "[user]\nname = Fixture\n").unwrap();
    assert!(config_paths_include_target(
        &workspace,
        vec![(link, 0)],
        &target,
        std::time::Instant::now() + Duration::from_secs(2),
    )
    .unwrap());
}

#[test]
fn auto_approval_protects_nested_repo_git_config_includes() {
    let workspace = Temp::new();
    let root = &workspace.0;
    fs::create_dir(root.join(".git")).unwrap();
    fs::create_dir(root.join(".git/objects")).unwrap();
    fs::create_dir(root.join(".git/refs")).unwrap();
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::create_dir(root.join("configs")).unwrap();
    fs::write(
        root.join(".git/config"),
        "[include]\npath = ../configs/custom.gitconfig\n",
    )
    .unwrap();
    fs::write(
        root.join("configs/custom.gitconfig"),
        "[includeIf \"gitdir:./../.git\"]\npath = more.config\n",
    )
    .unwrap();
    fs::write(
        root.join("configs/more.config"),
        "[core]\nignorecase = true\n",
    )
    .unwrap();
    for path in ["configs/custom.gitconfig", "configs/more.config"] {
        for tool in [Tool::Write, Tool::Edit] {
            assert!(requires_approval(
                root,
                &root.join("private"),
                "auto",
                tool,
                path
            ));
        }
    }
    assert!(!requires_approval(
        root,
        &root.join("private"),
        "auto",
        Tool::Write,
        "README.md"
    ));
}

#[tokio::test]
async fn private_app_data_is_excluded_from_workspace_tools() {
    let workspace = Temp::new();
    let root = &workspace.0;
    let private = root.join("panda-data");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("secrets.json"), "fixture-secret-marker").unwrap();
    for (tool, args) in [
        (Tool::Read, json!({"path":"panda-data/secrets.json"})),
        (Tool::List, json!({"path":"panda-data"})),
        (
            Tool::Grep,
            json!({"path":"panda-data", "query":"fixture-secret-marker"}),
        ),
        (
            Tool::Write,
            json!({"path":"panda-data/new", "content":"overwrite"}),
        ),
        (
            Tool::Edit,
            json!({"path":"panda-data/secrets.json", "oldText":"fixture", "newText":"changed"}),
        ),
    ] {
        assert!(execute(root, &private, tool, &args, &[])
            .await
            .unwrap_err()
            .contains("private app data"));
    }
    assert!(
        execute(root, &private, Tool::List, &json!({"path":"."}), &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(execute(
        root,
        &private,
        Tool::Grep,
        &json!({"query":"fixture-secret-marker"}),
        &[]
    )
    .await
    .unwrap()
    .is_empty());
    #[cfg(target_os = "macos")]
    {
        let result = run_command(root, &private, root, "cat panda-data/secrets.json", &[])
            .await
            .unwrap_err();
        assert!(
            result.contains("panda-data/secrets.json: Operation not permitted"),
            "{result}"
        );
        assert!(!result.contains("fixture-secret-marker"), "{result}");
    }
}

#[test]
fn parent_repository_hooks_require_approval_from_a_workspace_subdirectory() {
    let repo = Temp::new();
    let run_git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .current_dir(&repo.0)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    run_git(&["init", "-q"]);
    let workspace = repo.0.join("subdir");
    fs::create_dir_all(workspace.join("custom-hooks")).unwrap();
    run_git(&["config", "core.hooksPath", "subdir/custom-hooks"]);
    assert!(requires_approval(
        &workspace,
        &workspace.join("unused-private-dir"),
        "auto",
        Tool::Write,
        "custom-hooks/pre-commit"
    ));
    assert!(!requires_approval(
        &workspace,
        &workspace.join("unused-private-dir"),
        "auto",
        Tool::Write,
        "main.rs"
    ));
}

#[tokio::test]
async fn url_userinfo_is_redacted_across_shell_and_file_output_cutoffs() {
    let workspace = Temp::new();
    let root = &workspace.0;
    let url = "https://alice:supersecretpass@internal.host/api";
    let sample = |cutoff: usize| format!("{}{url}", "x".repeat(cutoff - 21));
    let output = bounded_output(sample(OUTPUT / 2).as_bytes(), &[])
        .await
        .unwrap();
    assert!(!output.contains("alice:") && !output.contains("super"));
    fs::write(root.join("sample.txt"), sample(OUTPUT)).unwrap();
    let output = execute(
        root,
        &root.join("private"),
        Tool::Read,
        &json!({"path":"sample.txt"}),
        &[],
    )
    .await
    .unwrap();
    assert!(!output.contains("alice:") && !output.contains("super"));
    assert_eq!(
        crate::local_models::hosts::redact_error("Authorization: Bearer xyz sk-fixtureToken", None),
        "Authorization: Bearer [redacted] [redacted]"
    );
}

#[tokio::test]
async fn active_secret_is_redacted_before_shell_and_file_clipping() {
    let secrets = vec!["UNIQUESECRET-CREDENTIAL-SUFFIX".into()];
    let text = |padding: usize| {
        format!(
            "{}{secret} trailing",
            "x".repeat(padding),
            secret = secrets[0]
        )
    };
    let shell = bounded_output(text(OUTPUT / 2 - 6).as_bytes(), &secrets)
        .await
        .unwrap();
    assert!(!shell.contains("UNIQUE") && shell.contains("[red"));

    let workspace = Temp::new();
    let root = &workspace.0;
    for padding in [OUTPUT - 41, EDIT_BYTES - 6] {
        fs::write(root.join("sample.txt"), text(padding)).unwrap();
        let file = execute(
            root,
            &root.join("unused-private-dir"),
            Tool::Read,
            &json!({"path":"sample.txt"}),
            &secrets,
        )
        .await
        .unwrap();
        assert!(!file.contains("UNIQUE"));
    }
}
