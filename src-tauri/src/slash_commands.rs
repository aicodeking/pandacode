//! Provider command catalogs are metadata, never arbitrary executable instructions.
mod acp;
pub(crate) mod claude;
mod codex;
mod deepseek;
mod kimi;
mod muse;
mod pi;
mod skill_switches;

use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    pub id: String,
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub kind: String,
    pub source: String,
    pub reason: Option<String>,
    #[serde(skip)]
    pub invocation: Invocation,
}

#[derive(Clone, Debug)]
pub enum Invocation {
    Native,
    Skill { name: String, path: PathBuf },
    Action(String),
    Unsupported,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Catalog {
    pub commands: Vec<SlashCommand>,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Cached {
    catalog: Option<Catalog>,
    runtime: Option<Catalog>,
    updated: Instant,
    touched: Instant,
    revision: u64,
    terminal_names: HashSet<String>,
    discovery: Arc<tokio::sync::Mutex<()>>,
}

type Key = (String, PathBuf);
fn catalog_key(provider: &str, cwd: &Path) -> Key {
    (provider.into(), canonical_checkout(cwd))
}

// Resolve aliases before taking CACHE. Preserve the reported path when it cannot be resolved.
fn canonical_checkout(path: &Path) -> PathBuf {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    crate::providers::external_path(&resolved)
}
#[derive(Default)]
struct CommandCache {
    entries: HashMap<Key, Cached>,
    revision: u64,
}

static CACHE: LazyLock<Mutex<CommandCache>> = LazyLock::new(|| Mutex::new(CommandCache::default()));
static DISCOVERY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const CACHE_AGE: Duration = Duration::from_secs(300);
/// Untouched entries are dropped after this long. Longer than `CACHE_AGE` so a
/// stale snapshot still serves completion while a refresh is pending.
const IDLE: Duration = Duration::from_secs(30 * 60);
const LIMIT: usize = 16;
const REFRESH_WARNING: &str =
    "Could not refresh harness commands. Try Refresh, or start a task to sync its command list.";

enum Commit {
    Ready(Catalog),
    Invalidated,
}

impl CommandCache {
    fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }

    /// Runs whenever the cache is touched, so an idle cache shrinks. Entries
    /// whose discovery gate is shared stay: a request is waiting on them.
    fn purge(&mut self, now: Instant) {
        self.entries.retain(|_, value| {
            Arc::strong_count(&value.discovery) > 1
                || now.saturating_duration_since(value.touched) < IDLE
        });
    }

    fn insert(
        &mut self,
        key: Key,
        catalog: Option<Catalog>,
        terminal_names: HashSet<String>,
    ) -> u64 {
        self.purge(Instant::now());
        let capacity = if self.entries.contains_key(&key) { LIMIT } else { LIMIT - 1 };
        while self.entries.len() > capacity {
            if let Some(oldest) = self
                .entries
                .iter()
                // Keep the shared gate while requests are waiting on it.
                .filter(|(candidate, value)| **candidate != key && Arc::strong_count(&value.discovery) == 1)
                .min_by_key(|(_, value)| value.touched)
                .map(|(key, _)| key.clone())
            {
                self.entries.remove(&oldest);
            } else {
                break;
            }
        }
        let revision = self.next_revision();
        let discovery = self.entries.get(&key)
            .map(|entry| Arc::clone(&entry.discovery))
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(())));
        let runtime = self.entries.get_mut(&key).and_then(|entry| entry.runtime.take());
        let now = Instant::now();
        self.entries.insert(
            key,
            Cached {
                catalog,
                runtime,
                updated: now,
                touched: now,
                revision,
                terminal_names,
                discovery,
            },
        );
        revision
    }

    fn cached(&mut self, key: &Key, since: Option<Instant>) -> Option<Catalog> {
        self.purge(Instant::now());
        let entry = self.entries.get_mut(key)?;
        entry.touched = Instant::now();
        if entry.updated.elapsed() >= CACHE_AGE || since.is_some_and(|since| entry.updated < since)
        {
            return None;
        }
        entry.catalog.clone()
    }

    fn begin(&mut self, key: &Key) -> u64 {
        self.purge(Instant::now());
        if let Some(entry) = self.entries.get_mut(key) {
            entry.touched = Instant::now();
            return entry.revision;
        }
        self.insert(key.clone(), None, HashSet::new())
    }

    fn discovery(&mut self, key: &Key) -> Arc<tokio::sync::Mutex<()>> {
        self.begin(key);
        Arc::clone(&self.entries[key].discovery)
    }

    fn snapshot(&mut self, key: &Key) -> Catalog {
        self.purge(Instant::now());
        let mut catalog = self.entries.get_mut(key).and_then(|entry| {
            entry.touched = Instant::now();
            entry.catalog.as_ref().or(entry.runtime.as_ref()).cloned()
        }).unwrap_or_default();
        normalize(&mut catalog, &key.0);
        catalog
    }

    fn invalidate(&mut self, key: Key) {
        // Keep a revision marker: an already-running discovery must not refill
        // this slot using the skill paths that were just invalidated.
        self.insert(key.clone(), None, HashSet::new());
        self.entries.get_mut(&key).unwrap().runtime = None;
    }

    /// Drops the scan behind every catalog of `checkout`, or of every checkout when a user-level
    /// root changed. Entries stay as revision markers, so a discovery already running cannot
    /// refill one with the skill list it read before the change.
    fn forget(&mut self, checkout: Option<&Path>) {
        self.forget_matching(|cached| checkout.is_none_or(|path| cached == path));
    }

    fn forget_matching(&mut self, matches: impl Fn(&Path) -> bool) {
        let mut revision = self.revision;
        for (key, entry) in &mut self.entries {
            if matches(&key.1) {
                revision = revision.wrapping_add(1);
                entry.revision = revision;
                entry.catalog = None;
            }
        }
        self.revision = revision;
    }

    fn commit(&mut self, key: Key, revision: u64, discovered: Result<Catalog, String>) -> Commit {
        let Some(previous) = self.entries.get(&key) else {
            return Commit::Invalidated;
        };
        if previous.revision != revision {
            return previous
                .catalog
                .clone()
                .map(Commit::Ready)
                .unwrap_or(Commit::Invalidated);
        }
        let terminal_names = previous.terminal_names.clone();
        let mut value = match discovered {
            Ok(mut value) => {
                if let Some(runtime) = &previous.runtime {
                    let names: HashSet<_> = value.commands.iter().map(|cmd| cmd.name.as_str()).collect();
                    let additional: Vec<_> = runtime.commands.iter()
                        .filter(|cmd| !names.contains(cmd.name.as_str()))
                        .cloned()
                        .collect();
                    value.commands.extend(additional);
                }
                value
            }
            Err(error) => {
                let mut value = previous.catalog.as_ref().or(previous.runtime.as_ref()).cloned().unwrap_or_default();
                // Only known protocol conditions get specific public warnings.
                // Process output stays behind the generic message.
                let warning = if key.0 == "kimi" && error == kimi::AUTH_REQUIRED {
                    kimi::AUTH_REQUIRED
                } else if matches!(key.0.as_str(), "opencode" | "antigravity" | "grok" | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "github-copilot" | "devin" | "hermes" | "cursor" | "vibe")
                    && error.starts_with(crate::providers::acp::ACP_STARTUP_TIMEOUT)
                {
                    crate::providers::acp::ACP_STARTUP_TIMEOUT
                } else if error == acp::NO_COMMANDS {
                    acp::NO_COMMANDS
                } else {
                    REFRESH_WARNING
                };
                value
                    .warnings
                    .retain(|warning| warning != REFRESH_WARNING && warning != kimi::AUTH_REQUIRED
                        && warning != crate::providers::acp::ACP_STARTUP_TIMEOUT && warning != acp::NO_COMMANDS);
                value.warnings.insert(0, warning.into());
                value
            }
        };
        apply_terminal_names(&mut value, &terminal_names);
        normalize(&mut value, &key.0);
        // The comparison and write share one lock, so a live frame cannot land
        // between the stale-result check and this write.
        self.insert(key, Some(value.clone()), terminal_names);
        Commit::Ready(value)
    }

    fn observe(&mut self, key: Key, data: &Value, mut value: Catalog) {
        let data = if data["type"] == "control_response" {
            &data["response"]["response"]
        } else {
            data
        };
        let explicit_terminals = data
            .get("terminal_slash_commands")
            .and_then(Value::as_array);
        let mut terminal_names = self
            .entries
            .get(&key)
            .map(|entry| entry.terminal_names.clone())
            .unwrap_or_default();
        if matches!(key.0.as_str(), "claude" | "glm" | "mimo" | "alibaba") {
            if let Some(names) = explicit_terminals {
                terminal_names = names
                    .iter()
                    .take(512)
                    .filter_map(Value::as_str)
                    .map(|name| format!("/{}", name.strip_prefix('/').unwrap_or(name)))
                    .filter(|name| valid_name(name))
                    .collect();
            }
            if data.get("subtype").and_then(Value::as_str) == Some("init") {
                if let Some(previous) = self
                    .entries
                    .get(&key)
                    .and_then(|entry| entry.catalog.as_ref())
                {
                    for command in &mut value.commands {
                        if let Some(old) = previous
                            .commands
                            .iter()
                            .find(|old| old.name == command.name)
                        {
                            if command.description.is_empty() {
                                command.description = old.description.clone();
                            }
                            if command.argument_hint.is_none() {
                                command.argument_hint = old.argument_hint.clone();
                            }
                        }
                    }
                }
            }
            apply_terminal_names(&mut value, &terminal_names);
        }
        normalize(&mut value, &key.0);
        self.insert(key.clone(), Some(value.clone()), terminal_names);
        value.commands.retain(|command| !matches!(command.invocation, Invocation::Skill { .. }));
        self.entries.get_mut(&key).unwrap().runtime = Some(value);
    }
}

