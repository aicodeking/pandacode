//! Token saver: detects optional local tools the per-thread saver can lean on.
//! The saver itself is prompt guidance assembled by the window; nothing here runs an agent.
use serde::Serialize;
use std::{path::{Path, PathBuf}, process::Command, sync::atomic::{AtomicBool, Ordering}, time::Duration};

use crate::workspace::{checked, run_process};

static INSTALLING: AtomicBool = AtomicBool::new(false);

/// How a tool gets onto the machine. `Manual` tools are never installed by the app: the panel
/// shows the command and the user runs it.
#[derive(Debug, Clone, Copy)]
// Npm and Manual are the install kinds the packs added next use; keeping them here means a new
// tool never reopens this enum.
#[allow(dead_code)]
pub enum Install {
    Brew(&'static str),
    Npm(&'static str),
    Manual(&'static str),
}

impl Install {
    /// The full command a person runs, shown in the panel and used in error messages.
    pub fn command(self) -> String {
        match self {
            Install::Brew(formula) => format!("brew install {formula}"),
            Install::Npm(package) => format!("npm install -g {package}"),
            Install::Manual(command) => command.to_string(),
        }
    }

    /// Whether the panel may run this install itself.
    pub fn installable(self) -> bool {
        !matches!(self, Install::Manual(_))
    }
}

/// One optional local tool a pack can require. Add a row here and a pack in `src/token-saver.ts`.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    /// The arguments that print the version. Most CLIs answer `--version`; one that only has a
    /// `version` subcommand refuses the flag, which must not read as "not installed" (#649).
    pub version_args: &'static [&'static str],
    pub install: Install,
}

/// Every tool the token saver can lean on. Keep ids in step with `TOOL_IDS` in `src/saver-tools.ts`.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec { id: "rtk", name: "RTK", binary: "rtk", version_args: &["--version"], install: Install::Brew("rtk") },
    ToolSpec { id: "gortex", name: "Gortex", binary: "gortex", version_args: &["version"], install: Install::Manual("curl -fsSL https://get.gortex.dev | sh") },
    ToolSpec { id: "pxpipe", name: "pxpipe", binary: "pxpipe", version_args: &["--version"], install: Install::Npm("pxpipe-proxy") },
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub installed: bool,
    pub version: String,
    /// The full install command, so the panel needs no package-manager knowledge.
    pub install: String,
    pub installable: bool,
    /// The detected executable, for guidance that names it. Never sent over Connect.
    pub path: String,
}

#[derive(Debug, Serialize, Default)]
pub struct Tools {
    pub tools: Vec<ToolInfo>,
}

/// A CLI from the user's PATH or a standard Homebrew prefix; GUI launches miss shell PATHs.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = std::env::var_os("HOME") {
        dirs.extend([".local/bin", ".cargo/bin"].map(|dir| Path::new(&home).join(dir)));
    }
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    dirs.into_iter().map(|dir| dir.join(&file)).find(|path| path.is_file())
}

/// `rtk 0.37.1` → `0.37.1`; a bare `0.16.0` stays as printed. Anything else stays as printed too.
pub fn version_line(output: &str) -> String {
    let line = output.lines().next().unwrap_or_default().trim();
    line.split_whitespace().last().unwrap_or(line).to_string()
}

/// Runs the tool's version command and returns the executable and printed version when it answers.
fn probe(binary: &str, version_args: &[&str]) -> Option<(PathBuf, String)> {
    let path = find_tool(binary)?;
    probe_path(binary, &path, version_args)
}

/// Runs one executable's version command. The arguments come from the tool's own `ToolSpec`, because
/// a CLI with only a `version` subcommand exits non-zero for `--version` while being installed.
fn probe_path(binary: &str, path: &Path, version_args: &[&str]) -> Option<(PathBuf, String)> {
    let mut command = Command::new(path);
    command.args(version_args);
    let output = run_process(command, binary, 4096, Duration::from_secs(8)).ok()?;
    output.status.success().then(|| (path.to_path_buf(), version_line(&String::from_utf8_lossy(&output.stdout.bytes))))
}

