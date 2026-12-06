//! Google Colab runtimes for cloud agents, the `pandacode_vm_*` tools and the native
//! `pandacode_colab_*` tools (docs/cloud-agents.md). The protocol is the one Google's own
//! `google-colab-cli` speaks: Colab's tunnel API on colab.research.google.com assigns and
//! releases runtimes (JSON behind an XSSI prefix), and each runtime's proxy serves Jupyter
//! (kernels, contents) and a WebSocket that carries SSH (`colab/tunnel.rs`).
//!
//! Sign-in is Google OAuth2 with the OAuth client of the user's installed Colab CLI, or
//! gcloud's application default credentials (`colab/oauth.rs`); PandaCode ships no client ID
//! or secret. The sign-in lives in the secure store (`colab_oauth`), the non-secret options
//! in `cloud::Settings.providers["colab"]`, and runtimes in `colab-sessions.json`.
pub mod activity;
pub mod jupyter;
mod oauth;
mod settings;
mod sign_in;
pub mod store;
mod tunnel;

use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::Url;

use super::http::block;
use super::sandbox::{checked, Info, Sandbox};
use super::Machine;
use settings::{auth_mode, options};
use store::{OAuthSecret, Records, SessionRecord};

pub use oauth::{sign_in_cancel, sign_in_start, SignInOptions};
pub(crate) use settings::{persist, uv_install_command};
#[cfg(test)]
pub(crate) use settings::{apply_options, local_config, signed_in_options};
pub use settings::{colab_mcp_command, config, connect, default_hardware, disconnect, install_cli, is_connected, native_tools_enabled, update_config, usage_summary, ColabConfig, ColabUsage, UvInstall, uv_install};
pub use sign_in::{SignInStarted, SignInStatus};

/// The current sign-in attempt's last state, for Settings reopened mid-sign-in.
pub fn sign_in_status() -> Option<SignInStatus> {
    sign_in::status()
}

type Result<T> = std::result::Result<T, String>;

pub const PROVIDER: &str = "colab";
pub(crate) const SECRET: &str = "colab_oauth";
pub const ACCELERATORS: [&str; 8] = ["NONE", "T4", "L4", "G4", "A100", "H100", "V5E1", "V6E1"];
pub const GPUS: [&str; 5] = ["T4", "L4", "G4", "A100", "H100"];
pub const TPUS: [&str; 2] = ["V5E1", "V6E1"];
/// Accelerators with a single (high-memory) shape: `shape=hm` is not sent for them.
const HIGH_MEM_ONLY: [&str; 3] = ["L4", "V5E1", "V6E1"];
/// Google's Colab MCP server, pinned to a reviewed commit (`uvx` runs it).
pub const COLAB_MCP_PKG: &str = "git+https://github.com/googlecolab/colab-mcp@b9ab3899e0f1fa493390b1fd6d54aa2e464ecdf1";
/// The Colab CLI whose OAuth client the sign-in uses, pinned (`uv tool install`).
pub const COLAB_CLI_PKG: &str = "google-colab-cli==0.8.0";
/// Starts an error that means the runtime is gone for good: retrying callers (the cloud
/// bridge) stop instead of waiting for it to come back.
pub const MACHINE_GONE: &str = "machine-gone: ";
const COLAB: &str = "https://colab.research.google.com";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const TOKENINFO_URL: &str = "https://oauth2.googleapis.com/tokeninfo";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const XSSI: &str = ")]}'\n";
const CLIENT_AGENT: &str = "colab-cli";
/// Tokens are renewed this many seconds before they expire.
const REFRESH_MARGIN: i64 = 300;
const LIMIT: usize = 16 << 20;
const QUICK: Duration = Duration::from_secs(30);
const ASSIGN_TIMEOUT: Duration = Duration::from_secs(45);
// Leave room for user approval inside a client's 180-second MCP deadline.
const ASSIGN_BUDGET: Duration = Duration::from_secs(110);
const RECONCILE_RESERVE: Duration = Duration::from_secs(15);
const MIN_POST_BUDGET: Duration = Duration::from_secs(5);
const ASSIGN_RETRIES: u32 = 3;
/// Colab disconnects an idle runtime after about 90 minutes without a client. A keep-alive
/// asking for less (the 15 idle minutes after a cloud run) is not sent, so a finished run
/// does not keep a billed runtime for another 90.
const UNATTENDED_MINUTES: u32 = 90;
const SERVICE: &str = "Google Colab";
const SIGN_IN_EXPIRED: &str = "Your Google sign-in expired or was revoked. Sign in to Google Colab again in Settings → Cloud.";
const GONE: &str = "That Colab runtime no longer exists. Create a new one.";
const NO_RESTART: &str = "Colab runtimes cannot be restarted once stopped; create a new runtime.";
const INSTALL_HINT: &str = "Install uv (https://docs.astral.sh/uv/) so PandaCode can run `uv tool install google-colab-cli`, or install the Google Cloud CLI (https://cloud.google.com/sdk or `brew install --cask google-cloud-sdk`), then try again.";

pub(crate) fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or_default()
}

/// Where Google's APIs live; tests point them at a loopback mock.
#[derive(Clone, Debug)]
pub(crate) struct Urls {
    pub colab: String,
    pub token: String,
    pub tokeninfo: String,
    pub revoke: String,
}
impl Default for Urls {
    fn default() -> Self {
        Urls { colab: COLAB.into(), token: TOKEN_URL.into(), tokeninfo: TOKENINFO_URL.into(), revoke: REVOKE_URL.into() }
    }
}
#[cfg(test)]
impl Urls {
    pub fn mock(base: &str) -> Self {
        Urls { colab: base.into(), token: format!("{base}/token"), tokeninfo: format!("{base}/tokeninfo"), revoke: format!("{base}/revoke") }
    }
}

