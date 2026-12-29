//! Read-only release checks and explicitly requested updates of known agent installs.
//!
//! Not telemetry: a check is a plain anonymous GET of each agent vendor's public
//! release metadata (npm, PyPI, Homebrew, GitHub or the vendor's release URL).
//! No identifier, usage, workspace or account data is sent, and no PandaCode
//! server is involved.
use crate::Result;
use rusqlite::OptionalExtension;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};
use tauri::{Emitter, Manager};
use tokio::sync::{Mutex, Semaphore};

#[path = "agent_updates_install.rs"]
mod install;

/// Whether any task has an active goal. It repeats `sessions_active_goal`'s predicate through
/// `active_goal_pred!`, so it reads that partial index instead of every task row, and a damaged
/// `goal_state` reads as inactive rather than failing the check.
pub(crate) const ACTIVE_GOAL_SQL: &str = concat!(
    "SELECT EXISTS(SELECT 1 FROM sessions WHERE ",
    crate::storage::active_goal_pred!(),
    ")"
);

/// The first task, if any, whose saved goal's whole value is not readable JSON: such a goal may
/// be active, so an install is refused and the task is named for the user to find.
const UNREADABLE_GOAL_SQL: &str = "SELECT title,id FROM sessions
     WHERE goal_state IS NOT NULL AND goal_state <> ''
       AND NOT (pandacode_valid_utf8(goal_state, 1) AND json_valid(goal_state))
     ORDER BY rowid LIMIT 1";

/// Set while an agent CLI is being replaced, so no task or console starts it mid-install.
static INSTALLING: AtomicBool = AtomicBool::new(false);

pub(crate) const INSTALL_ERROR: &str = "An agent update is being installed. Try again when it finishes.";

pub(crate) fn ensure_not_installing() -> Result<()> {
    if INSTALLING.load(Ordering::SeqCst) {
        return Err(INSTALL_ERROR.into());
    }
    Ok(())
}

pub(crate) struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALLING.store(false, Ordering::SeqCst);
    }
}

