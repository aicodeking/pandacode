//! The warm key's Claude config and skills folder stamps: config file edits, named connection
//! folders, bounded folder walks, the skills-folder stamp and the hermetic test home.
use super::*;
use super::key::*;
use super::key_tests::write_config;
use super::test_support::*;

#[test]
fn claude_config_file_edits_invalidate_a_warm_launch() {
    let cwd = std::env::temp_dir().join(format!("pandacode-warm-config-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(cwd.clone());
    std::fs::create_dir_all(cwd.join(".claude")).unwrap();
    let mut config = crate::providers::tests::config("claude");
    config.cwd = cwd.clone();
    let none = std::collections::BTreeSet::new();
    let key = || key_with_disabled(&config, &[], "", &none, &[], None).unwrap();
    let mut previous = key();
    assert_eq!(previous, key(), "unchanged config files keep the key");
    // Every write changes the byte length, so coarse mtime granularity cannot hide it.
    for (name, contents) in [
        (".mcp.json", "{}"),
        (".mcp.json", r#"{"mcpServers":{}}"#),
        (".claude/settings.json", "{}"),
        (".claude/settings.json", r#"{"model":"x"}"#),
        ("CLAUDE.md", "a"),
        ("CLAUDE.md", "ab"),
    ] {
        std::fs::write(cwd.join(name), contents).unwrap();
        let next = key();
        assert_ne!(next, previous, "writing {name} must start the next turn cold");
        previous = next;
    }
    std::fs::remove_file(cwd.join("CLAUDE.md")).unwrap();
    assert_ne!(key(), previous, "removing CLAUDE.md must start the next turn cold");
}

#[test]
fn claude_local_memory_rules_agents_and_commands_edits_invalidate_a_warm_launch() {
    let cwd = std::env::temp_dir().join(format!("pandacode-warm-config-dirs-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(cwd.clone());
    std::fs::create_dir_all(cwd.join(".claude")).unwrap();
    let mut config = crate::providers::tests::config("claude");
    config.cwd = cwd.clone();
    let none = std::collections::BTreeSet::new();
    let key = || key_with_disabled(&config, &[], "", &none, &[], None).unwrap();
    let mut previous = key();
    // Every write changes the byte length, so coarse mtime granularity cannot hide it.
    for name in ["CLAUDE.local.md", ".claude/rules/common/style.md", ".claude/agents/reviewer.md", ".claude/commands/check.md"] {
        for contents in ["a", "ab"] {
            write_config(&cwd, name, contents);
            let next = key();
            assert_ne!(next, previous, "writing {name} must start the next turn cold");
            previous = next;
        }
    }
    std::fs::remove_file(cwd.join(".claude/rules/common/style.md")).unwrap();
    assert_ne!(key(), previous, "removing a nested rule must start the next turn cold");
}

#[test]
fn a_named_connections_claude_folder_is_fingerprinted_instead_of_the_global_one() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-connection-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let (cwd, global, own, by_env) = (root.join("project"), root.join("global"), root.join("own"), root.join("by-env"));
    for dir in [&cwd, &global, &own, &by_env] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let provider_env = vec![("CLAUDE_CONFIG_DIR".to_string(), text(&global))];
    assert_eq!(claude_config_dir_from(provider_env.clone(), None, &cwd), Some(global.clone()));
    let folder = crate::connections::Connection {
        id: "work".into(),
        provider: "claude".into(),
        name: "Work".into(),
        config_dir: Some(text(&own)),
        ..Default::default()
    };
    assert_eq!(claude_config_dir_from(provider_env.clone(), Some(&folder), &cwd), Some(own.clone()));
    let env = |value: String| std::collections::BTreeMap::from([("CLAUDE_CONFIG_DIR".to_string(), value)]);
    let variable = crate::connections::Connection { config_dir: None, env: env(text(&by_env)), ..folder.clone() };
    assert_eq!(claude_config_dir_from(provider_env.clone(), Some(&variable), &cwd), Some(by_env.clone()));
    // The connection's own folder is applied after its variables, as at launch.
    let both = crate::connections::Connection { env: env(text(&by_env)), ..folder.clone() };
    assert_eq!(claude_config_dir_from(provider_env.clone(), Some(&both), &cwd), Some(own.clone()));
    // A relative folder resolves against the working folder the process starts in.
    let relative = crate::connections::Connection { config_dir: None, env: env("connection-config".into()), ..folder.clone() };
    assert_eq!(claude_config_dir_from(provider_env.clone(), Some(&relative), &cwd), Some(cwd.join("connection-config")));

    let user = claude_config_dir_from(provider_env, Some(&folder), &cwd).unwrap();
    let stamp = || claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]).unwrap();
    let mut previous = stamp();
    write_config(&global, "settings.json", "{}");
    write_config(&global, "rules/common/rule.md", "a");
    assert_eq!(stamp(), previous, "the global folder is not this connection's");
    for (name, contents) in [("settings.json", "{}"), ("settings.json", "{ }"), ("rules/common/rule.md", "a"), ("rules/common/rule.md", "ab")] {
        write_config(&own, name, contents);
        let next = stamp();
        assert_ne!(next, previous, "writing {name} in the connection's folder must start the next turn cold");
        previous = next;
    }
}

#[cfg(unix)]
#[test]
fn a_config_folder_walk_follows_symlinked_folders_once() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-walk-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let skills = root.join("skills");
    let external = root.join("external");
    std::fs::create_dir_all(skills.join("a")).unwrap();
    write_config(&external, "SKILL.md", "a");
    std::os::unix::fs::symlink(&skills, skills.join("a/loop")).unwrap();
    std::os::unix::fs::symlink(&external, skills.join("linked")).unwrap();
    let paths = |stamp: &Value| -> Vec<String> {
        stamp.as_array().unwrap().iter().filter_map(|item| item.get(0).and_then(Value::as_str).map(str::to_owned)).collect()
    };
    let before = config_dir_stamp(&skills).unwrap();
    let walked = paths(&before);
    assert!(walked.contains(&"a/loop".to_string()));
    assert!(!walked.iter().any(|path| path.starts_with("a/loop/")), "a link back to a visited folder is not walked: {walked:?}");
    assert!(walked.contains(&"linked/SKILL.md".to_string()), "a symlinked skill folder is walked: {walked:?}");
    write_config(&external, "SKILL.md", "ab");
    assert_ne!(config_dir_stamp(&skills).unwrap(), before, "editing a linked skill in place must start the next turn cold");
    assert_eq!(config_dir_stamp(&root.join("missing")), Some(Value::Null));
}

#[test]
fn a_config_walk_overflow_leaves_the_launch_without_a_warm_key() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-walk-cap-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let cwd = root.join("project");
    let user = root.join("user");
    let rules = cwd.join(".claude/rules");
    std::fs::create_dir_all(&rules).unwrap();
    let fingerprint = || claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]);
    let name = |index: usize| format!("f{index:04}.md");
    for index in (0..CONFIG_WALK_ENTRIES).rev() {
        std::fs::write(rules.join(name(index)), "x").unwrap();
    }
    let at_limit = config_dir_stamp(&rules).unwrap();
    let entries = at_limit.as_array().unwrap();
    assert_eq!(entries.len(), CONFIG_WALK_ENTRIES + 1, "the root and every entry up to the limit are stamped");
    assert_eq!(entries[1][0].as_str(), Some(name(0).as_str()));
    assert_eq!(entries[CONFIG_WALK_ENTRIES][0].as_str(), Some(name(CONFIG_WALK_ENTRIES - 1).as_str()));
    assert_eq!(config_dir_stamp(&rules), Some(at_limit));
    assert!(fingerprint().is_some());

    write_config(&rules, &name(CONFIG_WALK_ENTRIES), "x");
    assert_eq!(config_dir_stamp(&rules), None);
    assert_eq!(fingerprint(), None, "an oversized folder disables the warm key");

    std::fs::remove_file(rules.join(name(CONFIG_WALK_ENTRIES))).unwrap();
    std::fs::remove_file(rules.join(name(CONFIG_WALK_ENTRIES - 1))).unwrap();
    let nested = rules.join("nested");
    std::fs::create_dir(&nested).unwrap();
    assert!(config_dir_stamp(&rules).is_some(), "an empty directory at the limit fits");
    write_config(&nested, "rule.md", "x");
    assert_eq!(config_dir_stamp(&rules), None);
    assert_eq!(fingerprint(), None, "nested entries share the walk budget");
}

