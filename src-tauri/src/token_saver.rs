//! Token saver: detects optional local tools the per-thread saver can lean on, and builds the
//! pack guidance team workers get from `src/token-saver-packs.json`, the text the window's
//! `src/token-saver.ts` also uses. Nothing here runs an agent.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::{Path, PathBuf}, process::Command, sync::{atomic::{AtomicBool, Ordering}, LazyLock}, time::Duration};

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
    pub install: Install,
}

/// Every tool the token saver can lean on. Keep ids in step with `TOOL_IDS` in `src/saver-tools.ts`.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec { id: "rtk", name: "RTK", binary: "rtk", install: Install::Brew("rtk") },
    ToolSpec { id: "gortex", name: "Gortex", binary: "gortex", install: Install::Manual("curl -fsSL https://get.gortex.dev | sh") },
    ToolSpec { id: "pxpipe", name: "pxpipe", binary: "pxpipe", install: Install::Npm("pxpipe-proxy") },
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
fn version_line(output: &str) -> String {
    let line = output.lines().next().unwrap_or_default().trim();
    line.split_whitespace().last().unwrap_or(line).to_string()
}

/// Runs `<binary> --version` and returns the executable and printed version when it answers.
fn probe(binary: &str) -> Option<(PathBuf, String)> {
    let path = find_tool(binary)?;
    let mut command = Command::new(&path);
    command.arg("--version");
    let output = run_process(command, binary, 4096, Duration::from_secs(8)).ok()?;
    output.status.success().then(|| (path, version_line(&String::from_utf8_lossy(&output.stdout.bytes))))
}

