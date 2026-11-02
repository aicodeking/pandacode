//! Named provider connections: several setups of one harness (work and personal
//! subscriptions, separate Pi profiles). Each has its own executable, extra
//! arguments, environment and config folder. Non-secret values live in
//! `connections.json` beside the provider settings; secret values live in the
//! OS secure store under one account per connection and variable, and never
//! reach the webview, logs or errors. A task without a connection uses the
//! global provider configuration, exactly as before.
use crate::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const SERVICE: &str = "app.pandacode.connections";
const MAX_CONNECTIONS: usize = 50;
const MAX_ARGS: usize = 32;
const MAX_ARG_LEN: usize = 1024;
const MAX_ENV: usize = 64;
const MAX_ENV_VALUE: usize = 4096;
const MAX_NAME: usize = 60;
// ponytail: assignments of deleted tasks stay until the cap trims them; prune
// on task deletion if this ever matters.
const MAX_TASKS: usize = 5000;
// Named connections configure CLI harnesses; Local Models has its own host settings.
const PROVIDERS: &[&str] = &[
    "claude", "codex", "kimi", "opencode", "glm", "antigravity", "grok", "mimo", "alibaba", "pi", "deepseek", "commandcode", "cline", "kilo", "goose", "qwen", "letta", "fx", "omp", "github-copilot", "muse", "devin", "zcode", "hermes", "cursor", "vibe",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Connection {
    pub id: String,
    pub provider: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Non-secret variables with their values.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Names of variables whose values are in the secure store.
    #[serde(default)]
    pub secret_env: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// Bumped on every save, so a warm agent never outlives a changed connection.
    #[serde(default)]
    pub revision: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    connections: Vec<Connection>,
    /// Task id → connection id.
    tasks: BTreeMap<String, String>,
    /// Harnesses whose accounts form a pool (`account_pool.rs`).
    #[serde(default)]
    pools: BTreeSet<String>,
    /// Pool members left out by the user, as `provider/id` (`provider/` is the harness's own setup).
    #[serde(default)]
    pool_excluded: BTreeSet<String>,
}

struct Runtime {
    path: PathBuf,
    data: Snapshot,
}
static CONFIG: OnceLock<Mutex<Runtime>> = OnceLock::new();

pub fn setup(dir: &Path) -> Result<()> {
    let path = dir.join("connections.json");
    let data = match std::fs::read(&path) {
        Ok(bytes) if bytes.len() > 1024 * 1024 => return Err("Connections file is too large.".into()),
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "Could not load provider connections.".to_owned())?,
        Err(_) => Snapshot::default(),
    };
    CONFIG
        .set(Mutex::new(Runtime { path, data }))
        .map_err(|_| "Provider connections are already initialized.".into())
}

fn runtime() -> Result<std::sync::MutexGuard<'static, Runtime>> {
    CONFIG
        .get()
        .ok_or("Provider connections are not initialized.")?
        .lock()
        .map_err(|e| e.to_string())
}

fn persist(runtime: &mut Runtime, next: Snapshot) -> Result<()> {
    let temp = runtime.path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if let Err(error) = std::fs::rename(&temp, &runtime.path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.to_string());
    }
    runtime.data = next;
    Ok(())
}

/// The connection a task launches with, if it has one for this provider.
/// An assignment left from another provider is ignored.
pub fn for_task(session_id: &str, provider: &str) -> Option<Connection> {
    let runtime = CONFIG.get()?.lock().ok()?;
    let id = runtime.data.tasks.get(session_id)?;
    runtime.data.connections.iter().find(|c| &c.id == id && c.provider == provider).cloned()
}

/// A saved connection by id, for on-demand checks such as usage.
pub fn get(id: &str) -> Option<Connection> {
    let runtime = CONFIG.get()?.lock().ok()?;
    runtime.data.connections.iter().find(|c| c.id == id).cloned()
}

/// Whether the harness's accounts form a pool.
pub fn pooled(provider: &str) -> bool {
    CONFIG.get().and_then(|r| r.lock().ok()).is_some_and(|r| r.data.pools.contains(provider))
}

/// The harness's connections, in list order: the pool after its own setup.
pub fn pool_members(provider: &str) -> Vec<Connection> {
    CONFIG.get().and_then(|r| r.lock().ok()).map(|r| r.data.connections.iter().filter(|c| c.provider == provider).cloned().collect()).unwrap_or_default()
}

/// Members of the harness's pool the user left out (`""` is its own setup).
pub fn pool_excluded(provider: &str) -> BTreeSet<String> {
    let prefix = format!("{provider}/");
    CONFIG.get().and_then(|r| r.lock().ok()).map(|r| r.data.pool_excluded.iter().filter_map(|k| k.strip_prefix(&prefix).map(str::to_owned)).collect()).unwrap_or_default()
}

