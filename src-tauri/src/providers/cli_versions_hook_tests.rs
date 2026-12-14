use super::*;

static TEST_LOCK: Mutex<()> = Mutex::new(());

fn synthetic_stamp(dir: &Path, index: usize) -> BinaryStamp {
    let path = dir.join(format!("claude-{index}"));
    BinaryStamp { path: path.clone(), target: path, size: index as u64, modified: Some(index as u64) }
}

#[test]
fn a_help_answer_is_saved_per_build_and_read_back() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("pandacode-hook-events-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let binary = dir.join("claude");
    std::fs::write(&binary, b"build 1").unwrap();
    let file = dir.join(HOOK_EVENTS_FILE);
    load_hook_events(file.clone());
    let stamp = BinaryStamp::of(&binary).unwrap();
    assert_eq!(saved_hook_events(&stamp), None, "never asked");
    save_hook_events(stamp.clone(), true);
    assert_eq!(saved_hook_events(&stamp), Some(true));
    let saved = read_hook_events(&file);
    assert!(saved.iter().any(|answer| answer.stamp == stamp && answer.listed), "saved to disk");
    // An update changes the stamp, so the new build is asked again.
    std::fs::write(&binary, b"updated build").unwrap();
    let updated = BinaryStamp::of(&binary).unwrap();
    assert_ne!(updated, stamp);
    assert_eq!(saved_hook_events(&updated), None);
    // A foreign or unreadable file loads as empty.
    std::fs::write(&file, b"not json").unwrap();
    assert!(read_hook_events(&file).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_hook_events_caps_entries_and_retains_the_newest_stamp() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let mut state = hook_events();
        state.answers.clear();
        state.order.clear();
        state.file = None;
    }
    let dir = std::env::temp_dir().join(format!("pandacode-hook-events-cap-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(HOOK_EVENTS_FILE);
    load_hook_events(file.clone());

    let extra = 10;
    let total = CACHE_LIMIT + extra;
    for index in 0..total {
        save_hook_events(synthetic_stamp(&dir, index), index % 2 == 0);
    }

    let raw: SavedHookEvents = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(raw.format, 1);
    assert_eq!(raw.builds.len(), CACHE_LIMIT, "serialized file is capped at CACHE_LIMIT");

    let saved = read_hook_events(&file);
    assert_eq!(saved.len(), CACHE_LIMIT);
    let newest = synthetic_stamp(&dir, total - 1);
    assert_eq!(saved_hook_events(&newest), Some((total - 1).is_multiple_of(2)), "newest stamp stays in memory");
    assert!(saved.iter().any(|answer| answer.stamp == newest), "newest stamp stays on disk");

    for evicted_index in 0..extra {
        let evicted = synthetic_stamp(&dir, evicted_index);
        assert_eq!(saved_hook_events(&evicted), None, "oldest stamp {evicted_index} evicted from memory");
        assert!(!saved.iter().any(|answer| answer.stamp == evicted), "oldest stamp {evicted_index} evicted from disk");
    }

    // Updating the oldest retained stamp refreshes its recency, so inserting one more evicts the next-oldest.
    let refreshed = synthetic_stamp(&dir, extra);
    let next_oldest = synthetic_stamp(&dir, extra + 1);
    save_hook_events(refreshed.clone(), (extra % 2) != 0);
    let after = synthetic_stamp(&dir, total);
    save_hook_events(after.clone(), true);

    let saved = read_hook_events(&file);
    assert_eq!(saved.len(), CACHE_LIMIT);
    assert_eq!(saved_hook_events(&refreshed), Some((extra % 2) != 0), "updated stamp stays retained");
    assert_eq!(saved_hook_events(&after), Some(true), "newly inserted stamp stays retained");
    assert_eq!(saved_hook_events(&next_oldest), None, "next-oldest stamp evicted instead");
    assert!(saved.iter().any(|answer| answer.stamp == refreshed));
    assert!(saved.iter().any(|answer| answer.stamp == after));
    assert!(!saved.iter().any(|answer| answer.stamp == next_oldest));

    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn a_node_modules_cli_js_is_not_a_shim_and_its_hook_answer_is_cached() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let dir = std::env::temp_dir().join(format!("pandacode-hook-events-pkg-{}", uuid::Uuid::new_v4()));
    let pkg = dir.join("lib/node_modules/@anthropic-ai/claude-code");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::create_dir_all(&bin).unwrap();

    let cli_js = pkg.join("cli.js");
    std::fs::write(&cli_js, "#!/usr/bin/env node\nconsole.log('--include-hook-events');\n").unwrap();
    std::fs::set_permissions(&cli_js, std::fs::Permissions::from_mode(0o755)).unwrap();
    let claude = bin.join("claude");
    symlink(&cli_js, &claude).unwrap();

    let wrapper = dir.join("custom-wrapper");
    std::fs::write(&wrapper, "#!/bin/sh\necho '--include-hook-events'\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let file = dir.join(HOOK_EVENTS_FILE);
    load_hook_events(file.clone());

    let pkg_stamp = BinaryStamp::of(&claude).unwrap();
    let wrapper_stamp = BinaryStamp::of(&wrapper).unwrap();
    assert!(!pkg_stamp.shim(), "a #! cli.js under node_modules is a package entrypoint, not a shim");
    assert!(wrapper_stamp.shim(), "a standalone #! wrapper script remains a shim");

    save_hook_events(pkg_stamp.clone(), true);
    save_hook_events(wrapper_stamp.clone(), true);
    assert_eq!(saved_hook_events(&pkg_stamp), Some(true));
    assert_eq!(saved_hook_events(&wrapper_stamp), None);

    let reloaded = read_hook_events(&file);
    assert!(reloaded.iter().any(|answer| answer.stamp == pkg_stamp && answer.listed));
    assert!(!reloaded.iter().any(|answer| answer.stamp == wrapper_stamp));

    std::fs::write(&cli_js, "#!/usr/bin/env node\nconsole.log('--include-hook-events v2');\n").unwrap();
    let upgraded_stamp = BinaryStamp::of(&claude).unwrap();
    assert!(!upgraded_stamp.shim());
    assert_ne!(upgraded_stamp, pkg_stamp);
    assert_eq!(saved_hook_events(&upgraded_stamp), None);

    let _ = std::fs::remove_dir_all(dir);
}