/// `NONE` is a CPU runtime (variant DEFAULT); TPUs are TPU; the rest GPU.
pub fn variant(accelerator: &str) -> &'static str {
    match accelerator {
        "NONE" => "DEFAULT",
        a if TPUS.contains(&a) => "TPU",
        _ => "GPU",
    }
}
/// The assign URL's `shape` value: `hm` for High-RAM, unless the accelerator has one shape.
pub fn shape_param(accelerator: &str, high_mem: bool) -> Option<&'static str> {
    (high_mem && !HIGH_MEM_ONLY.contains(&accelerator)).then_some("hm")
}
/// An accelerator name as Colab spells it; empty and `CPU` mean `NONE`.
pub fn parse_accelerator(text: &str) -> Result<String> {
    let upper = text.trim().to_ascii_uppercase();
    let upper = if upper.is_empty() || upper == "CPU" { "NONE".to_string() } else { upper };
    ACCELERATORS.contains(&upper.as_str()).then_some(upper).ok_or_else(|| format!("Choose a Colab accelerator: {}.", ACCELERATORS.join(", ")))
}
/// A readable hardware name for a Colab accelerator code (`V5E1` is `v5e-1 TPU`); a
/// label passes through. The one spelling for tools, machines and the thread indicator.
pub fn hardware_label(accelerator: &str) -> String {
    match accelerator.trim().to_ascii_uppercase().as_str() {
        "" | "NONE" | "CPU" => "CPU".into(),
        "V5E1" => "v5e-1 TPU".into(),
        "V6E1" => "v6e-1 TPU".into(),
        code if GPUS.contains(&code) => format!("{code} GPU"),
        _ => accelerator.trim().to_string(),
    }
}
pub(crate) fn shape_label(machine_shape: &str) -> &'static str {
    if machine_shape == "HIGH_RAM" { "High-RAM" } else { "Standard" }
}
/// Colab's notebook hash for an assignment: a UUID with `_` for `-`, padded with `.` to 44.
pub fn nbh(id: uuid::Uuid) -> String {
    let text = id.to_string().replace('-', "_");
    format!("{text:.<44}")
}
pub(crate) fn strip_xssi(text: &str) -> &str {
    text.strip_prefix(XSSI).unwrap_or(text)
}
/// The page that opens a runtime in Colab's own notebook UI.
pub fn browser_url(endpoint: &str) -> String {
    format!("{COLAB}/notebooks/empty.ipynb?dbu=%2Ftun%2Fm%2F{endpoint}#datalabBackendUrl={COLAB}/tun/m/{endpoint}")
}
/// Settings → Cloud's line: the account, then non-default hardware. High-RAM is named only
/// where it is a choice (single-shape accelerators have one size).
pub fn detail(email: &str, accelerator: &str, high_mem: bool) -> String {
    let high_mem = shape_param(accelerator, high_mem).is_some();
    let mut parts = vec![email.to_string()];
    if accelerator != "NONE" || high_mem {
        parts.push(hardware_label(accelerator));
    }
    if high_mem {
        parts.push("High-RAM".into());
    }
    parts.join(" · ")
}
/// A form body (`application/x-www-form-urlencoded`).
pub(crate) fn form(pairs: &[(&str, &str)]) -> String {
    let mut url = Url::parse("http://form.invalid/").expect("static URL");
    url.query_pairs_mut().extend_pairs(pairs);
    url.query().unwrap_or_default().to_string()
}

fn variant_name(value: &Value) -> String {
    match (value.as_i64(), value.as_str()) {
        (Some(1), _) => "GPU".into(),
        (Some(2), _) => "TPU".into(),
        (_, Some(text)) if !text.is_empty() => text.to_string(),
        _ => "DEFAULT".into(),
    }
}
fn shape_name(value: &Value) -> String {
    if value.as_i64() == Some(1) || value.as_str() == Some("HIGH_RAM") { "HIGH_RAM".into() } else { "STANDARD".into() }
}

/// Fold Colab's assignment list into the known runtimes: keep names and kernels, refresh
/// proxy URLs and tokens, drop runtimes Colab no longer has, except ones created at or after
/// `fetched_at` (the list was asked for before they existed).
pub(crate) fn reconcile(known: &Records, assignments: &[Value], now: i64, fetched_at: i64) -> Records {
    let listed: Records = assignments
        .iter()
        .filter_map(|item| {
            let endpoint = item["endpoint"].as_str().filter(|e| super::valid_native(e))?;
            let proxy = &item["runtimeProxyInfo"];
            let old = known.get(endpoint).cloned().unwrap_or_default();
            let record = SessionRecord {
                name: if old.name.is_empty() { endpoint.to_string() } else { old.name },
                endpoint: endpoint.to_string(),
                url: proxy["url"].as_str().map(str::to_string).unwrap_or(old.url),
                token: proxy["token"].as_str().map(str::to_string).unwrap_or(old.token),
                token_expires_at: proxy["tokenExpiresInSeconds"].as_i64().map_or(old.token_expires_at, |seconds| now + seconds),
                accelerator: item["accelerator"].as_str().map(str::to_string).unwrap_or(old.accelerator),
                variant: variant_name(&item["variant"]),
                machine_shape: shape_name(&item["machineShape"]),
                kernel_id: old.kernel_id,
                created_at: old.created_at,
                session_id: old.session_id,
            };
            Some((endpoint.to_string(), record))
        })
        .collect();
    let newer: Records = known.iter().filter(|(endpoint, record)| record.created_at >= fetched_at && !listed.contains_key(*endpoint)).map(|(endpoint, record)| (endpoint.clone(), record.clone())).collect();
    listed.into_iter().chain(newer).collect()
}

pub fn machine(record: &SessionRecord) -> Machine {
    Machine {
        id: format!("colab:{}", record.endpoint),
        provider: PROVIDER.into(),
        name: if record.name.is_empty() { record.endpoint.clone() } else { record.name.clone() },
        state: "running".into(),
        os: "linux".into(),
        desktop: false,
        detail: format!("Google Colab · {} · {}", hardware_label(&record.accelerator), shape_label(&record.machine_shape)),
    }
}

/// A failed request: the HTTP status when there was one, and a readable message.
#[derive(Debug)]
pub(crate) struct Failure {
    service: Option<&'static str>,
    pub status: Option<u16>,
    pub timed_out: bool,
    pub transport: bool,
    /// The connection itself failed (DNS, TCP or TLS handshake): no request reached the server.
    pub connect: bool,
    pub tls: bool,
    pub message: String,
}
impl Failure {
    fn terminal_auth(&self) -> bool {
        matches!(self.status, Some(401 | 403)) || self.message == SIGN_IN_EXPIRED
    }
}
impl From<Failure> for String {
    fn from(failure: Failure) -> String {
        failure.message
    }
}
impl From<String> for Failure {
    fn from(message: String) -> Failure {
        Failure { service: None, status: None, timed_out: false, transport: false, connect: false, tls: false, message }
    }
}

/// Send a request and return the body, at most `limit` bytes, XSSI prefix removed.
pub(crate) async fn send_text(service: &'static str, request: reqwest::RequestBuilder, limit: usize) -> std::result::Result<String, Failure> {
    send_text_until(service, request, limit, None).await.map(|(_, body)| body)
}

async fn send_text_until(
    service: &'static str,
    request: reqwest::RequestBuilder,
    limit: usize,
    deadline: Option<tokio::time::Instant>,
) -> std::result::Result<(u16, String), Failure> {
    let send_result = match deadline {
        Some(until) => match tokio::time::timeout_at(until, request.send()).await {
            Ok(result) => result,
            Err(_) => {
                eprintln!("{service} transport error: timed out");
                return Err(Failure {
                    service: Some(service),
                    status: None,
                    timed_out: true,
                    transport: false,
                    connect: false,
                    tls: false,
                    message: format!("{service} did not answer in time."),
                });
            }
        },
        None => request.send().await,
    };
    let response = send_result.map_err(|e| {
        let tls = super::http::is_tls_error(&e);
        Failure {
            service: Some(service),
            status: None,
            timed_out: !tls && e.is_timeout(),
            transport: !tls && !e.is_timeout() && !e.is_builder() && !e.is_redirect(),
            connect: e.is_connect(),
            tls,
            message: super::http::transport_error(service, &e),
        }
    })?;
    let status = response.status().as_u16();
    let too_large = || Failure {
        service: Some(service),
        status: Some(status),
        timed_out: false,
        transport: false,
        connect: false,
        tls: false,
        message: format!("{service} sent a response that is too large."),
    };
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(too_large());
    }
    let body_result = match deadline {
        Some(until) => match tokio::time::timeout_at(until, response.bytes()).await {
            Ok(result) => result,
            Err(_) => {
                eprintln!("{service} transport error: timed out");
                let message = if (400..=500).contains(&status) {
                    colab_error_message(service, status, "")
                } else {
                    format!("{service} did not answer in time.")
                };
                return Err(Failure {
                    service: Some(service),
                    status: Some(status),
                    timed_out: true,
                    transport: false,
                    connect: false,
                    tls: false,
                    message,
                });
            }
        },
        None => response.bytes().await,
    };
    let bytes = body_result.map_err(|e| {
        let tls = super::http::is_tls_error(&e);
        Failure {
            service: Some(service),
            status: Some(status),
            timed_out: !tls && e.is_timeout(),
            transport: !tls && !e.is_timeout() && matches!(status, 200..300 | 502..=504),
            connect: false,
            tls,
            message: if tls {
                super::http::transport_error(service, &e)
            } else {
                super::http::body_transport_error(service, status, &e)
            },
        }
    })?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    let text = String::from_utf8_lossy(&bytes);
    let body = strip_xssi(&text).to_string();
    if !(200..300).contains(&status) {
        return Err(Failure {
            service: Some(service),
            status: Some(status),
            timed_out: false,
            transport: false,
            connect: false,
            tls: false,
            message: colab_error_message(service, status, &body),
        });
    }
    Ok((status, body))
}