fn apply_terminal_names(catalog: &mut Catalog, terminal_names: &HashSet<String>) {
    for command in &mut catalog.commands {
        if terminal_names.contains(&command.name)
            && matches!(command.invocation, Invocation::Native)
        {
            command.kind = "action".into();
            command.invocation =
                Invocation::Action(format!("console:{}", command.name.trim_start_matches('/')));
            command.source = "Harness console".into();
            command.reason = None;
        }
    }
}

/// No polling or filesystem watchers: refresh only when a picker opens or the harness pushes metadata.
pub async fn catalog(provider: &str, cwd: &Path, force: bool) -> Result<Catalog, String> {
    let catalog = unfiltered(provider, cwd, force).await?;
    skill_switches::for_path(provider, catalog, cwd).await
}

/// The harness's catalog before switched-off skills are hidden (`skill_switches`).
async fn unfiltered(provider: &str, cwd: &Path, force: bool) -> Result<Catalog, String> {
    validate_provider(provider)?;
    let key = catalog_key(provider, cwd);
    let started = Instant::now();
    let discovery = {
        let mut cache = CACHE.lock().map_err(|_| "Command discovery is unavailable.")?;
        if !force {
            if let Some(value) = cache.cached(&key, None) {
                return Ok(value);
            }
        }
        cache.discovery(&key)
    };
    // Coalesce requests for the same project before they occupy one of the
    // bounded process slots. Concurrent picker opens share the completed result.
    let _discovery = discovery.lock().await;
    if let Some(value) = CACHE.lock().ok().and_then(|mut cache| cache.cached(&key, Some(started))) {
        return Ok(value);
    }
    let _permit = DISCOVERY
        .acquire()
        .await
        .map_err(|_| "Command discovery is unavailable.")?;
    discover_catalog(provider, cwd, key, started).await
}

/// Local actions and the latest known catalog are available without starting a
/// harness. A stale snapshot is for completion; command dispatch still validates.
pub async fn snapshot(provider: &str, cwd: &Path) -> Result<Catalog, String> {
    let catalog = known_unfiltered(provider, cwd)?;
    skill_switches::for_path(provider, catalog, cwd).await
}

/// The latest cached catalog before switched-off skills are hidden; never discovers.
fn known_unfiltered(provider: &str, cwd: &Path) -> Result<Catalog, String> {
    validate_provider(provider)?;
    let key = catalog_key(provider, cwd);
    Ok(CACHE
        .lock()
        .map_err(|_| "Command discovery is unavailable.".to_string())?
        .snapshot(&key))
}

pub(crate) fn invalidate_provider(provider: &str) {
    if let Ok(mut cache) = CACHE.lock() {
        let keys: Vec<_> = cache
            .entries
            .keys()
            .filter(|key| key.0 == provider)
            .cloned()
            .collect();
        for key in keys {
            cache.invalidate(key);
        }
    }
}

/// Skill folders changed under `checkout`, or in a user-level root when that is `None`: the next
/// read of every harness's catalog for that scope scans the roots again. Add, Restore, Uninstall
/// and Undo call this, so a skill appears at once instead of after `CACHE_AGE` — or after a
/// project switch, which only worked because another checkout has its own cache key.
pub(crate) fn skills_changed(checkout: Option<&Path>) {
    let checkout = checkout.map(canonical_checkout);
    if let Ok(mut cache) = CACHE.lock() {
        cache.forget(checkout.as_deref());
    }
}

/// Invalidates the restored checkouts. Shared agents roots may also feed nested Pi tasks.
pub(crate) fn skills_changed_in(checkouts: &BTreeMap<PathBuf, bool>) {
    if checkouts.is_empty() {
        return;
    }
    let checkouts: Vec<_> = checkouts.iter()
        .map(|(checkout, shared)| (canonical_checkout(checkout), *shared))
        .collect();
    if let Ok(mut cache) = CACHE.lock() {
        cache.forget_matching(|cached| checkouts.iter().any(|(root, shared)| {
            cached == root || (*shared && cached.starts_with(root))
        }));
    }
}

