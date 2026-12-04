//! Worktree tests: creating, merging, removing and recreating task worktrees, the
//! `git worktree list` parser, nested-worktree refusals and legacy worktree migration.
use super::*;
use crate::workspace::worktree_list::{
    contains_nested_linked_worktree, is_worktree_list_z_unsupported, parse_worktree_porcelain_lines,
    parse_worktree_porcelain_z,
};

#[test]
fn worktree_lifecycle_reports_state_and_removes_only_clean_checkouts() {
    let f = Fixture::new(true);
    fs::write(f.root.join("base.txt"), "base").unwrap();
    git_stage(&f.root, vec!["base.txt".into()], true, Trust::Desktop).unwrap();
    git_commit(&f.root, "Base commit".into(), Trust::Desktop).unwrap();
    let branches = git_branches(&f.root, Trust::Desktop).unwrap();
    assert!(!branches.current.is_empty());
    assert!(branches.branches.contains(&branches.current));
    assert_eq!(branches.default_branch, "main");

    // A start point is honored, an existing branch can be reused, and a duplicate is explained.
    let created = create_worktree_with(&f.root, "lifecycle", Some(&branches.current), false).unwrap();
    assert_eq!(created.branch, "pandacode/lifecycle");
    let duplicate = create_worktree_with(&f.root, "lifecycle", None, false).unwrap_err();
    assert!(duplicate.contains("already exists"), "{duplicate}");
    assert!(create_worktree_with(&f.root, "lifecycle", None, true).is_err(), "branch is checked out");
    assert!(create_worktree_with(&f.root, "ghost", None, true).unwrap_err().contains("does not exist"));
    assert!(create_worktree_with(&f.root, "bad-base", Some("nope"), false).unwrap_err().contains("not found"));

    let status = worktree_status(&f.root, &created.path, Some(&created.branch), Trust::Desktop).unwrap();
    assert!(status.exists && status.clean && status.merged && !status.has_upstream);
    assert_eq!(status.branch, "pandacode/lifecycle");

    // Dirty checkouts are never removed; the status says why.
    fs::write(created.path.join("wip.txt"), "unsaved").unwrap();
    let dirty = worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap();
    assert!(!dirty.clean && dirty.changes == 1);
    assert!(remove_worktree(&f.root, &created.path, None, true).is_err());
    assert!(created.path.is_dir());
    fs::remove_file(created.path.join("wip.txt")).unwrap();

    // An unmerged branch survives removal; a merged one is deleted.
    fs::write(created.path.join("feature.txt"), "feature").unwrap();
    git_stage(&created.path, vec!["feature.txt".into()], true, Trust::Desktop).unwrap();
    git_commit(&created.path, "Feature commit".into(), Trust::Desktop).unwrap();
    assert!(!worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap().merged);
    let removal = remove_worktree(&f.root, &created.path, Some("pandacode/lifecycle"), true).unwrap();
    assert!(removal.removed && !removal.branch_deleted);
    assert!(removal.note.contains("kept"), "{}", removal.note);
    assert!(!created.path.exists());
    assert!(ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/lifecycle").unwrap());

    // The branch can come back at the same path, then go for good once merged.
    let restored = recreate_worktree(&f.root, &created.path, Some("pandacode/lifecycle")).unwrap();
    assert_eq!(restored, created.path);
    assert_eq!(git_status(&restored, Trust::Desktop).unwrap().branch, "pandacode/lifecycle");
    checked(run_git(&f.root, &["merge", "--no-edit", "pandacode/lifecycle"], 16 * 1024, false).unwrap()).unwrap();
    assert!(worktree_status(&f.root, &restored, None, Trust::Desktop).unwrap().merged);
    let removal = remove_worktree(&f.root, &restored, None, true).unwrap();
    assert!(removal.removed && removal.branch_deleted && removal.note.is_empty());
    assert!(!ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/lifecycle").unwrap());
    assert!(remove_worktree(&f.root, &f.root, None, false).is_err());
}

#[test]
fn nul_worktree_porcelain_preserves_spaces_and_newlines() {
    let entries = parse_worktree_porcelain_z(
        b"worktree /tmp/repo with spaces\nsecond line\0HEAD abc\0branch refs/heads/topic\0\0",
    )
    .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].path,
        Path::new("/tmp/repo with spaces\nsecond line")
    );
    assert_eq!(entries[0].branch.as_deref(), Some("topic"));
    assert!(!entries[0].prunable);
}