fn colab_error_message(service: &str, status: u16, body: &str) -> String {
    let reply = serde_json::from_str::<Value>(body).ok();
    let code = reply.as_ref().and_then(|reply| {
        let error = &reply["error"];
        match (error.as_str(), error["status"].as_str()) {
            (Some(code @ ("invalid_grant" | "invalid_client" | "invalid_request" | "unauthorized_client"
                | "access_denied" | "invalid_scope" | "unsupported_grant_type" | "temporarily_unavailable")), _)
            | (_, Some(code @ ("UNAUTHENTICATED" | "PERMISSION_DENIED" | "RESOURCE_EXHAUSTED"
                | "INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "NOT_FOUND" | "UNAVAILABLE"
                | "DEADLINE_EXCEEDED" | "ABORTED" | "INTERNAL"))) => Some(code),
            _ => None,
        }
    });
    match (status, code) {
        (401 | 403, Some(code)) => format!("{service} refused the credentials (HTTP {status}, {code}). Check them in Settings → Cloud."),
        (401 | 403, None) => format!("{service} refused the credentials (HTTP {status}). Check them in Settings → Cloud."),
        (_, Some(code)) => format!("{service} returned HTTP {status} ({code})."),
        (_, None) => format!("{service} returned HTTP {status}."),
    }
}

fn parse_with_status(status: u16, body: &str) -> std::result::Result<Value, Failure> {
    parse(SERVICE, body).map_err(|failure| Failure { status: Some(status), ..failure })
}

pub(crate) fn parse(service: &str, body: &str) -> std::result::Result<Value, Failure> {
    if body.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(body).map_err(|_| Failure::from(format!("{service} returned an unreadable response.")))
}

/// How requests are signed: the stored sign-in (refreshed as needed), or a token in hand.
#[derive(Clone)]
pub(crate) enum Auth {
    Stored,
    Token(String),
    #[cfg(test)]
    RefreshAfter {
        credentials: OAuthSecret,
        cached: Arc<std::sync::atomic::AtomicBool>,
    },
}

static REFRESH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A valid Google access token, refreshed and saved back when within 5 minutes of expiry.
pub(crate) async fn access_token(urls: &Urls) -> Result<String> {
    access_token_with(urls, None, super::http::client).await.map_err(String::from)
}

async fn access_token_with(
    urls: &Urls,
    deadline: Option<tokio::time::Instant>,
    client: impl FnOnce(Duration) -> Result<reqwest::Client>,
) -> std::result::Result<String, Failure> {
    let _guard = REFRESH.lock().await;
    let secret = store::signed_in()?;
    if secret.fresh(now(), REFRESH_MARGIN) {
        return Ok(secret.access_token);
    }
    let source = if auth_mode(&options()) == "adc" { store::load_adc().map_err(String::from)? } else { secret.clone() };
    let (token, expires_at, rotated) = refresh_with(urls, &source, deadline, client).await?;
    let refresh_token = if auth_mode(&options()) == "adc" { String::new() } else { rotated.unwrap_or(secret.refresh_token.clone()) };
    OAuthSecret { access_token: token.clone(), expires_at, refresh_token, ..secret }.save()?;
    Ok(token)
}

/// Trade a refresh token for an access token, its expiry and any rotated refresh token.
#[cfg(test)]
pub(crate) async fn refresh(urls: &Urls, credentials: &OAuthSecret) -> Result<(String, i64, Option<String>)> {
    refresh_with(urls, credentials, None, super::http::client).await.map_err(String::from)
}

async fn refresh_with(
    urls: &Urls,
    credentials: &OAuthSecret,
    deadline: Option<tokio::time::Instant>,
    client: impl FnOnce(Duration) -> Result<reqwest::Client>,
) -> std::result::Result<(String, i64, Option<String>), Failure> {
    if credentials.refresh_token.is_empty() || credentials.client_id.is_empty() {
        return Err("The Google sign-in has no refresh token. Sign in to Google Colab again in Settings → Cloud.".to_string().into());
    }
    let body = form(&[("client_id", &credentials.client_id), ("client_secret", &credentials.client_secret), ("refresh_token", &credentials.refresh_token), ("grant_type", "refresh_token")]);
    let reply = token_request_with(urls, body, deadline, client).await?;
    let token = reply["access_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| "Google did not return an access token.".to_string())?;
    Ok((token.to_string(), now() + reply["expires_in"].as_i64().unwrap_or(3600), reply["refresh_token"].as_str().map(str::to_string)))
}

pub(crate) async fn token_request(urls: &Urls, body: String) -> Result<Value> {
    token_request_with(urls, body, None, super::http::client).await.map_err(String::from)
}

async fn token_request_with(
    urls: &Urls,
    body: String,
    deadline: Option<tokio::time::Instant>,
    client: impl FnOnce(Duration) -> Result<reqwest::Client>,
) -> std::result::Result<Value, Failure> {
    let client = client(QUICK)?;
    let request = client.post(&urls.token).header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded").header(reqwest::header::ACCEPT, "application/json").body(body);
    match send_text_until("Google", request, LIMIT, deadline).await {
        Ok((_, body)) => parse("Google", &body),
        Err(failure) if !failure.tls && failure.message.contains("invalid_grant") => {
            Err(Failure { message: SIGN_IN_EXPIRED.into(), ..failure })
        }
        Err(failure) => Err(failure),
    }
}

/// One Colab account's runtimes.
#[derive(Clone)]
pub struct Colab {
    urls: Urls,
    auth: Auth,
    sessions: PathBuf,
    backoff: Duration,
    #[cfg(test)]
    root_cert: Option<reqwest::Certificate>,
}

// Serialize list commits and release invalidation for a sessions file.
#[derive(Default)]
struct ListFence {
    issued: u64,
    committed: u64,
}

struct ListTicket {
    sequence: u64,
    fetched_at: i64,
}

fn list_fences() -> &'static Mutex<HashMap<PathBuf, ListFence>> {
    static FENCES: OnceLock<Mutex<HashMap<PathBuf, ListFence>>> = OnceLock::new();
    FENCES.get_or_init(Default::default)
}