fn validate_provider(provider: &str) -> Result<(), String> {
    if !matches!(
        provider,
        "claude"
            | "codex"
            | "kimi"
            | "glm"
            | "opencode"
            | "antigravity"
            | "grok"
            | "mimo" | "alibaba"
            | "pi"
            | "deepseek"
            | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx"
            | "omp"
            | "github-copilot"
            | "muse"
            | "devin"
            | "hermes"
            | "cursor"
            | "vibe"
    ) {
        return Err("Unknown harness.".into());
    }
    Ok(())
}

async fn discover_catalog(provider: &str, cwd: &Path, key: Key, started: Instant) -> Result<Catalog, String> {
    for attempt in 0..2 {
        let revision = {
            let mut cache = CACHE
                .lock()
                .map_err(|_| "Command discovery is unavailable.")?;
            // A queued refresh can reuse a discovery or live update that landed
            // while it waited. No lock is held while a harness process runs.
            if let Some(value) = cache.cached(&key, Some(started)) {
                return Ok(value);
            }
            cache.begin(&key)
        };
        let discovered = match provider {
            "claude" => claude::discover(cwd).await,
            "glm" | "mimo" | "alibaba" => claude::discover_for(provider, cwd).await,
            "opencode" | "antigravity" | "grok" | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "github-copilot" | "devin" | "hermes" | "cursor" | "vibe" => {
                acp::discover(provider, cwd).await
            }
            "deepseek" => deepseek::discover(cwd),
            "codex" => codex::discover(cwd).await,
            "kimi" => kimi::discover(cwd).await,
            "pi" | "omp" => pi::discover(provider, cwd).await,
            "muse" => muse::discover(cwd).await,
            _ => unreachable!(),
        };
        let committed = CACHE
            .lock()
            .map_err(|_| "Command discovery is unavailable.")?
            .commit(key.clone(), revision, discovered);
        match committed {
            Commit::Ready(value) => return Ok(value),
            Commit::Invalidated if attempt == 0 => continue,
            Commit::Invalidated => {
                return Err("Commands changed during discovery. Refresh to try again.".into())
            }
        }
    }
    unreachable!()
}

/// Called only for command metadata frames from the parent provider session.
pub fn observe_runtime(provider: &str, cwd: &Path, data: &Value) -> bool {
    if provider == "codex" && data.get("method").and_then(Value::as_str) == Some("skills/changed") {
        let key = catalog_key(provider, cwd);
        if let Ok(mut cache) = CACHE.lock() {
            cache.invalidate(key);
        }
        return true;
    }
    let value = match provider {
        "claude" | "glm" | "mimo" | "alibaba" => claude::parse_runtime(data),
        "opencode" | "antigravity" | "grok" | "commandcode" | "cline" | "kilo" | "goose" | "qwen" | "letta" | "fx" | "github-copilot" | "devin" | "hermes" | "cursor" | "vibe" => acp::parse_runtime(provider, data),
        "kimi" => kimi::parse_runtime(data),
        _ => None,
    };
    if let Some(value) = value {
        let key = catalog_key(provider, cwd);
        if let Ok(mut cache) = CACHE.lock() {
            cache.observe(key, data, value);
        }
        true
    } else {
        false
    }
}

/// Stable FNV-1a over a skill's name and path, so ids never expose paths.
fn hashed_id(prefix: &str, name: &str, path: &str) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in name.bytes().chain(std::iter::once(0)).chain(path.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{prefix}:{hash:016x}")
}

fn normalize(catalog: &mut Catalog, provider: &str) {
    if matches!(provider, "glm" | "mimo" | "alibaba") {
        for command in &mut catalog.commands {
            if let Some(id) = command.id.strip_prefix("claude:") {
                command.id = format!("{provider}:{id}");
            }
            if command.source == "claude" {
                command.source = provider.into();
            }
        }
    }
    if provider == "kimi" {
        for command in kimi::terminal_commands() {
            if !catalog
                .commands
                .iter()
                .any(|existing| existing.name == command.name)
            {
                catalog.commands.push(command);
            }
        }
    }
    catalog.commands.retain(|command| valid_name(&command.name));
    catalog.commands.truncate(1000);
    for command in &mut catalog.commands {
        command.description = bounded(&command.description, 500);
        command.argument_hint = command
            .argument_hint
            .as_ref()
            .map(|hint| bounded(hint, 160));
        command.reason = command.reason.as_ref().map(|reason| bounded(reason, 500));
    }
    // Controls change PandaCode's persisted state, never hidden CLI state.
    // Other local actions only fill gaps in the provider's command catalog.
    for &(name, description, action, hint) in LOCAL_ACTIONS {
        let action = if provider == "codex" && name == "/resume" {
            "conversations"
        } else {
            action
        };
        if let Some(existing) = catalog
            .commands
            .iter_mut()
            .find(|command| command.name == name)
        {
            let console_only = matches!(&existing.invocation, Invocation::Action(action) if action.starts_with("console:"));
            if existing.kind != "unsupported" && !console_only && !is_local_control(name) {
                continue;
            }
            *existing = action_command(name, description, action, hint);
        } else {
            catalog
                .commands
                .push(action_command(name, description, action, hint));
        }
    }
    let mut names = HashSet::new();
    catalog
        .commands
        .retain(|command| names.insert(command.name.clone()));
    catalog.warnings.truncate(4);
    catalog
        .warnings
        .iter_mut()
        .for_each(|warning| *warning = bounded(warning, 500));
}

const LOCAL_ACTIONS: &[(&str, &str, &str, Option<&str>)] = &[
    ("/new", "Start a new task in this project", "new", None),
    (
        "/model",
        "Choose a harness, model, and reasoning effort",
        "model",
        None,
    ),
    (
        "/permissions",
        "Choose this task’s approval behavior",
        "permissions",
        None,
    ),
    ("/settings", "Open PandaCode settings", "settings", None),
    (
        "/theme",
        "Switch between dark and light appearance",
        "theme",
        None,
    ),
    ("/help", "Browse available slash commands", "help", None),
    (
        "/skills",
        "Browse skills and commands from this harness",
        "skills",
        None,
    ),
    (
        "/diff",
        "Show changes in this task’s checkout",
        "diff",
        None,
    ),
    (
        "/status",
        "Show this task’s model and context usage",
        "status",
        None,
    ),
    (
        "/context",
        "Show the context reported by this harness",
        "status",
        None,
    ),
    ("/mcp", "Show configured integrations", "integrations", None),
    ("/resume", "Search and switch tasks", "resume", None),
    ("/rename", "Rename this task", "rename", Some("<title>")),
    (
        "/btw",
        "Ask on the side while this task keeps working",
        "btw",
        Some("<question>"),
    ),
    ("/copy", "Copy the latest agent response", "copy", None),
    ("/pwd", "Show this task’s working directory", "pwd", None),
    (
        "/console",
        "Open this harness in an interactive console",
        "console",
        Some("[command]"),
    ),
];