/// Puts one account in or out of its harness's pool.
#[tauri::command]
pub async fn connection_pool_member_set(provider: String, id: String, included: bool) -> Result<Snapshot> {
    crate::blocking(move || {
        let mut runtime = runtime()?;
        if !crate::account_pool::MULTI_ACCOUNT.contains(&provider.as_str()) || (!id.is_empty() && !runtime.data.connections.iter().any(|c| c.id == id && c.provider == provider)) {
            return Err("This account is not in the pool.".into());
        }
        let mut next = runtime.data.clone();
        let member = format!("{provider}/{id}");
        if included { next.pool_excluded.remove(&member); } else { next.pool_excluded.insert(member); }
        persist(&mut runtime, next)?;
        Ok(runtime.data.clone())
    })
    .await
}

/// Moves a task to another account of its pool. Unlike `connection_assign` the harness session
/// is kept: the pool has already carried it into the new account's config folder.
pub(crate) fn reassign(session_id: &str, connection_id: Option<String>) -> Result<()> {
    save_assignment(session_id.to_owned(), connection_id).map(|_| ())
}

/// Turns a harness's account pool on or off.
#[tauri::command]
pub async fn connection_pool_set(provider: String, enabled: bool) -> Result<Snapshot> {
    if !crate::account_pool::POOLED.contains(&provider.as_str()) {
        return Err("Account pools are available for Claude Code and Codex.".into());
    }
    crate::blocking(move || {
        let mut runtime = runtime()?;
        let mut next = runtime.data.clone();
        if enabled { next.pools.insert(provider); } else { next.pools.remove(&provider); }
        persist(&mut runtime, next)?;
        Ok(runtime.data.clone())
    })
    .await
}

/// A connection made by "Add account…": a fresh config folder and the line that signs it in.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAccount {
    snapshot: Snapshot,
    id: String,
    config_dir: String,
    command: String,
}

/// Highest folder number tried for a new pool account.
const MAX_ACCOUNT_DIRS: u32 = 99;

/// Claims the first free `<home>/.<provider>-pandacode-<n>` (n from 2), owner-only on unix.
fn new_account_dir(home: &Path, provider: &str) -> Result<(PathBuf, u32)> {
    for n in 2..=MAX_ACCOUNT_DIRS {
        let dir = home.join(format!(".{provider}-pandacode-{n}"));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok((dir, n)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Could not create {}: {error}", dir.display())),
        }
    }
    Err("Every account folder number is taken. Remove an unused one from your home folder.".into())
}

/// The shell line that signs a harness in with its config folder (PowerShell on Windows, as the terminal prefers).
fn sign_in_command(provider: &str, dir: &str, windows: bool) -> String {
    let (var, login) = if provider == "codex" { ("CODEX_HOME", "codex login") } else { ("CLAUDE_CONFIG_DIR", "claude auth login") };
    if windows {
        // PowerShell also ends a single-quoted string at typographic single quotes; the variable
        // is removed afterwards so later runs in that terminal keep the main account.
        let quoted: String = dir.chars().flat_map(|c| if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { vec![c, c] } else { vec![c] }).collect();
        format!("$env:{var}='{quoted}'; {login}; Remove-Item Env:{var}")
    } else {
        format!("{var}='{}' {login}", dir.replace('\'', "'\\''"))
    }
}

/// Adds a pool account: a new owner-only config folder and a connection that uses it.
#[tauri::command]
pub async fn connection_new_account(provider: String) -> Result<NewAccount> {
    if !crate::account_pool::POOLED.contains(&provider.as_str()) {
        return Err("Account pools are available for Claude Code and Codex.".into());
    }
    crate::blocking(move || {
        let home = crate::agent_usage_providers::home().ok_or("Could not find your home folder.")?;
        let mut runtime = runtime()?;
        if runtime.data.connections.len() >= MAX_CONNECTIONS {
            return Err(format!("Use up to {MAX_CONNECTIONS} connections."));
        }
        let (dir, n) = new_account_dir(&home, &provider)?;
        let config_dir = dir.to_string_lossy().into_owned();
        let label = if provider == "codex" { "Codex" } else { "Claude" };
        // The folder number names the account unless a connection already has that name.
        let taken = |name: &str| runtime.data.connections.iter().any(|c| c.name.eq_ignore_ascii_case(name));
        let name = (n..n + 100).map(|k| format!("{label} account {k}")).find(|name| !taken(name)).unwrap_or_else(|| format!("{label} account {n}"));
        let input = Input { id: None, provider: provider.clone(), name, executable: None, args: vec![], env: vec![], config_dir: Some(config_dir.clone()) };
        let saved = validated(input, None).and_then(|(connection, _)| {
            let mut next = runtime.data.clone();
            next.connections.push(connection.clone());
            persist(&mut runtime, next).map(|()| connection)
        });
        let connection = match saved {
            Ok(connection) => connection,
            Err(error) => { let _ = std::fs::remove_dir(&dir); return Err(error); }
        };
        Ok(NewAccount { snapshot: runtime.data.clone(), id: connection.id, command: sign_in_command(&provider, &config_dir, cfg!(windows)), config_dir })
    })
    .await
}

