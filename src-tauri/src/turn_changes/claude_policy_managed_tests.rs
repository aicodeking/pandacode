//! macOS managed preferences (`com.anthropic.claudecode`, installed by MDM configuration
//! profiles) through the same host match the managed settings files use: their presence alone
//! withholds the explorer and stops relying on the edit-approval wait.
use super::{
    claude_allows_edits_with, claude_restricts_reads_with, edits_wait_for_run_using,
    managed_entry_restricts_reads, managed_path_may_allow,
};
use crate::claude_roots::managed_settings_match_with;
use std::path::{Path, PathBuf};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir()
            .join(format!("pandacode-managed-prefs-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A host whose managed settings file is absent, with `preferences` as its macOS folder.
fn host(scratch: &Scratch, preferences: &Path) -> (Vec<PathBuf>, PathBuf) {
    (vec![scratch.0.join("ClaudeCode").join("managed-settings.json")], preferences.to_path_buf())
}

fn restricts_reads(provider: &str, cwd: &Path, paths: &[PathBuf], preferences: &Path) -> bool {
    claude_restricts_reads_with(
        provider,
        cwd,
        || [Ok(None)],
        || managed_settings_match_with(Some(paths.to_vec()), Some(preferences), managed_entry_restricts_reads),
        |_| Some(cwd.join("no-claude-config")),
    )
}

fn edits_wait(provider: &str, paths: &[PathBuf], preferences: &Path) -> bool {
    let config = crate::providers::RunConfig { mode: "ask".into(), ..crate::providers::tests::config(provider) };
    edits_wait_for_run_using(&config, |config| {
        claude_allows_edits_with(
            config,
            || false,
            || None,
            || managed_settings_match_with(Some(paths.to_vec()), Some(preferences), managed_path_may_allow),
            || panic!("relay config"),
        )
    })
}

#[test]
fn a_machine_profile_withholds_the_explorer_and_the_edit_wait() {
    let scratch = Scratch::new("machine");
    let cwd = scratch.0.join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let (paths, preferences) = host(&scratch, &scratch.0.join("Managed Preferences"));
    for provider in ["claude", "glm"] {
        assert!(!restricts_reads(provider, &cwd, &paths, &preferences), "{provider}: no profile");
    }
    assert!(edits_wait("glm", &paths, &preferences), "no profile: the relay's edits wait");
    std::fs::create_dir_all(&preferences).unwrap();
    std::fs::write(preferences.join("com.anthropic.claudecode.plist"), "<plist/>").unwrap();
    for provider in ["claude", "glm"] {
        assert!(restricts_reads(provider, &cwd, &paths, &preferences), "{provider}: machine profile");
    }
    assert!(!edits_wait("glm", &paths, &preferences), "a profile may allow edits");
    // Other harnesses are unaffected by Claude Code's managed preferences.
    assert!(!restricts_reads("codex", &cwd, &paths, &preferences));
}

#[test]
fn a_per_user_profile_counts_too() {
    let scratch = Scratch::new("user");
    let cwd = scratch.0.join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let (paths, preferences) = host(&scratch, &scratch.0.join("Managed Preferences"));
    std::fs::create_dir_all(preferences.join("someone")).unwrap();
    std::fs::write(preferences.join("someone").join("com.apple.dock.plist"), "").unwrap();
    assert!(!restricts_reads("claude", &cwd, &paths, &preferences), "another domain does not count");
    std::fs::write(preferences.join("someone").join("com.anthropic.claudecode.plist"), "").unwrap();
    assert!(restricts_reads("claude", &cwd, &paths, &preferences));
    assert!(!edits_wait("glm", &paths, &preferences));
}
