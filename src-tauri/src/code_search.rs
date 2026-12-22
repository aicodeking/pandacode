//! Optional local code search through the third-party `codedb` CLI. One
//! bounded, read-only process per query: no daemon, no index service and no
//! telemetry (`CODEDB_NO_TELEMETRY=1`). When codedb is not installed the tool
//! says so, and agents keep their harness's own search tools.
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crate::workspace::{checked, run_process};

static INSTALLING: AtomicBool = AtomicBool::new(false);

const MISSING: &str = "codedb is not installed, so pandacode_code_search is unavailable. Install it from PandaCode Settings → Tools → Add-ons (Code search row), or run `npm install -g codedeebee`, or use the harness's own file search tools instead.";
const CODEDB_INSTALL: &str = "npm install -g codedeebee";
const QUERY_MAX: usize = 4096;
const OUTPUT_LIMIT: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Locates codedb where an interactive shell would find it, including common
/// per-user installation folders, even when PandaCode was opened from Finder
/// with a minimal PATH.
pub(crate) fn executable() -> Option<PathBuf> {
    crate::providers::tool_path("codedb")
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodeSearchInfo {
    id: &'static str,
    name: &'static str,
    installed: bool,
    version: String,
    install: &'static str,
    installable: bool,
    path: String,
}

fn probe_version(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command.arg("--version");
    let output = run_process(command, "codedb", 4096, Duration::from_secs(8))
        .ok()
        .filter(|output| output.status.success())
        .or_else(|| {
            let mut command = Command::new(path);
            command.arg("version");
            run_process(command, "codedb", 4096, Duration::from_secs(8))
                .ok()
                .filter(|output| output.status.success())
        })?;
    Some(crate::token_saver::version_line(&String::from_utf8_lossy(
        &output.stdout.bytes,
    )))
}

pub(crate) fn status() -> CodeSearchInfo {
    let path = executable();
    let version = path.as_deref().and_then(probe_version);
    CodeSearchInfo {
        id: "codedb",
        name: "Code search",
        installed: version.is_some(),
        version: version.unwrap_or_default(),
        install: CODEDB_INSTALL,
        installable: true,
        path: path.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

#[tauri::command]
pub async fn code_search_status() -> crate::Result<CodeSearchInfo> {
    crate::blocking(|| Ok(status())).await
}

#[tauri::command]
pub async fn code_search_install() -> crate::Result<CodeSearchInfo> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("Code search is already being installed.".into());
    }
    let result = crate::blocking(|| {
        let current = status();
        if current.installed {
            return Ok(current);
        }
        let npm = crate::providers::tool_path("npm").ok_or_else(|| {
            format!(
                "Node.js and npm are needed to install Code search. Run `{CODEDB_INSTALL}` after installing Node.js."
            )
        })?;
        let mut command = Command::new(npm);
        command
            .args(["install", "--global", "codedeebee"])
            .env("npm_config_yes", "true")
            .env("npm_config_update_notifier", "false")
            .env("npm_config_fund", "false")
            .env("NONINTERACTIVE", "1");
        checked(run_process(command, "npm", 1024 * 1024, Duration::from_secs(600))?)
            .map_err(|error| format!("Could not install Code search: {}", error.lines().last().unwrap_or(&error)))?;
        let installed = status();
        if !installed.installed {
            return Err("npm finished, but codedb was not found afterwards. Check that its bin folder is on PATH.".into());
        }
        Ok(installed)
    })
    .await;
    INSTALLING.store(false, Ordering::SeqCst);
    result
}

pub(crate) fn search(root: &Path, query: &str, symbols: bool) -> Result<Value, String> {
    search_with(executable().as_deref(), root, query, symbols)
}

fn search_with(
    binary: Option<&Path>,
    root: &Path,
    query: &str,
    symbols: bool,
) -> Result<Value, String> {
    let query = query.trim();
    if query.is_empty() || query.len() >= QUERY_MAX {
        return Err(format!("query must be 1..{} bytes", QUERY_MAX - 1));
    }
    let binary = binary.ok_or_else(|| MISSING.to_owned())?;
    let command_name = if symbols { "find" } else { "search" };
    let mut command = Command::new(binary);
    command
        .arg(root)
        .arg(command_name)
        .arg("--no-telemetry")
        .arg("--")
        .arg(query)
        .env("CODEDB_NO_TELEMETRY", "1")
        .env("CODEDB_NO_CLI_DAEMON", "1")
        .current_dir(root);
    let output = run_process(command, "codedb", OUTPUT_LIMIT, TIMEOUT)?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr.bytes);
        let reason = reason.trim();
        return Err(if reason.is_empty() {
            format!("codedb {command_name} failed.")
        } else {
            format!("codedb {command_name} failed: {reason}")
        });
    }
    let results = String::from_utf8_lossy(&output.stdout.bytes);
    Ok(json!({
        "query": query,
        "symbols": symbols,
        "truncated": output.stdout.truncated,
        "results": results.trim_end(),
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn fake(path: &Path, body: &str) {
        fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Shadows `super::search_with`: on Linux a parallel test's fork can briefly inherit the
    /// fake script's write fd, so exec fails with ETXTBSY until that child execs. Retry it.
    fn search_with(
        binary: Option<&Path>,
        root: &Path,
        query: &str,
        symbols: bool,
    ) -> Result<Value, String> {
        for _ in 0..50 {
            match super::search_with(binary, root, query, symbols) {
                Err(error) if error.contains("os error 26") => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                result => return result,
            }
        }
        super::search_with(binary, root, query, symbols)
    }

    /// A private scratch directory per test; no tempfile dependency.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("pandacode-code-search-{name}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn search_runs_the_codedb_cli_on_the_checkout_without_telemetry() {
        let temp = Scratch::new("argv");
        let codedb = temp.path().join("codedb");
        let marker = temp.path().join("args");
        fake(
            &codedb,
            &format!(
                "printf '%s|%s|%s|%s|%s|%s|%s' \"$1\" \"$2\" \"$3\" \"$4\" \"$5\" \"$CODEDB_NO_TELEMETRY\" \"$CODEDB_NO_CLI_DAEMON\" > '{}'\nprintf 'src/main.rs:1  fn main()'",
                marker.display()
            ),
        );
        let report =
            search_with(Some(&codedb), temp.path(), "  hello  ", false).unwrap();
        assert_eq!(
            fs::read_to_string(&marker).unwrap(),
            format!("{}|search|--no-telemetry|--|hello|1|1", temp.path().display())
        );
        assert_eq!(report["query"], "hello");
        assert_eq!(report["symbols"], false);
        assert_eq!(report["truncated"], false);
        assert_eq!(report["results"], "src/main.rs:1  fn main()");
    }

    #[test]
    fn symbol_queries_use_find() {
        let temp = Scratch::new("find-flag");
        let codedb = temp.path().join("codedb");
        let marker = temp.path().join("args");
        fake(
            &codedb,
            &format!("printf '%s' \"$2\" > '{}'", marker.display()),
        );
        let report = search_with(Some(&codedb), temp.path(), "main", true).unwrap();
        assert_eq!(fs::read_to_string(&marker).unwrap(), "find");
        assert_eq!(report["symbols"], true);
    }

    #[test]
    fn queries_are_bounded() {
        let temp = Scratch::new("bounded");
        let error = |query: &str| {
            search_with(None, temp.path(), query, false)
                .unwrap_err()
        };
        assert!(error("").contains("query must be"), "empty");
        assert!(error("   ").contains("query must be"), "blank");
        assert!(error(&"x".repeat(QUERY_MAX)).contains("query must be"), "long");
    }

    #[test]
    fn missing_codedb_reports_the_remedy() {
        let temp = Scratch::new("missing");
        let error = search_with(None, temp.path(), "main", false).unwrap_err();
        assert!(error.contains("codedb is not installed"), "{error}");
    }

    #[test]
    fn failures_carry_the_codedb_reason() {
        let temp = Scratch::new("failures");
        let codedb = temp.path().join("codedb");
        fake(&codedb, "echo '  index is locked  ' >&2\nexit 2");
        let error = search_with(Some(&codedb), temp.path(), "main", false).unwrap_err();
        assert_eq!(error, "codedb search failed: index is locked");
        fake(&codedb, "exit 3");
        let error = search_with(Some(&codedb), temp.path(), "main", false).unwrap_err();
        assert_eq!(error, "codedb search failed.");
    }

    #[test]
    fn oversized_results_are_truncated_with_a_flag() {
        let temp = Scratch::new("truncated");
        let codedb = temp.path().join("codedb");
        fake(&codedb, "yes 'src/main.rs:1  fn main()' | head -c 80000");
        let report = search_with(Some(&codedb), temp.path(), "main", false).unwrap();
        assert_eq!(report["truncated"], true);
        assert_eq!(report["results"].as_str().unwrap().len(), OUTPUT_LIMIT);
    }
}