pub(crate) struct GuardedCreate {
    machine: Machine,
    guard: AssignmentGuard,
}

impl GuardedCreate {
    pub(crate) fn machine(&self) -> &Machine {
        &self.machine
    }

    pub(crate) fn track_activity(&mut self, app: tauri::AppHandle) {
        self.guard.activity = Some(app);
    }

    pub(crate) fn handoff(mut self) -> Machine {
        self.guard.pending = None;
        self.machine
    }
}

enum PendingAssignment {
    Notebook(Url),
    Endpoint(String),
}

/// Owns cleanup of unclaimed assignments until create returns the runtime to its caller.
struct AssignmentGuard {
    colab: Colab,
    runtime: tokio::runtime::Handle,
    pending: Option<PendingAssignment>,
    activity: Option<tauri::AppHandle>,
}

impl AssignmentGuard {
    fn new(colab: &Colab) -> Self {
        Self { colab: colab.clone(), runtime: tokio::runtime::Handle::current(), pending: None, activity: None }
    }
}

impl Drop for AssignmentGuard {
    fn drop(&mut self) {
        let Some(pending) = self.pending.take() else { return };
        let colab = self.colab.clone();
        let activity = self.activity.take();
        self.runtime.spawn(async move {
            let endpoint = match pending {
                PendingAssignment::Notebook(url) => {
                    let Some(endpoint) = colab.abandoned_assignment(&url).await else { return };
                    endpoint
                }
                PendingAssignment::Endpoint(endpoint) => endpoint,
            };
            if colab.release_abandoned(&endpoint).await {
                let saved = crate::blocking({
                    let endpoint = endpoint.clone();
                    move || {
                        colab.forget_released(&endpoint)?;
                        if let Some(app) = activity {
                            activity::released(&app, &endpoint);
                        }
                        Ok(())
                    }
                }).await;
                if saved.is_err() {
                    eprintln!("Colab: could not clear the released runtime {endpoint} from local records.");
                }
            } else if valid(&endpoint).is_ok() {
                eprintln!("Colab: could not confirm release of unclaimed runtime {endpoint}.");
            }
        });
    }
}

impl Colab {
    pub fn connected() -> Result<Self> {
        if !is_connected() {
            return Err(store::signed_in().err().unwrap_or_else(|| "Sign in to Google Colab in Settings → Cloud first.".into()));
        }
        Ok(Colab {
            urls: Urls::default(),
            auth: Auth::Stored,
            sessions: store::path()?,
            backoff: Duration::from_secs(5),
            #[cfg(test)]
            root_cert: None,
        })
    }
    pub(crate) fn with(urls: Urls, auth: Auth, sessions: PathBuf, backoff: Duration) -> Self {
        Colab {
            urls,
            auth,
            sessions,
            backoff,
            #[cfg(test)]
            root_cert: None,
        }
    }
    #[cfg(test)]
    pub(crate) fn with_root_cert(mut self, root: reqwest::Certificate) -> Self {
        self.root_cert = Some(root);
        self
    }

    fn http_client(&self, timeout: Duration) -> Result<reqwest::Client> {
        #[cfg(test)]
        if let Some(root) = &self.root_cert {
            return super::http::client_with_root(timeout, root.clone());
        }
        super::http::client(timeout)
    }

    async fn token(&self) -> Result<String> {
        match &self.auth {
            Auth::Stored => access_token(&self.urls).await,
            _ => self.token_until(None).await.map_err(String::from),
        }
    }

    async fn token_until(&self, deadline: Option<tokio::time::Instant>) -> std::result::Result<String, Failure> {
        let client = |timeout| self.http_client(timeout);
        match &self.auth {
            Auth::Stored => access_token_with(&self.urls, deadline, client).await,
            Auth::Token(token) => Ok(token.clone()),
            #[cfg(test)]
            Auth::RefreshAfter { credentials, cached } => {
                if cached.load(std::sync::atomic::Ordering::SeqCst) {
                    return Ok(credentials.access_token.clone());
                }
                refresh_with(&self.urls, credentials, deadline, client).await.map(|(token, _, _)| token)
            }
        }
    }

    fn url(&self, path: &str, params: &[(&str, &str)]) -> Result<Url> {
        let mut url = Url::parse(&format!("{}{path}", self.urls.colab)).map_err(|_| "Invalid Colab URL.".to_string())?;
        url.query_pairs_mut().extend_pairs(params).append_pair("authuser", "0");
        Ok(url)
    }

    fn build_request(
        client: &reqwest::Client,
        method: reqwest::Method,
        url: Url,
        token: &str,
        headers: &[(&str, &str)],
    ) -> reqwest::RequestBuilder {
        let mut request = client
            .request(method.clone(), url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "application/json")
            .header("X-Colab-Client-Agent", CLIENT_AGENT);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if method == reqwest::Method::POST {
            // hyper treats an empty body as end-of-stream and omits Content-Length on
            // HTTP/1.1, and Colab's frontend answers a POST without it with HTTP 411.
            request = request.header(reqwest::header::CONTENT_LENGTH, 0).body(Vec::<u8>::new());
        }
        request
    }

    async fn call(&self, method: reqwest::Method, url: Url, headers: &[(&str, &str)], timeout: Duration) -> std::result::Result<Value, Failure> {
        let token = self.token().await?;
        let client = self.http_client(timeout)?;
        let request = Self::build_request(&client, method, url, &token, headers);
        let (status, body) = send_text_until(SERVICE, request, LIMIT, None).await?;
        parse_with_status(status, &body)
    }

    async fn call_until(
        &self,
        method: reqwest::Method,
        url: Url,
        headers: &[(&str, &str)],
        deadline: tokio::time::Instant,
        before_send: impl FnOnce() -> Result<()>,
    ) -> std::result::Result<Value, Failure> {
        let timed_out = || {
            eprintln!("{SERVICE} transport error: timed out");
            Failure {
                service: Some(SERVICE),
                status: None,
                timed_out: true,
                transport: false,
                connect: false,
                tls: false,
                message: format!("{SERVICE} did not answer in time."),
            }
        };
        if deadline.saturating_duration_since(tokio::time::Instant::now()).is_zero() {
            return Err(timed_out());
        }
        let token = match tokio::time::timeout_at(deadline, self.token_until(Some(deadline))).await {
            Ok(result) => result?,
            Err(_) => return Err(timed_out()),
        };
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        let client = self.http_client(remaining)?;
        let request = Self::build_request(&client, method, url, &token, headers);
        before_send()?;
        let (status, body) = send_text_until(SERVICE, request, LIMIT, Some(deadline)).await?;
        parse_with_status(status, &body)
    }

    pub(crate) async fn assignments(&self) -> Result<Vec<Value>> {
        let reply = self.call(reqwest::Method::GET, self.url("/tun/m/assignments", &[])?, &[], QUICK).await?;
        Ok(reply["assignments"].as_array().cloned().unwrap_or_default())
    }

    /// Fetch the account's runtimes and fold them into the sessions file, under its lock,
    /// keeping runtimes another process created while the list was on its way.
    pub fn records(&self) -> Result<Records> {
        block(self.records_async())
    }

