//! boat (boat.dev) sandboxes for cloud agents (docs/cloud-agents.md): persistent Ubuntu VMs
//! behind a bearer-token REST API (https://docs.boat.dev/api/v1.md). Sandboxes stop by
//! themselves after `ttlSeconds` (`keep_alive` sets it), snapshot their disk on stop and
//! come back with `resume`. Commands that wait are capped at 600 s by boat, so longer
//! ones run detached and are polled.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use super::{http, sandbox::{Info, Sandbox}, Machine};
use crate::Result;

const SERVICE: &str = "boat";
pub const DEFAULT_API: &str = "https://boat.dev/api/v1";
const KEY: &str = "boat_key";
const RECONNECT_ENDPOINT: &str = "Reconnect your Boat server so PandaCode can verify its API address before sending credentials.";
static BOAT_LOCK: Mutex<()> = Mutex::new(());

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BoatRecord {
    v: u32,
    key: String,
    #[serde(deserialize_with = "serde::Deserialize::deserialize")]
    api_url: Option<String>,
    detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
}
/// boat's longest waiting command, in seconds.
const WAIT_MAX: u64 = 600;
/// Auto-stop boat accepts, in seconds (1 s – 30 days).
const TTL_MAX: u64 = 2_592_000;
/// Auto-stop a free trial accepts; ending the trial (first payment) lifts it to `TTL_MAX`.
const TRIAL_TTL: u64 = 7_200;
/// Idle minutes a new machine gets before boat stops it.
const IDLE_MINUTES: u32 = 15;

#[derive(Debug)]
pub struct BoatIdentity {
    detail: String,
    pub(crate) account: String,
}

pub struct BoatBinding {
    pub api_url: String,
    pub account: String,
}

pub struct Boat {
    api: String,
    key: String,
    detail: Option<String>,
    account: Option<String>,
}