fn detect() -> Tools {
    let tools = TOOLS.iter().map(|spec| {
        let found = probe(spec.binary);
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

pub const HEADER: &str = "Response style (PandaCode token saver";
const PACKS: [&str; 4] = ["caveman", "lean-code", "quiet-tools", "rtk"];
const LEVELS: [&str; 3] = ["lite", "full", "ultra"];

#[derive(Deserialize)]
struct Texts {
    caveman: Caveman,
    /// A thread's style should reach the harness's own subagents too; never sent to workers.
    subagents: String,
    exceptions: String,
    guidance: Guidance,
}
#[derive(Deserialize)]
struct Caveman {
    lite: String,
    full: String,
    ultra: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Guidance {
    lean_code: String,
    quiet_tools: String,
    rtk: String,
}
/// The one copy of the pack text, shared with the window.
static TEXTS: LazyLock<Texts> = LazyLock::new(|| serde_json::from_str(include_str!("../../src/token-saver-packs.json")).expect("src/token-saver-packs.json"));

fn caveman(level: &str) -> &'static str {
    let caveman = &TEXTS.caveman;
    match level {
        "lite" => &caveman.lite,
        "ultra" => &caveman.ultra,
        _ => &caveman.full,
    }
}
fn pack_text(id: &str, level: &str) -> &'static str {
    let guidance = &TEXTS.guidance;
    match id {
        "caveman" => caveman(level),
        "lean-code" => &guidance.lean_code,
        "quiet-tools" => &guidance.quiet_tools,
        _ => &guidance.rtk,
    }
}

/// A thread's guidance for a set of packs, or an explicit switch-off; `guidance()` in the window.
/// An active style also asks the agent to pass it on to its own subagents. The window builds
/// thread blocks; this twin pins the shared text (`guidance_snapshot`).
#[cfg(test)]
pub fn guidance(packs: &[String], level: &str, rtk: bool) -> String {
    let packs: Vec<String> = packs.iter().filter(|id| *id != "rtk" || rtk).cloned().collect();
    compose(&packs, level, true)
}

/// A team worker's guidance: the same packs, without the subagent line (workers have none).
/// `rtk` is never checked for workers: its pack says to run a rejected command plainly.
pub fn worker_guidance(packs: &[String], level: &str) -> String {
    compose(packs, level, false)
}

fn compose(packs: &[String], level: &str, subagents: bool) -> String {
    if packs.is_empty() {
        return format!("{HEADER}): off. Answer in your normal style again.");
    }
    let mut lines: Vec<&str> = packs.iter().map(|id| pack_text(id, level)).collect();
    if packs.iter().any(|id| id == "caveman") {
        lines.push(&TEXTS.exceptions);
    }
    if subagents {
        lines.push(&TEXTS.subagents);
    }
    format!("{HEADER}, applies to this whole thread until changed; reader pays per token):\n{}", lines.join("\n\n"))
}

/// The packs a team worker runs with. Empty `packs` is an explicit "none".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub packs: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level: String,
    /// A follow-up turned off packs the worker's previous launch carried: its next launch says so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switch_off: bool,
}

impl Applied {
    /// Nothing to carry or say: a worker that never had packs.
    pub fn is_empty(&self) -> bool {
        self.packs.is_empty() && !self.switch_off
    }
    /// `quiet-tools+caveman/lite`, or `none`.
    pub fn label(&self) -> String {
        if self.packs.is_empty() {
            return "none".into();
        }
        let packs: Vec<String> = self.packs.iter().map(|id| if id == "caveman" { format!("caveman/{}", self.level) } else { id.clone() }).collect();
        packs.join("+")
    }
    /// The block for the worker's prompt.
    pub fn block(&self) -> String {
        format!("\n\n{}", worker_guidance(&self.packs, &self.level))
    }
}

/// An assignment's `tokenSaver`: `"none"` or `{packs, level}` (also as a JSON-encoded string),
/// in canonical pack order.
pub fn parse(value: &Value) -> Result<Applied, String> {
    match value.as_str() {
        Some("none") => return Ok(Applied::default()),
        Some(text) => if let Ok(object @ Value::Object(_)) = serde_json::from_str(text) {
            return parse(&object);
        },
        None => {}
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Request {
        packs: Vec<String>,
        level: Option<String>,
    }
    let request: Request = serde_json::from_value(value.clone()).map_err(|_| "tokenSaver is \"none\" or {\"packs\": [...], \"level\": \"lite\"|\"full\"|\"ultra\"}.".to_string())?;
    if let Some(unknown) = request.packs.iter().find(|id| !PACKS.contains(&id.as_str())) {
        return Err(format!("Unknown token saver pack {unknown:?}; use caveman, lean-code, quiet-tools or rtk."));
    }
    let caveman = request.packs.iter().any(|id| id == "caveman");
    let level = match request.level {
        Some(_) if !caveman => return Err("tokenSaver level applies only with caveman.".into()),
        Some(level) if !LEVELS.contains(&level.as_str()) => return Err("tokenSaver level is lite, full or ultra.".into()),
        Some(level) => level,
        None if caveman => "full".into(),
        None => String::new(),
    };
    let packs = PACKS.iter().filter(|id| request.packs.iter().any(|p| p == *id)).map(|id| id.to_string()).collect();
    Ok(Applied { packs, level, ..Default::default() })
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
            assert!(!spec.install.command().is_empty(), "{}", spec.id);
        }
        for spec in TOOLS.iter().filter(|spec| spec.install.installable()) {
            assert!(matches!(spec.install, Install::Brew(_) | Install::Npm(_)), "{}", spec.id);
        }
    }

    #[test]
    fn a_missing_tool_is_not_found() {
        assert!(probe("pandacode-no-such-tool-for-tests").is_none());
    }

    /// The only test that touches INSTALLING, so it never starts a real install.
    #[test]
    fn only_known_tools_install_and_one_at_a_time() {
        let unknown = tauri::async_runtime::block_on(token_saver_install("curl".into())).unwrap_err();
        assert_eq!(unknown, "Unknown tool.");
        INSTALLING.store(true, Ordering::SeqCst);
        let busy = tauri::async_runtime::block_on(token_saver_install("rtk".into())).unwrap_err();
        INSTALLING.store(false, Ordering::SeqCst);
        assert!(busy.contains("already being installed"), "{busy}");
    }

    #[test]
    fn assignments_name_known_packs_and_level_only_with_caveman() {
        let ok = parse(&serde_json::json!({"packs":["quiet-tools","caveman"],"level":"lite"})).unwrap();
        assert_eq!(ok.packs, ["caveman", "quiet-tools"]);
        assert_eq!(ok.label(), "caveman/lite+quiet-tools");
        assert_eq!(parse(&serde_json::json!({"packs":["caveman"]})).unwrap().level, "full");
        assert_eq!(parse(&serde_json::json!("none")).unwrap(), Applied::default());
        assert!(parse(&serde_json::json!({"packs":["verbose"]})).unwrap_err().contains("Unknown token saver pack"));
        assert!(parse(&serde_json::json!({"packs":["lean-code"],"level":"ultra"})).unwrap_err().contains("only with caveman"));
        assert!(parse(&serde_json::json!({"packs":["caveman"],"level":"max"})).is_err());
        assert!(parse(&serde_json::json!("off")).is_err());
        assert!(parse(&serde_json::json!({"packs":[],"extra":1})).is_err());
    }

    #[test]
    fn only_an_active_thread_style_asks_to_reach_subagents() {
        let packs = vec!["lean-code".to_string()];
        let thread = guidance(&packs, "full", false);
        assert!(thread.ends_with(&TEXTS.subagents) && thread.contains("Response style:"));
        let worker = worker_guidance(&packs, "full");
        assert_eq!(format!("{worker}\n\n{}", TEXTS.subagents), thread);
        assert!(!worker.contains("subagents"));
        assert!(!guidance(&[], "full", false).contains("subagents"), "a switch-off says nothing of it");
        assert_eq!(Applied { packs, ..Default::default() }.block(), format!("\n\n{worker}"));
    }

    #[test]
    fn quiet_tools_leaves_explore_advice_to_the_app_instructions() {
        let quiet = pack_text("quiet-tools", "");
        assert!(!quiet.contains("explore") && !quiet.contains("Edit tool"), "{quiet}");
        assert!(quiet.starts_with("Keep tool output small. Search with targeted patterns"));
    }

    /// Same 96 outputs, same hash as the window's snapshot in tests/token-saver.test.mjs.
    #[test]
    fn guidance_snapshot() {
        use sha2::{Digest, Sha256};
        let mut out = Vec::new();
        for mask in 0..16 {
            for level in LEVELS {
                for rtk in [false, true] {
                    let packs: Vec<String> = PACKS.iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0).map(|(_, id)| id.to_string()).collect();
                    out.push(guidance(&packs, level, rtk));
                }
            }
        }
        let hash: String = Sha256::digest(out.join("\0")).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hash, "6e2a8923af5b48bc63b6ac8cd8b48b19049095e727909c04228da63bd5390502");
    }

    #[test]
    fn assignments_may_send_the_object_as_a_json_string() {
        let applied = parse(&serde_json::json!("{\"packs\":[\"quiet-tools\",\"caveman\"],\"level\":\"lite\"}")).unwrap();
        assert_eq!(applied.label(), "caveman/lite+quiet-tools");
        assert!(parse(&serde_json::json!("{\"packs\":[\"verbose\"]}")).unwrap_err().contains("Unknown token saver pack"));
        assert!(parse(&serde_json::json!("[\"caveman\"]")).is_err());
    }
}