    async fn records_async(&self) -> Result<Records> {
        let colab = self.clone();
        let ticket = crate::blocking(move || Ok(colab.list_ticket())).await?;
        let assignments = self.assignments().await?;
        let colab = self.clone();
        crate::blocking(move || colab.save_list(ticket, &assignments, now())).await
    }

    fn list_ticket(&self) -> ListTicket {
        let mut fences = list_fences().lock().unwrap_or_else(|e| e.into_inner());
        let fence = fences.entry(self.sessions.clone()).or_default();
        fence.issued += 1;
        ListTicket { sequence: fence.issued, fetched_at: now() }
    }

    fn save_list(&self, ticket: ListTicket, assignments: &[Value], received_at: i64) -> Result<Records> {
        let mut fences = list_fences().lock().unwrap_or_else(|e| e.into_inner());
        let fence = fences.entry(self.sessions.clone()).or_default();
        if ticket.sequence <= fence.committed {
            return Ok(store::load(&self.sessions));
        }
        let saved = store::update(&self.sessions, |known| {
            let next = reconcile(&known, assignments, received_at, ticket.fetched_at);
            (next.clone(), next)
        })?;
        fence.committed = ticket.sequence;
        Ok(saved)
    }

    fn forget_released(&self, endpoint: &str) -> Result<()> {
        let mut fences = list_fences().lock().unwrap_or_else(|e| e.into_inner());
        let fence = fences.entry(self.sessions.clone()).or_default();
        fence.committed = fence.issued;
        store::remove(&self.sessions, endpoint)
    }

    pub fn machines(&self) -> Result<Vec<Machine>> {
        block(self.machines_async())
    }

    pub(super) async fn machines_async(&self) -> Result<Vec<Machine>> {
        Ok(self.records_async().await?.values().map(machine).collect())
    }

    pub fn create_with(&self, name: &str, accelerator: &str, high_mem: bool) -> Result<Machine> {
        block(self.create_with_async(name, accelerator, high_mem))
    }

    pub async fn create_with_async(&self, name: &str, accelerator: &str, high_mem: bool) -> Result<Machine> {
        Ok(self.create_guarded_until(name, accelerator, high_mem, None, || Ok(())).await?.handoff())
    }

    #[cfg(test)]
    async fn create_guarded(&self, name: &str, accelerator: &str, high_mem: bool) -> Result<GuardedCreate> {
        self.create_guarded_until(name, accelerator, high_mem, None, || Ok(())).await
    }

    pub(crate) async fn create_guarded_until(
        &self,
        name: &str,
        accelerator: &str,
        high_mem: bool,
        deadline: Option<std::time::Instant>,
        running: impl Fn() -> Result<()>,
    ) -> Result<GuardedCreate> {
        let accelerator = parse_accelerator(accelerator)?;
        let mut guard = AssignmentGuard::new(self);
        let assign_deadline = tokio::time::Instant::now() + ASSIGN_BUDGET;
        let assign_deadline = deadline.map_or(assign_deadline, |deadline| assign_deadline.min(deadline.into()));
        let running = || {
            running()?;
            if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
                return Err(assignment_timeout(&accelerator));
            }
            Ok(())
        };
        let reply = self.assign_with_guard(&accelerator, high_mem, assign_deadline, &mut guard, &running).await?;
        let endpoint = assignment_endpoint(&reply).ok_or("Google Colab did not report the new runtime.")?;
        if guard.pending.is_some() {
            guard.pending = Some(PendingAssignment::Endpoint(endpoint.clone()));
        }
        running()?;
        let name = if name.trim().is_empty() { format!("pc-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]) } else { name.trim().to_string() };
        let fresh = reconcile(&Records::new(), std::slice::from_ref(&reply), now(), i64::MAX);
        let mut record = fresh.get(&endpoint).cloned().unwrap_or_default();
        record.name = name;
        record.created_at = now();
        if reply["accelerator"].is_null() {
            record.accelerator = accelerator.clone();
        }
        if reply["machineShape"].is_null() && shape_param(&accelerator, high_mem).is_some() {
            record.machine_shape = "HIGH_RAM".into();
        }
        let sessions = self.sessions.clone();
        // Keep ownership in the blocking job until it finishes saving. If the caller
        // drops the join handle, the job's output drops the guard after the write.
        let (created, guard) = crate::blocking(move || {
            let created = machine(&record);
            let result = store::update(&sessions, |mut known| {
                known.insert(endpoint, record);
                (known, created)
            });
            Ok((result, guard))
        }).await?;
        running()?;
        Ok(GuardedCreate { machine: created?, guard })
    }

    #[cfg(test)]
    async fn assign(&self, accelerator: &str, high_mem: bool) -> Result<Value> {
        self.assign_until(accelerator, high_mem, tokio::time::Instant::now() + ASSIGN_BUDGET).await
    }

    #[cfg(test)]
    async fn assign_until(&self, accelerator: &str, high_mem: bool, deadline: tokio::time::Instant) -> Result<Value> {
        let mut guard = AssignmentGuard::new(self);
        let result = self.assign_with_guard(accelerator, high_mem, deadline, &mut guard, || Ok(())).await;
        guard.pending = None;
        result
    }

    async fn assign_with_guard(
        &self,
        accelerator: &str,
        high_mem: bool,
        deadline: tokio::time::Instant,
        guard: &mut AssignmentGuard,
        running: impl Fn() -> Result<()>,
    ) -> Result<Value> {
        use tokio::time::Instant;

        running()?;
        let hash = nbh(uuid::Uuid::new_v4());
        let mut params = vec![("nbh", hash.as_str()), ("variant", variant(accelerator)), ("accelerator", accelerator)];
        if let Some(shape) = shape_param(accelerator, high_mem) {
            params.push(("shape", shape));
        }
        let url = self.url("/tun/m/assign", &params)?;
        let post_deadline = deadline.checked_sub(RECONCILE_RESERVE).ok_or_else(|| assignment_timeout(accelerator))?;
        if post_deadline <= Instant::now() {
            return Err(assignment_timeout(accelerator));
        }
        let remaining = || post_deadline.saturating_duration_since(Instant::now());
        let get = |until| self.read_assignment(&url, until);
        // The first read is idempotent: one retry after a dropped connection or a 502-504.
        let mut reply = match get(post_deadline.min(Instant::now() + QUICK)).await {
            Err(failure) if retryable(&failure) && remaining() > self.backoff => {
                tokio::time::sleep(self.backoff).await;
                running()?;
                get(post_deadline.min(Instant::now() + QUICK)).await
            }
            first => first,
        }
        .map_err(|f| assign_error(f, accelerator))?;
        if is_assignment(&reply) {
            return Ok(reply);
        }
        if remaining() < MIN_POST_BUDGET {
            return Err(assignment_timeout(accelerator));
        }
        for attempt in 0..=ASSIGN_RETRIES {
            let xsrf = reply["token"].as_str().filter(|t| !t.is_empty()).ok_or("Google Colab did not return an assignment token.")?;
            let post_until = post_deadline.min(Instant::now() + ASSIGN_TIMEOUT);
            let earlier_post_pending = guard.pending.is_some();
            let failure = match self.call_until(
                reqwest::Method::POST,
                url.clone(),
                &[("X-Goog-Colab-Token", xsrf)],
                post_until,
                || {
                    running()?;
                    guard.pending = Some(PendingAssignment::Notebook(url.clone()));
                    Ok(())
                },
            ).await {
                Ok(assigned) if is_assignment(&assigned) => return Ok(assigned),
                Ok(_) => Failure {
                    status: Some(200),
                    ..Failure::from("Google Colab did not report the new runtime.".to_string())
                },
                Err(failure) => failure,
            };
            let can_retry = retryable(&failure);
            let unusable_success = matches!(failure.status, Some(200..300))
                && !failure.tls && !failure.timed_out && !failure.transport;
            // A later rejection cannot rule out a commit from an earlier POST. Keep
            // the notebook for bounded cleanup if any submission may have committed.
            if !earlier_post_pending && !assignment_may_have_committed(&failure) {
                guard.pending = None;
            }
            if !can_retry && !unusable_success {
                return Err(assign_error(failure, accelerator));
            }
            let terminal = || !can_retry || attempt == ASSIGN_RETRIES || remaining() < MIN_POST_BUDGET;
            if can_retry && attempt < ASSIGN_RETRIES {
                tokio::time::sleep((self.backoff * 2u32.pow(attempt)).min(remaining())).await;
            }

            reply = match self.reconcile_assignment_until(&url, deadline, terminal).await {
                Ok(assigned) if is_assignment(&assigned) => return Ok(assigned),
                Ok(reply) if !terminal() => reply,
                Err(err) if err.tls || err.terminal_auth() => return Err(assign_error(err, accelerator)),
                _ => return Err(assign_error(failure, accelerator)),
            };
        }
        unreachable!("the final POST either succeeded or was reconciled")
    }

    async fn reconcile_assignment_until(
        &self,
        url: &Url,
        deadline: tokio::time::Instant,
        terminal: impl Fn() -> bool,
    ) -> std::result::Result<Value, Failure> {
        use tokio::time::Instant;

        let get = |until| self.read_assignment(url, until);
        let first = get(deadline.min(Instant::now() + RECONCILE_RESERVE / 2)).await;
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return first;
        }
        match &first {
            Err(failure) if retryable(failure) => {}
            Ok(reply) if !is_assignment(reply) && terminal() => {
                if left > Duration::from_millis(50) {
                    tokio::time::sleep(self.backoff.min(left / 2)).await;
                }
            }
            _ => return first,
        }
        get(deadline.min(Instant::now() + QUICK)).await
    }