#[test]
fn line_worktree_porcelain_handles_crlf_and_quoted_paths() {
    let entries = parse_worktree_porcelain_lines(
        b"worktree /tmp/main checkout\r\nHEAD abc\r\nbranch refs/heads/main\r\n\r\n\
          worktree \"/tmp/space \\042quote\\\"\\\\name\\t\\303\\251\\nline\"\r\nHEAD def\r\n\
          detached\r\nprunable gitdir file points to non-existent location\r\n\r\n",
    )
    .unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, Path::new("/tmp/main checkout"));
    assert_eq!(entries[0].branch.as_deref(), Some("main"));
    assert!(!entries[0].prunable);
    assert_eq!(
        entries[1].path,
        Path::new("/tmp/space \"quote\"\\name\té\nline")
    );
    assert_eq!(entries[1].branch, None);
    assert!(entries[1].prunable);

    for malformed in [
        r#"worktree "/tmp/missing end"#,
        r#"worktree "/tmp/extra"tail"#,
        r#"worktree "/tmp/stray"quote""#,
        r#"worktree "/tmp/invalid\q""#,
        r#"worktree "/tmp/short\12""#,
        r#"worktree "/tmp/invalid\400""#,
    ] {
        assert!(
            parse_worktree_porcelain_lines(format!("{malformed}\nHEAD abc\n\n").as_bytes())
                .is_err(),
            "{malformed}"
        );
    }
    assert!(parse_worktree_porcelain_lines(
        b"worktree /tmp/unquoted\nextra path line\nHEAD abc\n\n"
    )
    .is_err());
}

#[test]
fn fallback_only_for_unsupported_worktree_list_z() {
    assert!(is_worktree_list_z_unsupported(
        b"error: unknown switch 'z'\nusage: git worktree list [<options>]"
    ));
    assert!(is_worktree_list_z_unsupported(
        b"ERROR: UNKNOWN OPTION '-Z'"
    ));
    assert!(is_worktree_list_z_unsupported(b"usage: git worktree list"));
    assert!(!is_worktree_list_z_unsupported(
        b"fatal: not a git repository"
    ));
    assert!(!is_worktree_list_z_unsupported(
        b"error: unknown switch 'f'"
    ));
    assert!(!is_worktree_list_z_unsupported(
        b"error: unknown option '-zz'"
    ));
}

#[test]
fn removal_refuses_an_ignored_nested_linked_worktree() {
    let f = Fixture::new(true);
    fs::write(f.root.join(".gitignore"), ".claude/worktrees/\n").unwrap();
    f.git(&["add", ".gitignore"]);
    f.git(&["-c", "core.hooksPath=/dev/null", "commit", "-m", "Ignore nested worktrees"]);
    let outer = create_worktree_with(&f.root, "outer", None, false).unwrap();
    let nested = outer.path.join(".claude/worktrees/inner");
    f.git(&["worktree", "add", "--detach", git_path(&nested).to_str().unwrap(), "HEAD"]);
    let untracked = nested.join("only-in-inner.txt");
    fs::write(&untracked, "unsaved").unwrap();
    assert!(worktree_status(&f.root, &outer.path, None, Trust::Desktop).unwrap().clean);

    let error = remove_worktree_for(&f.root, &outer.path, None, false, Trust::Desktop).unwrap_err();
    assert_eq!(error, "This worktree contains a nested linked worktree. Remove it first.");
    assert_eq!(fs::read_to_string(untracked).unwrap(), "unsaved");
}

