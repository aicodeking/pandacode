//! The registry of custom ACP clients the user configures in Settings → Agents.
//! One entry describes any conforming ACP agent by its launch command; the list
//! in `acp-clients.json` is the source of truth. Ids are `acp:<uuid>`, so they
//! can ride every surface that stores a provider id (sessions, workers, routes)
//! without colliding with the built-in roster. Secret environment values live in
//! `secret_store` under their own service and never enter this file, IPC
//! replies, prompts or logs; entries carry the secret's name only.

use crate::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Every custom client's id starts with this prefix; roster ids contain no colon.
pub(crate) const PREFIX: &str = "acp:";
const FILE: &str = "acp-clients.json";
const LABEL: &str = "Custom agent settings";
/// secret_store service for secret environment values, account `<client id>/<name>`.
const SERVICE: &str = "app.pandacode.acp-clients";
const MAX_CLIENTS: usize = 32;
const MAX_NAME: usize = 60;
const MAX_COMMAND: usize = 1024;
const MAX_ARGS: usize = 32;
const MAX_ARG: usize = 512;
/// The same limits the named-connection and provider environment editors apply.
const MAX_ENV: usize = crate::provider_settings::MAX_ENV;
const MAX_ENV_VALUE: usize = crate::provider_settings::MAX_ENV_VALUE;
const MAX_ICON: usize = 8;

pub(crate) const REMOVED: &str = "This custom agent was removed in Settings.";
pub(crate) const DISABLED: &str = "This custom agent is turned off in Settings → Agents.";
pub(crate) const NOT_FOUND: &str =
    "The agent's executable could not be found. Reinstall it or set its path in Settings → Agents.";

/// One environment variable. A secret entry's value is write-only: saving it
/// stores the value in the secure store and the file keeps an empty placeholder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AcpEnvEntry {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) value: String,
    #[serde(default)]
    pub(crate) secret: bool,
}

/// A user-configured generic ACP client.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct AcpClient {
    pub(crate) id: String,
    pub(crate) display_name: String,
    /// Absolute executable path, or a name resolved on PATH at launch.
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: Vec<AcpEnvEntry>,
    /// Working directory for discovery; a task still runs in its project folder.
    pub(crate) cwd: Option<String>,
    pub(crate) enabled: bool,
    /// Send steering messages into the running turn instead of holding them for
    /// the next one. Off by default: only agents that accept a concurrent
    /// `session/prompt` should turn this on.
    pub(crate) live_steering: bool,
    /// Whether the user opted this client into Panda Router's team pool. Off by
    /// default: an unranked pool entry is never picked, and cardless entries
    /// have no honest cost, so the router only considers an explicitly opted-in
    /// client (which then also needs a tier ranking to be pickable).
    pub(crate) team_pool: bool,
    pub(crate) icon: Option<String>,
    /// `#rrggbb`.
    pub(crate) color: Option<String>,
    /// Epoch milliseconds.
    pub(crate) created_at: u64,
}

impl AcpClient {
    /// The resolved launch environment: the client's own variables in name
    /// order, secret values read from the secure store. An unresolvable secret
    /// is left out so the agent's own sign-in error surfaces instead.
    pub(crate) fn launch_environment(&self) -> Vec<(String, String)> {
        let mut vars = Vec::new();
        for entry in &self.env {
            let value = if entry.secret {
                crate::secret_store::get(SERVICE, &account(&self.id, &entry.name))
            } else {
                Some(entry.value.clone())
            };
            if let Some(value) = value {
                vars.push((entry.name.clone(), value));
            }
        }
        vars
    }
}

/// Applies a client's own arguments and environment to a launch command. The
/// global provider environment is already applied by `providers::provider_command`;
/// these entries override shared names, like a per-provider set does.
pub(crate) fn configure_launch(command: &mut tokio::process::Command, provider: &str) {
    let Some(client) = client(provider) else { return };
    command.args(&client.args);
    for (name, value) in client.launch_environment() {
        command.env(name, value);
    }
}

pub(crate) fn is_custom(provider: &str) -> bool {
    provider.starts_with(PREFIX)
}

/// The registry entry for an `acp:<uuid>` provider id, or None.
pub(crate) fn client(provider: &str) -> Option<AcpClient> {
    if !is_custom(provider) {
        return None;
    }
    let state = registry().lock().ok()?;
    state.clients.iter().find(|entry| entry.id == provider).cloned()
}

/// Every client, in creation order.
pub(crate) fn list() -> Vec<AcpClient> {
    registry().lock().map(|state| state.clients.clone()).unwrap_or_default()
}

/// Env entry account in the secure store.
fn account(client_id: &str, name: &str) -> String {
    format!("{client_id}/{name}")
}

#[derive(Default)]
struct RegistryState {
    path: PathBuf,
    clients: Vec<AcpClient>,
}

fn registry() -> &'static Mutex<RegistryState> {
    static REGISTRY: OnceLock<Mutex<RegistryState>> = OnceLock::new();
    REGISTRY.get_or_init(Default::default)
}

/// Loads (or initializes) the registry file. Called once at startup beside
/// `provider_settings::setup`. A missing file is an empty registry; a corrupt
/// one is kept on disk but ignored, so the next save replaces it instead of
/// blocking the app like an unreadable settings file would.
pub fn setup(dir: &Path) {
    let path = dir.join(FILE);
    let clients = read_clients(&path);
    let mut state = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *state = RegistryState { path, clients };
}

/// Swaps the process-wide registry for a test's clients, so module tests can
/// drive the same lookup paths launches use without IPC.
#[cfg(test)]
pub(crate) fn install_for_tests(dir: &Path, clients: Vec<AcpClient>) {
    let mut state = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *state = RegistryState { path: dir.join(FILE), clients };
}