    async fn read_assignment(&self, url: &Url, deadline: tokio::time::Instant) -> std::result::Result<Value, Failure> {
        self.call_until(reqwest::Method::GET, url.clone(), &[], deadline, || Ok(())).await
    }

    async fn abandoned_assignment(&self, url: &Url) -> Option<String> {
        use tokio::time::Instant;

        let deadline = Instant::now() + RECONCILE_RESERVE;
        let delay = self.backoff.max(Duration::from_millis(100));
        while Instant::now() < deadline {
            // A token-only reply can precede a late commit. Use the original notebook
            // URL throughout and only stop a runtime identified by that URL's reply.
            match self.read_assignment(url, deadline.min(Instant::now() + RECONCILE_RESERVE / 2)).await {
                Ok(reply) => {
                    if let Some(endpoint) = assignment_endpoint(&reply) {
                        return Some(endpoint);
                    }
                }
                Err(failure) if retryable(&failure) => {}
                Err(_) => return None,
            }
            tokio::time::sleep_until(deadline.min(Instant::now() + delay)).await;
        }
        None
    }

    /// Release a runtime (Colab has no stop; it ends and its files go with it).
    pub fn unassign(&self, native: &str) -> Result<()> {
        self.unassign_until(native, std::time::Instant::now() + QUICK * 2, || Ok(()))
    }

    pub(crate) fn unassign_until(&self, native: &str, deadline: std::time::Instant, running: impl Fn() -> Result<()>) -> Result<()> {
        valid(native)?;
        block(self.release_until(native, deadline.into(), running))?;
        self.forget_released(native)
    }

    async fn release_abandoned(&self, native: &str) -> bool {
        use tokio::time::Instant;

        if valid(native).is_err() {
            return false;
        }
        let Ok(url) = self.url(&format!("/tun/m/unassign/{native}"), &[]) else {
            return false;
        };
        // Two submissions, each with a fresh token, followed by reconciliation.
        // Allow two reads per phase and leave a request window for each POST.
        let deadline = Instant::now() + QUICK;
        let next_deadline = || deadline.min(Instant::now() + QUICK / 8);
        for posts in 0..=2 {
            let mut read = self.call_until(reqwest::Method::GET, url.clone(), &[], next_deadline(), || Ok(())).await;
            if read.as_ref().is_err_and(|failure| {
                !failure.tls && (retryable(failure) || matches!(failure.status, Some(408 | 500..600)))
            }) {
                read = self.call_until(reqwest::Method::GET, url.clone(), &[], next_deadline(), || Ok(())).await;
            }
            let reply = match read {
                Ok(reply) if posts < 2 => reply,
                Err(Failure { service: Some(SERVICE), status: Some(404), tls: false, .. }) => return true,
                _ => return false,
            };
            let Some(xsrf) = reply["token"].as_str().filter(|token| !token.is_empty()) else {
                return false;
            };
            match self.call_until(reqwest::Method::POST, url.clone(), &[("X-Goog-Colab-Token", xsrf)], next_deadline(), || Ok(())).await {
                Ok(_) => return true,
                Err(failure) if !failure.tls && !failure.terminal_auth()
                    && (assignment_may_have_committed(&failure) || failure.status == Some(404)) => {}
                Err(_) => return false,
            }
        }
        false
    }

    async fn release_until(&self, native: &str, deadline: tokio::time::Instant, running: impl Fn() -> Result<()>) -> Result<()> {
        use tokio::time::Instant;
        let url = self.url(&format!("/tun/m/unassign/{native}"), &[])?;
        let read = || self.call_until(reqwest::Method::GET, url.clone(), &[], deadline.min(Instant::now() + QUICK), &running);
        // The first read is idempotent: one retry after a dropped connection or a 502-504.
        let first = match read().await {
            Err(failure) if retryable(&failure) && deadline.saturating_duration_since(Instant::now()) > self.backoff => {
                tokio::time::sleep(self.backoff).await;
                read().await
            }
            first => first,
        };
        let reply = match first {
            Err(Failure { service: Some(SERVICE), status: Some(404), tls: false, .. }) => return Ok(()),
            Err(failure) => return Err(failure.message),
            Ok(reply) => reply,
        };
        let xsrf = reply["token"].as_str().unwrap_or_default();
        match self.call_until(reqwest::Method::POST, url.clone(), &[("X-Goog-Colab-Token", xsrf)], deadline.min(Instant::now() + QUICK), &running).await {
            Ok(_) => Ok(()),
            // An unanswered POST may still have released it: a 404 on a fresh read says it did.
            Err(failure) if !failure.tls && !failure.terminal_auth()
                && (assignment_may_have_committed(&failure) || failure.status == Some(404)) => match read().await {
                Err(Failure { service: Some(SERVICE), status: Some(404), tls: false, .. }) => Ok(()),
                _ => Err(failure.message),
            },
            Err(failure) => Err(failure.message),
        }
    }