fn machine(sandbox: &Value) -> Machine {
    let id = sandbox["id"].as_str().unwrap_or_default();
    let state = match sandbox["state"].as_str().unwrap_or("unknown") {
        "ready" | "idle" | "running" => "running",
        "provisioning" | "provisioned" | "cloning" => "starting",
        "archiving" => "stopping",
        "archived" => "stopped",
        "error" => "error",
        other => other,
    };
    let size = match (sandbox["vcpu"].as_u64(), sandbox["memoryGB"].as_u64()) {
        (Some(cpu), Some(memory)) => format!(" · {cpu} CPU · {memory} GB"),
        _ => String::new(),
    };
    Machine {
        id: format!("boat:{id}"),
        provider: "boat".into(),
        name: sandbox["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(id).to_string(),
        state: state.into(),
        os: "linux".into(),
        desktop: false,
        detail: format!("boat{size}"),
    }
}

impl Boat {
    pub fn new(api: Option<String>, key: String) -> Self {
        Boat { api: api.unwrap_or_else(|| DEFAULT_API.into()).trim_end_matches('/').to_string(), key, detail: None, account: None }
    }
    fn connected() -> Result<Self> {
        Self::saved()?.ok_or_else(|| "Connect boat in Settings → Cloud first.".into())
    }

    fn saved() -> Result<Option<Self>> {
        let _lock = connection_lock()?;
        let Some(secret) = super::secret(KEY) else { return Ok(None) };
        Self::from_options(secret, super::load_settings().as_ref().and_then(|s| s.providers.get(SERVICE))).map(Some)
    }

    fn from_options(secret: String, options: Option<&BTreeMap<String, String>>) -> Result<Self> {
        let legacy = !secret.trim_start().starts_with('{');
        let mut boat = Self::from_secret(secret, || options.and_then(|o| o.get("apiUrl")).cloned())?;
        if legacy {
            boat.detail = options.and_then(|o| o.get("detail")).map(|detail| account_detail(Some(detail), &boat.key));
        }
        Ok(boat)
    }

    fn from_secret(secret: String, legacy_api: impl FnOnce() -> Option<String>) -> Result<Self> {
        const INVALID_RECORD: &str = "The saved boat connection is malformed. Reconnect boat in Settings → Cloud.";
        if secret.trim_start().starts_with('{') {
            let record: BoatRecord = serde_json::from_str(&secret).map_err(|_| INVALID_RECORD)?;
            if record.v != 1 || record.key.trim().is_empty() || record.key.chars().any(char::is_control) {
                return Err(INVALID_RECORD.into());
            }
            let api = saved_api(record.api_url.as_deref())?;
            if record.api_url.is_some() && api.is_none() {
                return Err(INVALID_RECORD.into());
            }
            let mut boat = Self::new(api, record.key);
            boat.detail = record.detail.as_deref().map(|detail| account_detail(Some(detail), &boat.key));
            boat.account = record.account.filter(|account| !account.is_empty());
            return Ok(boat);
        }
        if secret.trim().is_empty() || secret.chars().any(char::is_control) || serde_json::from_str::<Value>(&secret).is_ok() {
            return Err(INVALID_RECORD.into());
        }
        let api = saved_api(legacy_api().as_deref())?.ok_or(RECONNECT_ENDPOINT)?;
        Ok(Self::new(Some(api), secret))
    }
    fn verified_account(&self) -> Result<&str> {
        self.account.as_deref().filter(|account| {
            // Older records could bind to a user alone. Reconnect before using them for tasks.
            let scope = account.strip_prefix("id:").and_then(|rest| rest.split_once('|'))
                .map_or(*account, |(_, scope)| scope);
            scope.starts_with("team:") || scope.starts_with("key:")
        }).ok_or_else(|| "Reconnect boat in Settings → Cloud to verify this connection's account.".into())
    }
    fn client(&self, timeout: Duration) -> Result<reqwest::Client> {
        let url = crate::pandaos::parse_boat_url(&self.api)?;
        if !cfg!(test) && url.scheme() != "https" {
            return Err("The boat API URL must start with https://.".into());
        }
        http::boat_client(&url, timeout)
    }
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>, timeout: Duration) -> Result<Value> {
        let request = self.client(timeout)?.request(method, format!("{}{path}", self.api)).bearer_auth(&self.key);
        self.send(match body { Some(body) => request.json(&body), None => request }).await
    }
    /// Every authenticated request: an error that echoes the key never leaves this client.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Value> {
        http::send(SERVICE, request).await.map_err(|message| redact_boat_error(message, &self.key))
    }
    /// Verify the compatibility identity and sandbox read access before saving credentials.
    pub async fn login(&self) -> Result<BoatIdentity> {
        const NO_SANDBOXES: &str = "That endpoint does not expose /api/v1/sandboxes.";
        let client = self.client(Duration::from_secs(30))?;
        let get = |path| client.get(format!("{}{path}", self.api)).bearer_auth(&self.key);
        let me = http::send_status_only_ok(SERVICE, get("/me")).await
            .map_err(|message| redact_boat_error(message, &self.key))?;
        let identity = login_identity(&me, self, &client).await?;
        let reply = http::send_status_only_ok(SERVICE, get("/sandboxes?limit=1")).await
            .map_err(|message| match message.as_str() {
                "boat refused the credentials (HTTP 401). Check your API key." |
                "boat refused the credentials (HTTP 403). Check your API key." => "The boat API key lacks sandbox read (vms:read) permission.".into(),
                "boat returned HTTP 404." | "boat returned an unreadable response." => NO_SANDBOXES.into(),
                _ => redact_boat_error(message, &self.key),
            })?;
        if !reply.is_object() || reply["ok"].as_bool() == Some(false) || !reply["sandboxes"].is_array() {
            return Err(NO_SANDBOXES.into());
        }
        Ok(identity)
    }
    async fn login_team(&self, me: &Value, client: &reqwest::Client) -> Result<Option<String>> {
        const INVALID_TEAM: &str = "boat did not return a valid team ID for this API key.";
        let validate = |id: &Value| -> Result<Option<String>> {
            let id = id.as_str().filter(|id| {
                !id.trim().is_empty() && !id.contains('|')
                    && !id.bytes().any(|byte| byte.is_ascii_control())
                    && !http::echoes_secret(id, &self.key)
            }).ok_or(INVALID_TEAM)?;
            Ok(Some(id.to_owned()))
        };
        if let Some(id) = me["team"].get("id").or_else(|| me.get("teamId")).or_else(|| me.get("team_id")) {
            return validate(id);
        }
        let Some(origin) = self.api.strip_suffix("/api/v1") else { return Ok(None) };
        let request = client.get(format!("{origin}/v1/me")).bearer_auth(&self.key);
        let native = match http::send_status_only_ok(SERVICE, request).await {
            Ok(native) => native,
            Err(error) if matches!(error.as_str(), "boat returned HTTP 404." | "boat returned HTTP 405.") => return Ok(None),
            Err(error) => return Err(redact_boat_error(error, &self.key)),
        };
        if !native.is_object() || native["ok"].as_bool() == Some(false) {
            return Err(INVALID_TEAM.into());
        }
        if ["team", "role", "key_id"].iter().any(|field| native.get(field).is_some()) {
            return validate(&native["team"]["id"]);
        }
        Ok(None)
    }
    async fn list(&self) -> Result<Vec<Machine>> {
        let reply = self.call(reqwest::Method::GET, "/sandboxes?limit=200", None, Duration::from_secs(30)).await?;
        Ok(reply["sandboxes"].as_array().map(|all| all.iter().map(machine).collect()).unwrap_or_default())
    }
    async fn create(&self, name: &str) -> Result<Machine> {
        let created = self.call(reqwest::Method::POST, "/sandboxes", Some(json!({"ttlSeconds": IDLE_MINUTES * 60})), Duration::from_secs(60)).await?;
        let id = created["sandbox"]["id"].as_str().ok_or("boat did not return a sandbox ID.")?;
        // boat names sandboxes itself; rename so the machine reads as the cloud task's.
        let renamed = self.call(reqwest::Method::PATCH, &format!("/sandboxes/{id}"), Some(json!({"name": name})), Duration::from_secs(30)).await;
        Ok(machine(renamed.as_ref().ok().map(|r| &r["sandbox"]).filter(|s| s["id"].is_string()).unwrap_or(&created["sandbox"])))
    }
    async fn power(&self, id: &str, action: &str) -> Result<()> {
        let timeout = Duration::from_secs(120);
        match action {
            "start" => self.call(reqwest::Method::POST, &format!("/sandboxes/{id}/resume"), None, timeout).await.map(|_| ()),
            "stop" => self.call(reqwest::Method::POST, &format!("/sandboxes/{id}/stop"), None, timeout).await.map(|_| ()),
            "delete" => {
                let request = self.client(timeout)?.delete(format!("{}/sandboxes/{id}", self.api)).bearer_auth(&self.key).header("X-Ascii-Confirm-Delete", id);
                self.send(request).await.map(|_| ())
            }
            _ => Err(format!("boat sandboxes can start, stop or be deleted, not {action}.")),
        }
    }
    /// Free trials cap auto-stop at 2 h; when a longer TTL is refused for that, take the cap.
    /// Any other failure stays an error: a 2 h TTL could stop a paid machine mid-task.
    async fn keep_alive(&self, id: &str, minutes: u32) -> Result<()> {
        let seconds = (u64::from(minutes) * 60).clamp(60, TTL_MAX);
        match self.patch_ttl(id, seconds).await {
            Err(error) if seconds > TRIAL_TTL && error.to_lowercase().contains("trial") => self.patch_ttl(id, TRIAL_TTL).await,
            result => result,
        }
    }
    async fn patch_ttl(&self, id: &str, ttl: u64) -> Result<()> {
        self.call(reqwest::Method::PATCH, &format!("/sandboxes/{id}"), Some(json!({"ttlSeconds": ttl})), Duration::from_secs(30)).await.map(|_| ())
    }
    async fn exec(&self, id: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        let path = format!("/sandboxes/{id}/commands");
        if timeout.as_secs() <= WAIT_MAX {
            let body = json!({"command": command, "timeoutSeconds": timeout.as_secs().max(1)});
            let result = self.call(reqwest::Method::POST, &path, Some(body), timeout + Duration::from_secs(70)).await?;
            if result["timedOut"].as_bool() == Some(true) {
                return Ok((None, format!("Timed out after {} s.", timeout.as_secs())));
            }
            let (stdout, stderr) = command_streams(&result);
            return Ok((result["exitCode"].as_i64().map(|c| c as i32), self.screen_output(format!("{stdout}{stderr}"))));
        }
        let started = self.call(reqwest::Method::POST, &path, Some(json!({"command": command, "detached": true})), Duration::from_secs(90)).await?;
        let process = started["processId"].as_u64().ok_or("boat did not start the command.")?;
        let (deadline, mut offsets) = (Instant::now() + timeout, (0, 0));
        let (mut stdout, mut stderr) = (String::new(), String::new());
        loop {
            let url = format!("{path}/{process}?stdoutOffset={}&stderrOffset={}", offsets.0, offsets.1);
            let status = self.call(reqwest::Method::GET, &url, None, Duration::from_secs(60)).await?;
            // Reassemble each stream before screening a key split across poll responses.
            let (out, err) = command_streams(&status);
            stdout.push_str(out);
            stderr.push_str(err);
            offsets = (status["stdoutNextOffset"].as_u64().unwrap_or(offsets.0), status["stderrNextOffset"].as_u64().unwrap_or(offsets.1));
            if status["running"].as_bool() == Some(false) && status["more"].as_bool() != Some(true) {
                return Ok((status["exitCode"].as_i64().map(|c| c as i32), self.screen_output(stdout + &stderr)));
            }
            if Instant::now() >= deadline {
                let _ = self.call(reqwest::Method::DELETE, &format!("{path}/{process}"), None, Duration::from_secs(30)).await;
                let output = self.screen_output(stdout + &stderr);
                return Ok((None, format!("{output}\nTimed out after {} s.", timeout.as_secs())));
            }
            tokio::time::sleep(Duration::from_secs(if status["more"].as_bool() == Some(true) { 0 } else { 2 })).await;
        }
    }
    fn screen_output(&self, output: String) -> String {
        if http::echoes_secret(&output, &self.key) { "[redacted]".into() } else { output }
    }
}