/// `skills` skill folders, each with a `SKILL.md` and `files` supporting files in a
/// `references` folder (all within the walk depth), under `root/skills`. Returns the folder.
fn skills_tree(root: &Path, skills: usize, files: usize) -> PathBuf {
    let folder = root.join("skills");
    for skill in 0..skills {
        let dir = folder.join(format!("skill-{skill:03}"));
        write_config(&dir, "SKILL.md", "---\nname: x\n---\n");
        for file in 0..files {
            write_config(&dir, &format!("references/file-{file:03}.md"), "x");
        }
    }
    folder
}

/// Entries of a walk on disk below `folder` (not counting `folder` itself).
fn tree_entries(folder: &Path) -> usize {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            1 + if path.is_dir() { tree_entries(&path) } else { 0 }
        })
        .sum()
}

#[test]
fn a_real_sized_skills_folder_keeps_a_warm_key_and_stamps_quickly() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-skills-big-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let (cwd, user) = (root.join("project"), root.join("user"));
    std::fs::create_dir_all(&cwd).unwrap();
    // 40 skills with 24 supporting files each: 40 folders, 40 SKILL.md, 40 references folders
    // and 960 files, past the walk budget if every entry were stamped.
    let skills = skills_tree(&user, 40, 24);
    let on_disk = tree_entries(&skills);
    assert!(on_disk > CONFIG_WALK_ENTRIES, "{on_disk} entries on disk");
    assert_eq!(config_dir_stamp(&skills), None, "a full walk of this tree is past the budget");
    let started = std::time::Instant::now();
    let stamp = skills_dir_stamp(&skills).expect("a skills folder of this size keeps its warm key");
    let elapsed = started.elapsed();
    eprintln!("skills_dir_stamp over {on_disk} entries: {elapsed:?}");
    assert_eq!(stamp.as_array().unwrap().len(), 1 + 40 * 2, "the root, each skill folder and its SKILL.md");
    assert!(claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]).is_some());
    // The same tree as a project's `.claude/skills` keeps its key too.
    let project_skills = skills_tree(&cwd.join(".claude"), 40, 24);
    assert!(tree_entries(&project_skills) > CONFIG_WALK_ENTRIES);
    assert!(claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]).is_some());
}