fn read_clients(path: &Path) -> Vec<AcpClient> {
    let file: AcpClientsFile = match crate::secret_store::load(path, LABEL) {
        Ok(file) => file,
        Err(error) => {
            eprintln!("{error}");
            return Vec::new();
        }
    };
    let mut clients: Vec<AcpClient> = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for mut entry in file.clients {
        // A hand-edited or partially corrupt file loses only the junk entries;
        // the rest keep working. Names are compared case-insensitively, like saves.
        entry.display_name = entry.display_name.trim().to_owned();
        if !valid_id(&entry.id)
            || entry.display_name.is_empty()
            || entry.display_name.chars().count() > MAX_NAME
            || !valid_command(&entry.command)
            || entry.args.len() > MAX_ARGS
            || entry.env.len() > MAX_ENV
            || entry.args.iter().any(|arg| !valid_arg(arg))
            || !entry.env.iter().all(valid_env_entry)
        {
            continue;
        }
        entry.cwd = entry.cwd.take().map(|cwd| cwd.trim().to_owned()).filter(|cwd| !cwd.is_empty());
        entry.icon = entry
            .icon
            .take()
            .map(|icon| icon.trim().to_owned())
            .filter(|icon| !icon.is_empty() && icon.chars().count() <= MAX_ICON && !icon.chars().any(char::is_control));
        entry.color = entry.color.take().filter(|color| valid_color(color));
        if !ids.insert(entry.id.clone()) || !names.insert(name_key(&entry.display_name)) {
            continue;
        }
        clients.push(entry);
    }
    clients
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct AcpClientsFile {
    version: u8,
    clients: Vec<AcpClient>,
}

/// Write-only form of a client, as the Settings UI sees it. Environment values
/// never reach the webview — only names and whether they are secret.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpClientView {
    id: String,
    display_name: String,
    command: String,
    args: Vec<String>,
    env: Vec<AcpEnvEntryView>,
    cwd: Option<String>,
    enabled: bool,
    live_steering: bool,
    team_pool: bool,
    icon: Option<String>,
    color: Option<String>,
    created_at: u64,
    /// The resolved executable, or None while the command cannot be found.
    resolved: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpEnvEntryView {
    name: String,
    secret: bool,
    /// The stored value, present for plain entries only — the Settings form
    /// echoes it back so an edit never resets a saved variable. Secret entries
    /// never carry one; their values stay write-only in the secure store.
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<String>,
}

fn view(client: &AcpClient) -> AcpClientView {
    AcpClientView {
        id: client.id.clone(),
        display_name: client.display_name.clone(),
        command: client.command.clone(),
        args: client.args.clone(),
        env: client
            .env
            .iter()
            .map(|entry| AcpEnvEntryView {
                name: entry.name.clone(),
                secret: entry.secret,
                value: (!entry.secret).then(|| entry.value.clone()),
            })
            .collect(),
        cwd: client.cwd.clone(),
        enabled: client.enabled,
        live_steering: client.live_steering,
        team_pool: client.team_pool,
        icon: client.icon.clone(),
        color: client.color.clone(),
        created_at: client.created_at,
        resolved: resolve_command(&client.command).map(|path| path.to_string_lossy().into_owned()),
    }
}

/// The full editable form the UI submits; update replaces the whole entry, so
/// the form always sends every field.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AcpClientInput {
    display_name: String,
    command: String,
    args: Vec<String>,
    env: Vec<AcpEnvEntry>,
    cwd: Option<String>,
    /// None keeps the client's current state on update; create starts enabled.
    enabled: Option<bool>,
    live_steering: Option<bool>,
    /// None keeps the client's current opt-in on update; create starts opted out.
    team_pool: Option<bool>,
    icon: Option<String>,
    color: Option<String>,
}