/// The folder variable each harness reads for its own config and login.
fn config_dir_var(provider: &str) -> Option<&'static str> {
    match provider {
        "claude" | "glm" | "mimo" | "alibaba" => Some("CLAUDE_CONFIG_DIR"),
        "codex" => Some("CODEX_HOME"),
        "pi" => Some("PI_CODING_AGENT_DIR"),
        "opencode" => Some("OPENCODE_CONFIG_DIR"),
        "kilo" => Some("KILO_CONFIG_DIR"),
        _ => None,
    }
}

fn secret_account(id: &str, name: &str) -> String {
    format!("{id}/{name}")
}

/// Everything a launch needs from a connection. `secrets` are only for redaction.
pub struct Launch {
    pub executable: Option<PathBuf>,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub secrets: Vec<String>,
}

pub fn launch(connection: &Connection) -> Result<Launch> {
    launch_with(connection, |account| crate::secret_store::get(SERVICE, account))
}

fn launch_with(connection: &Connection, secret: impl Fn(&str) -> Option<String>) -> Result<Launch> {
    let mut env: Vec<(String, String)> = connection.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut secrets = Vec::new();
    for name in &connection.secret_env {
        let value = secret(&secret_account(&connection.id, name)).ok_or_else(|| {
            format!("The saved value of {name} for the connection “{}” is missing. Enter it again in Settings.", connection.name)
        })?;
        secrets.push(value.clone());
        env.push((name.clone(), value));
    }
    if let (Some(dir), Some(var)) = (&connection.config_dir, config_dir_var(&connection.provider)) {
        env.push((var.into(), dir.clone()));
    }
    Ok(Launch { executable: connection.executable.as_ref().map(PathBuf::from), args: connection.args.clone(), env, secrets })
}

impl Launch {
    pub fn apply(&self, command: &mut tokio::process::Command) {
        command.args(&self.args).envs(self.env.iter().map(|(k, v)| (k, v)));
    }
    pub fn redact(&self, text: &str) -> String {
        self.secrets.iter().filter(|s| !s.is_empty()).fold(text.to_owned(), |text, secret| text.replace(secret.as_str(), "[redacted]"))
    }
}

/// Part of the warm-agent key: a different connection (or a changed one) never adopts
/// another's process. Holds only the id and revision, never values.
pub fn warm_key(session_id: &str, provider: &str) -> String {
    for_task(session_id, provider).map(|c| format!("{}#{}", c.id, c.revision)).unwrap_or_default()
}

fn valid_env_name(name: &str) -> bool {
    crate::provider_settings::valid_env_name(name)
}

/// One variable from the settings form. A secret without a value keeps its saved one.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvInput {
    name: String,
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    secret: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    #[serde(default)]
    id: Option<String>,
    provider: String,
    name: String,
    #[serde(default)]
    executable: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: Vec<EnvInput>,
    #[serde(default)]
    config_dir: Option<String>,
}

fn validate_args(args: &[String]) -> Result<()> {
    if args.len() > MAX_ARGS {
        return Err(format!("Use up to {MAX_ARGS} launch arguments."));
    }
    if args.iter().any(|a| a.is_empty() || a.len() > MAX_ARG_LEN || a.contains('\0')) {
        return Err(format!("Launch arguments must be non-empty, under {MAX_ARG_LEN} characters and contain no NUL."));
    }
    Ok(())
}

fn validate_dir(dir: Option<String>, provider: &str) -> Result<Option<String>> {
    let Some(dir) = dir.filter(|d| !d.trim().is_empty()) else { return Ok(None) };
    if config_dir_var(provider).is_none() {
        return Err("Set this harness's config folder variable under Environment instead.".into());
    }
    if dir.len() > 4096 || dir.chars().any(char::is_control) || !Path::new(&dir).is_absolute() {
        return Err("Choose an absolute config folder path.".into());
    }
    Ok(Some(dir))
}

const KEYLESS_COMMANDCODE: &str =
    "Only one Command Code account can use the default command-code login. Give this account its own Command Code API key.";

fn owns_commandcode_key(env: &BTreeMap<String, String>, secret_env: &[String]) -> bool {
    let name = crate::provider_settings::COMMANDCODE_KEY.env;
    env.get(name).is_some_and(|value| !value.trim().is_empty()) || secret_env.iter().any(|key| key == name)
}