/// The saved `apiUrl`, checked again on every use, so a legacy or hand-edited address that is not
/// strict https (credentials, query, shell characters, non-ASCII host) never receives the key.
fn saved_api(raw: Option<&str>) -> Result<Option<String>> {
    raw.map(str::trim).filter(|v| !v.is_empty()).map(crate::pandaos::validate_https_boat_url).transpose()
}

fn command_streams(result: &Value) -> (&str, &str) {
    (result["stdout"].as_str().unwrap_or_default(), result["stderr"].as_str().unwrap_or_default())
}

impl Sandbox for Boat {
    /// Snapshots keep the disk for 14 days after a stop; auto-stop reaches 30 days.
    fn info(&self) -> Info {
        Info { persistent: true, max_unattended_minutes: 24 * 60 }
    }
    fn list(&self) -> Result<Vec<Machine>> {
        http::block(Boat::list(self))
    }
    fn create(&self, name: &str) -> Result<Machine> {
        http::block(Boat::create(self, name))
    }
    fn power(&self, native: &str, action: &str) -> Result<()> {
        http::block(Boat::power(self, native, action))
    }
    fn exec(&self, native: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        http::block(Boat::exec(self, native, command, timeout))
    }
    fn keep_alive(&self, native: &str, minutes: u32) -> Result<()> {
        http::block(Boat::keep_alive(self, native, minutes))
    }
}