fn action_command(name: &str, description: &str, action: &str, hint: Option<&str>) -> SlashCommand {
    SlashCommand {
        id: format!("pandacode:{action}:{name}"),
        name: name.into(),
        description: description.into(),
        argument_hint: hint.map(str::to_string),
        kind: "action".into(),
        source: "PandaCode".into(),
        reason: None,
        invocation: Invocation::Action(action.into()),
    }
}

fn is_local_control(name: &str) -> bool {
    matches!(
        name,
        "/new"
            | "/model"
            | "/permissions"
            | "/settings"
            | "/theme"
            | "/resume"
            | "/rename"
            | "/btw"
            | "/copy"
            | "/pwd"
            | "/diff"
            | "/console"
    )
}

fn local_control(provider: &str, name: &str) -> Option<SlashCommand> {
    if !is_local_control(name) {
        return None;
    }
    LOCAL_ACTIONS
        .iter()
        .find(|entry| entry.0 == name)
        .map(|&(name, description, action, hint)| {
            let action = if provider == "codex" && name == "/resume" {
                "conversations"
            } else {
                action
            };
            action_command(name, description, action, hint)
        })
}

fn bounded(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}
fn valid_name(name: &str) -> bool {
    if name == "/?" {
        return true;
    }
    name.len() > 1
        && name.len() <= 160
        && name.starts_with('/')
        && name[1..]
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
}