fn keyless_commandcode_conflict(
    connections: &[Connection],
    provider: &str,
    env: &BTreeMap<String, String>,
    secret_env: &[String],
    editing: Option<&str>,
) -> bool {
    provider == "commandcode"
        && !owns_commandcode_key(env, secret_env)
        && connections.iter().any(|c| {
            c.provider == "commandcode" && Some(c.id.as_str()) != editing && !owns_commandcode_key(&c.env, &c.secret_env)
        })
}

/// Checks everything except secret values, which go straight to the secure store.
/// Returns the stored connection and the secrets to save (name, value).
fn validated(input: Input, existing: Option<&Connection>) -> Result<(Connection, Vec<(String, String)>)> {
    if !PROVIDERS.contains(&input.provider.as_str()) {
        return Err("Choose an available harness.".into());
    }
    if let Some(existing) = existing {
        if existing.provider != input.provider {
            return Err("A connection's harness cannot change. Add a new connection instead.".into());
        }
    }
    let name = input.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("Give the connection a name of up to {MAX_NAME} characters."));
    }
    validate_args(&input.args)?;
    let executable = match input.executable.filter(|p| !p.trim().is_empty()) {
        Some(path) => crate::provider_settings::validated_executable_path(&path)?,
        None => None,
    };
    let config_dir = validate_dir(input.config_dir, &input.provider)?;
    if input.env.len() > MAX_ENV {
        return Err(format!("Use up to {MAX_ENV} environment variables."));
    }
    let mut env = BTreeMap::new();
    let mut secret_env = Vec::new();
    let mut secrets = Vec::new();
    for var in input.env {
        if !valid_env_name(&var.name) {
            return Err("Environment variable names use letters, digits and underscores, and do not start with a digit.".into());
        }
        if env.contains_key(&var.name) || secret_env.contains(&var.name) {
            return Err(format!("{} is listed twice.", var.name));
        }
        let value = var.value.filter(|v| !v.is_empty());
        if value.as_ref().is_some_and(|v| v.len() > MAX_ENV_VALUE || v.contains('\0')) {
            return Err(format!("The value of {} is too long or contains NUL.", var.name));
        }
        if var.secret && config_dir_var(&input.provider) == Some(var.name.as_str()) {
            return Err(format!("{} is a folder, not a secret. Set it as the config folder instead.", var.name));
        }
        // A Command Code API key is always a secret, whatever the form sent. A key an older build
        // saved in plain text moves to the secure store when the connection is next saved.
        let forced = var.name == crate::provider_settings::COMMANDCODE_KEY.env;
        if var.secret || forced {
            let legacy = existing.and_then(|c| c.env.get(&var.name)).filter(|v| !v.trim().is_empty()).cloned();
            match value.or(legacy) {
                Some(value) => secrets.push((var.name.clone(), value)),
                None if existing.is_some_and(|c| c.secret_env.contains(&var.name)) => {}
                // An empty plain field is no key at all.
                None if !var.secret => continue,
                None => return Err(format!("Enter a value for {}.", var.name)),
            }
            secret_env.push(var.name);
        } else {
            env.insert(var.name, value.unwrap_or_default());
        }
    }
    let connection = Connection {
        id: existing.map_or_else(|| uuid::Uuid::new_v4().to_string(), |c| c.id.clone()),
        provider: input.provider,
        name,
        executable,
        args: input.args,
        env,
        secret_env,
        config_dir,
        revision: existing.map_or(1, |c| c.revision + 1),
    };
    Ok((connection, secrets))
}

#[tauri::command]
pub async fn connections_list() -> Result<Snapshot> {
    Ok(runtime()?.data.clone())
}

#[tauri::command]
pub async fn connection_save(connection: Input) -> Result<Snapshot> {
    crate::blocking(move || {
        let mut runtime = runtime()?;
        let index = match &connection.id {
            Some(id) => Some(runtime.data.connections.iter().position(|c| &c.id == id).ok_or("This connection no longer exists.")?),
            None if runtime.data.connections.len() >= MAX_CONNECTIONS => return Err(format!("Use up to {MAX_CONNECTIONS} connections.")),
            None => None,
        };
        let previous = index.map(|i| runtime.data.connections[i].clone());
        let (saved, secrets) = validated(connection, previous.as_ref())?;
        let editing = index.map(|_| saved.id.as_str());
        if keyless_commandcode_conflict(&runtime.data.connections, &saved.provider, &saved.env, &saved.secret_env, editing) {
            return Err(KEYLESS_COMMANDCODE.into());
        }
        for (name, value) in &secrets {
            crate::secret_store::set(SERVICE, &secret_account(&saved.id, name), value)?;
        }
        for dropped in previous.iter().flat_map(|c| &c.secret_env).filter(|n| !saved.secret_env.contains(n)) {
            crate::secret_store::remove(SERVICE, &secret_account(&saved.id, dropped));
        }
        let mut next = runtime.data.clone();
        match index {
            Some(i) => next.connections[i] = saved,
            None => next.connections.push(saved),
        }
        persist(&mut runtime, next)?;
        Ok(runtime.data.clone())
    })
    .await
}