/// Claims the agent-install slot only while no agent, console, assessment, goal or team runs.
pub(crate) fn reserve_install(state: &crate::AppState) -> Result<InstallGuard> {
    // The same registry lock guards agent admission and harness reservations.
    let agents = state
        .agents
        .lock()
        .map_err(|_| "Agent state is unavailable.")?;
    if state.shutdown.load(Ordering::SeqCst) != 0 {
        return Err("PandaCode is shutting down.".into());
    }
    if crate::app_updates::installing() {
        return Err("PandaCode is installing an update. Try again after it restarts.".into());
    }
    if crate::jev::is_busy() {
        return Err("Finish Jev browser tests and setup before updating an agent.".into());
    }
    let terminals_open = !state
        .terminals
        .lock()
        .map_err(|_| "Terminal state is unavailable.")?
        .is_empty();
    if !agents.is_empty() || terminals_open {
        return Err("Finish running agents and close terminals before updating an agent.".into());
    }
    let store = state
        .store
        .lock()
        .map_err(|_| "Task state is unavailable.")?;
    if crate::jev_decisions::active_for_store(&store)? {
        return Err("Finish Jev assessments before updating an agent.".into());
    }
    let busy = |sql: &str, what: &str| -> Result<bool> {
        store.db.query_row(sql, [], |row| row.get(0)).map_err(|_| format!("{what} state is unavailable."))
    };
    if busy(ACTIVE_GOAL_SQL, "Goal")? {
        return Err("Pause active goals before updating an agent.".into());
    }
    // A goal that cannot be read could be active: refuse rather than guess. The title is read
    // as text when it is UTF-8, as a damaged title is no reason to hide which task is meant.
    let unreadable: Option<(Option<String>, String)> = store
        .db
        .query_row(UNREADABLE_GOAL_SQL, [], |row| {
            Ok((row.get_ref(0)?.as_str().ok().filter(|title| !title.is_empty()).map(str::to_owned), row.get(1)?))
        })
        .optional()
        .map_err(|_| "Goal state is unavailable.")?;
    if let Some((title, id)) = unreadable {
        return Err(match title {
            Some(title) => format!("Cannot update an agent while a saved goal is unreadable in task \"{title}\" ({id})."),
            None => format!("Cannot update an agent while a saved goal is unreadable in task {id}."),
        });
    }
    // Read the saved snapshots directly so a missing tracker row cannot admit an install.
    // Accept JSON5 snapshots, like json_extract, and report malformed snapshots separately.
    // The whole stored value must be valid UTF-8 without a NUL, so a JSON prefix followed by
    // damaged bytes counts as malformed, never as a readable completed team.
    let team_checks = "SELECT EXISTS(
         SELECT 1 FROM architect_teams
         WHERE CASE WHEN pandacode_valid_utf8(content, 1) AND json_valid(content, 2)
                    THEN json_extract(content,'$.status') END IN ('running','waiting')
     ), EXISTS(SELECT 1 FROM architect_teams
         WHERE content IS NOT NULL AND NOT (pandacode_valid_utf8(content, 1) AND json_valid(content, 2)))";
    let (active_team, malformed_team): (bool, bool) = store.db
        .query_row(team_checks, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|_| "Team state is unavailable.")?;
    if active_team {
        return Err("Finish running teams before updating an agent.".into());
    }
    if malformed_team {
        return Err("Cannot update an agent while a saved team snapshot is malformed JSON.".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("An agent update is already being installed.".into());
    }
    Ok(InstallGuard)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentUpdate {
    pub provider: String,
    pub name: String,
    pub providers: Vec<String>,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub status: String,
    pub method: Option<String>,
    pub can_update: bool,
    pub message: Option<String>,
    pub checked_at: i64,
    pub docs_url: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Version {
    numbers: [u64; 3],
    pre: Option<String>,
    text: String,
}

impl Version {
    fn at_least(&self, other: &Self) -> bool {
        self.numbers > other.numbers
            || (self.numbers == other.numbers && (self.pre.is_none() || self.pre == other.pre))
    }
}

fn parse_version(input: &str) -> Option<Version> {
    if input.len() > 4096 {
        return None;
    }
    input.split_whitespace().take(12).find_map(|word| {
        let word = word
            .strip_prefix("rust-v")
            .or_else(|| word.strip_prefix('v'))
            .unwrap_or(word);
        if word.len() > 80
            || !word
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        {
            return None;
        }
        let (main, _) = word.split_once('+').unwrap_or((word, ""));
        let (base, pre) = main
            .split_once('-')
            .map_or((main, None), |(a, b)| (a, Some(b)));
        let pieces: Vec<_> = base.split('.').collect();
        if pieces.len() != 3
            || pieces
                .iter()
                .any(|p| p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        if pre.is_some_and(str::is_empty) {
            return None;
        }
        Some(Version {
            numbers: [
                pieces[0].parse().ok()?,
                pieces[1].parse().ok()?,
                pieces[2].parse().ok()?,
            ],
            pre: pre.map(str::to_owned),
            text: word.to_owned(),
        })
    })
}

/// Every harness PandaCode can start, so a new one is checked without touching this file.
use crate::providers::PROVIDERS;

/// Families with a verified release feed and update route; every other agent is listed as manual.
const UPDATABLE: [&str; 10] = [
    "claude",
    "codex",
    "kimi",
    "opencode",
    "grok",
    "cline",
    "pi",
    "antigravity",
    "muse",
    "hermes",
];

fn family(provider: &str) -> &str {
    if matches!(provider, "glm" | "mimo" | "alibaba") {
        "claude"
    } else {
        provider
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Installation {
    provider: String,
    name: String,
    providers: Vec<String>,
    path: PathBuf,
    canonical: PathBuf,
    modified: Option<std::time::SystemTime>,
    size: u64,
    compatible: bool,
}

fn group_installations(found: Vec<(String, String, PathBuf)>) -> Vec<Installation> {
    let mut groups: Vec<Installation> = Vec::new();
    for (provider, name, path) in found {
        let Ok(canonical) = path.canonicalize() else {
            continue;
        };
        let canonical = crate::providers::external_path(&canonical);
        let path = crate::providers::external_path(&path);
        let Ok(metadata) = canonical.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        // A custom alias directly naming a version file stays pinned even when
        // the normal launcher advances. Only aliases sharing that launcher merge.
        if let Some(group) = groups
            .iter_mut()
            .find(|g| g.canonical == canonical && g.path == path)
        {
            group.compatible &= family(&group.provider) == family(&provider);
            group.providers.push(provider);
        } else {
            groups.push(Installation {
                provider: provider.clone(),
                name,
                providers: vec![provider],
                path,
                canonical,
                modified: metadata.modified().ok(),
                size: metadata.len(),
                compatible: true,
            });
        }
    }
    groups
}

fn installed() -> Vec<Installation> {
    group_installations(
        PROVIDERS
            .iter()
            .filter_map(|(id, name)| {
                crate::providers::executable(id).map(|path| ((*id).into(), (*name).into(), path))
            })
            .collect(),
    )
}

#[derive(Clone)]
struct Checked {
    install: Installation,
    row: AgentUpdate,
    source: Option<String>,
}

#[derive(Default)]
struct Cache {
    installations: Vec<Installation>,
    result: Vec<Checked>,
    attempted: Option<Instant>,
    generation: u64,
}
fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
static GENERATION: AtomicU64 = AtomicU64::new(0);
fn invalidate() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Whether a cache entry can still be used. The age is given rather than
/// measured, so the six-hour edge can be checked on any machine: an instant six
/// hours old does not exist on one that has been up for less than that.
fn reusable_at(
    cache: &Cache,
    installations: &[Installation],
    force: bool,
    generation: u64,
    age: Option<Duration>,
) -> bool {
    cache.generation == generation
        && cache.installations == installations
        && age.is_some_and(|age| age < Duration::from_secs(if force { 10 } else { 6 * 60 * 60 }))
}

fn reusable(cache: &Cache, installations: &[Installation], force: bool, generation: u64) -> bool {
    reusable_at(
        cache,
        installations,
        force,
        generation,
        cache.attempted.map(|at| at.elapsed()),
    )
}

fn metadata_endpoint(source: &str) -> Option<(&'static str, &'static str)> {
    match source {
        "claude" => Some((
            "https://downloads.claude.ai/claude-code-releases/latest",
            "text",
        )),
        "claude:stable" => Some((
            "https://downloads.claude.ai/claude-code-releases/stable",
            "text",
        )),
        "npm:claude" => Some((
            "https://registry.npmjs.org/@anthropic-ai%2fclaude-code/latest",
            "version",
        )),
        "codex" => Some((
            "https://releases.openai.com/codex/channels/latest",
            "tag_name",
        )),
        "npm:codex" => Some((
            "https://registry.npmjs.org/@openai%2fcodex/latest",
            "version",
        )),
        // OpenCode v1 and v2 are separate release lines and npm packages. Feeds
        // are versioned so a v1 installation is never offered a v2 release.
        "opencode-v1" | "npm:opencode-v1" => {
            Some(("https://registry.npmjs.org/opencode-ai/latest", "version"))
        }
        "opencode-v2" | "npm:opencode-v2" => Some((
            "https://registry.npmjs.org/@opencode%2fcli/latest",
            "version",
        )),
        "npm:cline" => Some(("https://registry.npmjs.org/cline/latest", "version")),
        "pi" | "npm:pi" => Some(("https://pi.dev/api/latest-version", "version")),
        "antigravity" => Some((
            "https://api.github.com/repos/google-antigravity/antigravity-cli/releases/latest",
            "tag_name",
        )),
        "hermes" => Some((
            "https://api.github.com/repos/NousResearch/hermes-agent/releases/latest",
            "tag_name",
        )),
        "muse:muse-stable" => Some((
            "https://api.meta.ai/muse-code/channels/muse-stable",
            "muse-version",
        )),
        "muse:muse-canary" => Some((
            "https://api.meta.ai/muse-code/channels/muse-canary",
            "muse-version",
        )),
        "kimi" => Some(("https://cdn.kimi.com/kimi-code/latest", "text")),
        "kimi-python" => Some(("https://pypi.org/pypi/kimi-cli/json", "info.version")),
        "grok" => Some((
            "https://storage.googleapis.com/grok-build-public-artifacts/cli/stable",
            "text",
        )),
        "grok:alpha" => Some((
            "https://storage.googleapis.com/grok-build-public-artifacts/cli/alpha",
            "text",
        )),
        "grok:enterprise" => Some((
            "https://storage.googleapis.com/grok-build-public-artifacts/cli/enterprise",
            "text",
        )),
        "brew:cask:codex" => Some(("https://formulae.brew.sh/api/cask/codex.json", "version")),
        "brew:cask:claude-code" => Some((
            "https://formulae.brew.sh/api/cask/claude-code.json",
            "version",
        )),
        "brew:cask:claude-code@latest" => Some((
            "https://formulae.brew.sh/api/cask/claude-code@latest.json",
            "version",
        )),
        "brew:formula:opencode" => Some((
            "https://formulae.brew.sh/api/formula/opencode.json",
            "versions.stable",
        )),
        _ => None,
    }
}

fn latest_version(bytes: &[u8], format: &str) -> Option<Version> {
    let value;
    let raw = if format == "text" {
        std::str::from_utf8(bytes).ok()?.trim()
    } else {
        value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
        match format {
            "info.version" => value["info"]["version"].as_str()?,
            "versions.stable" => value["versions"]["stable"].as_str()?,
            "tag_name" => value["tag_name"].as_str()?,
            _ => value["version"].as_str()?,
        }
    };
    if format == "muse-version" {
        // Muse's channel manifest adds a build tag (1.5.0-R11039.1) while the
        // CLI reports the public version (1.5.0). Compare that base version only.
        let (base, build) = raw.split_once('-')?;
        let suffix = build.strip_prefix('R')?;
        if build.len() > 32
            || suffix.is_empty()
            || suffix.starts_with('.')
            || suffix.ends_with('.')
            || suffix.contains("..")
            || !suffix.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        {
            return None;
        }
        let mut parsed = parse_version(base)?;
        parsed.text = base.to_owned();
        return Some(parsed);
    }
    let parsed = parse_version(raw)?;
    let normalized = raw
        .strip_prefix("rust-v")
        .or_else(|| raw.strip_prefix('v'))
        .unwrap_or(raw);
    (parsed.text == normalized && parsed.pre.is_none()).then_some(parsed)
}

async fn latest(source: &str) -> Result<Version> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let (url, format) =
        metadata_endpoint(source).ok_or("This agent does not expose a supported release feed.")?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(4))
        .user_agent("PandaCode agent update checker")
        .build()
        .map_err(|_| "Could not create the release checker.")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "Could not reach the official release service. Try again later.")?;
    if !response.status().is_success() {
        return Err(
            "The official release service is unavailable or rate limited. Try again later.".into(),
        );
    }
    const LIMIT: usize = 512 * 1024;
    if response.content_length().is_some_and(|n| n > LIMIT as u64) {
        return Err("The release response exceeded its size limit.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Could not read the release response.")?
    {
        if bytes.len() + chunk.len() > LIMIT {
            return Err("The release response exceeded its size limit.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    latest_version(&bytes, format)
        .ok_or("The official release service did not return a stable version.".into())
}

fn base_row(install: &Installation) -> AgentUpdate {
    AgentUpdate {
        provider: install.provider.clone(),
        name: install.name.clone(),
        providers: install.providers.clone(),
        installed_version: None,
        latest_version: None,
        status: "unsupported".into(),
        method: None,
        can_update: false,
        message: None,
        checked_at: crate::storage::now(),
        docs_url: install::docs(family(&install.provider)).map(Into::into),
    }
}

async fn inspect(installation: Installation) -> Checked {
    let mut row = base_row(&installation);
    if !installation.compatible {
        row.message = Some("This executable is selected for incompatible agents. Choose the correct executable in each agent's settings.".into());
        return Checked {
            install: installation,
            row,
            source: None,
        };
    }
    let agent_family = family(&installation.provider);
    let antigravity_agy = agent_family == "antigravity"
        && installation
            .path
            .file_stem()
            .is_some_and(|stem| stem.eq_ignore_ascii_case("agy"));
    if agent_family == "antigravity" && !antigravity_agy {
        row.message = Some("Antigravity's ACP server is maintained separately from the agy CLI. Use its official installer to update this server.".into());
        return Checked {
            install: installation,
            row,
            source: None,
        };
    }
    if !UPDATABLE.contains(&agent_family) {
        row.message = Some(
            "PandaCode cannot update this agent. Use its own updater or package manager.".into(),
        );
        let local = installation.clone();
        if let Ok(Ok(version)) = tokio::task::spawn_blocking(move || {
            install::version(&local.path, family(&local.provider))
        })
        .await
        {
            row.installed_version = Some(version.text);
        }
        return Checked {
            install: installation,
            row,
            source: None,
        };
    }
    let local = installation.clone();
    let details = tokio::task::spawn_blocking(move || {
        let version = install::version(&local.path, family(&local.provider))?;
        let method = install::detect(&local, &version);
        let source = install::source(&local, &version, method.as_ref().ok());
        Ok::<_, String>((version, method, source))
    })
    .await;
    let (version, method, source) = match details {
        Ok(Ok(details)) => details,
        _ => {
            row.status = "error".into();
            row.message = Some(
                "Could not read this agent's version. Check its installation in Settings.".into(),
            );
            return Checked {
                install: installation,
                row,
                source: None,
            };
        }
    };
    row.installed_version = Some(version.text.clone());
    let source = match source {
        Ok(source) => source,
        Err(message) => {
            row.message = Some(message);
            return Checked {
                install: installation,
                row,
                source: None,
            };
        }
    };
    match latest(&source).await {
        Ok(latest) => {
            row.latest_version = Some(latest.text.clone());
            match method {
                Ok(plan) => {
                    row.method = Some(plan.label().into());
                    row.can_update = !version.at_least(&latest);
                    row.status = if row.can_update {
                        "available"
                    } else {
                        "current"
                    }
                    .into();
                }
                Err(message) => {
                    row.status = if version.at_least(&latest) {
                        "current"
                    } else {
                        "available"
                    }
                    .into();
                    row.message = Some(message);
                }
            }
        }
        Err(message) => {
            row.status = "error".into();
            row.message = Some(message);
        }
    }
    Checked {
        install: installation,
        row,
        source: Some(source),
    }
}

async fn check(force: bool) -> Result<Vec<Checked>> {
    let installations = crate::blocking(|| Ok(installed())).await?;
    let mut cached = cache().lock().await;
    let generation = GENERATION.load(Ordering::SeqCst);
    if reusable(&cached, &installations, force, generation) {
        return Ok(cached.result.clone());
    }
    let semaphore = std::sync::Arc::new(Semaphore::new(3));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, installation) in installations.iter().cloned().enumerate() {
        let semaphore = semaphore.clone();
        tasks.spawn(async move {
            let _permit = semaphore
                .acquire()
                .await
                .expect("update check semaphore stays open");
            (index, inspect(installation).await)
        });
    }
    let mut results = Vec::new();
    while let Some(result) = tasks.join_next().await {
        results.push(result.map_err(|_| "An agent update check stopped unexpectedly.")?);
    }
    results.sort_by_key(|(index, _)| *index);
    let mut result: Vec<_> = results.into_iter().map(|(_, row)| row).collect();
    if GENERATION.load(Ordering::SeqCst) == generation {
        *cached = Cache {
            installations,
            result: result.clone(),
            attempted: Some(Instant::now()),
            generation,
        };
    } else {
        for checked in &mut result {
            checked.row.status = "error".into();
            checked.row.can_update = false;
            checked.row.message = Some(
                "An agent changed during this check. Refresh to read its current version.".into(),
            );
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn check_agent_updates(
    window: tauri::WebviewWindow,
    force: Option<bool>,
) -> Result<Vec<AgentUpdate>> {
    if window.label() != "main" {
        return Err("Only the main window can check agent updates.".into());
    }
    Ok(check(force.unwrap_or(false))
        .await?
        .into_iter()
        .map(|checked| checked.row)
        .collect())
}

#[derive(Clone, Serialize)]
struct Progress {
    provider: String,
    phase: &'static str,
    message: Option<String>,
}

#[tauri::command]
pub async fn update_agent(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    provider: String,
) -> Result<AgentUpdate> {
    if window.label() != "main" {
        return Err("Only the main window can update agents.".into());
    }
    if !PROVIDERS.iter().any(|(id, _)| *id == provider) {
        return Err("Unknown agent.".into());
    }
    let checked = check(false)
        .await?
        .into_iter()
        .find(|checked| checked.row.providers.contains(&provider))
        .ok_or("This agent is not installed.")?;
    if !checked.row.can_update {
        return Ok(checked.row);
    }
    crate::blocking(move || {
        let state = app.state::<crate::AppState>();
        // Keep the guard inside the bounded worker: cancelling IPC cannot drop
        // admission while its package manager is still changing executable files.
        let _installing = reserve_install(&state)?;
        let mut row = checked.row;
        let current = installed()
            .into_iter()
            .find(|item| item.providers.contains(&provider))
            .ok_or("The agent installation changed. Check for updates again.")?;
        if current != checked.install {
            return Err("The agent installation changed. Check for updates again.".into());
        }
        let before = install::version(&current.path, family(&provider))?;
        let target = parse_version(row.latest_version.as_deref().unwrap_or(""))
            .ok_or("Check the latest version before updating.")?;
        let plan = install::detect(&current, &before)?;
        if Some(install::source(&current, &before, Some(&plan))?).as_ref()
            != checked.source.as_ref()
        {
            return Err("The agent's release channel changed. Check for updates again.".into());
        }
        let progress = |phase, message| {
            let _ = app.emit(
                "agent-update-progress",
                Progress {
                    provider: provider.clone(),
                    phase,
                    message,
                },
            );
        };
        progress("updating", None);
        let result = install::apply(
            &plan,
            &current.path,
            family(&provider),
            &before,
            &target,
            || progress("verifying", None),
        );
        invalidate();
        for alias in &row.providers {
            crate::providers::acp_catalog::invalidate(alias);
            crate::slash_commands::invalidate_provider(alias);
            crate::agent_usage::invalidate(alias);
            let _ = app.emit(
                "provider-models-changed",
                serde_json::json!({"provider":alias}),
            );
        }
        row.checked_at = crate::storage::now();
        match result {
            Ok(version) => {
                row.installed_version = Some(version.text);
                row.status = "current".into();
                row.can_update = false;
                row.message = None;
                progress("completed", None);
            }
            Err(message) => {
                let message = format!("{message} Check updates to retry.");
                row.status = "error".into();
                row.can_update = false;
                row.message = Some(message.clone());
                progress("error", Some(message));
            }
        }
        Ok(row)
    })
    .await
}

#[cfg(test)]
mod tests_active_goal;
#[cfg(test)]
mod tests {
    use super::*;

    fn assert_install_rejects_untracked_team(snapshot: &str, expected: &str) {
        let (state, project_id) = crate::concurrent_task_tests::test_state();
        {
            let store = state.store.lock().unwrap();
            assert!(store.team_meta_usable());
            let task = store.create_session(&project_id, "codex", "default", "ask").unwrap();
            store.db.execute(
                "INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)",
                [task.id.as_str(), snapshot],
            ).unwrap();
            assert_eq!(store.db.execute("DELETE FROM architect_team_meta", []).unwrap(), 1);
        }
        assert_eq!(reserve_install(&state).err().as_deref(), Some(expected));
    }

    #[test]
    fn install_admission_rejects_untracked_running_team() {
        assert_install_rejects_untracked_team(
            r#"{"status":"running"}"#,
            "Finish running teams before updating an agent.",
        );
    }

    #[test]
    fn install_admission_rejects_untracked_json5_team() {
        assert_install_rejects_untracked_team(
            "{status:'running',}",
            "Finish running teams before updating an agent.",
        );
    }

    #[test]
    fn install_admission_guards_active_and_malformed_team_snapshots() {
        use crate::storage::{id, Store, SCHEMA_VERSION};

        let (state, _) = crate::concurrent_task_tests::test_state();
        for version in [SCHEMA_VERSION, SCHEMA_VERSION + 1] {
            let path = std::env::temp_dir().join(format!("pandacode-agent-updates-{}.db", id()));
            let store = Store::open(&path).unwrap();
            let project = store.add_project(&std::env::temp_dir()).unwrap();
            let task = store.create_session(&project.id, "codex", "default", "ask").unwrap();
            store.db.execute(
                "INSERT INTO architect_teams(session_id,content) VALUES(?1,'{}')",
                [&task.id],
            ).unwrap();
            store.db.pragma_update(None, "user_version", version).unwrap();
            drop(store);
            *state.store.lock().unwrap() = Store::open(&path).unwrap();

            let set_snapshot = |snapshot| {
                state.store.lock().unwrap().db.execute(
                    "UPDATE architect_teams SET content=?1 WHERE session_id=?2",
                    rusqlite::params![snapshot, task.id],
                ).unwrap();
            };
            assert_eq!(state.store.lock().unwrap().team_meta_usable(), version == SCHEMA_VERSION);
            for snapshot in ["{not valid", "{"] {
                set_snapshot(snapshot);
                assert_eq!(
                    reserve_install(&state).err().as_deref(),
                    Some("Cannot update an agent while a saved team snapshot is malformed JSON."),
                    "schema v{version}, snapshot {snapshot:?}",
                );
            }
            for snapshot in [r#"{"status":"running"}"#, "{status:'waiting',}"] {
                set_snapshot(snapshot);
                assert_eq!(
                    reserve_install(&state).err().as_deref(),
                    Some("Finish running teams before updating an agent."),
                );
            }
            for snapshot in [r#"{"status":"completed"}"#, "{status:'completed',}"] {
                set_snapshot(snapshot);
                drop(reserve_install(&state).expect("a completed team allows admission"));
            }

            *state.store.lock().unwrap() = Store::open(std::path::Path::new(":memory:")).unwrap();
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn parses_bounded_agent_versions_without_lexical_order_or_command_fragments() {
        for (banner, expected) in [
            ("codex-cli 0.154.0", [0, 154, 0]),
            ("2.1.280 (Claude Code)", [2, 1, 280]),
            ("v1.4.12", [1, 4, 12]),
            ("kimi, version 1.28.0", [1, 28, 0]),
        ] {
            assert_eq!(parse_version(banner).unwrap().numbers, expected);
        }
        for invalid in [
            "",
            "latest",
            "1.2.3;touch",
            "$(curl bad)",
            "999999999999999999999999999.0.0",
        ] {
            assert!(parse_version(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn release_feeds_are_fixed_and_reject_arbitrary_metadata_or_commands() {
        assert_eq!(
            latest_version(
                br#"{"tag_name":"rust-v0.156.1","assets":[{"url":"https://untrusted.test"}]}"#,
                "tag_name"
            )
            .unwrap()
            .text,
            "0.156.1"
        );
        assert_eq!(
            latest_version(br#"{"info":{"version":"1.28.0"}}"#, "info.version")
                .unwrap()
                .numbers,
            [1, 28, 0]
        );
        assert_eq!(
            latest_version(br#"{"versions":{"stable":"1.18.32"}}"#, "versions.stable")
                .unwrap()
                .text,
            "1.18.32"
        );
        for body in [
            br#"{"version":"1.2.3; rm"}"#.as_slice(),
            br#"{"version":"version 1.2.3"}"#,
            br#"{"version":"1.2.3-alpha"}"#,
        ] {
            assert!(latest_version(body, "version").is_none());
        }
        assert!(metadata_endpoint("https://arbitrary.test").is_none());
        assert_ne!(metadata_endpoint("codex"), metadata_endpoint("npm:codex"));
        assert_ne!(metadata_endpoint("kimi"), metadata_endpoint("kimi-python"));
        assert_ne!(
            metadata_endpoint("claude"),
            metadata_endpoint("claude:stable")
        );
    }

    #[test]
    fn checks_cache_for_six_hours_but_throttles_forced_checks_for_ten_seconds() {
        let cache = Cache {
            attempted: Some(Instant::now()),
            generation: 2,
            ..Default::default()
        };
        assert!(reusable(&cache, &[], false, 2));
        assert!(reusable(&cache, &[], true, 2));
        assert!(!reusable(&cache, &[], false, 3));
        // The ages are given, not measured: an instant that old cannot exist on a
        // machine that has been up for less than that.
        assert!(reusable_at(
            &cache,
            &[],
            false,
            2,
            Some(Duration::from_secs(11))
        ));
        assert!(!reusable_at(
            &cache,
            &[],
            true,
            2,
            Some(Duration::from_secs(11))
        ));
        assert!(reusable_at(
            &cache,
            &[],
            false,
            2,
            Some(Duration::from_secs(6 * 3600 - 1))
        ));
        assert!(!reusable_at(
            &cache,
            &[],
            false,
            2,
            Some(Duration::from_secs(6 * 3600))
        ));
        assert!(!reusable_at(&cache, &[], false, 2, None));
    }

    #[test]
    fn compares_numeric_versions_and_never_offers_a_downgrade() {
        let parse = |s| parse_version(s).unwrap();
        assert!(parse("1.10.0").at_least(&parse("1.9.99")));
        assert!(!parse("1.9.99").at_least(&parse("1.10.0")));
        assert!(parse("2.0.0").at_least(&parse("2.0.0-beta")));
        assert!(!parse("2.0.0-beta").at_least(&parse("2.0.0")));
    }

    #[cfg(unix)]
    #[test]
    fn shared_claude_launcher_merges_aliases_but_pinned_mimo_stays_separate() {
        let dir =
            std::env::temp_dir().join(format!("pandacode-update-groups-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pinned = dir.join("2.1.280");
        let launcher = dir.join("claude");
        std::fs::write(&pinned, "fixture").unwrap();
        std::os::unix::fs::symlink(&pinned, &launcher).unwrap();
        let groups = group_installations(vec![
            ("claude".into(), "Claude Code".into(), launcher.clone()),
            ("glm".into(), "GLM".into(), launcher),
            ("mimo".into(), "MiMo".into(), pinned),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].providers, ["claude", "glm"]);
        assert_eq!(groups[1].providers, ["mimo"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn every_harness_gets_an_update_row_and_unsupported_ones_stay_manual() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("pandacode-update-all-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let found = PROVIDERS
            .iter()
            .map(|(id, name)| {
                let path = dir.join(id);
                std::fs::write(&path, "#!/bin/sh\necho 'agent 1.2.3'\n").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                ((*id).into(), (*name).into(), path)
            })
            .collect();
        let groups = group_installations(found);
        let ids: Vec<_> = groups.iter().map(|group| group.provider.as_str()).collect();
        assert_eq!(ids, PROVIDERS.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        for group in groups {
            let family = family(&group.provider).to_owned();
            if UPDATABLE.contains(&family.as_str()) || family == "antigravity" {
                continue;
            }
            let row = inspect(group).await.row;
            assert_eq!(row.status, "unsupported", "{}", row.provider);
            assert_eq!(
                row.installed_version.as_deref(),
                Some("1.2.3"),
                "{}",
                row.provider
            );
            assert!(row.message.is_some() && !row.can_update);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn antigravity_reads_agy_cli_version_and_leaves_acp_server_manual() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "pandacode-update-antigravity-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let agy_path = dir.join("agy");
        std::fs::write(&agy_path, "#!/bin/sh\necho '1.5.13'\n").unwrap();
        std::fs::set_permissions(&agy_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The agy CLI is an updatable native row now; proving its version probe
        // stays local avoids a live release-feed request in unit tests.
        let version = super::install::version(&agy_path, "antigravity").unwrap();
        assert_eq!(version.text, "1.5.13");

        let acp_marker = dir.join("acp-ran");
        let acp_path = dir.join("agy_acp_server.par");
        std::fs::write(
            &acp_path,
            format!("#!/bin/sh\ntouch '{}'\necho '9.9.9'\n", acp_marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&acp_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let acp_group = group_installations(vec![(
            "antigravity".into(),
            "Antigravity".into(),
            acp_path,
        )])
        .pop()
        .unwrap();
        let acp_row = inspect(acp_group).await.row;
        assert_eq!(acp_row.status, "unsupported");
        assert!(!acp_row.can_update);
        assert!(acp_row.installed_version.is_none());
        assert!(acp_row.message.as_deref().unwrap().contains("ACP server"));
        assert!(!acp_marker.exists());

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_agent_release_feeds_are_fixed_and_parse_cleanly() {
        assert_eq!(
            latest_version(
                br#"{"ok":true,"version":"1.10.0","packageName":"@earendil-works/pi-coding-agent"}"#,
                "version"
            )
            .unwrap()
            .text,
            "1.10.0"
        );
        assert_eq!(
            latest_version(br#"{"tag_name":"1.6.0"}"#, "tag_name")
                .unwrap()
                .numbers,
            [1, 6, 0]
        );
        assert_eq!(
            latest_version(br#"{"tag_name":"v1.0.6"}"#, "tag_name")
                .unwrap()
                .text,
            "1.0.6"
        );
        let muse = latest_version(
            br#"{"channel":"muse-stable","version":"1.5.0-R11039.1"}"#,
            "muse-version",
        )
        .unwrap();
        assert_eq!(muse.text, "1.5.0");
        assert_eq!(muse.numbers, [1, 5, 0]);
        assert!(muse.pre.is_none());
        for body in [
            br#"{"version":"1.5.0-bad"}"#.as_slice(),
            br#"{"version":"1.5.0-R"}"#,
            br#"{"version":"not-a-version"}"#,
        ] {
            assert!(latest_version(body, "muse-version").is_none());
        }
        for source in [
            "opencode-v1",
            "opencode-v2",
            "npm:opencode-v1",
            "npm:opencode-v2",
            "pi",
            "npm:pi",
            "antigravity",
            "hermes",
            "muse:muse-stable",
            "muse:muse-canary",
        ] {
            assert!(metadata_endpoint(source).is_some(), "{source}");
        }
        assert_ne!(
            metadata_endpoint("opencode-v1"),
            metadata_endpoint("opencode-v2")
        );
        assert_ne!(
            metadata_endpoint("muse:muse-stable"),
            metadata_endpoint("muse:muse-canary")
        );
    }

    #[tokio::test]
    #[ignore = "Read-only official release requests and installed version probes; never installs updates"]
    async fn live_installed_agent_update_checks() {
        for checked in check(true).await.unwrap() {
            println!(
                "{} status={} method={} installed={} latest={}",
                checked.row.provider,
                checked.row.status,
                checked.row.method.as_deref().unwrap_or("manual"),
                checked
                    .row
                    .installed_version
                    .as_deref()
                    .unwrap_or("unknown"),
                checked.row.latest_version.as_deref().unwrap_or("unknown")
            );
            assert!(matches!(
                checked.row.status.as_str(),
                "current" | "available" | "unsupported" | "error"
            ));
        }
    }
}