pub fn split_command(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let name = &text[..end];
    valid_name(name).then(|| (name, text[end..].trim_start()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub action: Option<String>,
    pub arguments: String,
    pub accepts_attachments: bool,
    #[serde(skip)]
    pub maintenance: bool,
    #[serde(skip)]
    pub prompt: String,
    #[serde(skip)]
    pub skill: Option<(String, PathBuf)>,
}

impl Resolution {
    /// A native `/compact`: the one maintenance command that changes what a resumed process
    /// would load, so its turn starts no post-turn warm spare. Read-only maintenance commands
    /// (`/status`, `/context`, …) leave the conversation as it was and still warm the next turn.
    pub(crate) fn compacts(&self) -> bool {
        self.maintenance && split_command(&self.prompt).is_some_and(|(name, _)| name == "/compact")
    }
}

pub async fn resolve(provider: &str, cwd: &Path, text: &str) -> Result<Resolution, String> {
    let Some((name, _)) = split_command(text) else {
        return Ok(plain_resolution(text));
    };
    if is_local_control(name) {
        return resolve_from_catalog(provider, text, &Catalog::default());
    }
    // A switched-off skill is hidden from the catalog; typing it says so instead of "Unknown".
    let catalog = unfiltered(provider, cwd, false).await?;
    skill_switches::resolve_at(provider, text, catalog, cwd).await
}

/// [`resolve`] against the latest known catalog only: never starts the harness, for callers
/// (a phone below the task's mode) that may not launch discovery in the project.
pub async fn resolve_known(provider: &str, cwd: &Path, text: &str) -> Result<Resolution, String> {
    resolve_known_by(provider, cwd, text, |catalog| skill_switches::resolve_at(provider, text, catalog, cwd)).await
}

/// [`resolve_known`] with the switch check (`resolve_at`, which reads the user's settings)
/// passed in, so a test can supply the switches.
async fn resolve_known_by<F>(provider: &str, cwd: &Path, text: &str, switches: impl FnOnce(Catalog) -> F) -> Result<Resolution, String>
where
    F: std::future::Future<Output = Result<Resolution, String>>,
{
    let Some((name, _)) = split_command(text) else {
        return Ok(plain_resolution(text));
    };
    if is_local_control(name) {
        return resolve_from_catalog(provider, text, &Catalog::default());
    }
    // Unfiltered, so a switched-off skill gets the switched-off error, as in `resolve`.
    let catalog = known_unfiltered(provider, cwd)?;
    switches(catalog).await
}

/// A command may be removed after the picker cached it. Claude's fresh
/// initialization metadata is the final check before writing its user message.
pub fn validate_claude_start(text: &str, metadata: &Value) -> Result<(), String> {
    let Some((name, _)) = split_command(text) else {
        return Ok(());
    };
    let Some(catalog) = claude::parse_runtime(metadata) else {
        return Ok(());
    };
    if !is_local_control(name)
        && catalog
            .commands
            .iter()
            .any(|command| command.name == name && matches!(command.invocation, Invocation::Native))
    {
        return Ok(());
    }
    Err(format!("Claude no longer advertises {name} as a supported command. Refresh the command list and try again."))
}

fn plain_resolution(text: &str) -> Resolution {
    Resolution {
        action: None,
        arguments: String::new(),
        accepts_attachments: true,
        maintenance: false,
        prompt: text.into(),
        skill: None,
    }
}

fn resolve_from_catalog(
    provider: &str,
    text: &str,
    catalog: &Catalog,
) -> Result<Resolution, String> {
    let mut result = plain_resolution(text);
    let Some((name, arguments)) = split_command(text) else {
        return Ok(result);
    };
    let local = local_control(provider, name);
    let command = local.as_ref().or_else(|| catalog.commands.iter().find(|command| command.name == name))
        .ok_or_else(|| format!("Unknown command {name}. Type / to browse this harness’s commands, or refresh the list."))?;
    match &command.invocation {
        Invocation::Native => {
            // Kimi ACP recognizes a literal space separator, not tabs/newlines.
            result.prompt = format!(
                "{name}{}",
                if arguments.is_empty() {
                    String::new()
                } else {
                    format!(" {arguments}")
                }
            );
            result.maintenance = matches!(
                name,
                "/compact"
                    | "/status"
                    | "/context"
                    | "/usage"
                    | "/cost"
                    | "/mcp"
                    | "/tasks"
                    | "/help"
            );
            // Kimi's slash dispatcher drops image parts for skills as well as
            // built-ins; reject them before a task turn can be written.
            result.accepts_attachments = provider != "kimi" && !result.maintenance;
        }
        Invocation::Skill { name, path } => {
            result.prompt = format!(
                "${name}{}",
                if arguments.is_empty() {
                    String::new()
                } else {
                    format!(" {arguments}")
                }
            );
            result.skill = Some((name.clone(), path.clone()));
        }
        Invocation::Action(action) => {
            if !arguments.is_empty() && !action_accepts_arguments(action) {
                return Err(format!(
                    "{name} opens a PandaCode control and does not accept arguments."
                ));
            }
            result.action = Some(action.clone());
            result.arguments = arguments.into();
        }
        Invocation::Unsupported => {
            return Err(command.reason.clone().unwrap_or_else(|| {
                "This command is available only in the harness’s terminal interface.".into()
            }))
        }
    }
    Ok(result)
}

fn action_accepts_arguments(action: &str) -> bool {
    action.starts_with("console:")
        || matches!(
            action,
            "rename"
                | "btw"
                | "goal"
                | "usage"
                | "conversations"
                | "fork"
                | "export"
                | "worktree"
                | "plan"
                | "fast"
                | "mention"
                | "cd"
                | "init"
                | "recap"
                | "console"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn native_catalog(names: &[&str]) -> Catalog {
        Catalog {
            commands: names
                .iter()
                .map(|name| SlashCommand {
                    id: format!("test:{name}"),
                    name: (*name).into(),
                    description: format!("Run {name}"),
                    argument_hint: None,
                    kind: "prompt".into(),
                    source: "test".into(),
                    reason: None,
                    invocation: Invocation::Native,
                })
                .collect(),
            warnings: vec![],
        }
    }

    fn key(provider: &str) -> Key {
        (provider.into(), PathBuf::from("project"))
    }

    fn command<'a>(catalog: &'a Catalog, name: &str) -> &'a SlashCommand {
        catalog
            .commands
            .iter()
            .find(|command| command.name == name)
            .unwrap()
    }

    fn ready(commit: Commit) -> Catalog {
        match commit {
            Commit::Ready(value) => value,
            Commit::Invalidated => panic!("Expected a catalog"),
        }
    }

    #[test]
    fn commands_do_not_capture_file_paths_or_embedded_prose() {
        assert_eq!(
            split_command(" /skill:name  keep  spacing"),
            Some(("/skill:name", "keep  spacing"))
        );
        assert_eq!(split_command("/Users/me/src is the project"), None);
        assert_eq!(split_command("Read /file"), None);
        assert_eq!(split_command("/"), None);
    }

    #[test]
    fn btw_is_the_app_side_thread_for_every_harness() {
        for provider in ["claude", "codex", "kimi"] {
            let mut value = native_catalog(&["/btw"]);
            if provider == "kimi" {
                apply_terminal_names(&mut value, &HashSet::from(["/btw".into()]));
            }
            normalize(&mut value, provider);
            assert!(
                matches!(&command(&value, "/btw").invocation, Invocation::Action(action) if action == "btw"),
                "{provider}"
            );
            let result = resolve_from_catalog(provider, "/btw what changed?", &value).unwrap();
            assert_eq!(result.action.as_deref(), Some("btw"));
            assert_eq!(result.arguments, "what changed?");
        }
    }

    #[test]
    fn local_actions_do_not_shadow_provider_commands() {
        let mut catalog = Catalog {
            commands: vec![SlashCommand {
                id: "kimi:help".into(),
                name: "/help".into(),
                description: "Native help".into(),
                argument_hint: None,
                kind: "prompt".into(),
                source: "Kimi".into(),
                reason: None,
                invocation: Invocation::Native,
            }],
            warnings: vec![],
        };
        normalize(&mut catalog, "kimi");
        assert!(matches!(
            catalog
                .commands
                .iter()
                .find(|v| v.name == "/help")
                .unwrap()
                .invocation,
            Invocation::Native
        ));
        assert_eq!(
            catalog
                .commands
                .iter()
                .filter(|v| v.name == "/model")
                .count(),
            1
        );
    }

    #[test]
    fn deepseek_skills_resolve_as_native_prompts() {
        let mut catalog = Catalog {
            commands: vec![SlashCommand {
                id: "deepseek:skill:1".into(),
                name: "/ds-tdd".into(),
                description: "Test-first loop".into(),
                argument_hint: Some("[instructions]".into()),
                kind: "prompt".into(),
                source: "DeepSeek skill · project".into(),
                reason: None,
                invocation: Invocation::Native,
            }],
            warnings: vec![],
        };
        normalize(&mut catalog, "deepseek");
        assert!(matches!(
            command(&catalog, "/ds-tdd").invocation,
            Invocation::Native
        ));
        let result = resolve_from_catalog("deepseek", "/ds-tdd fix the bug", &catalog).unwrap();
        assert_eq!(result.prompt, "/ds-tdd fix the bug");
        assert!(result.skill.is_none() && result.action.is_none());
        assert!(result.accepts_attachments && !result.maintenance);
    }

    #[test]
    fn kimi_shell_fallbacks_preserve_acp_commands_and_help_aliases() {
        let mut catalog = native_catalog(&["/help", "/clear", "/fork"]);
        normalize(&mut catalog, "kimi");
        for name in ["/help", "/clear", "/fork"] {
            assert!(matches!(
                command(&catalog, name).invocation,
                Invocation::Native
            ));
        }
        for name in ["/editor", "/reload-tui", "/undo", "/sessions", "/?"] {
            let resolution = resolve_from_catalog("kimi", name, &catalog).unwrap();
            assert_eq!(
                resolution.action,
                Some(format!("console:{}", name.trim_start_matches('/')))
            );
        }
        assert_eq!(split_command("/?"), Some(("/?", "")));
        assert!(resolve_from_catalog("kimi", "/not-an-advertised-command", &catalog).is_err());
    }

    #[test]
    fn a_live_catalog_wins_over_an_older_in_flight_discovery() {
        let mut cache = CommandCache::default();
        let key = key("kimi");
        let revision = cache.begin(&key);
        cache.observe(key.clone(), &json!({}), native_catalog(&["/skill:current"]));
        let value = ready(cache.commit(
            key.clone(),
            revision,
            Ok(native_catalog(&["/skill:removed"])),
        ));
        assert!(value
            .commands
            .iter()
            .any(|entry| entry.name == "/skill:current"));
        assert!(!value
            .commands
            .iter()
            .any(|entry| entry.name == "/skill:removed"));
        assert_eq!(
            cache.cached(&key, None).unwrap().commands[0].name,
            "/skill:current"
        );
    }

    #[test]
    fn invalidation_rejects_stale_paths_until_a_new_discovery_finishes() {
        let mut cache = CommandCache::default();
        let key = key("codex");
        let revision = cache.begin(&key);
        cache.invalidate(key.clone());
        assert!(matches!(
            cache.commit(key.clone(), revision, Ok(native_catalog(&["/removed"]))),
            Commit::Invalidated
        ));
        assert!(cache.cached(&key, None).is_none());
        let fresh_revision = cache.begin(&key);
        let value = ready(cache.commit(
            key.clone(),
            fresh_revision,
            Ok(native_catalog(&["/current"])),
        ));
        assert_eq!(value.commands[0].name, "/current");
        let revision = cache.begin(&key);
        cache.invalidate(key.clone());
        assert!(matches!(
            cache.commit(key, revision, Err("private failure".into())),
            Commit::Invalidated
        ));
    }

    #[test]
    fn a_skill_change_forgets_that_checkouts_catalogs_and_their_running_discoveries() {
        let mut cache = CommandCache::default();
        let changed = ("claude".into(), PathBuf::from("changed-project"));
        let also_changed = ("deepseek".into(), PathBuf::from("changed-project"));
        let kept = ("claude".into(), PathBuf::from("other-project"));
        for key in [&changed, &also_changed, &kept] {
            cache.insert(key.clone(), Some(native_catalog(&["/before"])), HashSet::new());
        }
        let revision = cache.entries[&changed].revision;
        cache.forget(Some(Path::new("changed-project")));
        for key in [&changed, &also_changed] {
            assert!(cache.cached(key, None).is_none(), "{key:?}");
        }
        assert!(cache.cached(&kept, None).is_some());
        assert!(matches!(
            cache.commit(changed.clone(), revision, Ok(native_catalog(&["/stale"]))),
            Commit::Invalidated
        ));
        assert!(
            cache.cached(&changed, None).is_none(),
            "a scan that began before the change must not refill the entry"
        );
    }

    #[test]
    fn skill_changes_preserve_cursor_commands_advertised_by_a_live_task() {
        let mut cache = CommandCache::default();
        let key = key("cursor");
        let frame = json!({"method":"session/update","params":{"update":{
            "sessionUpdate":"available_commands_update",
            "availableCommands":[{"name":"review","description":"Review changes"}]
        }}});
        cache.observe(key.clone(), &frame, acp::parse_runtime("cursor", &frame).unwrap());
        cache.forget(None);
        assert!(cache.snapshot(&key).commands.iter().any(|cmd| cmd.id == "cursor:/review"));
        let revision = cache.begin(&key);
        let refreshed = ready(cache.commit(key, revision, Err(acp::NO_COMMANDS.into())));
        assert!(refreshed.commands.iter().any(|cmd| cmd.id == "cursor:/review"));
    }

    #[test]
    fn a_user_level_skill_change_forgets_every_checkouts_catalog() {
        let mut cache = CommandCache::default();
        let one = ("kimi".into(), PathBuf::from("one"));
        let two = ("codex".into(), PathBuf::from("two"));
        for key in [&one, &two] {
            cache.insert(key.clone(), Some(native_catalog(&["/before"])), HashSet::new());
        }
        cache.forget(None);
        for key in [&one, &two] {
            assert!(cache.cached(key, None).is_none(), "{key:?}");
        }
        assert_eq!(cache.entries.len(), 2, "revision markers stay");
    }

    #[test]
    fn a_checkout_spelled_with_dot_segments_still_matches_its_catalog() {
        let mut cache = CommandCache::default();
        let dir = std::env::temp_dir();
        let key = catalog_key("claude", &dir);
        cache.insert(key.clone(), Some(native_catalog(&["/before"])), HashSet::new());
        cache.forget(Some(&canonical_checkout(&dir.join("."))));
        assert!(cache.cached(&key, None).is_none());
    }

    #[test]
    fn failed_refresh_preserves_last_good_commands_without_leaking_errors() {
        let mut cache = CommandCache::default();
        let key = key("claude");
        cache.insert(
            key.clone(),
            Some(native_catalog(&["/ship"])),
            HashSet::new(),
        );
        for _ in 0..2 {
            let revision = cache.begin(&key);
            let value = ready(cache.commit(
                key.clone(),
                revision,
                Err("secret token at /private/config".into()),
            ));
            assert_eq!(command(&value, "/ship").description, "Run /ship");
            assert_eq!(value.warnings, vec![REFRESH_WARNING]);
        }
        assert!(cache.cached(&key, None).is_some());
    }

    #[test]
    fn kimi_auth_warning_is_allowlisted_and_keeps_the_last_good_catalog() {
        let mut cache = CommandCache::default();
        let key = key("kimi");
        cache.insert(
            key.clone(),
            Some(native_catalog(&["/skill:build"])),
            HashSet::new(),
        );
        for _ in 0..2 {
            let revision = cache.begin(&key);
            let value = ready(cache.commit(key.clone(), revision, Err(kimi::AUTH_REQUIRED.into())));
            assert_eq!(
                command(&value, "/skill:build").description,
                "Run /skill:build"
            );
            assert_eq!(value.warnings, vec![kimi::AUTH_REQUIRED]);
        }
        let revision = cache.begin(&key);
        let value = ready(cache.commit(
            key.clone(),
            revision,
            Err(format!("{} SECRET", kimi::AUTH_REQUIRED)),
        ));
        assert_eq!(value.warnings, vec![REFRESH_WARNING]);
        assert_eq!(
            command(&value, "/skill:build").description,
            "Run /skill:build"
        );
        let revision = cache.begin(&key);
        let value = ready(cache.commit(key, revision, Ok(native_catalog(&["/skill:current"]))));
        assert!(value.warnings.is_empty());
        let other_key = ("claude".into(), PathBuf::from("project"));
        let revision = cache.begin(&other_key);
        let value = ready(cache.commit(other_key, revision, Err(kimi::AUTH_REQUIRED.into())));
        assert_eq!(value.warnings, vec![REFRESH_WARNING]);
    }

    #[test]
    fn lru_cache_is_bounded_and_expired_entries_are_not_reused() {
        let mut cache = CommandCache::default();
        let now = Instant::now();
        for index in 0..16 {
            let key = ("kimi".into(), PathBuf::from(format!("project-{index}")));
            cache.insert(
                key.clone(),
                Some(native_catalog(&["/compact"])),
                HashSet::new(),
            );
            cache.entries.get_mut(&key).unwrap().touched = now - Duration::from_secs(30 - index);
        }
        let oldest = ("kimi".into(), PathBuf::from("project-0"));
        let next_oldest = ("kimi".into(), PathBuf::from("project-1"));
        assert!(cache.cached(&oldest, None).is_some());
        cache.insert(
            key("kimi"),
            Some(native_catalog(&["/status"])),
            HashSet::new(),
        );
        assert_eq!(cache.entries.len(), 16);
        assert!(cache.entries.contains_key(&oldest));
        assert!(!cache.entries.contains_key(&next_oldest));
        cache.entries.get_mut(&oldest).unwrap().updated = now - CACHE_AGE;
        assert!(cache.cached(&oldest, None).is_none());
        assert!(
            cache.entries[&oldest].catalog.is_some(),
            "Refresh failures can still recover the prior catalog"
        );
    }

    #[test]
    fn idle_entries_are_purged_unless_a_discovery_holds_their_gate() {
        let mut cache = CommandCache::default();
        let now = Instant::now();
        let idle = ("kimi".into(), PathBuf::from("idle"));
        let waiting = ("kimi".into(), PathBuf::from("waiting"));
        let recent = ("kimi".into(), PathBuf::from("recent"));
        for key in [&idle, &waiting, &recent] {
            cache.insert(key.clone(), Some(native_catalog(&["/compact"])), HashSet::new());
        }
        let gate = cache.discovery(&waiting);
        for key in [&idle, &waiting] {
            cache.entries.get_mut(key).unwrap().touched = now - IDLE;
        }
        // Any touch purges, even a lookup of another key.
        assert!(cache.cached(&("kimi".into(), PathBuf::from("miss")), None).is_none());
        assert!(!cache.entries.contains_key(&idle));
        assert!(cache.entries.contains_key(&waiting));
        assert!(cache.cached(&recent, None).is_some());
        drop(gate);
        cache.entries.get_mut(&waiting).unwrap().touched = now - IDLE;
        cache.snapshot(&recent);
        assert!(!cache.entries.contains_key(&waiting));
        assert_eq!(cache.entries.len(), 1);
    }

    /// A phone below the task's mode resolves against the cache: a switched-off skill there
    /// gets the switched-off error (not "Unknown command"), and a stale entry is never
    /// refreshed, so no harness is launched.
    #[tokio::test]
    async fn resolve_known_reports_switched_off_skills_without_launching_a_harness() {
        let cwd = PathBuf::from(format!("/resolve-known-{}", uuid::Uuid::new_v4()));
        let key = catalog_key("claude", &cwd);
        let skill = SlashCommand {
            id: "test:/release".into(),
            name: "/release".into(),
            description: "Release".into(),
            argument_hint: None,
            kind: "prompt".into(),
            source: "skill".into(),
            reason: None,
            invocation: Invocation::Skill { name: "release".into(), path: cwd.join(".claude/skills/release/SKILL.md") },
        };
        let stale = Instant::now() - CACHE_AGE;
        let revision = {
            let mut cache = CACHE.lock().unwrap();
            let revision = cache.insert(key.clone(), Some(Catalog { commands: vec![skill], warnings: vec![] }), HashSet::new());
            cache.entries.get_mut(&key).unwrap().updated = stale;
            revision
        };
        let disabled: std::collections::BTreeSet<String> = ["release".to_string()].into();
        let error = resolve_known_by("claude", &cwd, "/release now", |catalog| async {
            skill_switches::resolve_with("claude", "/release now", catalog, &disabled, Default::default)
        })
        .await
        .err()
        .unwrap();
        assert_eq!(error, crate::skill_manager::off_error(&disabled, "release"));
        let cache = CACHE.lock().unwrap();
        let entry = &cache.entries[&key];
        assert_eq!((entry.revision, entry.updated), (revision, stale), "no discovery ran");
    }

    #[tokio::test]
    async fn snapshots_expose_local_controls_without_launching_a_harness() {
        let catalog = snapshot("antigravity", Path::new("/snapshot-only-project"))
            .await
            .unwrap();
        assert_eq!(command(&catalog, "/model").source, "PandaCode");
        assert_eq!(command(&catalog, "/settings").kind, "action");
        assert!(snapshot("unknown", Path::new("/snapshot-only-project"))
            .await
            .is_err());
    }

    /// The switch reads (settings, SQLite, SKILL.md) run on a blocking thread, never on the
    /// async runtime's own thread.
    #[tokio::test(flavor = "current_thread")]
    async fn slash_skill_switch_reads_run_on_a_blocking_thread_not_the_async_runtime() {
        let runtime = std::thread::current().id();
        let cwd = Path::new("/snapshot-only-project");
        let shown = snapshot("claude", cwd).await.unwrap();
        assert!(skill_switches::resolve_at("claude", "/model", shown, cwd)
            .await
            .is_ok());
        let readers = skill_switches::READERS.lock().unwrap().clone();
        assert!(!readers.is_empty());
        assert!(!readers.contains(&runtime));
    }

    #[test]
    fn startup_timeouts_preserve_cached_commands_without_echoing_process_output() {
        let mut cache = CommandCache::default();
        let key = key("antigravity");
        let revision = cache.insert(key.clone(), Some(native_catalog(&["/review"])), HashSet::new());
        let timeout = crate::providers::acp::ACP_STARTUP_TIMEOUT;
        let catalog = ready(cache.commit(key.clone(), revision, Err(format!("{timeout} SECRET process output"))));
        assert_eq!(catalog.warnings, vec![timeout]);
        assert_eq!(command(&catalog, "/review").name, "/review");
        let revision = cache.begin(&key);
        let catalog = ready(cache.commit(key, revision, Err(acp::NO_COMMANDS.into())));
        assert_eq!(catalog.warnings, vec![acp::NO_COMMANDS]);
        assert_eq!(command(&catalog, "/review").name, "/review");
    }

    #[test]
    fn cache_snapshots_retain_stale_commands_while_refresh_is_required() {
        let mut cache = CommandCache::default();
        let key = key("antigravity");
        cache.insert(key.clone(), Some(native_catalog(&["/review"])), HashSet::new());
        cache.entries.get_mut(&key).unwrap().updated = Instant::now() - CACHE_AGE;
        assert!(cache.cached(&key, None).is_none());
        assert_eq!(command(&cache.snapshot(&key), "/review").name, "/review");
        assert_eq!(command(&cache.snapshot(&key), "/model").kind, "action");
    }

    #[tokio::test]
    async fn discovery_for_the_same_project_shares_a_gate_across_runtime_updates() {
        let mut cache = CommandCache::default();
        let key = key("antigravity");
        let first = cache.discovery(&key);
        let guard = first.lock().await;
        cache.insert(key.clone(), Some(native_catalog(&["/review"])), HashSet::new());
        let second = cache.discovery(&key);
        assert!(second.try_lock().is_err());
        cache.invalidate(key.clone());
        assert!(cache.discovery(&key).try_lock().is_err());
        drop(guard);
        assert!(second.try_lock().is_ok());
        assert!(cache.discovery(&("opencode".into(), PathBuf::from("other-project"))).try_lock().is_ok());
    }

    #[test]
    fn evicted_discovery_cannot_overwrite_a_recreated_key() {
        let mut cache = CommandCache::default();
        let key = key("kimi");
        let old_revision = cache.begin(&key);
        cache.entries.remove(&key);
        let new_revision = cache.begin(&key);
        assert_ne!(old_revision, new_revision);
        assert!(matches!(
            cache.commit(key.clone(), old_revision, Ok(native_catalog(&["/old"]))),
            Commit::Invalidated
        ));
        let value = ready(cache.commit(key, new_revision, Ok(native_catalog(&["/new-skill"]))));
        assert_eq!(value.commands[0].name, "/new-skill");
    }

    #[test]
    fn claude_names_only_init_preserves_rich_fields_and_terminal_classification() {
        let mut cache = CommandCache::default();
        let key = key("claude");
        let rich = json!({"type":"control_response","response":{"subtype":"success","response":{
            "commands":[{"name":"ship","description":"Ship a release","argumentHint":"<version>"},{"name":"interactive-only","description":"Terminal action"}],
            "terminal_slash_commands":["interactive-only"]
        }}});
        cache.observe(key.clone(), &rich, claude::parse_runtime(&rich).unwrap());
        let init = json!({"type":"system","subtype":"init","slash_commands":["ship","interactive-only","model"]});
        cache.observe(key.clone(), &init, claude::parse_runtime(&init).unwrap());
        let value = cache.cached(&key, None).unwrap();
        assert_eq!(command(&value, "/ship").description, "Ship a release");
        assert_eq!(
            command(&value, "/ship").argument_hint.as_deref(),
            Some("<version>")
        );
        assert!(matches!(
            command(&value, "/interactive-only").invocation,
            Invocation::Action(ref action) if action == "console:interactive-only"
        ));
        assert!(
            matches!(&command(&value, "/model").invocation, Invocation::Action(action) if action == "model")
        );
        let changed = json!({"type":"system","subtype":"commands_changed","commands":[{"name":"interactive-only","description":"Updated terminal action"}]});
        cache.observe(
            key.clone(),
            &changed,
            claude::parse_runtime(&changed).unwrap(),
        );
        let value = cache.cached(&key, None).unwrap();
        assert!(matches!(
            command(&value, "/interactive-only").invocation,
            Invocation::Action(ref action) if action == "console:interactive-only"
        ));
        assert!(
            !value.commands.iter().any(|entry| entry.name == "/ship"),
            "Updates are full replacements"
        );
        let explicit = json!({"type":"system","subtype":"commands_changed","commands":[{"name":"interactive-only"}],"terminal_slash_commands":[]});
        cache.observe(
            key.clone(),
            &explicit,
            claude::parse_runtime(&explicit).unwrap(),
        );
        assert!(matches!(
            command(&cache.cached(&key, None).unwrap(), "/interactive-only").invocation,
            Invocation::Native
        ));
    }

    #[test]
    fn only_a_native_compact_withholds_the_next_warm_spare() {
        let names = ["/compact", "/status", "/context", "/usage", "/cost", "/mcp", "/tasks", "/help", "/review"];
        let value = native_catalog(&names);
        for text in ["/compact", "/compact keep the API notes"] {
            let result = resolve_from_catalog("claude", text, &value).unwrap();
            assert!(result.maintenance && result.compacts(), "{text}");
        }
        for name in &names[1..8] {
            let result = resolve_from_catalog("claude", name, &value).unwrap();
            assert!(result.maintenance, "{name} stays a maintenance command");
            assert!(!result.compacts(), "{name} still warms the next turn");
        }
        assert!(!resolve_from_catalog("claude", "/review", &value).unwrap().compacts());
        assert!(!plain_resolution("/compact").compacts(), "unresolved text is not the command");
    }

    #[test]
    fn native_kimi_commands_normalize_only_the_separator_and_reject_images() {
        let value = native_catalog(&["/skill:build", "/compact"]);
        for text in [
            "/skill:build\t  keep  spacing\nand lines",
            "/skill:build\nkeep  spacing\nand lines",
        ] {
            let result = resolve_from_catalog("kimi", text, &value).unwrap();
            assert_eq!(result.prompt, "/skill:build keep  spacing\nand lines");
            assert!(!result.accepts_attachments);
            assert!(!result.maintenance);
        }
        let result = resolve_from_catalog("kimi", "/compact\t\n ", &value).unwrap();
        assert_eq!(result.prompt, "/compact");
        assert!(result.maintenance);
        assert!(!result.accepts_attachments);
        assert!(
            resolve_from_catalog("kimi", "Build from this screenshot", &value)
                .unwrap()
                .accepts_attachments
        );
        assert!(
            resolve_from_catalog("claude", "/skill:build image", &value)
                .unwrap()
                .accepts_attachments
        );
    }

    #[test]
    fn app_controls_override_native_commands_without_changing_native_work_commands() {
        let mut value = native_catalog(&[
            "/model",
            "/permissions",
            "/new",
            "/theme",
            "/rename",
            "/btw",
            "/compact",
            "/review",
            "/help",
            "/status",
        ]);
        normalize(&mut value, "claude");
        for name in ["/model", "/permissions", "/new", "/theme", "/rename", "/btw"] {
            assert!(matches!(
                command(&value, name).invocation,
                Invocation::Action(_)
            ));
            assert_eq!(command(&value, name).source, "PandaCode");
            assert!(resolve_from_catalog("claude", name, &value)
                .unwrap()
                .action
                .is_some());
        }
        for name in ["/compact", "/review", "/help", "/status"] {
            assert!(matches!(
                command(&value, name).invocation,
                Invocation::Native
            ));
            assert!(resolve_from_catalog("kimi", name, &value)
                .unwrap()
                .action
                .is_none());
        }
        assert!(resolve_from_catalog("claude", "/model opus", &value)
            .err()
            .unwrap()
            .contains("does not accept arguments"));
        assert_eq!(
            resolve_from_catalog("kimi", "/rename\tMy new task", &value)
                .unwrap()
                .arguments,
            "My new task"
        );
    }

    #[tokio::test]
    async fn local_controls_resolve_without_waiting_for_discovery() {
        let permits = DISCOVERY.acquire_many(2).await.unwrap();
        let result = tokio::time::timeout(
            Duration::from_millis(100),
            resolve("claude", Path::new("missing-project"), "/model"),
        )
        .await
        .expect("A local control must not wait for CLI discovery")
        .unwrap();
        assert_eq!(result.action.as_deref(), Some("model"));
        let console = resolve("kimi", Path::new("missing-project"), "/console /login")
            .await
            .unwrap();
        assert_eq!(console.action.as_deref(), Some("console"));
        assert_eq!(console.arguments, "/login");
        let resume = resolve("codex", Path::new("missing-project"), "/resume game")
            .await
            .unwrap();
        assert_eq!(resume.action.as_deref(), Some("conversations"));
        assert_eq!(resume.arguments, "game");
        drop(permits);
    }

    #[test]
    fn console_commands_preserve_arguments_without_becoming_model_prompts() {
        let mut value = native_catalog(&["/interactive-only"]);
        apply_terminal_names(&mut value, &HashSet::from(["/interactive-only".into()]));
        let result =
            resolve_from_catalog("claude", "/interactive-only exact  args", &value).unwrap();
        assert_eq!(result.action.as_deref(), Some("console:interactive-only"));
        assert_eq!(result.arguments, "exact  args");
        assert!(result.skill.is_none());
        assert!(!result.maintenance);
        assert_eq!(command(&value, "/interactive-only").kind, "action");
    }

    #[test]
    fn each_argument_aware_app_route_preserves_user_input() {
        for action in [
            "btw",
            "goal",
            "usage",
            "conversations",
            "fork",
            "export",
            "worktree",
            "plan",
            "fast",
            "mention",
            "cd",
            "init",
            "recap",
            "console",
            "console:feedback",
        ] {
            let value = Catalog {
                commands: vec![action_command(
                    "/fixture",
                    "Fixture",
                    action,
                    Some("[arguments]"),
                )],
                warnings: Vec::new(),
            };
            let result = resolve_from_catalog("codex", "/fixture preserve  this", &value).unwrap();
            assert_eq!(result.action.as_deref(), Some(action));
            assert_eq!(result.arguments, "preserve  this");
        }
        for action in [
            "model",
            "permissions",
            "jobs",
            "archive",
            "delete",
            "preferences",
        ] {
            let value = Catalog {
                commands: vec![action_command("/fixture", "Fixture", action, None)],
                warnings: Vec::new(),
            };
            assert!(resolve_from_catalog("codex", "/fixture extra", &value).is_err());
        }
    }
}