/// Resolves the launch executable: an absolute path must exist; a bare name is
/// looked up on PATH the way every other harness command is.
pub(crate) fn resolve_command(command: &str) -> Option<PathBuf> {
    let candidate = Path::new(command);
    if candidate.is_absolute() {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    crate::providers::find_on_path(command)
}

fn valid_id(id: &str) -> bool {
    id.starts_with(PREFIX) && uuid::Uuid::parse_str(id.strip_prefix(PREFIX).unwrap_or("")).is_ok()
}

fn valid_command(command: &str) -> bool {
    let command = command.trim();
    !command.is_empty() && command.len() <= MAX_COMMAND && !command.chars().any(char::is_control)
}

fn valid_arg(arg: &str) -> bool {
    !arg.is_empty() && arg.len() <= MAX_ARG && !arg.chars().any(char::is_control)
}

fn valid_env_entry(entry: &AcpEnvEntry) -> bool {
    if !crate::provider_settings::valid_env_name(&entry.name) {
        return false;
    }
    // The secure store enforces its own bounds for secrets; a plain value is
    // checked here. Both refuse control characters (which would smuggle
    // newlines or NULs into a child process environment).
    entry.value.len() <= MAX_ENV_VALUE && !entry.value.chars().any(char::is_control)
}

fn valid_color(color: &str) -> bool {
    let hex = color.strip_prefix('#').unwrap_or("");
    hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// Validates an input and shapes it into an entry. Secret values with content
/// are moved to the secure store by `secure_secrets` before persisting.
fn validated(id: &str, input: AcpClientInput) -> Result<AcpClient> {
    let display_name = input.display_name.trim().to_owned();
    if display_name.is_empty() {
        return Err("Give the agent a display name.".into());
    }
    if display_name.chars().count() > MAX_NAME {
        return Err("Keep the display name under 60 characters.".into());
    }
    let command = input.command.trim().to_owned();
    if command.is_empty() {
        return Err("Enter the agent's command or executable path.".into());
    }
    if !valid_command(&command) {
        return Err("The command is too long or contains invalid characters.".into());
    }
    if input.args.len() > MAX_ARGS {
        return Err(format!("Keep the argument list at {MAX_ARGS} entries or fewer."));
    }
    if input.args.iter().any(|arg| !valid_arg(arg)) {
        return Err("An argument is empty, too long, or contains invalid characters.".into());
    }
    if input.env.len() > MAX_ENV {
        return Err(format!("Keep the environment list at {MAX_ENV} entries or fewer."));
    }
    if input.env.iter().any(|entry| !valid_env_entry(entry)) {
        return Err("An environment variable name must be letters, digits and underscores, and its value must be short enough and free of control characters.".into());
    }
    let icon = input.icon.map(|icon| icon.trim().to_owned()).filter(|icon| !icon.is_empty());
    if icon
        .as_ref()
        .is_some_and(|icon| icon.chars().count() > MAX_ICON || icon.chars().any(char::is_control))
    {
        return Err("The icon must be a short character or emoji.".into());
    }
    let color = input
        .color
        .map(|color| color.trim().to_owned())
        .filter(|color| !color.is_empty());
    if color.as_ref().is_some_and(|color| !valid_color(color)) {
        return Err("The color must be a #rrggbb hex value.".into());
    }
    let cwd = input.cwd.map(|cwd| cwd.trim().to_owned()).filter(|cwd| !cwd.is_empty());
    if cwd
        .as_ref()
        .is_some_and(|cwd| cwd.chars().any(char::is_control) || cwd.len() > MAX_COMMAND)
    {
        return Err("The working directory is too long or contains invalid characters.".into());
    }
    Ok(AcpClient {
        id: id.to_owned(),
        display_name,
        command,
        args: input.args,
        env: input.env,
        cwd,
        enabled: input.enabled.unwrap_or(true),
        live_steering: input.live_steering.unwrap_or(false),
        team_pool: input.team_pool.unwrap_or(false),
        icon,
        color,
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_millis() as u64)
            .unwrap_or_default(),
    })
}

/// Stores a client's secret values and empties them in the entry, so only the
/// secure store ever holds the value.
fn secure_secrets(id: &str, client: &mut AcpClient) -> Result<()> {
    for entry in &mut client.env {
        if !entry.secret {
            continue;
        }
        let value = std::mem::take(&mut entry.value);
        if !value.trim().is_empty() {
            crate::secret_store::set(SERVICE, &account(id, &entry.name), &value)
                .map_err(|error| format!("Could not save the secret: {error}"))?;
        }
    }
    Ok(())
}

/// Removes stored secrets for entries a save deleted or renamed.
fn forget_removed_secrets(id: &str, before: &[AcpEnvEntry], after: &[AcpEnvEntry]) {
    for entry in before.iter().filter(|entry| entry.secret) {
        if !after.iter().any(|kept| kept.name == entry.name) {
            crate::secret_store::remove(SERVICE, &account(id, &entry.name));
        }
    }
}

fn persist(state: &mut RegistryState) -> Result<()> {
    let file = AcpClientsFile { version: 1, clients: state.clients.clone() };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    // Same treatment as provider-settings.json: 0600 (unix), flushed, renamed
    // into place, so a crash never leaves a half-written registry behind.
    let temp = state.path.with_extension("json.tmp");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::File::options()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temp)
            .and_then(|mut file| file.write_all(&bytes).and_then(|_| file.sync_all()))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
    if let Err(error) = std::fs::rename(&temp, &state.path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(())
}

/// Creates a client in `state`; the id is assigned here and never changes.
fn create_in(state: &mut RegistryState, input: AcpClientInput) -> Result<AcpClient> {
    let id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
    let mut client = validated(&id, input)?;
    if state
        .clients
        .iter()
        .any(|entry| name_key(&entry.display_name) == name_key(&client.display_name))
    {
        return Err("That display name is already in use.".into());
    }
    if state.clients.len() >= MAX_CLIENTS {
        return Err("The custom agent list is full. Remove one before adding another.".into());
    }
    secure_secrets(&id, &mut client)?;
    state.clients.push(client.clone());
    persist(state)?;
    Ok(client)
}

/// Replaces a client's editable fields in `state`; id and creation time never change.
fn update_in(state: &mut RegistryState, id: &str, input: AcpClientInput) -> Result<AcpClient> {
    let position = state
        .clients
        .iter()
        .position(|entry| entry.id == id)
        .ok_or(REMOVED)?;
    let keep_enabled = input.enabled;
    let keep_team_pool = input.team_pool;
    let mut client = validated(id, input)?;
    if state
        .clients
        .iter()
        .any(|entry| entry.id != id && name_key(&entry.display_name) == name_key(&client.display_name))
    {
        return Err("That display name is already in use.".into());
    }
    client.enabled = keep_enabled.unwrap_or(state.clients[position].enabled);
    // An omitted opt-in keeps the client's current one, exactly like `enabled`:
    // the form sends the field when it changes it, and a payload from an older
    // UI never silently opts a client into the team pool.
    client.team_pool = keep_team_pool.unwrap_or(state.clients[position].team_pool);
    client.created_at = state.clients[position].created_at;
    forget_removed_secrets(id, &state.clients[position].env, &client.env);
    secure_secrets(id, &mut client)?;
    state.clients[position] = client.clone();
    persist(state)?;
    Ok(client)
}

/// Removes a client from `state` and its stored secrets. History keeps the id;
/// runs on it then fail with the removed-client notice.
fn remove_in(state: &mut RegistryState, id: &str) -> Result<()> {
    let position = state
        .clients
        .iter()
        .position(|entry| entry.id == id)
        .ok_or(REMOVED)?;
    let removed = state.clients.remove(position);
    for entry in removed.env.iter().filter(|entry| entry.secret) {
        crate::secret_store::remove(SERVICE, &account(id, &entry.name));
    }
    persist(state)?;
    Ok(())
}

/// Creates a client; the id is assigned here and never changes.
#[tauri::command]
pub async fn acp_client_create(input: AcpClientInput) -> Result<AcpClientView> {
    let client = crate::blocking(move || {
        let mut state = registry().lock().map_err(|e| e.to_string())?;
        create_in(&mut state, input)
    })
    .await?;
    Ok(view(&client))
}

/// Replaces a client's editable fields. The id and creation time never change.
#[tauri::command]
pub async fn acp_client_update(id: String, input: AcpClientInput) -> Result<AcpClientView> {
    let client = crate::blocking(move || {
        let mut state = registry().lock().map_err(|e| e.to_string())?;
        update_in(&mut state, &id, input)
    })
    .await?;
    // A changed command invalidates its cached catalogs, like a saved executable does.
    crate::providers::acp_catalog::invalidate(&client.id);
    crate::slash_commands::invalidate_provider(&client.id);
    Ok(view(&client))
}

/// Removes a client and its stored secrets. History keeps the id; runs on it
/// then fail with the removed-client notice.
#[tauri::command]
pub async fn acp_client_remove(id: String) -> Result<()> {
    let invalidated = id.clone();
    crate::blocking(move || {
        let mut state = registry().lock().map_err(|e| e.to_string())?;
        remove_in(&mut state, &id)
    })
    .await?;
    crate::providers::acp_catalog::invalidate(&invalidated);
    crate::slash_commands::invalidate_provider(&invalidated);
    Ok(())
}

/// Lists every client with resolved executable paths; no secret values.
#[tauri::command]
pub async fn acp_client_list() -> Result<Vec<AcpClientView>> {
    crate::blocking(|| {
        let state = registry().lock().map_err(|e| e.to_string())?;
        Ok(state.clients.iter().map(view).collect())
    })
    .await
}

/// Resolves a command the way a launch will: an existing absolute path, or a
/// bare name looked up on PATH. Validation failures (empty, over 1024 bytes,
/// control characters including NUL) are errors, not null; a valid command
/// that resolves to nothing is `null` — the field's expected not-found answer.
#[tauri::command]
pub async fn acp_client_resolve(command: String) -> Result<Option<String>> {
    crate::blocking(move || resolve_input(&command)).await
}

/// The sync core of `acp_client_resolve`, so tests cover the branches without IPC.
fn resolve_input(command: &str) -> Result<Option<String>> {
    let command = command.trim();
    if command.is_empty() {
        return Err("Enter the agent's command or executable path.".into());
    }
    if command.len() > MAX_COMMAND || command.chars().any(char::is_control) {
        return Err("The command is too long or contains invalid characters.".into());
    }
    Ok(resolve_command(command).map(|path| path.to_string_lossy().into_owned()))
}

/// The outcome of a Test connection: one discovery session (`initialize`,
/// `session/new`), no prompt. `models` is the discovered non-default count.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTestOutcome {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    models: usize,
}

