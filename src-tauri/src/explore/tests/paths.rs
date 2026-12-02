use super::*;

#[test]
fn windows_absolute_paths_match_ordinary_and_extended_roots() {
    let disk = r"\\?\C:\repo\";
    let unc = r"\\?\UNC\server\share\repo";
    for (root, absolute, expected) in [
        (disk, r"C:\repo\src\a.rs", Some(r"src\a.rs")),
        (disk, "c:/repo/src/a.rs", Some("src/a.rs")),
        (disk, r"c:/repo\src/a.rs", Some("src/a.rs")),
        (disk, r"c:\repo", Some("")),
        (disk, r"C:\repo\src\foo:bar.rs", Some(r"src\foo:bar.rs")),
        (disk, r"D:\repo\a.rs", None),
        (disk, r"C:\repo2\a.rs", None),
        (disk, r"C:repo\a.rs", None),
        (r"\\?\C:\", "c:/src/a.rs", Some("src/a.rs")),
        (unc, r"\\SERVER\SHARE\repo\src\a.rs", Some(r"src\a.rs")),
        (unc, "//SERVER/SHARE/repo/src/a.rs", Some("src/a.rs")),
        (unc, "//server/share/repo", Some("")),
        (unc, "//other/share/repo/a.rs", None),
        (unc, "//server/share2/repo/a.rs", None),
        (r"\\server\share\repo", r"\\?\UnC\server\share\repo\a.rs", Some("a.rs")),
    ] {
        let base = Path::new(root);
        assert_eq!(relative_under(base, base, absolute, true), expected, "{absolute} under {root}");
    }
    assert_eq!(
        relative_under(Path::new(disk), Path::new(r"C:\alias"), "c:/alias/src/a.rs", true),
        Some("src/a.rs")
    );
}

#[test]
fn non_windows_paths_keep_path_strip_prefix_semantics() {
    let root = Path::new("/project");
    let given = Path::new("/alias");
    assert_eq!(relative_under(root, given, "/project", false), Some(""));
    assert_eq!(relative_under(root, given, "/alias/src/a.rs", false), Some("src/a.rs"));
    assert_eq!(relative_under(root, given, "/project2/src/a.rs", false), None);
    assert_eq!(relative_under(root, given, "/Project/src/a.rs", false), None);
}

#[test]
fn paths_under_the_root_as_given_are_inside_it() {
    let root = scratch_dir("pandacode-explore-alias");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join("src/real.ts"), "needle\n").unwrap();
    // On macOS the temporary folder is a symlink, so the root as given is not the canonical one.
    let given = root.join("src/real.ts").to_string_lossy().into_owned();
    let glob = format!("{}/src/**", root.display());
    let reply = run(&root, &json!({"read":[given],"search":["needle"],"glob":[glob]})).unwrap();
    assert_eq!(reply["read"][0]["text"], "1:needle\n", "{reply}");
    assert_eq!(reply["search"][0]["matches"], 1, "{reply}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_search_whose_only_glob_is_invalid_does_not_search_everything() {
    let repo = Repo::new();
    repo.write("a.rs", "needle\n");
    let reply = repo.explore(json!({"search":["needle"],"glob":["a{"]}));
    assert!(reply["glob_errors"][0].as_str().unwrap().contains("a{"));
    assert!(reply["search"][0]["error"].as_str().unwrap().contains("glob"), "{reply}");
    assert!(reply["search"][0].get("matches").is_none());
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_file_inside_the_project_reads_its_target() {
    let repo = Repo::new();
    repo.write("AGENTS.md", "notes\n");
    repo.write(".env", "TOKEN=x\n");
    std::os::unix::fs::symlink(repo.0.join("AGENTS.md"), repo.0.join("CLAUDE.md")).unwrap();
    std::os::unix::fs::symlink(repo.0.join(".env"), repo.0.join("config.txt")).unwrap();
    let reply = repo.explore(json!({"read":["CLAUDE.md","config.txt"]}));
    assert_eq!(reply["read"][0]["text"], "1:notes\n", "{reply}");
    assert!(reply["read"][1]["error"].as_str().unwrap().contains("credentials"), "{reply}");
}

#[test]
fn a_line_and_column_from_compiler_output_reads_around_that_line() {
    let repo = Repo::new();
    repo.write("a.rs", (1..=50).map(|n| format!("line {n}\n")).collect::<String>());
    let reply = repo.explore(json!({"read":["a.rs:42:13"]}));
    assert_eq!((reply["read"][0]["from"].as_u64(), reply["read"][0]["to"].as_u64()), (Some(32), Some(50)), "{reply}");
}

#[test]
fn refused_entries_count_toward_the_walk_cap_and_quit_early() {
    let repo = Repo::new();
    for at in 0..200 {
        repo.write(&format!("secret{at}.pem"), "secret");
    }
    repo.write("valid.rs", "fn valid() {}\n");
    let _cap = WalkCapGuard::set(4);
    let budget = limit();
    let walk = super::super::index::walk(&repo.0, false, &budget);
    assert!(walk.incomplete && budget.was_cut());
    assert!(walk.secret.count < 200, "the filter must pass a cut entry to the quitting visitor");
    assert!(walk.files.iter().all(|file| file.path.ends_with(".rs")));
}

#[test]
fn expired_or_stopped_walks_quit_before_recording_refused_entries() {
    let repo = Repo::new();
    for at in 0..2_500 {
        repo.write(&format!("secret{at}.pem"), "secret");
    }
    repo.write("valid.rs", "fn valid() {}\n");
    for budget in [Limit::lasting(std::time::Duration::ZERO, Arc::default()), Limit::new(Arc::new(AtomicBool::new(true)))] {
        let walk = super::super::index::walk(&repo.0, false, &budget);
        assert!(walk.incomplete && budget.was_cut());
        assert_eq!(walk.secret.count, 0);
        assert!(walk.files.is_empty());
    }
}

#[test]
fn a_walk_stopped_at_its_entry_cap_says_the_reply_is_incomplete() {
    let repo = Repo::new();
    for at in 0..10 {
        repo.write(&format!("f{at}.rs"), "needle\n");
    }
    let _cap = WalkCapGuard::set(3);
    let reply = repo.explore(json!({"search":["needle"]}));
    assert_eq!(reply["incomplete"], true, "{reply}");
}
