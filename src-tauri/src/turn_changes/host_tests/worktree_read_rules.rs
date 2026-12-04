use super::*;

#[test]
fn linked_worktrees_inherit_main_checkout_local_read_rules() {
    for relative in [false, true] {
        let settings = Settings::new();
        let (main, worktree, _) = linked_checkout(&settings, false, relative);
        let config = settings.base.join("config");
        assert!(!read_deny_rules(&config, &main));
        assert!(!read_deny_rules(&config, &worktree));
        std::fs::write(main.join(".claude/settings.local.json"),
            r#"{"permissions":{"deny":["Read(restricted/customer.csv)"]}}"#).unwrap();
        assert!(read_deny_rules(&config, &main));
        assert!(read_deny_rules(&config, &worktree), "relative={relative}");
        let nested = worktree.join("src/nested");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(read_deny_rules(&config, &nested), "nested relative={relative}");
        assert!(read_deny_rules(&config, &worktree), "home-rooted main checkout is still a project");
        assert!(read_deny_rules(&main.join(".claude"), &worktree), "active config");
    }
}

#[test]
fn linked_worktrees_inherit_only_local_settings_and_bare_repos_have_no_main_checkout() {
    for bare in [false, true] {
        let settings = Settings::new();
        let (main, worktree, _) = linked_checkout(&settings, bare, false);
        // A shared settings.json is not inherited from an unrelated main checkout.
        std::fs::write(main.join(".claude/settings.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
        if bare {
            // Do not treat the bare repo's parent as a checkout.
            std::fs::create_dir_all(settings.base.join(".claude")).unwrap();
            std::fs::write(settings.base.join(".claude/settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
        }
        assert!(!read_deny_rules(&settings.base.join("config"), &worktree), "bare={bare}");
    }
}

#[test]
fn nonstandard_common_gitdirs_resolve_main_checkout_read_rules() {
    for value in ["../../../sub", "\"../../../sub\""] {
        let settings = Settings::new();
        let (main, worktree, common) = nonstandard_linked_checkout(&settings);
        std::fs::write(common.join("config"), format!(
            "# comment\n[CoRe] ; comment\n BaRe = false\n WoRkTrEe = {value} # main checkout\n[remote \"origin\"]\n worktree = ignored\n[core \"other\"]\n worktree = ignored\n bare = true\n"
        )).unwrap();
        assert_eq!(linked_worktree_main_root(&worktree).unwrap(), Some(main.canonicalize().unwrap()));
        assert!(!linked_reads_restricted(&settings, &worktree), "clean main {value}");
        for kind in ["deny", "ask"] {
            std::fs::write(main.join(".claude/settings.local.json"),
                json!({"permissions":{kind:["Read"]}}).to_string()).unwrap();
            assert!(linked_reads_restricted(&settings, &worktree), "{kind} {value}");
        }
    }
}

#[test]
fn nonstandard_common_gitdirs_need_worktree_or_explicit_bare() {
    let settings = Settings::new();
    let (main, worktree, common) = nonstandard_linked_checkout(&settings);
    for config in ["", "[core]\n bare = false\n", "[core \"subsection\"]\n bare = true\n",
        "[remote \"core\"]\n bare = true\n", "[core]\n bare = true\n[core]\n bare = false\n"] {
        std::fs::write(common.join("config"), config).unwrap();
        assert!(linked_reads_restricted(&settings, &worktree), "{config:?}");
    }
    std::fs::write(main.join(".claude/settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    std::fs::write(common.join("config"), "[core]\n bare = true ; no checkout\n").unwrap();
    assert!(!linked_reads_restricted(&settings, &worktree));
    // An explicit checkout takes precedence over bare, even for a nonstandard gitdir.
    std::fs::write(common.join("config"), "[core]\n bare = true\n worktree = ../../../sub\n").unwrap();
    assert!(linked_reads_restricted(&settings, &worktree));
}

#[test]
fn linked_worktree_config_errors_fail_closed_for_all_common_dir_names() {
    for standard in [false, true] {
        let settings = Settings::new();
        let (worktree, common) = if standard {
            let (main, worktree, _) = linked_checkout(&settings, false, false);
            (worktree, main.join(".git"))
        } else {
            let (_, worktree, common) = nonstandard_linked_checkout(&settings);
            (worktree, common)
        };
        let config = common.join("config");
        for bytes in [b"[core\n bare = true".to_vec(), b"[core] garbage\n bare = true".to_vec(),
            b"[core]\n bare = perhaps".to_vec(), b"[core]\n worktree = \"unfinished".to_vec(),
            b"[core]\n bare = true\n worktree = \"\"".to_vec(), vec![0xff], vec![b' '; 1024 * 1024 + 1]] {
            std::fs::write(&config, &bytes).unwrap();
            assert!(linked_reads_restricted(&settings, &worktree), "standard={standard} len={}", bytes.len());
        }
        std::fs::remove_file(&config).unwrap();
        assert!(linked_reads_restricted(&settings, &worktree), "missing config");
        std::fs::create_dir(&config).unwrap();
        assert!(linked_reads_restricted(&settings, &worktree), "config is directory");
    }
}

#[test]
fn git_config_values_preserve_quoted_comments_and_native_windows_paths() {
    for (value, expected) in [
        (r#""../../../sub # ; space " ; comment"#, "../../../sub # ; space "),
        (r#""C:\\repo\\main" # comment"#, r"C:\repo\main"),
        (r#""\\\\server\\share\\main""#, r"\\server\share\main"),
        (r"C:/repo/main", "C:/repo/main"),
    ] {
        let (_, worktree) = git_core_checkout(&format!("[core]\nworktree = {value}\n")).unwrap();
        assert_eq!(worktree.as_deref(), Some(expected));
        if cfg!(windows) && (expected.starts_with("C:") || expected.starts_with(r"\\")) {
            assert!(Path::new(expected).is_absolute(), "{expected}");
        }
    }
    for config in ["[core]\n bare\n", "[core]\n bare = YES # comment\n"] {
        assert_eq!(git_core_checkout(config).unwrap(), (true, None));
    }
    assert_eq!(git_core_checkout("[core]\n worktree = \\\n next").unwrap(), (false, Some("next".into())));
    for config in ["[core]\n worktree = missing\\",
        "[core \"]", "[core \"bad\\\"]", "[core \"bad\\q\"]",
        "[core]\n bare = true\n[core \"bad\" \"section\"]", "[core]\n worktree = a\0b"] {
        assert!(git_core_checkout(config).is_err(), "{config:?}");
    }
}

#[test]
fn dot_git_common_directory_bare_flag_requires_no_explicit_worktree() {
    let settings = Settings::new();
    let (main, worktree, _) = linked_checkout(&settings, false, false);
    std::fs::write(main.join(".claude/settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    std::fs::write(main.join(".git/config"), "[core]\n bare = true\n").unwrap();
    assert!(!linked_reads_restricted(&settings, &worktree));
    std::fs::write(main.join(".git/config"), "[core]\n bare = true\n worktree = ..\n").unwrap();
    assert!(linked_reads_restricted(&settings, &worktree));
}

#[test]
fn dot_git_separate_gitdir_inherits_explicit_main_checkout_read_deny() {
    for bare in [false, true] {
        for relative in [false, true] {
            let settings = Settings::new();
            let (main, worktree, _) = dot_git_separate_checkout(&settings, bare, relative);
            std::fs::create_dir(main.join(".claude")).unwrap();
            std::fs::write(main.join(".claude/settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
            assert!(linked_reads_restricted(&settings, &worktree), "bare={bare} relative={relative}");
        }
    }
}

#[test]
fn dot_git_separate_gitdir_clean_explicit_main_checkout_allows_explore() {
    for relative in [false, true] {
        let settings = Settings::new();
        let (main, worktree, _) = dot_git_separate_checkout(&settings, false, relative);
        assert_eq!(linked_worktree_main_root(&worktree).unwrap(), Some(main.canonicalize().unwrap()));
        assert!(!linked_reads_restricted(&settings, &worktree), "relative={relative}");
    }
}

#[test]
fn linked_worktree_git_config_includes_fail_closed() {
    for header in ["include", "InClUdE", "includeIf \"gitdir:../actual/\"", "InClUdEiF \"gitdir:../actual/\""] {
        for bare in [false, true] {
            let settings = Settings::new();
            let (main, worktree, _) = linked_checkout(&settings, bare, false);
            let common = if bare { settings.base.join("repo.git") } else { main.join(".git") };
            let config = format!("[core]\n bare = {bare}\n[{header}]\n path = checkout.config\n");
            std::fs::write(common.join("config"), &config).unwrap();
            // Plain `[include]` skips missing files per git-config(1), so write an invalid target
            // there to prove invalid local includes still fail closed; `[includeIf]` fails closed
            // without reading any target.
            if header.eq_ignore_ascii_case("include") {
                std::fs::write(common.join("checkout.config"), "[core]\n bare = perhaps\n").unwrap();
            }
            assert_eq!(git_core_checkout(&config), Err("unsupported git config include"));
            assert!(linked_reads_restricted(&settings, &worktree), "{header} bare={bare}");
        }
    }
}

#[test]
fn nonstandard_common_gitdirs_reject_dangling_or_file_worktrees() {
    let settings = Settings::new();
    let (_, worktree, common) = nonstandard_linked_checkout(&settings);
    for value in ["../../../absent", "config"] {
        std::fs::write(common.join("config"), format!("[core]\n worktree = {value}\n")).unwrap();
        assert!(linked_reads_restricted(&settings, &worktree), "{value}");
    }
}

#[test]
fn nonstandard_common_gitdirs_accept_absolute_native_paths() {
    let settings = Settings::new();
    let (main, worktree, common) = nonstandard_linked_checkout(&settings);
    let value = main.to_str().unwrap().replace('\\', "\\\\");
    std::fs::write(common.join("config"), format!("[core]\n worktree = \"{value}\"\n")).unwrap();
    assert_eq!(linked_worktree_main_root(&worktree).unwrap(), Some(main.canonicalize().unwrap()));
    assert!(!linked_reads_restricted(&settings, &worktree));
}

#[cfg(unix)]
#[test]
fn unreadable_common_gitdir_config_or_main_checkout_fails_closed() {
    use std::os::unix::fs::PermissionsExt;
    let settings = Settings::new();
    let (main, worktree, common) = nonstandard_linked_checkout(&settings);
    let config = common.join("config");
    std::fs::write(&config, "[core]\n worktree = ../../../sub\n").unwrap();
    for path in [&config, &main] {
        let permissions = std::fs::metadata(path).unwrap().permissions();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let restricted = linked_reads_restricted(&settings, &worktree);
        std::fs::set_permissions(path, permissions).unwrap();
        assert!(restricted, "unreadable {}", path.display());
    }
}

#[test]
fn malformed_linked_worktree_metadata_fails_closed() {
    for name in ["gitfile", "commondir"] {
        for bytes in [b"".to_vec(), b"invalid".to_vec(), b"gitdir: ".to_vec(), vec![0xff], vec![b'x'; 16 * 1024 + 1]] {
            let settings = Settings::new();
            let (_, worktree, gitdir) = linked_checkout(&settings, false, false);
            let path = if name == "gitfile" { worktree.join(".git") } else { gitdir.join("commondir") };
            std::fs::write(path, &bytes).unwrap();
            assert!(read_deny_rules(&settings.base.join("config"), &worktree), "{name} length={}", bytes.len());
        }
    }
    let settings = Settings::new();
    let (_, worktree, gitdir) = linked_checkout(&settings, false, false);
    std::fs::remove_file(gitdir.join("commondir")).unwrap();
    assert!(!read_deny_rules(&settings.base.join("config"), &worktree), "ordinary gitfile/submodule");
    std::fs::create_dir(gitdir.join("commondir")).unwrap();
    assert!(read_deny_rules(&settings.base.join("config"), &worktree), "commondir is not a file");
}

#[cfg(unix)]
#[test]
fn unreadable_and_dangling_worktree_metadata_fails_closed() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    for name in ["gitfile", "commondir"] {
        let settings = Settings::new();
        let (_, worktree, gitdir) = linked_checkout(&settings, false, false);
        let path = if name == "gitfile" { worktree.join(".git") } else { gitdir.join("commondir") };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let restricted = read_deny_rules(&settings.base.join("config"), &worktree);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(restricted, "unreadable {name}");
        std::fs::remove_file(&path).unwrap();
        symlink(settings.base.join("absent"), &path).unwrap();
        assert!(read_deny_rules(&settings.base.join("config"), &worktree), "dangling {name}");
    }
    let settings = Settings::new();
    let (main, worktree, _) = linked_checkout(&settings, false, false);
    std::fs::write(main.join(".claude/settings.local.json"), r#"{"permissions":{"deny":["Read"]}}"#).unwrap();
    let pointer = worktree.join("pointer");
    std::fs::rename(worktree.join(".git"), &pointer).unwrap();
    symlink(&pointer, worktree.join(".git")).unwrap();
    assert!(read_deny_rules(&settings.base.join("config"), &worktree), "symlink to gitfile");
}