fn account_detail(login: Option<&str>, key: &str) -> String {
    const FALLBACK: &str = "boat account";
    let Some(login) = login else { return FALLBACK.into() };
    if login.chars().any(char::is_control) {
        return FALLBACK.into();
    }
    let login = login.trim();
    if login.is_empty() || login.chars().count() > 128 {
        return FALLBACK.into();
    }
    // Reflected credential fragments are rejected as well as full keys (`http::echoes_secret`).
    if http::echoes_secret(login, key) {
        FALLBACK.into()
    } else {
        login.into()
    }
}

/// Only the compatibility API's signed-in user can access the sandbox routes.
async fn login_identity(me: &Value, boat: &Boat, client: &reqwest::Client) -> Result<BoatIdentity> {
    let key = &boat.key;
    const NOT_AN_ACCOUNT: &str = "That address did not answer like a boat API (no signed-in account in /me). Check the boat API address.";
    if !me.is_object() || me["ok"].as_bool() == Some(false) {
        return Err(NOT_AN_ACCOUNT.into());
    }
    if let Some(login) = me["user"]["login"].as_str().filter(|login| !login.trim().is_empty()) {
        let id = me["user"]["id"].as_str();
        if [Some(login), id].into_iter().flatten().any(|part| part.chars().any(char::is_control) || http::echoes_secret(part, key))
            || id.is_some_and(|id| id.contains('|'))
        {
            return Err(NOT_AN_ACCOUNT.into());
        }
        let mut account = String::new();
        if let Some(id) = id.filter(|id| !id.is_empty()) {
            account.push_str(&format!("id:{id}|"));
        }
        if let Some(team) = boat.login_team(me, client).await? {
            account.push_str(&format!("team:{team}|"));
        } else {
            let mut digest = Sha256::new();
            digest.update(b"pandacode-boat-key-scope-v1:");
            digest.update(key.as_bytes());
            let fingerprint = format!("{:x}", digest.finalize());
            account.push_str(&format!("key:{}|", &fingerprint[..32]));
        }
        account.push_str(&format!("login:{}", login.trim()));
        return Ok(BoatIdentity { detail: account_detail(Some(login), key), account });
    }
    if !me["team"]["name"].is_null() || !me["role"].is_null() {
        return Err("That address answered as the native boat /v1 API, which does not expose /sandboxes. Use the /api/v1 compatibility endpoint (for example https://<host>/api/v1).".into());
    }
    Err(NOT_AN_ACCOUNT.into())
}