#[tauri::command]
pub async fn connection_delete(state: tauri::State<'_, crate::AppState>, id: String) -> Result<Snapshot> {
    // The running-agent check and the save happen under the agents lock (agents → connections,
    // the order `connection_assign` uses), so no task can start on this connection in between.
    let (snapshot, affected, removed) = {
        let agents = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?;
        let mut runtime = runtime()?;
        let affected: Vec<String> = runtime.data.tasks.iter().filter(|(_, c)| **c == id).map(|(task, _)| task.clone()).collect();
        if affected.iter().any(|task| agents.contains_key(task)) {
            return Err("Stop the agents using this connection before deleting it.".into());
        }
        let Some(removed) = runtime.data.connections.iter().find(|c| c.id == id).cloned() else {
            return Ok(runtime.data.clone());
        };
        let mut next = runtime.data.clone();
        next.connections.retain(|c| c.id != id);
        next.tasks.retain(|_, connection| *connection != id);
        next.pool_excluded.retain(|member| !member.ends_with(&format!("/{id}")));
        persist(&mut runtime, next)?;
        (runtime.data.clone(), affected, removed)
    };
    for name in &removed.secret_env {
        crate::secret_store::remove(SERVICE, &secret_account(&removed.id, name));
    }
    // The tasks go back to the harness's own setup, whose copy of their session (if an account
    // pool left one there) may be stale: start fresh and carry the conversation forward.
    let store = state.store.lock().map_err(|e| e.to_string())?;
    for task in &affected {
        // Only a missing task has no context to start fresh; an unreadable field does not make
        // the task missing.
        if store.require_session(task).is_ok() {
            fresh_context(&store, task)?;
        }
    }
    Ok(snapshot)
}

/// Set (or clear, with `None`) the connection a task launches with.
#[tauri::command]
pub async fn connection_assign(
    state: tauri::State<'_, crate::AppState>,
    session_id: String,
    connection_id: Option<String>,
) -> Result<Snapshot> {
    if crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.contains_key(&session_id) {
        return Err("Stop the agent before changing its connection.".into());
    }
    if session_id.is_empty() || session_id.len() > 128 {
        return Err("Unknown task.".into());
    }
    let current = runtime()?.data.tasks.get(&session_id).cloned();
    if current != connection_id {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        if store.require_session(&session_id).is_ok() {
            fresh_context(&store, &session_id)?;
        }
    }
    crate::blocking(move || save_assignment(session_id, connection_id)).await
}

fn save_assignment(session_id: String, connection_id: Option<String>) -> Result<Snapshot> {
    let mut runtime = runtime()?;
    let mut next = runtime.data.clone();
    assign(&mut next, session_id, connection_id)?;
    persist(&mut runtime, next)?;
    Ok(runtime.data.clone())
}

/// A harness session lives in its connection's config folder and cannot be resumed
/// from another, so the task starts a fresh one and the next message carries the
/// conversation forward through context recovery, as a harness switch does.
fn fresh_context(store: &crate::storage::Store, session_id: &str) -> Result<()> {
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    crate::context_recovery::queue(store, session_id)?;
    store
        .db
        .execute(
            "UPDATE sessions SET resume_id=NULL,goal_state=NULL,codex_settings=NULL,context_used_tokens=NULL,context_window=NULL WHERE id=?1",
            [session_id],
        )
        .map_err(|e| e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())
}