    pub fn keep_alive_now(&self, native: &str) -> Result<()> {
        valid(native)?;
        let url = self.url(&format!("/tun/m/{native}/keep-alive/"), &[])?;
        match block(self.call(reqwest::Method::GET, url, &[("X-Colab-Tunnel", "Google")], Duration::from_secs(15))) {
            Ok(_) | Err(Failure { timed_out: true, .. }) => Ok(()),
            Err(failure) => Err(failure.message),
        }
    }

    /// Compute units left and spent per hour, when Colab reports them.
    pub fn usage(&self) -> Result<Option<(f64, f64)>> {
        let reply = block(self.call(reqwest::Method::GET, self.url("/tun/m/ccu-info", &[])?, &[], QUICK))?;
        Ok(reply["currentBalance"].as_f64().map(|balance| (balance, reply["consumptionRateHourly"].as_f64().unwrap_or_default())))
    }

    /// The runtime with a proxy token good for at least 5 more minutes.
    #[cfg(test)]
    pub(crate) fn runtime(&self, native: &str) -> Result<SessionRecord> {
        self.runtime_with(native, || self.records())
    }

    fn runtime_with(&self, native: &str, records: impl FnOnce() -> Result<Records>) -> Result<SessionRecord> {
        valid(native)?;
        match store::load(&self.sessions).get(native) {
            Some(record) if !record.token.is_empty() && !record.url.is_empty() && record.token_expires_at - now() > REFRESH_MARGIN => Ok(record.clone()),
            _ => records()?.remove(native).ok_or_else(|| GONE.into()),
        }
    }

    fn records_until(&self, deadline: tokio::time::Instant) -> Result<Records> {
        block(async {
            tokio::time::timeout_at(deadline, self.records_async()).await
                .map_err(|_| super::colab_tools::DEADLINE_ERROR.to_string())?
        })
    }

    pub(super) fn runtime_until(
        &self, native: &str, deadline: tokio::time::Instant, running: &impl Fn() -> Result<()>,
    ) -> Result<SessionRecord> {
        running()?;
        let record = self.runtime_with(native, || block(async {
            tokio::select! {
                biased;
                error = tunnel::wait_for_stop(running) => Err(error),
                result = tokio::time::timeout_at(deadline, self.records_async()) => {
                    result.map_err(|_| super::colab_tools::DEADLINE_ERROR.to_string())?
                }
            }
        }))?;
        running()?;
        if tokio::time::Instant::now() >= deadline {
            return Err(super::colab_tools::DEADLINE_ERROR.into());
        }
        Ok(record)
    }

    /// Run `command` with `sh -c` over the runtime's SSH WebSocket, feeding `stdin`. A
    /// failed connection checks whether the runtime still exists, so a runtime that ended
    /// reads as gone rather than as a network error worth retrying.
    pub fn shell(&self, native: &str, command: &str, stdin: Option<&[u8]>, timeout: Duration) -> Result<tunnel::Outcome> {
        let deadline = std::time::Instant::now() + timeout + SHELL_SETUP;
        self.shell_guarded_until(native, command, stdin, timeout, deadline, &|| Ok(()))
    }

    pub(crate) fn shell_guarded_until(
        &self, native: &str, command: &str, stdin: Option<&[u8]>, timeout: Duration,
        deadline: std::time::Instant,
        running: &impl Fn() -> Result<()>,
    ) -> Result<tunnel::Outcome> {
        let running = || {
            running()?;
            if std::time::Instant::now() >= deadline {
                return Err(super::colab_tools::DEADLINE_ERROR.into());
            }
            Ok(())
        };
        let records = || {
            running()?;
            let records = self.records_until(deadline.into())?;
            running()?;
            Ok(records)
        };
        running()?;
        let record = self.runtime_with(native, records)?;
        running()?;
        let result = match tunnel::run_guarded(&record, command, stdin, timeout, deadline, &running) {
            Err(tunnel::Error::Unauthorized) => {
                let record = records()?.remove(native).ok_or_else(|| GONE.to_string())?;
                tunnel::run_guarded(&record, command, stdin, timeout, deadline, &running)
            }
            other => other,
        };
        result.map_err(|error| match error {
            tunnel::Error::SubmissionBlocked(message) | tunnel::Error::MayHaveRun(message) => message,
            tls @ tunnel::Error::Tls => String::from(tls),
            _ if records().is_ok_and(|records| !records.contains_key(native)) => GONE.into(),
            other => String::from(other),
        })
    }

    /// `Sandbox::exec`, bounded by `deadline` and stopped when `running` fails.
    pub(crate) fn exec_until(
        &self, native: &str, command: &str, timeout: Duration, deadline: std::time::Instant, running: &impl Fn() -> Result<()>,
    ) -> Result<(Option<i32>, String)> {
        let outcome = self.shell_guarded_until(native, command, None, timeout, deadline, running).map_err(tag_gone)?;
        let mut text = outcome.stdout;
        if outcome.code != Some(0) {
            text.push_str(&outcome.stderr);
        }
        if outcome.timed_out {
            text.push_str(&timed_out_note(timeout));
        }
        Ok((outcome.code, text))
    }

    pub fn restart_kernel(&self, native: &str) -> Result<()> {
        self.restart_kernel_until(native, tokio::time::Instant::now() + Duration::from_secs(120), || Ok(()))
    }
    pub(crate) fn restart_kernel_until(
        &self, native: &str, deadline: tokio::time::Instant, running: impl Fn() -> Result<()>,
    ) -> Result<()> {
        let running = || {
            running()?;
            if tokio::time::Instant::now() >= deadline {
                return Err(super::colab_tools::DEADLINE_ERROR.into());
            }
            Ok(())
        };
        running()?;
        let record = self.runtime_until(native, deadline, &running)?;
        block(async {
            let lock = kernel_lock(&record.endpoint);
            let _turn = kernel_setup_turn(&lock, deadline, &running).await?;
            running()?;
            let kernel = store::load(&self.sessions).remove(native).and_then(|saved| saved.kernel_id)
                .ok_or("No Colab kernel to restart. Run Python to start a kernel.")?;
            jupyter::restart_guarded(&record, &kernel, deadline, &running).await
        })
    }

    /// The runtime's kernel, made at most once at a time per runtime: the kernel ID is read
    /// again under the runtime's lock, so two first calls share one new kernel.
    pub(super) fn kernel_guarded(&self, record: &SessionRecord, deadline: tokio::time::Instant, running: &impl Fn() -> Result<()>) -> Result<String> {
        block(self.kernel_async(record, deadline, running))
    }

