use super::{claude_restricts_reads_with, read_deny_rules, settings_restrict_reads};
use crate::connections::Launch;
use serde_json::json;
use std::path::PathBuf;

/// A temporary Claude config folder and project with no repository; removed on drop.
struct Folders {
    base: PathBuf,
}
impl Folders {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!("pandacode-claude-plugins-{}", crate::storage::id()));
        std::fs::create_dir_all(base.join("config")).unwrap();
        std::fs::create_dir_all(base.join("project/.claude")).unwrap();
        Self { base }
    }
    fn config(&self) -> PathBuf {
        self.base.join("config")
    }
    fn project(&self) -> PathBuf {
        self.base.join("project")
    }
}
impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn launch(args: &[&str]) -> Launch {
    Launch { executable: None, args: args.iter().map(|arg| (*arg).into()).collect(), env: vec![], secrets: vec![] }
}

fn launch_restricts(provider: &str, folders: &Folders, args: &[&str]) -> bool {
    let cwd = folders.project();
    claude_restricts_reads_with(provider, &cwd, || [Ok(Some(launch(args)))], || false, |_| Some(folders.config()))
}

#[test]
fn enabled_plugins_withhold_explore() {
    for value in [json!(true), json!("yes"), json!(1), json!(-1.5), json!([]), json!({}), json!({"hooks":false})] {
        let settings = json!({"enabledPlugins":{"guard@market": false, "other@market": value}});
        assert!(settings_restrict_reads(&settings), "{value}");
    }
}

#[test]
fn malformed_enabled_plugins_fail_closed() {
    for plugins in [json!(true), json!("guard@market"), json!(["guard@market"]), json!(1)] {
        assert!(settings_restrict_reads(&json!({"enabledPlugins":plugins})), "{plugins}");
    }
}

#[test]
fn disabled_or_absent_plugins_leave_explore_available() {
    for plugins in [json!(null), json!({}), json!({"a@m":false,"b@m":null,"c@m":0,"d@m":"","e@m":0.0})] {
        assert!(!settings_restrict_reads(&json!({"enabledPlugins":plugins})), "{plugins}");
    }
}

#[test]
fn enabled_plugins_in_user_or_project_settings_files_withhold_explore() {
    for user in [true, false] {
        for file in ["settings.json", "settings.local.json"] {
            let folders = Folders::new();
            assert!(!read_deny_rules(&folders.config(), &folders.project()), "baseline");
            let dir = if user { folders.config() } else { folders.project().join(".claude") };
            std::fs::write(dir.join(file), r#"{"enabledPlugins":{"guard@market":true}}"#).unwrap();
            assert!(read_deny_rules(&folders.config(), &folders.project()), "{file} user={user}");
        }
    }
}

#[test]
fn plugin_dir_and_agents_connection_flags_withhold_explore() {
    let folders = Folders::new();
    for provider in ["claude", "glm"] {
        assert!(!launch_restricts(provider, &folders, &["--model", "opus"]), "{provider} baseline");
        for args in [&["--plugin-dir", "/plugins/guard"][..], &["--plugin-dir=/plugins/guard"],
            &["--agents", r#"{"reviewer":{}}"#], &[r#"--agents={"reviewer":{}}"#]] {
            assert!(launch_restricts(provider, &folders, args), "{provider} {args:?}");
        }
    }
}