#[test]
fn skill_md_edits_and_skill_adds_removes_and_renames_change_the_skills_stamp() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-skills-edit-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let (cwd, user) = (root.join("project"), root.join("user"));
    std::fs::create_dir_all(&cwd).unwrap();
    let skills = skills_tree(&user, 30, 30);
    let stamp = || claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]).unwrap();
    let mut previous = stamp();
    assert_eq!(stamp(), previous, "an unchanged folder keeps its stamp");

    // Every write changes the byte length, so coarse mtime granularity cannot hide it.
    write_config(&skills, "skill-007/SKILL.md", "---\nname: edited\n---\n");
    let edited = stamp();
    assert_ne!(edited, previous, "editing a SKILL.md must start the next turn cold");
    previous = edited;

    write_config(&skills, "skill-new/SKILL.md", "x");
    let added = stamp();
    assert_ne!(added, previous, "adding a skill must start the next turn cold");
    previous = added;

    std::fs::rename(skills.join("skill-new"), skills.join("skill-renamed")).unwrap();
    let renamed = stamp();
    assert_ne!(renamed, previous, "renaming a skill must start the next turn cold");
    previous = renamed;

    std::fs::remove_dir_all(skills.join("skill-003")).unwrap();
    let removed = stamp();
    assert_ne!(removed, previous, "removing a skill must start the next turn cold");
    previous = removed;

    // A supporting file is read when the skill runs, not at startup: editing one in place
    // keeps the key, while adding one beside SKILL.md changes the skill folder's own mtime.
    write_config(&skills, "skill-001/references/file-000.md", "edited in place");
    assert_eq!(stamp(), previous, "a skill's nested supporting file is not stamped");
    write_config(&skills, "skill-001/helper.py", "print()");
    assert_ne!(stamp(), previous, "a file added at the top of a skill folder changes its stamp");
}