    async fn kernel_async(&self, record: &SessionRecord, deadline: tokio::time::Instant, running: &impl Fn() -> Result<()>) -> Result<String> {
        running()?;
        let lock = kernel_lock(&record.endpoint);
        let mut pending = kernel_setup_turn(&lock, deadline, running).await?;
        running()?;
        let saved = store::load(&self.sessions).get(&record.endpoint).and_then(|saved| saved.kernel_id.clone());
        let current = SessionRecord { kernel_id: saved.or_else(|| record.kernel_id.clone()), ..record.clone() };
        if let Some(kernel) = jupyter::probe_kernel_guarded(&current, deadline, running).await? {
            return Ok(kernel);
        }
        // An earlier POST with no usable reply may have made a kernel: adopt the one kernel
        // that is new since then. When several are new the record is dropped, so the next call
        // makes a fresh kernel instead of failing again; a failed listing (stop, deadline, a
        // 502) keeps it for the next call to reconcile.
        let adopted = match pending.as_deref() {
            Some(before) => {
                let now = jupyter::kernel_ids_guarded(&current, deadline, running).await?;
                jupyter::new_kernel(before, &now)
            }
            None => Ok(None),
        };
        let kernel = match adopted {
            Ok(Some(kernel)) => kernel,
            Ok(None) => {
                *pending = None;
                let before = jupyter::kernel_ids_guarded(&current, deadline, running).await?;
                // Recorded before the POST: a call dropped mid-request leaves it for the next.
                *pending = Some(before);
                let mut submitted = false;
                let created = jupyter::create_kernel_guarded(&current, deadline, running, &mut submitted).await;
                if !submitted {
                    *pending = None;
                }
                created?
            }
            Err(error) => {
                *pending = None;
                return Err(error);
            }
        };
        if current.kernel_id.as_deref() != Some(kernel.as_str()) {
            let (endpoint, id) = (record.endpoint.clone(), kernel.clone());
            store::update(&self.sessions, move |known| {
                let next = known
                    .into_iter()
                    .map(|(key, item)| {
                        let item = if key == endpoint { SessionRecord { kernel_id: Some(id.clone()), ..item } } else { item };
                        (key, item)
                    })
                    .collect();
                (next, ())
            })?;
        }
        *pending = None;
        Ok(kernel)
    }
}

/// The runtime's kernel IDs from before a submitted POST whose kernel ID has yet to be saved.
type PendingKernel = Option<Vec<String>>;

/// One lock per runtime for making its kernel, process-wide, holding the [`PendingKernel`].
fn kernel_lock(endpoint: &str) -> Arc<tokio::sync::Mutex<PendingKernel>> {
    type KernelLocks = HashMap<String, Arc<tokio::sync::Mutex<PendingKernel>>>;
    static LOCKS: OnceLock<Mutex<KernelLocks>> = OnceLock::new();
    let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    locks.entry(endpoint.to_string()).or_default().clone()
}

async fn kernel_setup_turn<'a>(
    lock: &'a tokio::sync::Mutex<PendingKernel>, deadline: tokio::time::Instant, running: &impl Fn() -> Result<()>,
) -> Result<tokio::sync::MutexGuard<'a, PendingKernel>> {
    tokio::select! {
        biased;
        error = tunnel::wait_for_stop(running) => Err(error),
        turn = tokio::time::timeout_at(deadline, lock.lock()) => {
            turn.map_err(|_| super::colab_tools::DEADLINE_ERROR.to_string())
        }
    }
}

/// Room past a shell command's own time for the runtime's turn, the connection and its stop.
const SHELL_SETUP: Duration = Duration::from_secs(60);

/// Said after the output of a command the runtime stopped at its timeout.
pub(crate) fn timed_out_note(timeout: Duration) -> String {
    format!("\n[Timed out after {} s; the command was stopped on the Colab runtime.]", timeout.as_secs().max(1))
}

/// `error` marked with [`MACHINE_GONE`] when it says the runtime no longer exists.
pub(crate) fn tag_gone(error: String) -> String {
    if error == GONE {
        format!("{MACHINE_GONE}{error}")
    } else {
        error
    }
}

fn valid(native: &str) -> Result<()> {
    super::valid_native(native).then_some(()).ok_or_else(|| "Unknown Colab runtime.".into())
}
fn is_assignment(reply: &Value) -> bool {
    reply["endpoint"].is_string() && reply["runtimeProxyInfo"].is_object()
}
fn assignment_endpoint(reply: &Value) -> Option<String> {
    reply["endpoint"].as_str().filter(|endpoint| super::valid_native(endpoint)).map(str::to_string)
}
fn assignment_may_have_committed(failure: &Failure) -> bool {
    failure.tls || match failure.status {
        None => failure.timed_out || failure.transport,
        Some(200..300 | 408 | 500..600) => true,
        Some(_) => false,
    }
}
fn retryable(failure: &Failure) -> bool {
    if failure.tls || failure.terminal_auth() {
        return false;
    }
    match failure.status {
        None => failure.timed_out || failure.transport,
        Some(200..300) => failure.timed_out || failure.transport,
        Some(502..=504) => true,
        Some(_) => false,
    }
}
fn assign_error(failure: Failure, accelerator: &str) -> String {
    if failure.tls || failure.terminal_auth() || failure.service != Some(SERVICE) {
        return failure.message;
    }
    match failure.status {
        Some(412) => "Google Colab refused the runtime: too many active Colab sessions, or a usage or capacity limit. Stop a runtime, wait and retry, or pick other hardware.".into(),
        Some(400) if accelerator != "NONE" => format!("Google Colab has no quota or entitlement for accelerator {accelerator} on this account. Pick another (for example T4) or use a CPU runtime."),
        None | Some(200..300) if failure.timed_out => assignment_timeout(accelerator),
        _ => failure.message,
    }
}

fn assignment_timeout(accelerator: &str) -> String {
    if accelerator == "NONE" {
        return format!("{SERVICE} did not answer in time.");
    }
    let hardware = hardware_label(accelerator);
    format!("{SERVICE} did not assign the requested {hardware} runtime in time. Capacity may be limited; try again or choose another accelerator.")
}

impl Sandbox for Colab {
    fn info(&self) -> Info {
        Info { persistent: false, max_unattended_minutes: UNATTENDED_MINUTES }
    }
    fn list(&self) -> Result<Vec<Machine>> {
        self.machines()
    }
    fn create(&self, name: &str) -> Result<Machine> {
        let (accelerator, high_mem) = default_hardware();
        self.create_with(name, &accelerator, high_mem)
    }
    fn power(&self, native: &str, action: &str) -> Result<()> {
        match action {
            "stop" | "delete" => self.unassign(native),
            "start" => Err(NO_RESTART.into()),
            _ => Err("Unknown action for a Colab runtime.".into()),
        }
    }
    fn exec(&self, native: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        let deadline = std::time::Instant::now() + timeout + SHELL_SETUP;
        self.exec_until(native, command, timeout, deadline, &|| Ok(()))
    }
    /// Only a keep-alive for Colab's full idle window is sent (see `UNATTENDED_MINUTES`).
    fn keep_alive(&self, native: &str, minutes: u32) -> Result<()> {
        if minutes < UNATTENDED_MINUTES {
            return Ok(());
        }
        self.keep_alive_now(native)
    }
    /// One SSH connection with the bytes on stdin, so git bundles go up in one piece.
    fn upload(&self, native: &str, path: &str, bytes: &[u8], private: bool) -> Result<()> {
        let quoted = super::shell_quote(path);
        let command = format!("mkdir -p \"$(dirname {quoted})\" && umask {} && cat > {quoted}", if private { "077" } else { "022" });
        let outcome = self.shell(native, &command, Some(bytes), Duration::from_secs(600)).map_err(tag_gone)?;
        checked((outcome.code, format!("{}{}", outcome.stdout, outcome.stderr)))
    }
}

pub fn sandbox() -> Result<Box<dyn Sandbox>> {
    Ok(Box::new(Colab::connected()?))
}

#[cfg(test)]
mod tests;