fn foreign_nested_worktree_fixture() -> (Fixture, Fixture, PathBuf, PathBuf) {
    let repo_a = Fixture::new(true);
    let repo_b = Fixture::new(true);
    fs::write(repo_a.root.join(".gitignore"), "nested/\n").unwrap();
    repo_a.git(&["add", ".gitignore"]);
    repo_a.git(&[
        "-c",
        "core.hooksPath=/dev/null",
        "commit",
        "-m",
        "Ignore nested worktrees",
    ]);
    let wt_a = create_worktree_with(&repo_a.root, "outer", None, false).unwrap();
    let foreign = wt_a.path.join("nested/foreign_wt");
    repo_b.git(&[
        "worktree",
        "add",
        "--detach",
        git_path(&foreign).to_str().unwrap(),
        "HEAD",
    ]);
    let unsaved = foreign.join("unsaved.txt");
    fs::write(&unsaved, "unsaved in the foreign worktree\n").unwrap();
    assert!(
        worktree_status(&repo_a.root, &wt_a.path, None, Trust::Desktop)
            .unwrap()
            .clean
    );
    (repo_a, repo_b, wt_a.path, unsaved)
}

#[test]
fn removal_refuses_a_foreign_nested_linked_worktree() {
    let (repo_a, _repo_b, outer, unsaved) = foreign_nested_worktree_fixture();
    let error = remove_worktree(&repo_a.root, &outer, None, false).unwrap_err();
    assert_eq!(
        error,
        "This worktree contains a nested linked worktree. Remove it first."
    );
    assert_eq!(
        fs::read_to_string(unsaved).unwrap(),
        "unsaved in the foreign worktree\n"
    );
}

#[test]
fn removal_refuses_a_foreign_nested_worktree_with_missing_gitdir() {
    let (repo_a, repo_b, outer, unsaved) = foreign_nested_worktree_fixture();
    fs::rename(
        repo_b.root.join(".git/worktrees/foreign_wt"),
        repo_b.base.join("offline-admin"),
    )
    .unwrap();

    let error = remove_worktree_for(&repo_a.root, &outer, None, false, Trust::Desktop)
        .unwrap_err();
    assert!(error.contains("for nested worktrees: unreadable gitdir"), "{error}");
    assert!(outer.is_dir());
    assert_eq!(fs::read_to_string(unsaved).unwrap(), "unsaved in the foreign worktree\n");
}

#[cfg(unix)]
#[test]
fn removal_refuses_a_foreign_nested_worktree_with_unreadable_gitdir() {
    use std::os::unix::fs::PermissionsExt;

    struct RestorePermissions<'a>(&'a Path, fs::Permissions);
    impl Drop for RestorePermissions<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, self.1.clone());
        }
    }

    // Root can bypass the mode bits on the foreign gitdir.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (repo_a, repo_b, outer, unsaved) = foreign_nested_worktree_fixture();
    let admin = repo_b.root.join(".git/worktrees/foreign_wt");
    let _restore = RestorePermissions(&admin, fs::metadata(&admin).unwrap().permissions());
    fs::set_permissions(&admin, fs::Permissions::from_mode(0o000)).unwrap();

    let error = remove_worktree_for(&repo_a.root, &outer, None, false, Trust::Desktop)
        .unwrap_err();
    assert!(error.contains("for nested worktrees: unreadable gitdir"), "{error}");
    assert!(outer.is_dir());
    assert_eq!(fs::read_to_string(unsaved).unwrap(), "unsaved in the foreign worktree\n");
}