/// Runs a discovery session against the client's agent and reports the result,
/// warming the model catalog the picker reuses. Never prompts; an agent that
/// requires sign-in surfaces its own error text.
#[tauri::command]
pub async fn acp_client_test(provider_id: String) -> Result<AcpTestOutcome> {
    let id = provider_id.clone();
    let (_, path) = crate::blocking(move || {
        let client = client(&id).ok_or(REMOVED)?;
        let path = resolve_command(&client.command).ok_or(NOT_FOUND)?;
        Ok((client, path))
    })
    .await?;
    let mut command = crate::providers::provider_command(&provider_id, &path)?;
    configure_launch(&mut command, &provider_id);
    let scratch = crate::providers::acp::ScratchDir::new("acp-client-test")?;
    let discovery = crate::providers::acp_catalog::begin(&provider_id, &path);
    let outcome = match crate::providers::acp::inspect(command, scratch.path(), false).await {
        Ok((metadata, _)) => {
            crate::providers::acp_catalog::store(discovery, &metadata);
            AcpTestOutcome {
                ok: true,
                error: None,
                models: crate::providers::acp::parse_models_for(&provider_id, &metadata)
                    .len()
                    .saturating_sub(1),
            }
        }
        Err(error) => AcpTestOutcome { ok: false, error: Some(error), models: 0 },
    };
    drop(scratch);
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-acp-registry-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn registry_at(dir: &Path) -> RegistryState {
        RegistryState { path: dir.join(FILE), clients: Vec::new() }
    }

    fn input(name: &str, command: &str) -> AcpClientInput {
        AcpClientInput {
            display_name: name.into(),
            command: command.into(),
            ..Default::default()
        }
    }

    fn stored(id: &str) -> Option<String> {
        crate::secret_store::get(SERVICE, id)
    }

    #[test]
    fn created_clients_round_trip_through_the_file() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let client = create_in(&mut state, input("Fixture Agent", "/opt/bin/fixture-agent")).unwrap();
        assert!(valid_id(&client.id) && client.id.starts_with(PREFIX));
        assert!(client.enabled);
        assert!(!client.live_steering);
        // Opted out of the team pool until the user asks for it.
        assert!(!client.team_pool);
        assert!(client.created_at > 0);
        assert_eq!(state.clients.len(), 1);
        // An explicit opt-in round-trips through the file too.
        let pooled = create_in(
            &mut state,
            AcpClientInput { team_pool: Some(true), ..input("Pooled Agent", "/opt/bin/pooled") },
        )
        .unwrap();
        assert!(pooled.team_pool);
        assert_eq!(state.clients.len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&state.path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // A fresh load from disk sees the same entries.
        let reloaded = read_clients(&state.path);
        assert_eq!(reloaded.len(), 2);
        assert!(!reloaded[0].team_pool);
        assert!(reloaded[1].team_pool);
        assert_eq!(reloaded[0], client);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_names_are_refused_case_insensitively_and_ids_stay_unique() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let first = create_in(&mut state, input("Fixture Agent", "/opt/bin/one")).unwrap();
        assert!(create_in(&mut state, input("fixture agent", "/opt/bin/two")).is_err());
        let second = create_in(&mut state, input("Other Agent", "/opt/bin/two")).unwrap();
        assert_ne!(first.id, second.id);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn validation_refuses_bad_input_with_plain_messages() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        assert_eq!(create_in(&mut state, input("", "/opt/bin/x")).unwrap_err(), "Give the agent a display name.");
        assert_eq!(create_in(&mut state, input("Agent", "")).unwrap_err(), "Enter the agent's command or executable path.");
        let created = create_in(&mut state, input("Agent", "/opt/bin/x")).unwrap();
        let update = AcpClientInput { color: Some("red".into()), ..input("Agent", "/opt/bin/x") };
        assert_eq!(update_in(&mut state, &created.id, update).unwrap_err(), "The color must be a #rrggbb hex value.");
        let long_args = AcpClientInput {
            args: (0..33).map(|index| format!("arg-{index}")).collect(),
            ..input("Agent", "/opt/bin/x")
        };
        assert!(update_in(&mut state, &created.id, long_args).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn secret_values_reach_the_secure_store_and_never_the_file() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let secret = AcpEnvEntry { name: "FIXTURE_TOKEN".into(), value: "fixture-secret-value".into(), secret: true };
        let plain = AcpEnvEntry { name: "FIXTURE_ENDPOINT".into(), value: "https://example.invalid".into(), secret: false };
        let created = create_in(
            &mut state,
            AcpClientInput { env: vec![secret, plain.clone()], ..input("Secretive Agent", "/opt/bin/x") },
        )
        .unwrap();
        assert_eq!(stored(&account(&created.id, "FIXTURE_TOKEN")).as_deref(), Some("fixture-secret-value"));
        // A later update keeps the stored secret when the value comes back empty.
        let keep = AcpClientInput {
            env: vec![
                AcpEnvEntry { name: "FIXTURE_TOKEN".into(), value: String::new(), secret: true },
                plain,
            ],
            ..input("Secretive Agent", "/opt/bin/x")
        };
        update_in(&mut state, &created.id, keep).unwrap();
        assert_eq!(stored(&account(&created.id, "FIXTURE_TOKEN")).as_deref(), Some("fixture-secret-value"));
        let saved = std::fs::read(&state.path).unwrap();
        assert!(!String::from_utf8_lossy(&saved).contains("fixture-secret-value"));
        // Removing the entry removes its stored secret.
        let without = AcpClientInput { env: vec![], ..input("Secretive Agent", "/opt/bin/x") };
        update_in(&mut state, &created.id, without).unwrap();
        assert_eq!(stored(&account(&created.id, "FIXTURE_TOKEN")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn update_keeps_identity_and_removal_cleans_up() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let created = create_in(&mut state, input("Agent", "/opt/bin/old")).unwrap();
        let updated = update_in(&mut state, &created.id, input("Renamed Agent", "/opt/bin/new")).unwrap();
        assert_eq!(updated.id, created.id);
        assert_eq!(updated.created_at, created.created_at);
        assert_eq!(updated.display_name, "Renamed Agent");
        // Team-pool opt-in rides the same semantics as `enabled`: an explicit
        // value replaces it, and a payload without the field keeps the current one.
        let opt_in = AcpClientInput { team_pool: Some(true), ..input("Renamed Agent", "/opt/bin/new") };
        assert!(update_in(&mut state, &created.id, opt_in).unwrap().team_pool);
        let omitted = update_in(&mut state, &created.id, input("Renamed Agent", "/opt/bin/new")).unwrap();
        assert!(omitted.team_pool);
        let opt_out = AcpClientInput { team_pool: Some(false), ..input("Renamed Agent", "/opt/bin/new") };
        assert!(!update_in(&mut state, &created.id, opt_out).unwrap().team_pool);
        assert!(update_in(&mut state, "acp:00000000-0000-4000-8000-000000000000", input("Ghost", "/opt/bin/x")).is_err());
        remove_in(&mut state, &created.id).unwrap();
        assert!(state.clients.is_empty());
        // The file keeps an empty list rather than disappearing, so the next
        // launch reads a valid registry.
        let saved: AcpClientsFile = serde_json::from_str(&std::fs::read_to_string(&state.path).unwrap()).unwrap();
        assert!(saved.clients.is_empty());
        assert!(remove_in(&mut state, &created.id).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn junk_entries_are_dropped_and_the_rest_keep_working() {
        let dir = temp_dir();
        let state_path = dir.join(FILE);
        let file = json!({
            "version": 1u8,
            "clients": [
                {
                    "id": format!("{PREFIX}{}", uuid::Uuid::new_v4()),
                    "displayName": "Good Agent",
                    "command": "/opt/bin/good",
                    "args": ["serve"],
                    "env": [],
                    "enabled": false,
                    "createdAt": 1700000000000u64
                },
                {"id": "acp:not-a-uuid", "displayName": "Bad Id", "command": "/opt/bin/x"},
                {"id": format!("{PREFIX}{}", uuid::Uuid::new_v4()), "displayName": "  ", "command": "/opt/bin/x"},
                {"id": format!("{PREFIX}{}", uuid::Uuid::new_v4()), "displayName": "No Command", "command": "  "},
                {
                    "id": format!("{PREFIX}{}", uuid::Uuid::new_v4()),
                    "displayName": "Too Many Args",
                    "command": "/opt/bin/x",
                    "args": (0..40).map(|index| index.to_string()).collect::<Vec<_>>()
                },
                {
                    "id": format!("{PREFIX}{}", uuid::Uuid::new_v4()),
                    "displayName": "Bad Env Name",
                    "command": "/opt/bin/x",
                    "env": [{"name": "bad name", "value": "value", "secret": false}]
                }
            ]
        });
        std::fs::write(&state_path, serde_json::to_vec(&file).unwrap()).unwrap();
        let clients = read_clients(&state_path);
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].display_name, "Good Agent");
        assert!(!clients[0].enabled);
        // The entry predates `teamPool` entirely (a file written by an earlier
        // build): it loads as opted out, like a fresh client.
        assert!(!clients[0].team_pool);
        assert_eq!(clients[0].args, vec!["serve"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_ids_or_names_in_a_hand_edited_file_keep_the_first_entry() {
        let dir = temp_dir();
        let state_path = dir.join(FILE);
        let id = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let file = json!({
            "version": 1u8,
            "clients": [
                {"id": id, "displayName": "Twin", "command": "/opt/bin/first"},
                {"id": id, "displayName": "Twin Two", "command": "/opt/bin/second"},
                {"id": format!("{PREFIX}{}", uuid::Uuid::new_v4()), "displayName": "twin", "command": "/opt/bin/third"}
            ]
        });
        std::fs::write(&state_path, serde_json::to_vec(&file).unwrap()).unwrap();
        let clients = read_clients(&state_path);
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].command, "/opt/bin/first");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resolve_prefers_an_existing_absolute_path_and_uses_path_lookup_otherwise() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let real = dir.join("fixture-agent");
        std::fs::write(&real, "#!/bin/sh\n").unwrap();
        let absolute = create_in(
            &mut state,
            AcpClientInput { command: real.to_string_lossy().into_owned(), ..input("Absolute Agent", "") },
        )
        .unwrap();
        assert_eq!(resolve_command(&absolute.command), Some(real.clone()));
        let missing = create_in(&mut state, input("Missing Agent", "/nonexistent/fixture-binary")).unwrap();
        assert_eq!(resolve_command(&missing.command), None);
        let bare = create_in(&mut state, input("Path Agent", "sh")).unwrap();
        assert!(resolve_command(&bare.command).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn over_capacity_lists_are_refused_at_the_boundaries() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let created = create_in(&mut state, input("Env Agent", "/opt/bin/x")).unwrap();
        let env = (0..=MAX_ENV)
            .map(|index| AcpEnvEntry { name: format!("NAME_{index}"), value: String::new(), secret: false })
            .collect::<Vec<_>>();
        let over = AcpClientInput { env, ..input("Env Agent", "/opt/bin/x") };
        assert!(update_in(&mut state, &created.id, over).is_err());
        let long_name = "x".repeat(MAX_NAME + 1);
        assert!(create_in(&mut state, input(&long_name, "/opt/bin/x")).is_err());
        let max_name = "x".repeat(MAX_NAME);
        assert!(create_in(&mut state, input(&max_name, "/opt/bin/x")).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    // The IPC commands thin-wrap these helpers under the process-wide registry;
    // the view shape is pinned here so the Settings UI can code against it.
    #[test]
    fn views_carry_names_but_no_values() {
        let client = AcpClient {
            id: format!("{PREFIX}{}", uuid::Uuid::new_v4()),
            display_name: "Viewed Agent".into(),
            command: "/opt/bin/x".into(),
            args: vec!["--stdio".into()],
            env: vec![
                AcpEnvEntry { name: "TOKEN".into(), value: String::new(), secret: true },
                AcpEnvEntry { name: "ENDPOINT".into(), value: "https://example.invalid".into(), secret: false },
            ],
            cwd: None,
            enabled: true,
            live_steering: false,
            team_pool: true,
            icon: None,
            color: Some("#112233".into()),
            created_at: 1,
        };
        let encoded = serde_json::to_value(view(&client)).unwrap();
        assert_eq!(encoded["id"], client.id);
        assert_eq!(encoded["displayName"], "Viewed Agent");
        assert_eq!(encoded["liveSteering"], false);
        assert_eq!(encoded["teamPool"], true);
        assert_eq!(encoded["env"][0]["name"], "TOKEN");
        assert_eq!(encoded["env"][0]["secret"], true);
        // A secret entry never carries its value.
        assert!(encoded["env"][0].get("value").is_none());
        // A plain entry does, so an edit can echo it back unchanged.
        assert_eq!(encoded["env"][1]["name"], "ENDPOINT");
        assert_eq!(encoded["env"][1]["value"], "https://example.invalid");
    }

    /// The Settings round-trip the form performs: list, edit other fields,
    /// submit the echoed values back. Plain values must survive; the secret
    /// must never appear in a view, a payload echo or the file.
    #[test]
    fn plain_env_values_round_trip_through_list_and_update() {
        let dir = temp_dir();
        let mut state = registry_at(&dir);
        let secret = AcpEnvEntry { name: "TOKEN".into(), value: "fixture-secret-value".into(), secret: true };
        let plain = AcpEnvEntry { name: "ENDPOINT".into(), value: "https://fixture.invalid".into(), secret: false };
        let created = create_in(
            &mut state,
            AcpClientInput { env: vec![secret, plain], ..input("Echo Agent", "/opt/bin/x") },
        )
        .unwrap();
        // The UI lists, then echoes every field back through update.
        let listed = view(&state.clients[0]);
        assert_eq!(listed.id, created.id);
        let echoed: Vec<AcpEnvEntry> = listed
            .env
            .iter()
            .map(|entry| AcpEnvEntry {
                name: entry.name.clone(),
                value: entry.value.clone().unwrap_or_default(),
                secret: entry.secret,
            })
            .collect();
        assert_eq!(echoed[1].value, "https://fixture.invalid");
        assert_eq!(echoed[0].value, "");
        let renamed = update_in(
            &mut state,
            &created.id,
            AcpClientInput { display_name: "Renamed".into(), env: echoed, ..input("ignored", "/opt/bin/x") },
        )
        .unwrap();
        // The plain value survived the round-trip untouched.
        assert_eq!(
            renamed.env.iter().find(|entry| entry.name == "ENDPOINT").map(|entry| entry.value.as_str()),
            Some("https://fixture.invalid")
        );
        // The stored secret survived too, and never reaches the view or the file.
        assert_eq!(stored(&account(&created.id, "TOKEN")).as_deref(), Some("fixture-secret-value"));
        let view_json = serde_json::to_string(&view(&renamed)).unwrap();
        assert!(!view_json.contains("fixture-secret-value"));
        let file_text = std::fs::read_to_string(&state.path).unwrap();
        assert!(!file_text.contains("fixture-secret-value"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resolve_rejects_bad_commands_and_answers_null_for_unresolved_ones() {
        assert_eq!(resolve_input("").unwrap_err(), "Enter the agent's command or executable path.");
        assert_eq!(resolve_input("   ").unwrap_err(), "Enter the agent's command or executable path.");
        assert_eq!(
            resolve_input(&"x".repeat(MAX_COMMAND + 1)).unwrap_err(),
            "The command is too long or contains invalid characters."
        );
        assert_eq!(
            resolve_input("/opt/bin/\0x").unwrap_err(),
            "The command is too long or contains invalid characters."
        );
        // A valid command that resolves to nothing is null, not an error.
        assert_eq!(resolve_input("/nonexistent/fixture-binary").unwrap(), None);
        // An existing absolute path resolves to itself.
        let dir = temp_dir();
        let real = dir.join("fixture-agent");
        std::fs::write(&real, "#!/bin/sh\n").unwrap();
        assert_eq!(resolve_input(real.to_string_lossy().as_ref()).unwrap(), Some(real.to_string_lossy().into_owned()));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The stub ACP v1 agent (`tests/fixtures/acp-stub-agent.sh`): a real
    /// newline-delimited JSON-RPC process the ignored tests below drive through
    /// the registry's launch, Test connection, model catalog, command discovery
    /// and full run paths — the live smoke the per-CLI ignored tests in
    /// `providers::acp` do for the built-in harnesses.
    #[cfg(unix)]
    const STUB_AGENT: &str = include_str!("../../tests/fixtures/acp-stub-agent.sh");

    /// The stub tests share one process-wide registry and settings root, so
    /// they serialize against each other when several run at once.
    #[cfg(unix)]
    fn stub_gate() -> &'static tokio::sync::Mutex<()> {
        static GATE: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        GATE.get_or_init(|| tokio::sync::Mutex::new(()))
    }

    /// Writes the stub fixture into `dir` as an executable script.
    #[cfg(unix)]
    fn stub_agent_fixture(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("stub-agent.sh");
        std::fs::write(&script, STUB_AGENT).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// `ScratchDir` (and the Test connection) need a ready secure store; tests
    /// that own one clean it up afterwards, like the Antigravity smoke test.
    #[cfg(unix)]
    fn ensure_secret_store() -> Option<PathBuf> {
        if crate::secret_store::dir().is_none() {
            let root = std::env::temp_dir().join(format!("pandacode-acp-stub-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            crate::secret_store::setup(&root);
            Some(root)
        } else {
            None
        }
    }

    #[cfg(unix)]
    fn stub_client(command: &Path) -> AcpClient {
        AcpClient {
            id: format!("{PREFIX}{}", uuid::Uuid::new_v4()),
            display_name: "Stub Agent".into(),
            command: command.to_string_lossy().into_owned(),
            enabled: true,
            ..Default::default()
        }
    }

    /// (1)–(3): creating the client in the registry, the Test connection's
    /// discovery session, and the picker catalog, against the live stub.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "Spawns the stub ACP agent fixture process; run explicitly with `cargo test acp_registry -- --ignored`"]
    async fn stub_agent_round_trips_create_test_connection_and_model_catalog() {
        let _gate = stub_gate().lock().await;
        let owned_secret = ensure_secret_store();
        let dir = temp_dir();
        let script = stub_agent_fixture(&dir);
        install_for_tests(&dir, Vec::new());
        // (1) Registry create points at the stub and resolves it.
        let created = acp_client_create(AcpClientInput {
            display_name: "Stub Agent".into(),
            command: script.to_string_lossy().into_owned(),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(created.id.starts_with(PREFIX) && valid_id(&created.id), "{}", created.id);
        assert!(created.enabled);
        assert_eq!(created.resolved.as_deref(), Some(script.to_string_lossy().as_ref()));
        assert_eq!(client(&created.id).map(|entry| entry.display_name).as_deref(), Some("Stub Agent"));
        // (2) The same inspect path the Test connection runs: a real discovery
        // session that answers ok with both advertised models.
        let outcome = acp_client_test(created.id.clone()).await.unwrap();
        assert_eq!(outcome.error.as_deref(), None, "error: {:?}", outcome.error);
        assert!(outcome.ok);
        assert_eq!(outcome.models, 2, "both advertised models beyond Default");
        // (3) The picker catalog for the acp: id: Default first, then the two
        // models the stub advertised over the wire.
        let models = crate::providers::list_model_catalog(&created.id, None).await.unwrap();
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["default", "stub-a", "stub-b"]);
        assert_eq!(models[1].name, "Stub A");
        assert_eq!(models[2].name, "Stub B");
        crate::providers::acp_catalog::invalidate(&created.id);
        let _ = std::fs::remove_dir_all(dir);
        drop(created);
        if let Some(root) = owned_secret {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    /// (4): slash command discovery for the acp: id runs its own discovery
    /// session against the stub and namespaces the advertised command under it.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "Spawns the stub ACP agent fixture process; run explicitly with `cargo test acp_registry -- --ignored`"]
    async fn stub_agent_slash_discovery_lists_the_advertised_command() {
        let _gate = stub_gate().lock().await;
        let dir = temp_dir();
        let script = stub_agent_fixture(&dir);
        let client = stub_client(&script);
        install_for_tests(&dir, vec![client.clone()]);
        let project = std::env::temp_dir().join(format!("pandacode-acp-stub-project-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&project).unwrap();
        let catalog = crate::slash_commands::catalog(&client.id, &project, true).await.unwrap();
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        // The catalog also carries the shared local actions; the stub's own
        // command is the only one namespaced under the client's id.
        let own: Vec<_> = catalog
            .commands
            .iter()
            .filter(|command| command.id.starts_with(&format!("{}:", client.id)))
            .collect();
        assert_eq!(own.len(), 1, "{:?}", catalog.commands.iter().map(|command| command.id.as_str()).collect::<Vec<_>>());
        assert_eq!(own[0].id, format!("{}:/review", client.id));
        assert_eq!(own[0].name, "/review");
        assert_eq!(own[0].argument_hint.as_deref(), Some("[focus]"));
        crate::slash_commands::invalidate_provider(&client.id);
        let _ = std::fs::remove_dir_all(project);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The full live run: the run loop launches the stub exactly as a task
    /// would, streams its message chunk and tool call, answers its
    /// `session/request_permission` (Full access picks the only `allow_once`),
    /// and finishes on its `end_turn`. The stub echoes the permission answer it
    /// received into a second chunk, so the assertion covers the real reply.
    ///
    /// A failing-then-passing note (2026-11-30): `Protocol::initial()`,
    /// `approve()` and `cancel()` in `providers.rs` had no arm for custom
    /// `acp:<uuid>` ids and fell through to Claude-style control frames a
    /// conforming ACP agent never answers — the run sat until its 120 s
    /// startup deadline, so this test reported `Elapsed` after 30 s. The
    /// `providers.rs` owner fixed all three the same day (follow-up
    /// `acp-fix-protocol-initial-arm`): custom ids now get the same ACP
    /// initialize, option-kind decision and `session/cancel` frames the
    /// built-in ACP harnesses use, and this test passes in about a second.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "Spawns the stub ACP agent fixture process; run explicitly with `cargo test acp_registry -- --ignored`"]
    async fn stub_agent_run_streams_chunk_tool_call_permission_and_end_turn() {
        use crate::providers::{AgentEvent, RunConfig, RunInput, Sink};
        let _gate = stub_gate().lock().await;
        let root = temp_dir();
        let script = stub_agent_fixture(&root);
        // Minimal process-wide settings: no provider environment and no named
        // connections, so the launch is exactly the registry entry's own command.
        // Another test may have initialized these globals first (the files then
        // describe no provider environment or connection for this id either way).
        std::fs::write(root.join("provider-settings.json"), "{}").unwrap();
        let _ = crate::provider_settings::setup(&root);
        std::fs::write(
            root.join("connections.json"),
            r#"{"connections":[],"tasks":{},"pools":[],"poolExcluded":[]}"#,
        )
        .unwrap();
        let _ = crate::connections::setup(&root);
        let client = stub_client(&script);
        install_for_tests(&root, vec![client.clone()]);
        let project = std::env::temp_dir().join(format!("pandacode-acp-stub-run-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&project).unwrap();
        let config = RunConfig {
            session_id: format!("stub-run-{}", uuid::Uuid::new_v4()),
            provider: client.id.clone(),
            model: "default".into(),
            reasoning_effort: None,
            mode: "full".into(),
            cwd: project.clone(),
            resume_id: None,
            prompt: "Say hello and read the stub input".into(),
            instructions: String::new(),
            skill: None,
            goal: None,
            codex_settings: None,
            images: Vec::new(),
            no_fresh_resume_fallback: false,
            install_lock: None,
            auto_retry: false,
        };
        let events: std::sync::Arc<std::sync::Mutex<Vec<AgentEvent>>> = Default::default();
        // A closed input channel means Stop, so the unused sender lives for the run.
        let (_input, receiver) = tokio::sync::mpsc::unbounded_channel::<RunInput>();
        let sink: Sink = {
            let events = events.clone();
            std::sync::Arc::new(move |event: AgentEvent| events.lock().unwrap().push(event))
        };
        let run = crate::providers::run_with_tools(config, sink, receiver, None, Default::default());
        let result = match tokio::time::timeout(std::time::Duration::from_secs(30), run).await {
            Ok(result) => result,
            Err(_) => {
                let transcript: Vec<(String, String)> = events
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|event| (event.kind.clone(), event.text.clone()))
                    .collect();
                panic!("the run hung; transcript: {transcript:?}")
            }
        };
        let transcript: Vec<(String, String)> = events
            .lock()
            .unwrap()
            .iter()
            .map(|event| (event.kind.clone(), event.text.clone()))
            .collect();
        assert!(result.is_ok(), "{result:?}\n{transcript:?}");
        assert!(!transcript.iter().any(|(kind, _)| kind == "error"), "{transcript:?}");
        assert!(
            transcript.iter().any(|(_, text)| text.contains("Stub agent hello")),
            "the stub's first chunk never arrived: {transcript:?}"
        );
        // The stub only says this after reading the run's permission reply, so
        // Full access answered the request with the advertised allow option.
        assert!(
            transcript.iter().any(|(_, text)| text.contains("acknowledged proceed-once")),
            "the permission reply never reached the stub: {transcript:?}"
        );
        let tool_reached = events.lock().unwrap().iter().any(|event| {
            event
                .tool
                .as_ref()
                .is_some_and(|tool| tool.input.contains("stub-input.txt"))
        });
        assert!(tool_reached, "the stub's tool call never arrived: {transcript:?}");
        crate::slash_commands::invalidate_provider(&client.id);
        let _ = std::fs::remove_dir_all(project);
        let _ = std::fs::remove_dir_all(root);
    }
}