/// Suppress full and partial key echoes while keeping errors such as the trial TTL refusal.
fn redact_boat_error(message: String, key: &str) -> String {
    if http::echoes_secret(&message, key) {
        "boat returned an error that repeated part of the API key, so it is not shown.".into()
    } else {
        message
    }
}

fn file_lock(dir: &Path) -> Result<crate::pandaos::WriteLock> {
    let path = dir.join("boat.lock");
    crate::pandaos::lock_file(&path, &path, Duration::from_secs(3))
        .map_err(|_| "Could not acquire the boat connection lock. Try again.".into())
}

fn connection_lock() -> Result<(MutexGuard<'static, ()>, crate::pandaos::WriteLock)> {
    let local = BOAT_LOCK.lock().map_err(|_| "Could not lock boat connection settings.")?;
    let dir = crate::secret_store::dir().ok_or("Boat connection storage is not available yet.")?;
    Ok((local, file_lock(dir)?))
}

type BoatConnectionStatus = (bool, Option<String>, Option<String>);

pub(super) fn connection_status() -> BoatConnectionStatus {
    let _lock = match connection_lock() {
        Ok(lock) => lock,
        Err(error) => return (false, None, Some(error)),
    };
    let secret = super::secret(KEY);
    if secret.is_none() {
        return (false, None, None);
    }
    status_from_record(secret, super::load_settings().as_ref().and_then(|s| s.providers.get(SERVICE)))
}

fn status_from_record(secret: Option<String>, options: Option<&BTreeMap<String, String>>) -> BoatConnectionStatus {
    match secret.map(|secret| Boat::from_options(secret, options)) {
        Some(Ok(boat)) => (true, Some(boat.api), boat.detail),
        Some(Err(error)) => (false, None, Some(error)),
        None => (false, None, None),
    }
}

/// Check the key with a real request, then save it. `options.apiUrl` points at another boat host.
pub fn connect(key: &str, options: &Value) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Enter a boat API key (`boat api-key create pandacode --preset ci`).".into());
    }
    // Same strict checks as PandaOS boat targets: https only, no credentials, query or fragment.
    let api = requested_api(options)?;
    if key.chars().any(char::is_control) {
        return Err("That secret looks empty or malformed.".into());
    }
    let login = http::block(Boat::new(api.clone(), key.to_string()).login())?;
    let _lock = connection_lock()?;
    save_connection(&SavedConnection, key, api, login)
}

/// `options.apiUrl`: missing or null means boat.dev, a string must pass `saved_api`, and any other
/// JSON type is refused before a request is made.
fn requested_api(options: &Value) -> Result<Option<String>> {
    match options.get("apiUrl") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => saved_api(Some(raw)),
        Some(_) => Err("The boat API address must be a https:// URL string.".into()),
    }
}

/// Where the boat connection is kept; tests substitute a store whose writes fail.
trait ConnectionStore {
    fn secret(&self) -> Option<String>;
    fn set_secret(&self, value: &str) -> Result<()>;
    fn remove_secret(&self) -> Result<()>;
    fn update_settings(&self, change: impl FnOnce(&mut super::Settings) -> Result<()>) -> Result<()>;
}

struct SavedConnection;