#[test]
fn nested_worktree_scan_accepts_an_ordinary_submodule_gitfile() {
    let f = Fixture::new(true);
    let module = f.root.join("nested/submodule");
    let gitdir = f.root.join(".git/modules/submodule");
    fs::create_dir_all(&module).unwrap();
    fs::create_dir_all(gitdir).unwrap();
    fs::write(module.join(".git"), "gitdir: ../../.git/modules/submodule\n").unwrap();

    assert_eq!(contains_nested_linked_worktree(&f.root), Ok(false));
}

#[test]
fn missing_worktree_folder_is_recognized_and_recreated_from_the_registry() {
    let f = Fixture::new(true);
    let created = create_worktree_with(&f.root, "vanished", None, false).unwrap();
    let registered = worktree_entry(&Gate::Open, &f.root, &created.path).unwrap().unwrap();
    assert_eq!(registered.branch.as_deref(), Some("pandacode/vanished"));
    assert!(!registered.prunable);
    fs::remove_dir_all(&created.path).unwrap();
    let registered = worktree_entry(&Gate::Open, &f.root, &created.path).unwrap().unwrap();
    assert_eq!(registered.branch.as_deref(), Some("pandacode/vanished"));
    assert!(registered.prunable);
    let unrelated = f.base.join("unrelated").join(created.path.file_name().unwrap());
    assert!(worktree_entry(&Gate::Open, &f.root, &unrelated).unwrap().is_none());
    let status = worktree_status(&f.root, &created.path, None, Trust::Desktop).unwrap();
    assert!(!status.exists);
    assert_eq!(status.branch, "pandacode/vanished", "branch comes from git worktree list");
    let restored = recreate_worktree(&f.root, &created.path, None).unwrap();
    assert!(restored.join(".git").is_file());
    let removal = remove_worktree(&f.root, &restored, None, false).unwrap();
    assert!(removal.removed && !removal.branch_deleted);
    assert!(ref_exists(&Gate::Open, &f.root, "refs/heads/pandacode/vanished").unwrap());
}