fn assign(data: &mut Snapshot, session_id: String, connection_id: Option<String>) -> Result<()> {
    match connection_id {
        Some(id) => {
            if !data.connections.iter().any(|c| c.id == id) {
                return Err("This connection no longer exists.".into());
            }
            if !data.tasks.contains_key(&session_id) && data.tasks.len() >= MAX_TASKS {
                let oldest = data.tasks.keys().next().cloned();
                if let Some(oldest) = oldest {
                    data.tasks.remove(&oldest);
                }
            }
            data.tasks.insert(session_id, id);
        }
        None => {
            data.tasks.remove(&session_id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_account_folders_skip_taken_numbers_and_are_owner_only() {
        let home = std::env::temp_dir().join(format!("pandacode-new-account-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(home.join(".claude-pandacode-2")).unwrap();
        let (dir, n) = new_account_dir(&home, "claude").unwrap();
        assert_eq!((dir.clone(), n), (home.join(".claude-pandacode-3"), 3));
        assert_eq!(new_account_dir(&home, "codex").unwrap().1, 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn sign_in_commands_quote_the_folder() {
        assert_eq!(sign_in_command("claude", "/Users/o'neil/.claude-pandacode-2", false), "CLAUDE_CONFIG_DIR='/Users/o'\\''neil/.claude-pandacode-2' claude auth login");
        assert_eq!(sign_in_command("codex", "/home/a/.codex-pandacode-2", false), "CODEX_HOME='/home/a/.codex-pandacode-2' codex login");
        assert_eq!(sign_in_command("claude", "C:\\Users\\o'neil\\.claude-pandacode-2", true), "$env:CLAUDE_CONFIG_DIR='C:\\Users\\o''neil\\.claude-pandacode-2'; claude auth login; Remove-Item Env:CLAUDE_CONFIG_DIR");
        assert_eq!(sign_in_command("codex", "C:\\Users\\O\u{2019}Neil\\.codex-pandacode-2", true), "$env:CODEX_HOME='C:\\Users\\O\u{2019}\u{2019}Neil\\.codex-pandacode-2'; codex login; Remove-Item Env:CODEX_HOME");
    }

    fn input(provider: &str) -> Input {
        Input { id: None, provider: provider.into(), name: "Claude Work".into(), executable: None, args: vec![], env: vec![], config_dir: None }
    }

    #[test]
    fn validation_rejects_bad_names_args_env_and_folders() {
        assert!(validated(input("claude"), None).is_ok());
        assert!(validated(Input { provider: "nope".into(), ..input("claude") }, None).is_err());
        assert!(validated(Input { name: " ".into(), ..input("claude") }, None).is_err());
        assert!(validated(Input { name: "x".repeat(61), ..input("claude") }, None).is_err());
        assert!(validated(Input { args: vec!["a\0b".into()], ..input("claude") }, None).is_err());
        assert!(validated(Input { args: vec!["x".repeat(1025)], ..input("claude") }, None).is_err());
        assert!(validated(Input { args: vec!["--x".into(); 33], ..input("claude") }, None).is_err());
        assert!(validated(Input { args: vec!["--verbose".into(); 32], ..input("claude") }, None).is_ok());
        for name in ["", "1ABC", "A-B", "A B", "A=B"] {
            let env = vec![EnvInput { name: name.into(), value: Some("v".into()), secret: false }];
            assert!(validated(Input { env, ..input("claude") }, None).is_err(), "{name}");
        }
        let nul = vec![EnvInput { name: "A".into(), value: Some("a\0".into()), secret: false }];
        assert!(validated(Input { env: nul, ..input("claude") }, None).is_err());
        let twice = vec![EnvInput { name: "A".into(), value: None, secret: false }, EnvInput { name: "A".into(), value: Some("k".into()), secret: true }];
        assert!(validated(Input { env: twice, ..input("claude") }, None).is_err());
        assert!(validated(Input { config_dir: Some("relative/dir".into()), ..input("claude") }, None).is_err());
        assert!(validated(Input { config_dir: Some("/tmp/x".into()), ..input("grok") }, None).is_err());
        assert!(validated(Input { executable: Some("/definitely/missing".into()), ..input("claude") }, None).is_err());
    }

    #[test]
    fn secrets_are_split_out_and_kept_when_left_blank() {
        let env = vec![
            EnvInput { name: "PLAIN".into(), value: Some("1".into()), secret: false },
            EnvInput { name: "API_KEY".into(), value: Some("fixture-secret".into()), secret: true },
        ];
        let (saved, secrets) = validated(Input { env, ..input("claude") }, None).unwrap();
        assert_eq!(secrets, [("API_KEY".to_string(), "fixture-secret".to_string())]);
        assert_eq!(saved.secret_env, ["API_KEY"]);
        assert!(!serde_json::to_string(&saved).unwrap().contains("fixture-secret"));
        // Editing without retyping the secret keeps it; a new secret needs a value.
        let env = vec![EnvInput { name: "API_KEY".into(), value: None, secret: true }];
        let (edited, secrets) = validated(Input { id: Some(saved.id.clone()), env, ..input("claude") }, Some(&saved)).unwrap();
        assert!(secrets.is_empty());
        assert_eq!((edited.id.as_str(), edited.revision), (saved.id.as_str(), 2));
        let env = vec![EnvInput { name: "OTHER".into(), value: None, secret: true }];
        assert!(validated(Input { env, ..input("claude") }, Some(&saved)).is_err());
        assert!(validated(input("codex"), Some(&saved)).is_err(), "a connection keeps its harness");
    }

    #[test]
    fn a_commandcode_api_key_is_always_stored_as_a_secret() {
        let key = |value: Option<&str>, secret: bool| vec![EnvInput { name: "COMMAND_CODE_API_KEY".into(), value: value.map(Into::into), secret }];
        // Sent as a plain variable, it still goes to the secure store.
        let (saved, secrets) = validated(Input { env: key(Some("fixture-key"), false), ..input("commandcode") }, None).unwrap();
        assert_eq!(secrets, [("COMMAND_CODE_API_KEY".to_string(), "fixture-key".to_string())]);
        assert!(saved.env.is_empty() && saved.secret_env == ["COMMAND_CODE_API_KEY"]);
        assert!(!serde_json::to_string(&saved).unwrap().contains("fixture-key"));
        // An empty plain field is no key, not an error.
        let (saved, secrets) = validated(Input { env: key(Some(""), false), ..input("commandcode") }, None).unwrap();
        assert!(secrets.is_empty() && saved.env.is_empty() && saved.secret_env.is_empty());
        // A legacy connection with the key in plain text migrates on its next save, retyped or not.
        let legacy = Connection {
            env: BTreeMap::from([("COMMAND_CODE_API_KEY".into(), "legacy-key".into())]),
            ..keyless("c1", "commandcode")
        };
        for env in [key(None, true), key(None, false)] {
            let (edited, secrets) = validated(Input { id: Some("c1".into()), env, ..input("commandcode") }, Some(&legacy)).unwrap();
            assert_eq!(secrets, [("COMMAND_CODE_API_KEY".to_string(), "legacy-key".to_string())]);
            assert!(edited.env.is_empty() && edited.secret_env == ["COMMAND_CODE_API_KEY"]);
            assert!(!serde_json::to_string(&edited).unwrap().contains("legacy-key"));
        }
        let (_, secrets) = validated(Input { id: Some("c1".into()), env: key(Some("new-key"), true), ..input("commandcode") }, Some(&legacy)).unwrap();
        assert_eq!(secrets, [("COMMAND_CODE_API_KEY".to_string(), "new-key".to_string())], "a retyped key wins");
    }

    fn keyless(id: &str, provider: &str) -> Connection {
        Connection { id: id.into(), provider: provider.into(), name: "Account".into(), ..Default::default() }
    }

    #[test]
    fn one_keyless_commandcode_connection_is_allowed() {
        let (saved, _) = validated(input("commandcode"), None).unwrap();
        assert!(saved.env.is_empty() && saved.secret_env.is_empty());
        assert!(!keyless_commandcode_conflict(&[], &saved.provider, &saved.env, &saved.secret_env, None));
    }

    #[test]
    fn a_second_keyless_commandcode_connection_is_refused() {
        let existing = [keyless("c1", "commandcode")];
        let (saved, _) = validated(input("commandcode"), None).unwrap();
        assert!(keyless_commandcode_conflict(&existing, &saved.provider, &saved.env, &saved.secret_env, None));
        assert_eq!(
            KEYLESS_COMMANDCODE,
            "Only one Command Code account can use the default command-code login. Give this account its own Command Code API key."
        );
    }

    #[test]
    fn a_commandcode_connection_with_its_own_key_is_allowed() {
        let existing = [keyless("c1", "commandcode")];
        let env = BTreeMap::from([("COMMAND_CODE_API_KEY".into(), "fixture-key".into())]);
        assert!(!keyless_commandcode_conflict(&existing, "commandcode", &env, &[], None));
        let secret = vec!["COMMAND_CODE_API_KEY".to_string()];
        assert!(!keyless_commandcode_conflict(&existing, "commandcode", &BTreeMap::new(), &secret, None));
        let blank = BTreeMap::from([("COMMAND_CODE_API_KEY".into(), "  ".into())]);
        assert!(keyless_commandcode_conflict(&existing, "commandcode", &blank, &[], None), "a blank value does not own a key");
    }

    #[test]
    fn editing_the_keyless_commandcode_connection_does_not_conflict_with_itself() {
        let existing = [keyless("c1", "commandcode")];
        assert!(!keyless_commandcode_conflict(&existing, "commandcode", &BTreeMap::new(), &[], Some("c1")));
        assert!(keyless_commandcode_conflict(&existing, "commandcode", &BTreeMap::new(), &[], Some("other")));
    }

    #[test]
    fn a_keyless_connection_for_another_provider_is_not_refused() {
        let existing = [keyless("c1", "commandcode")];
        assert!(!keyless_commandcode_conflict(&existing, "claude", &BTreeMap::new(), &[], None));
    }

    #[test]
    fn launch_applies_args_env_secrets_and_config_dir_and_redacts() {
        let connection = Connection {
            id: "c1".into(),
            provider: "claude".into(),
            name: "Work".into(),
            args: vec!["--verbose".into()],
            env: BTreeMap::from([("PLAIN".into(), "1".into())]),
            secret_env: vec!["API_KEY".into()],
            config_dir: Some("/Users/me/.claude-work".into()),
            ..Default::default()
        };
        let launch = launch_with(&connection, |account| (account == "c1/API_KEY").then(|| "fixture-secret".to_string())).unwrap();
        let mut command = tokio::process::Command::new("true");
        launch.apply(&mut command);
        let std = command.as_std();
        assert_eq!(std.get_args().collect::<Vec<_>>(), ["--verbose"]);
        let envs: BTreeMap<_, _> = std.get_envs().map(|(k, v)| (k.to_str().unwrap().to_owned(), v.unwrap().to_str().unwrap().to_owned())).collect();
        assert_eq!(envs["PLAIN"], "1");
        assert_eq!(envs["API_KEY"], "fixture-secret");
        assert_eq!(envs["CLAUDE_CONFIG_DIR"], "/Users/me/.claude-work");
        assert_eq!(launch.redact("auth failed for fixture-secret"), "auth failed for [redacted]");
        let missing = launch_with(&connection, |_| None).err().unwrap();
        assert!(missing.contains("API_KEY") && !missing.contains("fixture"));
        let codex = launch_with(&Connection { provider: "codex".into(), secret_env: vec![], ..connection }, |_| None).unwrap();
        assert!(codex.env.contains(&("CODEX_HOME".into(), "/Users/me/.claude-work".into())));
    }

    #[test]
    fn changing_connection_starts_a_fresh_harness_session_that_carries_the_conversation() {
        let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
        store.message(&task.id, "user", "Earlier request").unwrap();
        store.message(&task.id, "assistant", "Earlier answer").unwrap();
        store.resume(&task.id, "session-in-work-config").unwrap();
        fresh_context(&store, &task.id).unwrap();
        let task = store.session(&task.id).unwrap();
        assert_eq!(task.resume_id, None);
        let (prompt, through) = crate::context_recovery::prepare(&store, &task, "Continue where you left off.").unwrap();
        assert!(through.is_some());
        assert!(prompt.contains("Earlier answer") && prompt.contains("Continue where you left off."));
    }

    /// Issue 252, end to end: the binding is saved in connections.json, and the agent's
    /// real launch (here a script standing in for `claude`) carries the config folder.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_bound_task_persists_its_connection_and_spawns_with_its_config_dir() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pandacode-connection-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        setup(&dir).unwrap();
        let marker = dir.join("env.txt");
        let script = dir.join("claude-stand-in");
        std::fs::write(&script, format!("#!/bin/sh\nenv > '{}.tmp'\nmv '{0}.tmp' '{0}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config_dir = dir.join("claude-work").display().to_string();
        let connection = Connection {
            id: "work".into(),
            provider: "claude".into(),
            name: "Claude Work".into(),
            executable: Some(script.display().to_string()),
            config_dir: Some(config_dir.clone()),
            revision: 1,
            ..Default::default()
        };
        {
            let mut runtime = runtime().unwrap();
            let next = Snapshot { connections: vec![connection], ..runtime.data.clone() };
            persist(&mut runtime, next).unwrap();
        }
        let store = crate::storage::Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&dir).unwrap();
        let task = store.create_session(&project.id, "claude", "default", "auto").unwrap();
        let other = store.create_session(&project.id, "claude", "default", "auto").unwrap();

        save_assignment(task.id.clone(), Some("work".into())).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("connections.json")).unwrap()).unwrap();
        assert_eq!(saved["tasks"][&task.id], "work");
        assert_eq!(for_task(&other.id, "claude"), None, "only the bound task uses it");
        assert_eq!(warm_key(&task.id, "claude"), "work#1");
        assert_eq!(warm_key(&other.id, "claude"), "", "a warm agent never crosses connections");

        let config = crate::providers::RunConfig {
            session_id: task.id.clone(),
            provider: "claude".into(),
            model: "default".into(),
            reasoning_effort: None,
            mode: "full".into(),
            cwd: dir.clone(),
            resume_id: None,
            prompt: "hello".into(),
            instructions: String::new(),
            skill: None,
            goal: None,
            codex_settings: None,
            images: Vec::new(),
            no_fresh_resume_fallback: false,
            install_lock: None,
            auto_retry: false,
            team_environment: Default::default(),
            team_use_global_environment: true,
        };
        let (input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let sink: crate::providers::Sink = std::sync::Arc::new(move |_| {
            let _ = &input; // A closed input channel means Stop.
        });
        // The stand-in speaks no protocol, so how the run ends does not matter here.
        let _ = crate::providers::run(config, sink, receiver).await;
        let env = std::fs::read_to_string(&marker).expect("the connection's executable was launched");
        assert!(env.lines().any(|line| line == format!("CLAUDE_CONFIG_DIR={config_dir}")), "{env}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn assignment_requires_a_known_connection_and_clears() {
        let mut data = Snapshot { connections: vec![Connection { id: "c1".into(), ..Default::default() }], tasks: BTreeMap::new(), ..Default::default() };
        assert!(assign(&mut data, "t1".into(), Some("missing".into())).is_err());
        assign(&mut data, "t1".into(), Some("c1".into())).unwrap();
        assert_eq!(data.tasks["t1"], "c1");
        assign(&mut data, "t1".into(), None).unwrap();
        assert!(data.tasks.is_empty());
    }
}