impl ConnectionStore for SavedConnection {
    fn secret(&self) -> Option<String> {
        super::secret(KEY)
    }
    fn set_secret(&self, value: &str) -> Result<()> {
        super::set_secret(KEY, value)
    }
    fn remove_secret(&self) -> Result<()> {
        try_remove_secret(KEY)
    }
    fn update_settings(&self, change: impl FnOnce(&mut super::Settings) -> Result<()>) -> Result<()> {
        super::update_settings(change)
    }
}

/// Delete from the cloud secret namespace and report failure to the connection transaction.
fn try_remove_secret(name: &str) -> Result<()> {
    crate::secret_store::try_remove(super::SERVICE, name)
}

fn save_connection(store: &impl ConnectionStore, key: &str, api: Option<String>, identity: BoatIdentity) -> Result<()> {
    strip_legacy_settings(store)?;
    store.set_secret(&encode_record(key, api.as_deref(), Some(&identity.detail), Some(&identity.account)))
}

fn encode_record(key: &str, api: Option<&str>, detail: Option<&str>, account: Option<&str>) -> String {
    serde_json::to_string(&BoatRecord { v: 1, key: key.into(), api_url: api.map(str::to_owned), detail: detail.map(str::to_owned), account: account.map(str::to_owned) })
        .expect("Boat records contain only strings and a version")
}

fn strip_legacy_settings(store: &impl ConnectionStore) -> Result<()> {
    store.update_settings(|settings| {
        let Some(options) = settings.providers.get_mut(SERVICE) else { return Ok(()) };
        if !options.contains_key("apiUrl") && !options.contains_key("detail") {
            return Ok(());
        }
        // Preserve a usable raw-key connection across either subsequent write failing.
        if let Some(secret) = store.secret().filter(|secret| !secret.trim_start().starts_with('{')) {
            let record = match Boat::from_options(secret.clone(), Some(options)) {
                Ok(boat) => encode_record(&boat.key, Some(&boat.api), boat.detail.as_deref(), None),
                // An unusable legacy connection must stay unusable even after removing its URL.
                Err(_) => json!({"v": 0, "key": secret, "apiUrl": options.get("apiUrl")}).to_string(),
            };
            store.set_secret(&record)?;
        }
        options.remove("apiUrl");
        options.remove("detail");
        if options.is_empty() {
            settings.providers.remove(SERVICE);
        }
        Ok(())
    })
}

pub fn disconnect() -> Result<()> {
    let _lock = connection_lock()?;
    disconnect_from(&SavedConnection)
}

fn disconnect_from(store: &impl ConnectionStore) -> Result<()> {
    strip_legacy_settings(store)?;
    store.remove_secret().map_err(|e| format!("Could not remove the boat key, so boat is still connected: {e}"))
}

pub(super) fn list_connected() -> Result<Vec<Machine>> {
    match Boat::saved()? {
        Some(boat) => http::block(boat.list()),
        None => Ok(Vec::new()),
    }
}

pub fn sandbox() -> Result<Box<dyn Sandbox>> {
    Ok(Box::new(Boat::connected()?))
}

pub fn connected_binding() -> Result<BoatBinding> {
    let boat = Boat::connected()?;
    let account = boat.verified_account()?.to_owned();
    Ok(BoatBinding { api_url: boat.api, account })
}

pub fn sandbox_for_binding(expected_api: Option<&str>, expected_account: Option<&str>) -> Result<Box<dyn Sandbox>> {
    let boat = Boat::connected()?;
    let (Some(expected_api), Some(expected_account)) = (expected_api, expected_account) else {
        return Err("This legacy boat task is missing its server or account binding. Start a new cloud task.".into());
    };
    let canonical_api = saved_api(Some(expected_api))?;
    if canonical_api.as_deref().map(|api| api.trim_end_matches('/')) != Some(boat.api.as_str()) {
        return Err(format!("This task belongs to boat server {expected_api}, but PandaCode is currently connected to {}. Reconnect its server or start a new cloud task.", boat.api));
    }
    let account = boat.verified_account()?;
    if account != expected_account {
        return Err("This task belongs to a different boat account or server instance. Reconnect its original account and server or start a new cloud task.".into());
    }
    Ok(Box::new(boat))
}

#[cfg(test)]
#[path = "boat_tests.rs"]
mod boat_tests;