#[cfg(unix)]
#[test]
fn a_skills_folder_stamps_linked_skills_and_walks_skill_categories() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-skills-links-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let skills = root.join("skills");
    let external = root.join("external");
    write_config(&external, "SKILL.md", "a");
    write_config(&skills, "category/nested/SKILL.md", "a");
    std::fs::create_dir_all(skills.join("loop-holder")).unwrap();
    std::os::unix::fs::symlink(&skills, skills.join("loop-holder/loop")).unwrap();
    std::os::unix::fs::symlink(&external, skills.join("linked")).unwrap();
    let paths = |stamp: &Value| -> Vec<String> {
        stamp.as_array().unwrap().iter().filter_map(|item| item.get(0).and_then(Value::as_str).map(str::to_owned)).collect()
    };
    let before = skills_dir_stamp(&skills).unwrap();
    let walked = paths(&before);
    assert!(walked.contains(&"linked/SKILL.md".to_string()), "a symlinked skill's SKILL.md is stamped: {walked:?}");
    assert!(walked.contains(&"category/nested/SKILL.md".to_string()), "a folder without SKILL.md is walked: {walked:?}");
    assert!(walked.contains(&"loop-holder/loop".to_string()));
    assert!(!walked.iter().any(|path| path.starts_with("loop-holder/loop/")), "a link back to the skills folder is not walked: {walked:?}");

    write_config(&external, "SKILL.md", "ab");
    let linked = skills_dir_stamp(&skills).unwrap();
    assert_ne!(linked, before, "editing a linked skill's SKILL.md in place must start the next turn cold");
    write_config(&skills, "category/nested/SKILL.md", "ab");
    assert_ne!(skills_dir_stamp(&skills).unwrap(), linked, "editing a categorised skill must start the next turn cold");
    assert_eq!(skills_dir_stamp(&root.join("missing")), Some(Value::Null));
}

#[test]
fn a_pathological_skills_folder_still_leaves_the_launch_without_a_warm_key() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-skills-cap-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let (cwd, user) = (root.join("project"), root.join("user"));
    std::fs::create_dir_all(&cwd).unwrap();
    let skills = user.join("skills");
    std::fs::create_dir_all(&skills).unwrap();
    for index in 0..=CONFIG_WALK_ENTRIES {
        std::fs::write(skills.join(format!("loose-{index:04}.md")), "x").unwrap();
    }
    assert_eq!(skills_dir_stamp(&skills), None);
    assert_eq!(claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&user), None, &[]), None);
    // Each skill folder costs two entries (itself and its SKILL.md), sharing the same budget.
    std::fs::remove_dir_all(&skills).unwrap();
    skills_tree(&user, CONFIG_WALK_ENTRIES / 2 + 1, 0);
    assert_eq!(skills_dir_stamp(&skills), None);
}