#[test]
fn worktree_preserves_explicit_current_and_legacy_prefixes() {
    let f = Fixture::new(true);
    // Historical branch and path prefixes remain supported after a rename.
    for prefix in ["pandacode", "kingcode", "codex"] {
        let branch = format!("{prefix}/existing-convention");
        let path = create_worktree(&f.root, branch.clone()).unwrap();
        assert_eq!(git_status(&path, Trust::Desktop).unwrap().branch, branch);
        assert_eq!(
            path,
            f.base
                .join(format!("project-worktrees/{prefix}-existing-convention"))
        );
        assert_eq!(
            legacy_worktree_parent(&path, std::slice::from_ref(&f.root)),
            Some(f.root.clone())
        );
    }
}
#[test]
fn worktree_creates_an_isolated_task_in_the_same_project_and_survives_restart() {
    use crate::storage::Store;
    use std::sync::{Arc, Mutex};
    let fixture = Fixture::new(true);
    fs::write(fixture.root.join("checkout.txt"), "main checkout").unwrap();
    fixture.git(&["add", "checkout.txt"]);
    fixture.git(&[
        "-c",
        "core.hooksPath=/dev/null",
        "commit",
        "-m",
        "Track checkout",
    ]);
    let database = fixture.base.join("store.sqlite");
    let store = Arc::new(Mutex::new(Store::open(&database).unwrap()));
    let (project, source) = {
        let store = store.lock().unwrap();
        let project = store.add_project(&fixture.root).unwrap();
        let source = store
            .create_session(&project.id, "codex", "gpt-5.6-sol", "full")
            .unwrap();
        let source = store
            .set_reasoning_effort(&source.id, Some("high"))
            .unwrap();
        store
            .record_context_usage(
                &source.id,
                &crate::storage::ContextUsage {
                    used_tokens: 30_000,
                    context_window: Some(200_000),
                },
            )
            .unwrap();
        store
            .message(&source.id, "user", "Existing conversation")
            .unwrap();
        store.resume(&source.id, "existing-remote-session").unwrap();
        (project, source)
    };
    let task = crate::create_worktree_task(&store, &source.id, "isolated-task".into()).unwrap();
    let path = PathBuf::from(task.worktree_path.as_ref().unwrap());
    assert_ne!(task.id, source.id);
    assert_eq!(task.project_id, project.id);
    assert_eq!(task.provider, source.provider);
    assert_eq!(task.model, source.model);
    assert_eq!(task.reasoning_effort.as_deref(), Some("high"));
    assert!(task.context_usage.is_none());
    assert_eq!(task.mode, "full");
    assert!(task.resume_id.is_none());
    fs::write(path.join("checkout.txt"), "worktree checkout").unwrap();
    {
        let store = store.lock().unwrap();
        assert_eq!(store.projects().unwrap().len(), 1);
        assert_eq!(store.sessions().unwrap().len(), 2);
        assert!(store.messages(&task.id, None).unwrap().is_empty());
        assert_eq!(
            store.session(&source.id).unwrap().resume_id.as_deref(),
            Some("existing-remote-session")
        );
        let worktree_root = store.workspace_root(&project.id, Some(&task.id)).unwrap();
        let main_root = store.workspace_root(&project.id, Some(&source.id)).unwrap();
        assert_eq!(
            read_file(&worktree_root, "checkout.txt".into()).unwrap(),
            "worktree checkout"
        );
        assert_eq!(
            read_file(&main_root, "checkout.txt".into()).unwrap(),
            "main checkout"
        );
        assert_eq!(
            store.workspace_root(&project.id, None).unwrap(),
            fixture.root
        );
        assert_eq!(
            git_status(&worktree_root, Trust::Desktop).unwrap().branch,
            "pandacode/isolated-task"
        );
        assert_eq!(git_status(&main_root, Trust::Desktop).unwrap().branch, "main");
        git_stage(&worktree_root, vec!["checkout.txt".into()], true, Trust::Desktop).unwrap();
        assert_eq!(git_status(&worktree_root, Trust::Desktop).unwrap().files[0].index, "M");
        assert!(git_status(&main_root, Trust::Desktop).unwrap().files.is_empty());
        git_commit(&worktree_root, "Change worktree checkout".into(), Trust::Desktop).unwrap();
    }
    let nested = crate::create_worktree_task(&store, &task.id, "nested-task".into()).unwrap();
    assert_eq!(nested.project_id, project.id);
    assert_eq!(nested.reasoning_effort.as_deref(), Some("high"));
    assert!(nested.context_usage.is_none());
    assert_eq!(
        read_file(
            Path::new(nested.worktree_path.as_ref().unwrap()),
            "checkout.txt".into()
        )
        .unwrap(),
        "worktree checkout"
    );
    assert_eq!(store.lock().unwrap().projects().unwrap().len(), 1);
    drop(store);
    let reopened = Store::open(&database).unwrap();
    assert_eq!(
        reopened
            .session(&task.id)
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    assert!(reopened.session(&task.id).unwrap().context_usage.is_none());
    assert_eq!(
        reopened.session(&task.id).unwrap().worktree_path,
        task.worktree_path
    );
    assert_eq!(
        reopened
            .workspace_root(&project.id, Some(&nested.id))
            .unwrap(),
        PathBuf::from(nested.worktree_path.unwrap())
    );
}

#[test]
fn worktree_task_rejects_project_reassignment_mismatched_context_and_missing_checkout() {
    use crate::storage::Store;
    use std::sync::{Arc, Mutex};
    let fixture = Fixture::new(true);
    let store = Arc::new(Mutex::new(Store::open(Path::new(":memory:")).unwrap()));
    let source = {
        let store = store.lock().unwrap();
        let project = store.add_project(&fixture.root).unwrap();
        store
            .create_session(&project.id, "claude", "sonnet", "ask")
            .unwrap()
    };
    let task = crate::create_worktree_task(&store, &source.id, "guarded-task".into()).unwrap();
    {
        let store = store.lock().unwrap();
        let other = store.add_project(&fixture.base).unwrap();
        assert!(store
            .workspace_root(&other.id, Some(&task.id))
            .unwrap_err()
            .contains("does not belong"));
        assert!(store
            .configure(&task.id, "kimi", "other-model", Some(&other.id))
            .unwrap_err()
            .contains("original project"));
        let unchanged = store.session(&task.id).unwrap();
        assert_eq!(unchanged.provider, "claude");
        assert_eq!(unchanged.model, "sonnet");
        assert_eq!(unchanged.project_id, source.project_id);
        let changed = store
            .configure(&task.id, "kimi", "kimi-code", Some(&source.project_id))
            .unwrap();
        assert_eq!(changed.provider, "kimi");
        assert_eq!(changed.worktree_path, task.worktree_path);
        let metadata_path = Path::new(task.worktree_path.as_ref().unwrap()).join(".git");
        let metadata = fs::read(&metadata_path).unwrap();
        fs::remove_file(&metadata_path).unwrap();
        assert!(store
            .workspace_root(&source.project_id, Some(&task.id))
            .unwrap_err()
            .contains("Git metadata is missing"));
        fs::write(metadata_path, metadata).unwrap();
        fs::remove_dir_all(task.worktree_path.as_ref().unwrap()).unwrap();
        assert!(store
            .workspace_root(&source.project_id, Some(&task.id))
            .unwrap_err()
            .contains("Worktree folder is unavailable"));
        assert_eq!(
            store
                .workspace_root(&source.project_id, Some(&source.id))
                .unwrap(),
            fixture.root
        );
    }
    assert!(
        crate::create_worktree_task(&store, &task.id, "missing-parent".into())
            .unwrap_err()
            .contains("Worktree folder is unavailable")
    );
    assert_eq!(store.lock().unwrap().sessions().unwrap().len(), 2);
    assert!(!fixture
        .base
        .join("project-worktrees/pandacode-missing-parent")
        .exists());
}

#[test]
fn legacy_worktree_projects_migrate_without_losing_history_or_touching_files() {
    use crate::storage::Store;
    let fixture = Fixture::new(true);
    let first_path = create_worktree(&fixture.root, "kingcode/legacy-task".into()).unwrap();
    let empty_path = create_worktree(&fixture.root, "kingcode/empty-task".into()).unwrap();
    fs::write(first_path.join("unsaved.txt"), "keep uncommitted work").unwrap();
    let database = fixture.base.join("legacy.sqlite");
    let (main, task, legacy_id);
    {
        let store = Store::open(&database).unwrap();
        main = store.add_project(&fixture.root).unwrap();
        let legacy = store.add_project(&first_path).unwrap();
        legacy_id = legacy.id.clone();
        store.add_project(&empty_path).unwrap();
        task = store
            .create_session(&legacy.id, "codex", "gpt-5.6-sol", "plan")
            .unwrap();
        store
            .update(
                &task.id,
                Some("Keep this title".into()),
                Some(true),
                None,
                None,
            )
            .unwrap();
        store
            .message(&task.id, "user", "Keep this conversation")
            .unwrap();
        store.resume(&task.id, "keep-provider-resume").unwrap();
        // Recreate the last released schema to exercise the real upgrade.
        store
            .db
            .execute_batch(
                "DROP INDEX IF EXISTS sessions_active_goal; DROP INDEX IF EXISTS sessions_worktree; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms; ALTER TABLE sessions DROP COLUMN worktree_path; PRAGMA user_version=3;",
            )
            .unwrap();
    }
    {
        let store = Store::open(&database).unwrap();
        assert_eq!(store.projects().unwrap().len(), 1);
        assert_eq!(store.projects().unwrap()[0].id, main.id);
        assert!(store.project(&legacy_id).is_err());
        let migrated = store.session(&task.id).unwrap();
        assert_eq!(migrated.project_id, main.id);
        assert_eq!(migrated.worktree_path.as_deref(), first_path.to_str());
        assert_eq!(migrated.title, "Keep this title");
        // There is no archive: an archived task is settled when the store opens.
        assert!(!migrated.archived);
        assert_eq!(migrated.task_stage, "completed");
        assert_eq!(migrated.mode, "plan");
        assert_eq!(migrated.resume_id.as_deref(), Some("keep-provider-resume"));
        assert_eq!(
            store.messages(&task.id, None).unwrap()[0].content,
            "Keep this conversation"
        );
        let empty = store
            .sessions()
            .unwrap()
            .into_iter()
            .find(|session| session.worktree_path.as_deref() == empty_path.to_str())
            .unwrap();
        assert_eq!(empty.project_id, main.id);
        assert!(store.messages(&empty.id, None).unwrap().is_empty());
        assert_eq!(
            fs::read_to_string(first_path.join("unsaved.txt")).unwrap(),
            "keep uncommitted work"
        );
        assert_eq!(
            git_status(&empty_path, Trust::Desktop).unwrap().branch,
            "kingcode/empty-task"
        );
    }
    let reopened = Store::open(&database).unwrap();
    assert_eq!(reopened.projects().unwrap().len(), 1);
    assert_eq!(reopened.sessions().unwrap().len(), 2);
    assert_eq!(reopened.session(&task.id).unwrap().id, task.id);
}

#[test]
fn nested_legacy_worktrees_migrate_directly_to_main_before_or_after_v4_in_any_order() {
    use crate::storage::Store;
    for old_version in [3, 4] {
        for reverse_order in [false, true] {
            let fixture = Fixture::new(true);
            let new_path = create_worktree(&fixture.root, "kingcode/New".into()).unwrap();
            let yo_path = create_worktree(&new_path, "kingcode/Yo".into()).unwrap();
            fs::write(yo_path.join("draft.txt"), "preserve nested changes").unwrap();
            let database = fixture.base.join("nested.sqlite");
            let (main, new_task, yo_task);
            {
                let store = Store::open(&database).unwrap();
                main = store.add_project(&fixture.root).unwrap();
                let new_project = if old_version == 3 {
                    store.add_project(&new_path).unwrap()
                } else {
                    main.clone()
                };
                let yo_project = store.add_project(&yo_path).unwrap();
                if old_version == 3 {
                    store
                        .db
                        .execute(
                            "UPDATE projects SET name=?2 WHERE id=?1",
                            [
                                new_project.id.as_str(),
                                if reverse_order { "Z-New" } else { "A-New" },
                            ],
                        )
                        .unwrap();
                }
                store
                    .db
                    .execute(
                        "UPDATE projects SET name=?2 WHERE id=?1",
                        [
                            yo_project.id.as_str(),
                            if reverse_order { "A-Yo" } else { "Z-Yo" },
                        ],
                    )
                    .unwrap();
                new_task = store
                    .create_session(&new_project.id, "codex", "default", "ask")
                    .unwrap();
                yo_task = store
                    .create_session(&yo_project.id, "claude", "sonnet", "plan")
                    .unwrap();
                store
                    .message(&yo_task.id, "user", "Keep nested history")
                    .unwrap();
                store.resume(&yo_task.id, "nested-resume").unwrap();
                if old_version == 3 {
                    store.db.execute_batch("DROP INDEX IF EXISTS sessions_active_goal; DROP INDEX IF EXISTS sessions_worktree; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms; ALTER TABLE sessions DROP COLUMN worktree_path; PRAGMA user_version=3;").unwrap();
                } else {
                    // Match an installed v4 build: New is already a task,
                    // while its nested Yo checkout remains a project.
                    store
                        .db
                        .execute(
                            "UPDATE sessions SET worktree_path=?2 WHERE id=?1",
                            [&new_task.id, new_path.to_str().unwrap()],
                        )
                        .unwrap();
                    store
                        .db
                        .execute_batch("DROP INDEX IF EXISTS sessions_active_goal; ALTER TABLE sessions DROP COLUMN goal_state; ALTER TABLE sessions DROP COLUMN codex_settings; DROP TABLE subagents; DROP INDEX sessions_completed_archive; ALTER TABLE sessions DROP COLUMN task_stage; ALTER TABLE sessions DROP COLUMN task_description; ALTER TABLE sessions DROP COLUMN completed_at; ALTER TABLE sessions DROP COLUMN reasoning_effort; ALTER TABLE sessions DROP COLUMN context_used_tokens; ALTER TABLE sessions DROP COLUMN context_window; ALTER TABLE messages DROP COLUMN turn_duration_ms;")
                        .unwrap();
                    store.db.pragma_update(None, "user_version", 4).unwrap();
                }
            }
            {
                let store = Store::open(&database).unwrap();
                assert_eq!(
                    store.projects().unwrap().len(),
                    1,
                    "v{old_version}, reverse={reverse_order}"
                );
                assert_eq!(store.projects().unwrap()[0].id, main.id);
                assert_eq!(store.sessions().unwrap().len(), 2);
                for (task, path) in [(&new_task, &new_path), (&yo_task, &yo_path)] {
                    let migrated = store.session(&task.id).unwrap();
                    assert_eq!(migrated.project_id, main.id);
                    assert_eq!(migrated.worktree_path.as_deref(), path.to_str());
                    assert_eq!(
                        store.workspace_root(&main.id, Some(&task.id)).unwrap(),
                        *path
                    );
                }
                assert_eq!(
                    store.session(&yo_task.id).unwrap().resume_id.as_deref(),
                    Some("nested-resume")
                );
                assert_eq!(
                    store.messages(&yo_task.id, None).unwrap()[0].content,
                    "Keep nested history"
                );
                assert_eq!(
                    fs::read_to_string(yo_path.join("draft.txt")).unwrap(),
                    "preserve nested changes"
                );
                assert_eq!(
                    store
                        .db
                        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
                        .unwrap(),
                    crate::storage::SCHEMA_VERSION
                );
            }
            let reopened = Store::open(&database).unwrap();
            assert_eq!(reopened.projects().unwrap().len(), 1);
            assert_eq!(reopened.sessions().unwrap().len(), 2);
        }
    }
}

#[test]
fn legacy_migration_ignores_unregistered_roots_custom_paths_and_unrelated_repositories() {
    let fixture = Fixture::new(true);
    let worktree = create_worktree(&fixture.root, "recognized".into()).unwrap();
    assert_eq!(
        legacy_worktree_parent(&worktree, std::slice::from_ref(&fixture.root)),
        Some(fixture.root.clone())
    );
    assert!(legacy_worktree_parent(&worktree, &[]).is_none());
    let custom = fixture.base.join("custom-worktree");
    fixture.git(&["worktree", "add", "-b", "custom", custom.to_str().unwrap()]);
    assert!(legacy_worktree_parent(&custom, std::slice::from_ref(&fixture.root)).is_none());
    let nested_custom = create_worktree(&custom, "nested-custom".into()).unwrap();
    assert!(
        legacy_worktree_parent(&nested_custom, std::slice::from_ref(&fixture.root)).is_none()
    );
    let unrelated = fixture.base.join("project-worktrees/kingcode-unrelated");
    let other = Fixture::new(true);
    other.git(&[
        "worktree",
        "add",
        "-b",
        "different-repository",
        unrelated.to_str().unwrap(),
    ]);
    assert!(legacy_worktree_parent(&unrelated, std::slice::from_ref(&fixture.root)).is_none());
}