fn detect() -> Tools {
    let tools = TOOLS.iter().map(|spec| {
        let found = probe(spec.binary, spec.version_args);
        ToolInfo {
            id: spec.id,
            name: spec.name,
            installed: found.is_some(),
            version: found.as_ref().map(|(_, version)| version.clone()).unwrap_or_default(),
            install: spec.install.command(),
            installable: spec.install.installable(),
            path: found.map(|(path, _)| path.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }).collect();
    Tools { tools }
}

fn installed(tools: &Tools, id: &str) -> bool {
    tools.tools.iter().any(|tool| tool.id == id && tool.installed)
}

fn install_brew(spec: ToolSpec, formula: &str) -> crate::Result<Tools> {
    let brew = find_tool("brew").ok_or_else(|| format!("Homebrew is needed to install {}. Install Homebrew from brew.sh, or run `{}` another way.", spec.name, spec.install.command()))?;
    let mut command = Command::new(brew);
    command
        .args(["install", formula])
        .env("HOMEBREW_NO_AUTO_UPDATE", "1")
        .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .env("NONINTERACTIVE", "1");
    checked(run_process(command, "Homebrew", 1024 * 1024, Duration::from_secs(600))?)
        .map_err(|error| format!("Could not install {}: {}", spec.name, error.lines().last().unwrap_or(&error)))?;
    finish(spec, "Homebrew")
}

fn install_npm(spec: ToolSpec, package: &str) -> crate::Result<Tools> {
    let npm = find_tool("npm").ok_or_else(|| format!("Node.js and npm are needed to install {}. Install Node.js, or run `{}` another way.", spec.name, spec.install.command()))?;
    let mut command = Command::new(npm);
    command
        .args(["install", "--global", package])
        .env("npm_config_yes", "true")
        .env("npm_config_update_notifier", "false")
        .env("npm_config_fund", "false")
        .env("NONINTERACTIVE", "1");
    checked(run_process(command, "npm", 1024 * 1024, Duration::from_secs(600))?)
        .map_err(|error| format!("Could not install {}: {}", spec.name, error.lines().last().unwrap_or(&error)))?;
    finish(spec, "npm")
}

/// Re-detects after a package manager finished, so a tool it could not find is an error, not a lie.
fn finish(spec: ToolSpec, manager: &str) -> crate::Result<Tools> {
    let tools = detect();
    if !installed(&tools, spec.id) {
        return Err(format!("{manager} finished, but {} was not found afterwards. Check that its bin folder is on PATH.", spec.binary));
    }
    Ok(tools)
}

/// Install a tool a pack needs, one at a time. Manual tools answer with their command instead.
#[tauri::command]
pub async fn token_saver_install(tool: String) -> crate::Result<Tools> {
    let Some(found) = TOOLS.iter().find(|spec| spec.id == tool) else {
        return Err("Unknown tool.".into());
    };
    let spec = *found;
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("A token-saver tool is already being installed.".into());
    }
    let result = crate::blocking(move || {
        let tools = detect();
        if installed(&tools, spec.id) {
            return Ok(tools);
        }
        match spec.install {
            Install::Brew(formula) => install_brew(spec, formula),
            Install::Npm(package) => install_npm(spec, package),
            Install::Manual(command) => Err(format!("Install {} with `{command}`, then reopen the token saver.", spec.name)),
        }
    })
    .await;
    INSTALLING.store(false, Ordering::SeqCst);
    result
}

#[tauri::command]
pub async fn token_saver_tools() -> crate::Result<Tools> {
    crate::blocking(|| Ok(detect())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_the_first_line() {
        assert_eq!(version_line("rtk 0.37.1\nmore"), "0.37.1");
        assert_eq!(version_line("0.16.0\n"), "0.16.0");
        assert_eq!(version_line(""), "");
    }

    #[test]
    fn every_tool_is_described_once_and_has_a_command() {
        let mut ids: Vec<_> = TOOLS.iter().map(|spec| spec.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), TOOLS.len(), "tool ids must be unique");
        for spec in TOOLS {
            assert!(!spec.name.is_empty(), "{}", spec.id);
            assert!(!spec.version_args.is_empty(), "{}", spec.id);
            assert!(!spec.install.command().is_empty(), "{}", spec.id);
        }
        for spec in TOOLS.iter().filter(|spec| spec.install.installable()) {
            assert!(matches!(spec.install, Install::Brew(_) | Install::Npm(_)), "{}", spec.id);
        }
    }

    #[test]
    fn a_missing_tool_is_not_found() {
        assert!(probe("pandacode-no-such-tool-for-tests", &["--version"]).is_none());
    }

    #[test]
    fn gortex_is_probed_with_its_version_subcommand() {
        // #649: `gortex --version` exits 1 ("unknown flag: --version"); `gortex version` exits 0.
        let gortex = TOOLS.iter().find(|spec| spec.id == "gortex").expect("gortex spec");
        assert_eq!(gortex.version_args, ["version"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_that_answers_only_its_version_subcommand_is_detected() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("pandacode-version-probe-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("gortex-fixture");
        std::fs::write(&path, "#!/bin/sh\nif [ \"$1\" = version ]; then echo 'gortex v0.64.12+824fbf7'; exit 0; fi\necho 'Error: unknown flag: --version' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(probe_path("gortex-fixture", &path, &["--version"]).is_none(), "the flag gortex refuses");
        let (found, version) = probe_path("gortex-fixture", &path, &["version"]).expect("the subcommand gortex answers");
        assert_eq!(found, path);
        assert_eq!(version, "v0.64.12+824fbf7");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn only_known_tools_install_and_one_at_a_time() {
        let unknown = tauri::async_runtime::block_on(token_saver_install("curl".into())).unwrap_err();
        assert_eq!(unknown, "Unknown tool.");
        INSTALLING.store(true, Ordering::SeqCst);
        let busy = tauri::async_runtime::block_on(token_saver_install("rtk".into())).unwrap_err();
        assert!(busy.contains("already being installed"), "{busy}");
        INSTALLING.store(false, Ordering::SeqCst);
    }
}