#[test]
fn unit_tests_key_against_a_hermetic_home_not_the_developers_claude_folder() {
    let home = test_home();
    assert!(home.starts_with(std::env::temp_dir()), "{home:?}");
    assert!(!home.exists(), "the test home is never created: {home:?}");
    let config = crate::providers::tests::config("claude");
    let claude = home.join(".claude");
    // The launch key ends with the macOS managed-preferences stamp, `null` in unit tests.
    let with_preferences = |stamps: Option<Vec<Value>>| {
        stamps.map(|mut stamps| {
            stamps.push(Value::Null);
            stamps
        })
    };
    assert_eq!(
        claude_config_fingerprint(&config, None),
        with_preferences(claude_config_fingerprint_with(&config.cwd, UserConfigRoot::Resolved(&claude), Some(&claude), &[])),
        "the key resolves the test home, with no inherited CLAUDE_CONFIG_DIR, host managed settings or managed preferences"
    );
    // A saved or connection folder still wins over the test home, as at launch.
    let root = std::env::temp_dir().join(format!("pandacode-warm-hermetic-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let own = root.join("own");
    write_config(&own, "settings.json", "{}");
    let folder = crate::connections::Connection {
        id: "work".into(),
        provider: "claude".into(),
        name: "Work".into(),
        config_dir: Some(own.to_string_lossy().into_owned()),
        ..Default::default()
    };
    assert_eq!(
        claude_config_fingerprint(&config, Some(&folder)),
        with_preferences(claude_config_fingerprint_with(&config.cwd, UserConfigRoot::Resolved(&own), Some(&claude), &[])),
    );
}

#[test]
fn an_empty_claude_config_dir_fingerprints_the_cwd_and_home_claude_folders() {
    let root = std::env::temp_dir().join(format!("pandacode-warm-empty-config-{}", uuid::Uuid::new_v4().simple()));
    let _cleanup = TempDir(root.clone());
    let (cwd, home) = (root.join("project"), root.join("home/.claude"));
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    // `CLAUDE_CONFIG_DIR=""` makes Claude Code read user config relative to `cwd`, with legacy
    // paths under `~/.claude`; unset resolves to `~/.claude`.
    let empty = || claude_config_fingerprint_with(&cwd, UserConfigRoot::EmptyConfigDir, Some(&home), &[]).unwrap();
    let unset = || claude_config_fingerprint_with(&cwd, UserConfigRoot::Resolved(&home), Some(&home), &[]).unwrap();
    let mut previous = empty();
    assert_eq!(previous, empty(), "unchanged config files keep the key");
    assert_ne!(previous, unset(), "an empty CLAUDE_CONFIG_DIR never shares a spare with an unset one");
    for (name, contents) in [
        ("settings.json", "{}"),
        ("settings.local.json", "{}"),
        ("skills/a/SKILL.md", "a"),
        ("agents/a.md", "a"),
        ("commands/a.md", "a"),
        ("rules/a.md", "a"),
    ] {
        write_config(&cwd, name, contents);
        let next = empty();
        assert_ne!(next, previous, "writing <cwd>/{name} with an empty CLAUDE_CONFIG_DIR must start the next turn cold");
        previous = next;
    }
    for (name, contents) in [
        ("settings.json", "{}"),
        ("settings.local.json", "{}"),
        ("skills/a/SKILL.md", "a"),
        ("agents/a.md", "a"),
        ("commands/a.md", "a"),
    ] {
        write_config(&home, name, contents);
        let next = empty();
        assert_ne!(next, previous, "writing ~/.claude/{name} with an empty CLAUDE_CONFIG_DIR must start the next turn cold");
        previous = next;
    }
    // Two `<cwd>` and `<home>/.claude` user stamps, under a marker no unset variable carries.
    assert_eq!(previous.first(), Some(&json!("empty-config-dir")));
    assert_eq!(unset().first(), Some(&json!("resolved")));
    assert_eq!(
        claude_config_fingerprint_with(&cwd, UserConfigRoot::EmptyConfigDir, None, &[]),
        None,
        "an empty CLAUDE_CONFIG_DIR with no known home starts no spare"
    );
}
