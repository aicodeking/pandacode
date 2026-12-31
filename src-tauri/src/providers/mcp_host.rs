//! Short-lived, authenticated loopback MCP for team and opt-in browser tools.
//! No credentials or server definitions are written into the user's configuration.
use super::*;
use crate::memory_release::governor::{MemoryClass, MemoryGovernor, MemoryLease, GOVERNOR};
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, SemaphorePermit},
    task::JoinHandle,
};

const HEADER_LIMIT: usize = 8192;
// Raw input plus a copy of the request line and lowercase names (values
// borrow the input). Pre-size the table once. 192 bytes covers a String
// and &str per bucket, load factor, power-of-two rounding and control bytes.
// The fixed slack also covers the minimum table size for tiny requests.
const fn header_budget(fields: usize) -> usize {
    2 * HEADER_LIMIT + 512 + 192 * fields
}
const HEADER_RESERVE: usize = header_budget(64);
// Shared by every run, including warm spares. Reserve 4 MiB independently of
// the governor: cancellation must work even under global memory pressure.
const REGULAR_BYTES: usize = 60 * 1024 * 1024;
const CONTROL_LIMIT: usize = 64 * 1024;
const CONTROL_SLOTS: usize = 8;
const CONTROL_PROBES: usize = 32;
const PROBE_TIMEOUT: Duration = Duration::from_millis(250);
// Each probe covers the entire parser for up to 64 fields even under pressure.
const CONTROL_BYTES: usize = (4 * 1024 * 1024 - CONTROL_PROBES * HEADER_RESERVE) / CONTROL_SLOTS;
static INGRESS: Ingress = Ingress::new(&GOVERNOR);
// Bounds concurrent 503 write+drain tasks so a flood can neither stall the
// accept loop nor queue unbounded rejection work. Beyond this, drop the socket.
static REJECTIONS: Semaphore = Semaphore::const_new(16);

struct Ingress<'a> {
    governor: &'a MemoryGovernor,
    connections: Semaphore,
    bytes: Semaphore,
    probes: Semaphore,
    control: Semaphore,
}

impl<'a> Ingress<'a> {
    const fn new(governor: &'a MemoryGovernor) -> Self {
        Self {
            governor,
            connections: Semaphore::const_new(4 * host_tools::MAX_CALLS),
            bytes: Semaphore::const_new(REGULAR_BYTES),
            probes: Semaphore::const_new(CONTROL_PROBES),
            control: Semaphore::const_new(CONTROL_SLOTS),
        }
    }

    fn connect(&self) -> Option<Connection<'_>> {
        if let Ok(slot) = self.connections.try_acquire() {
            if let Ok(bytes) = self.bytes.try_acquire_many(HEADER_RESERVE as u32) {
                if let Some(lease) = self.governor.try_acquire(MemoryClass::McpIngress, HEADER_RESERVE) {
                    return Some(Connection { pool: self, slot, regular: Some((bytes, lease)) });
                }
            }
        }
        Some(Connection { pool: self, slot: self.probes.try_acquire().ok()?, regular: None })
    }
}

struct Connection<'a> {
    pool: &'a Ingress<'a>,
    slot: SemaphorePermit<'a>,
    // None starts as a header-only probe. After authentication a control
    // permit replaces the probe, bounding body reads and dispatch separately.
    regular: Option<(SemaphorePermit<'a>, MemoryLease<'a>)>,
}

impl Connection<'_> {
    fn resize_regular(&mut self, total: usize) -> bool {
        if let Some((bytes, lease)) = &mut self.regular {
            let current = bytes.num_permits();
            if total <= current {
                drop(bytes.split(current - total));
                lease.shrink(total);
                return true;
            }
            if total <= REGULAR_BYTES {
                if let Ok(extra) = self.pool.bytes.try_acquire_many((total - current) as u32) {
                    if lease.resize(total) {
                        bytes.merge(extra);
                        return true;
                    }
                }
            }
        }
        false
    }

    // Called only after the complete headers have passed authentication.
    fn admit_body(&mut self, length: usize) -> Result<(), u16> {
        if self.regular.is_none() {
            if length > CONTROL_LIMIT {
                return Err(503);
            }
            self.slot = self.pool.control.try_acquire().map_err(|_| 503u16)?;
            return Ok(());
        }
        self.reserve(length, length)
    }

    fn reserve(&mut self, wire: usize, total: usize) -> Result<(), u16> {
        if self.resize_regular(total) {
            return Ok(());
        }
        // A header might have fit but the body or decoded charge might not.
        if wire > CONTROL_LIMIT || total > CONTROL_BYTES {
            return Err(503);
        }
        if self.regular.is_some() {
            self.slot = self.pool.control.try_acquire().map_err(|_| 503u16)?;
            self.regular = None;
        }
        Ok(())
    }

    fn admit_decode(&mut self, body: &[u8]) -> Result<usize, u16> {
        let decoded = decoded_budget(body);
        self.reserve(body.len(), body.len().saturating_add(decoded))?;
        Ok(decoded)
    }

    async fn respond(&mut self, context: &Context, body: Vec<u8>, ingress: tokio::time::Instant, caller: Option<&Caller>) -> HttpResponse {
        let Ok(decoded) = self.admit_decode(&body) else {
            return HttpResponse::empty(503);
        };
        let request = serde_json::from_slice::<Value>(&body);
        let wire = body.len();
        drop(body);
        let Ok(request) = request else {
            return HttpResponse::error(Value::Null, -32700, "Invalid JSON");
        };
        // A control slot must never enter a handler, approval or slot wait.
        if self.regular.is_none() && !(request["jsonrpc"] == "2.0"
            && request.get("id").is_none()
            && request["method"] == "notifications/cancelled"
            && valid_request_id(&request["params"]["requestId"]))
        {
            return HttpResponse::empty(503);
        }
        // Shrinking after dropping the wire cannot fail.
        self.reserve(wire, decoded).expect("shrinking an admitted request");
        let mut total = decoded;
        context.dispatch(request, ingress, caller, |text| {
            // Keep every embedded value charged through dispatch. A tool call
            // can never fall back to cancellation capacity after classification.
            total = total.saturating_add(decoded_budget(text.as_bytes()));
            self.resize_regular(total)
        }).await
    }
}

// In addition to the wire, allow one copy for owned strings and two for
// serde_json's doubling escape scratch, plus structural overhead for dense
// arrays/maps. Count punctuation only outside strings so
// embedded source code isn't mistaken for millions of JSON nodes. Reapply
// this estimate to each unescaped JSON string immediately before parsing it.
fn decoded_budget(body: &[u8]) -> usize {
    let mut bytes = body.len().saturating_mul(3);
    let mut string = false;
    let mut escaped = false;
    for &b in body {
        match b {
            _ if escaped => escaped = false,
            b'\\' if string => escaped = true,
            b'"' => string = !string,
            b'{' if !string => bytes = bytes.saturating_add(1024),
            b'[' | b',' | b':' if !string => bytes = bytes.saturating_add(128),
            _ => {}
        }
    }
    bytes
}

fn valid_request_id(id: &Value) -> bool {
    matches!(id, Value::String(s) if !s.is_empty() && s.len() <= 256) || id.is_i64() || id.is_u64()
}
const RESULT_LIMIT: usize = 128 * 1024;
pub(super) const SERVER_NAME: &str = "pandacode_architect";
/// Folder (in the app's private data) for per-run `--mcp-config` files, and the file's name.
const CONFIG_DIR: &str = "mcp-config";
const CONFIG_FILE: &str = "mcp.json";
const PEER_REFUSED: &str = "PandaCode could not confirm this computer call came from this task's agent, so it was refused.";
/// What Codex's per-server tool timeout allows beyond a tool's own: its approval wait.
const CODEX_APPROVAL_ROOM: Duration = Duration::from_secs(300);
/// Versions this loopback server speaks. `2026-07-28` is the revision ZCode
/// probes for; the older two are what the other harnesses negotiate.
const MCP_VERSIONS: &[&str] = &["2026-07-28", "2025-06-18", "2025-03-26"];
/// Claude Code keeps MCP tools behind ToolSearch, so a deferred title tool costs one more
/// request (resending the whole context) on nearly every titled turn. Its small schema is
/// always loaded instead (`anthropic/alwaysLoad`; other clients ignore `_meta`).
const ALWAYS_LOADED: &[&str] = &[crate::session_titles::TOOL];

/// One `tools/list` entry: name, description and input schema from the run's catalog, and
/// the always-load hint for the tools in [`ALWAYS_LOADED`].
fn listed_tool(spec: &Value) -> Value {
    let (name, description, schema) = (&spec["name"], &spec["description"], &spec["inputSchema"]);
    if name.as_str().is_some_and(|name| ALWAYS_LOADED.contains(&name)) {
        json!({"name":name,"description":description,"inputSchema":schema,"_meta":{"anthropic/alwaysLoad":true}})
    } else {
        json!({"name":name,"description":description,"inputSchema":schema})
    }
}

/// Providers that load third-party/project MCP configs dynamically get an
/// unguessable server name, stable for one task within one app launch, so a user/project MCP server named `pandacode_architect`
/// cannot spoof host-tool pass-through. Providers that hardcode `pandacode_architect`
/// or strip colliding keys in isolated settings (`claude`, `glm`, `mimo`, `alibaba`,
/// `codex`, `cline`) keep `SERVER_NAME`.
pub(super) fn uses_ephemeral_server_name(provider: &str) -> bool {
    matches!(
        provider,
        "opencode"
            | "kilo"
            | "cursor"
            | "grok"
            | "github-copilot"
            | "hermes"
            | "antigravity"
            | "commandcode"
            | "devin"
            | "kimi"
            | "zcode"
            | "muse"
            | "deepseek"
    )
}

/// A key drawn once per app launch from the OS CSPRNG. It never leaves this process.
fn server_name_key() -> &'static [u8; 32] {
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        key
    })
}

/// The hex suffix of an ephemeral server name: HMAC-SHA256 of `(provider, session_id)` under
/// `key`. A task's turns reuse one name within an app launch, so the harness's tool
/// declarations (and the prompt cache behind them) stay byte-identical between turns; other
/// tasks, other providers and the next launch get different, still unguessable names.
fn server_name_suffix(key: &[u8; 32], provider: &str, session_id: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    // Length-prefixed so no (provider, session) pair can collide with another.
    for part in [provider, session_id] {
        mac.update(&(part.len() as u64).to_be_bytes());
        mac.update(part.as_bytes());
    }
    mac.finalize().into_bytes().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn server_name_for(provider: &str, session_id: &str) -> String {
    server_name_with(server_name_key(), provider, session_id)
}

fn server_name_with(key: &[u8; 32], provider: &str, session_id: &str) -> String {
    // A run without a task id has nothing to keep stable: it gets a fresh name.
    let suffix = if session_id.is_empty() {
        uuid::Uuid::new_v4().simple().to_string()
    } else {
        server_name_suffix(key, provider, session_id)
    };
    if provider == "antigravity" {
        // agy declares each tool as `mcp_<server>_<tool>` and drops any name over 64
        // characters, so this 22-character name leaves room for 37-character tool names.
        format!("pandacode_{}", &suffix[..12])
    } else if uses_ephemeral_server_name(provider) {
        format!("{SERVER_NAME}_{}", &suffix[..16])
    } else {
        SERVER_NAME.to_owned()
    }
}

pub(super) struct Server {
    server_name: String,
    authority: String,
    token: String,
    task: JoinHandle<()>,
    /// The turn this server serves. A warm agent's server starts with a placeholder and
    /// is rebound to the real turn when the agent is adopted (see `warm`).
    context: Arc<std::sync::RwLock<Arc<Context>>>,
    /// The agent process computer tools answer (with its descendants); 0 until spawned.
    root: Arc<std::sync::atomic::AtomicU32>,
    /// The 0600 `--mcp-config` file, removed with the server.
    config_file: Mutex<Option<AgentTemp>>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}
impl Server {
    #[cfg(test)]
    pub(super) async fn start_for_run(
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
    ) -> Result<Option<Self>, String> {
        Self::start_for_provider_portable("claude", host, session_id, sink, mode, false).await
    }

    pub(super) async fn start_for_provider(
        provider: &str,
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
    ) -> Result<Option<Self>, String> {
        Self::start_for_provider_portable(provider, host, session_id, sink, mode, false).await
    }

    /// `portable` serves harnesses a reduced wire schema: the one dialogs could not represent.
    pub(super) async fn start_for_provider_portable(
        provider: &str,
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
        portable: bool,
    ) -> Result<Option<Self>, String> {
        let required = host.tools.iter().any(|tool| !optional_transport_tool(tool["name"].as_str().unwrap_or_default()));
        match Self::start_with_approvals_named_portable(server_name_for(provider, &session_id), host, session_id, sink, mode, portable).await {
            Ok(server) => Ok(Some(server)),
            Err(_) if !required => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn server_name(&self) -> &str {
        &self.server_name
    }

    pub(super) fn required(&self) -> bool {
        self.current().host.tools.iter().any(|tool| !optional_transport_tool(tool["name"].as_str().unwrap_or_default()))
    }
    fn current(&self) -> Arc<Context> {
        current(&self.context)
    }
    /// Serve a new turn at the same address and token, which the agent already knows.
    pub(super) fn rebind(&self, host: ToolHost, session_id: String, sink: Sink, mode: &str) -> Result<(), String> {
        host_tools::HostTools::new(host.clone())?;
        let previous = self.current();
        let next = Arc::new(Context::new(previous.authority.clone(), previous.authorization.clone(), host, session_id, sink, mode, previous.portable));
        next.client_timeout_secs.store(previous.client_timeout_secs.load(Ordering::Relaxed), Ordering::Relaxed);
        *self.context.write().map_err(|_| "Agent tools are unavailable".to_string())? = next;
        Ok(())
    }
    #[cfg(test)]
    pub(super) async fn start(
        host: ToolHost,
        session_id: String,
        sink: Sink,
    ) -> Result<Self, String> {
        // Legacy fixtures intentionally exercise only the unprotected team catalog.
        // Production callers use start_with_approvals for protected callbacks.
        if !host.approval_tools.is_empty() {
            return Err("Protected app tools cannot use the architect MCP transport".into());
        }
        Self::start_with_approvals_portable(host, session_id, sink, "ask", false).await
    }
    pub(super) async fn start_with_approvals(
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
    ) -> Result<Self, String> {
        Self::start_with_approvals_named_portable(SERVER_NAME.to_owned(), host, session_id, sink, mode, false).await
    }
    #[cfg(test)]
    pub(super) async fn start_with_approvals_portable(
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
        portable: bool,
    ) -> Result<Self, String> {
        Self::start_with_approvals_named_portable(SERVER_NAME.to_owned(), host, session_id, sink, mode, portable).await
    }
    async fn start_with_approvals_named_portable(
        server_name: String,
        host: ToolHost,
        session_id: String,
        sink: Sink,
        mode: &str,
        portable: bool,
    ) -> Result<Self, String> {
        host_tools::HostTools::new(host.clone())?;
        if host.tools.iter().any(|tool| tool["type"] != "function") {
            return Err("Architect MCP tools must be individual functions".into());
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| "Could not open the local architect tools connection".to_string())?;
        let authority = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .to_string();
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let context = Arc::new(std::sync::RwLock::new(Arc::new(Context::new(authority.clone(), format!("Bearer {token}"), host, session_id, sink, mode, portable))));
        let server_context = context.clone();
        let root = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let server_root = root.clone();
        let server_port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    _ = clients.join_next(), if !clients.is_empty() => {},
                    result = listener.accept() => {
                        let Ok((mut stream, peer)) = result else {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        };
                        if !peer.ip().is_loopback() { continue; }
                        let Some(mut connection) = INGRESS.connect() else {
                            // Never block accept or queue unbounded rejection tasks.
                            if let Ok(permit) = REJECTIONS.try_acquire() {
                                clients.spawn(async move {
                                    let _permit = permit;
                                    let _ = tokio::time::timeout(Duration::from_millis(100), async {
                                        let _ = HttpResponse::empty(503).write(&mut stream).await;
                                        drain(&mut stream).await;
                                    }).await;
                                });
                            }
                            continue;
                        };
                        let context = current(&context);
                        let caller = Caller { port: peer.port(), server_port, root: root.load(std::sync::atomic::Ordering::SeqCst) };
                        let ingress = tokio::time::Instant::now();
                        clients.spawn(async move {
                            let mut line = Cow::default();
                            let response = match tokio::time::timeout(Duration::from_secs(5), read_request(&mut stream, &context, &mut line, &mut connection)).await {
                                // A client that gives up on a call (its own timeout) closes the
                                // connection: the call ends here too, so its pending approval
                                // expires and a late Approve runs nothing.
                                // Keep the charge through dispatch, including approval and slot waits.
                                Ok(Ok(body)) => tokio::select! {
                                    response = connection.respond(&context, body, ingress, Some(&caller)) => response,
                                    () = closed(&stream) => return,
                                },
                                Ok(Err(status)) => HttpResponse::empty(status),
                                Err(_) => HttpResponse::empty(408),
                            };
                            let rejected = response.status >= 400;
                            if rejected {
                                eprintln!("PandaCode MCP bridge: {} for {}", response.status, context.redact_line(&line));
                            }
                            // Release any owned diagnostic before returning the header charge.
                            drop(line);
                            drop(connection.regular.take());
                            let _ = tokio::time::timeout(Duration::from_secs(2), response.write(&mut stream)).await;
                            if rejected { drain(&mut stream).await; }
                        });
                    },
                }
            }
            // Dropping the JoinSet cancels pending callbacks as well as readers.
        });
        Ok(Self {
            server_name,
            authority,
            token,
            task,
            context: server_context,
            root: server_root,
            config_file: Mutex::new(None),
        })
    }
    /// The spawned agent's pid. None (no pid) leaves computer tools refused.
    pub(super) fn set_root(&self, pid: Option<u32>) {
        self.root.store(pid.unwrap_or(0), std::sync::atomic::Ordering::SeqCst);
    }
    /// A Claude `--mcp-config` (`claude_mcp_config`) in a 0600 file for `--mcp-config`: on the command line `ps` would show
    /// the token to every process of this user.
    pub(super) fn claude_config_path(&self, config: &Value) -> Result<PathBuf, String> {
        const FAILED: &str = "Could not write the PandaCode tools configuration to the app data folder. Check that the disk has free space and is writable, then try again.";
        #[cfg(not(test))]
        let root = crate::secret_store::dir().ok_or(FAILED)?.join(CONFIG_DIR);
        #[cfg(test)]
        let root = std::env::temp_dir().join("pandacode-test").join(CONFIG_DIR);
        static SWEPT: std::sync::Once = std::sync::Once::new();
        SWEPT.call_once(|| AgentTemp::sweep(&root));
        let folder = write_config(&root, config).ok_or(FAILED)?;
        let path = launch::external_path(&folder.0.join(CONFIG_FILE));
        *self.config_file.lock().map_err(|_| FAILED)? = Some(folder);
        Ok(path)
    }
    /// `alwaysLoad` keeps the team tools in the model's up-front list instead
    /// of deferred behind Claude's ToolSearch.
    pub(super) fn claude_config(&self) -> Value {
        json!({"mcpServers":{SERVER_NAME:{"type":"http","url":format!("http://{}/mcp",self.authority),"headers":{"Authorization":format!("Bearer {}",self.token)},"alwaysLoad":true}}})
    }
    pub(super) fn pi_config(&self) -> Value {
        json!({"url":format!("http://{}/mcp",self.authority),"authorization":format!("Bearer {}",self.token)})
    }
    pub(super) fn kimi_config(&self) -> Value {
        json!({"type":"http","name":self.server_name(),"url":format!("http://{}/mcp",self.authority),"headers":[{"name":"Authorization","value":format!("Bearer {}",self.token)}]})
    }
    pub(super) fn muse_config(&self) -> Value {
        json!({"type":"http","name":self.server_name(),"url":format!("http://{}/mcp",self.authority),"headers":[{"name":"Authorization","value":format!("Bearer {}",self.token)}]})
    }
    // Codex sets one tool_timeout_sec per server, not per tool: room for Codex's approval
    // wait plus the longest timeout a served tool's definition declares (360 s for tools
    // without their own); each call is bounded by its own timeout on the host side.
    pub(super) fn codex_config(&self) -> Value {
        let longest = self.current().host.tools.iter().map(crate::agent_tools::tool_timeout).max().unwrap_or(crate::agent_tools::DEFAULT_TOOL_TIMEOUT);
        let tool_timeout = (CODEX_APPROVAL_ROOM + longest).max(MCP_TOOL_TIMEOUT).as_secs();
        self.current().client_timeout_secs.store(tool_timeout, Ordering::Relaxed);
        json!({SERVER_NAME:{"url":format!("http://{}/mcp",self.authority),"http_headers":{"Authorization":format!("Bearer {}",self.token)},"enabled":true,"required":self.required(),"startup_timeout_sec":if self.required() {15} else {3},"tool_timeout_sec":tool_timeout}})
    }
    /// ZCode's `session/create` `mcpServers` entry. Session isolation keeps the
    /// per-run bridge out of the user's server registry, and `alwaysLoad` is
    /// what lifts the tools into the model's list — ZCode defers every
    /// MCP tool it does not always load behind its tool search.
    pub(super) fn zcode_config(&self) -> Value {
        json!({"type":"http","name":self.server_name(),"url":format!("http://{}/mcp",self.authority),
            "headers":[{"name":"Authorization","value":format!("Bearer {}",self.token)}],
            "isolation":"session","alwaysLoad":true})
    }
    pub(super) fn redact(&self, text: &str) -> String {
        text.replace(&self.token, "[redacted]")
    }
}

/// Name of Google's browser-notebook MCP server in every harness's server list.
pub(super) const COLAB_MCP: &str = "colab-mcp";
/// How long Codex waits for a stdio server to start: a first `uvx` run fetches and builds it.
const STDIO_STARTUP_SECS: u64 = 90;

/// An extra stdio MCP server one run launches beside `pandacode_architect`.
/// Only ever passed on the harness's command line or in a private temp file,
/// never written into the user's own configuration.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stdio {
    pub(super) name: String,
    pub(super) command: String,
    pub(super) args: Vec<String>,
}

impl Stdio {
    pub(super) fn new(name: &str, command: String, args: Vec<String>) -> Self {
        Self { name: name.into(), command, args }
    }
    fn claude_entry(&self) -> Value {
        json!({"command": self.command, "args": self.args})
    }
    fn codex_entry(&self) -> Value {
        json!({"command": self.command, "args": self.args, "enabled": true, "required": false,
            "startup_timeout_sec": STDIO_STARTUP_SECS, "tool_timeout_sec": 300})
    }
    /// ACP `McpServerStdio`: stdio is the baseline transport, so it needs no capability.
    fn acp_entry(&self) -> Value {
        json!({"name": self.name, "command": self.command, "args": self.args, "env": []})
    }
    /// ZCode's entry: the ACP one scoped to this session and loaded up front, like the bridge
    /// (`Server::zcode_config`), so its tools reach the model.
    pub(super) fn zcode_entry(&self) -> Value {
        zcode_scoped(self.acp_entry())
    }
    pub(super) fn cline_entry(&self) -> Value {
        json!({"command": self.command, "args": self.args, "disabled": false})
    }
}

/// Marks an `mcpServers` entry for ZCode: session isolation and always-load.
pub(super) fn zcode_scoped(mut entry: Value) -> Value {
    if entry.is_object() {
        entry["isolation"] = json!("session");
        entry["alwaysLoad"] = json!(true);
    }
    entry
}

/// This run's extra stdio servers: Colab's MCP when the user turned it on, for local runs
/// of the user's own tasks only. A cloud run's harness lives on another machine, and a
/// managed team worker keeps to the tools its lead gave it.
pub(super) fn stdio_servers(session_id: &str) -> Vec<Stdio> {
    if crate::cloud_agents::transport::is_cloud(session_id) || crate::providers::is_worker_run(session_id) {
        return Vec::new();
    }
    crate::cloud::colab::colab_mcp_command()
        .map(|(command, args)| Stdio::new(COLAB_MCP, command, args))
        .into_iter()
        .collect()
}

/// `--mcp-config` for Claude-family CLIs: the bridge's config with the stdio servers
/// added to `mcpServers`. Without extras the bridge's config is returned untouched.
pub(super) fn claude_mcp_config(bridge: Option<Value>, extra: &[Stdio]) -> Option<Value> {
    if extra.is_empty() {
        return bridge;
    }
    let mut config = bridge.filter(|config| config["mcpServers"].is_object()).unwrap_or_else(|| json!({"mcpServers":{}}));
    for server in extra {
        config["mcpServers"][&server.name] = server.claude_entry();
    }
    Some(config)
}

/// Codex `mcp_servers.<name>` overrides: the bridge's plus the stdio servers.
pub(super) fn codex_mcp_servers(bridge: Option<Value>, extra: &[Stdio]) -> Option<Value> {
    if extra.is_empty() {
        return bridge;
    }
    let mut servers = bridge.filter(Value::is_object).unwrap_or_else(|| json!({}));
    for server in extra {
        servers[&server.name] = server.codex_entry();
    }
    Some(servers)
}

/// ACP `mcpServers` entries that ride beside the bridge's HTTP entry.
pub(super) fn acp_mcp_servers(extra: &[Stdio]) -> Vec<Value> {
    extra.iter().map(Stdio::acp_entry).collect()
}

/// ZCode `mcpServers` entries that ride beside the bridge's (`Stdio::zcode_entry`).
pub(super) fn zcode_mcp_servers(extra: &[Stdio]) -> Vec<Value> {
    extra.iter().map(Stdio::zcode_entry).collect()
}

impl Server {
    /// Ends the server and forgets the agent's pid (every run end: `stop` or drop). Until
    /// then the pid can't be reused: the run reaps its agent (`child.wait()`) only after this.
    pub(super) fn stop(&self) {
        self.set_root(None);
        self.task.abort();
    }
    pub(super) fn approve(&self, id: &str, approved: bool) -> bool {
        let reply = self
            .current()
            .approvals
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(id));
        if let Some(reply) = reply {
            let _ = reply.send(approved);
            true
        } else {
            false
        }
    }
}

/// A private folder holding `config` as a file created 0600 (never readable in between).
fn write_config(root: &Path, config: &Value) -> Option<AgentTemp> {
    use std::io::Write;
    let folder = AgentTemp::create_in(root)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(folder.0.join(CONFIG_FILE)).ok()?;
    file.write_all(config.to_string().as_bytes()).ok()?;
    Some(folder)
}

/// Who sent a request: the client's port, this server's port and the run's agent pid.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy)]
struct Caller {
    port: u16,
    server_port: u16,
    root: u32,
}
impl Caller {
    /// Whether the client socket belongs to the run's agent or a descendant. The token alone
    /// isn't enough for computer tools: another task's agent could have read it.
    fn in_run(&self) -> bool {
        #[cfg(target_os = "macos")]
        return peer::in_tree(self.root, self.port, self.server_port);
        // Computer tools are macOS-only.
        #[cfg(not(target_os = "macos"))]
        true
    }
}

fn current(context: &std::sync::RwLock<Arc<Context>>) -> Arc<Context> {
    match context.read() {
        Ok(context) => context.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

const MCP_TOOL_TIMEOUT: Duration = Duration::from_secs(360);
/// Claude Code's HTTP MCP idle limit. Use this ceiling when the client does not
/// have a longer configured limit. Shorter client timeouts can cancel the request.
const DEFAULT_MCP_CLIENT_TIMEOUT: Duration = Duration::from_secs(300);
/// Leave room for the response when the tool uses most of the client's timeout.
const MCP_REPLY_RESERVE: Duration = Duration::from_secs(5);

/// How long a call waits for one of the running slots.
const SLOT_WAIT: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(30) };

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LiveAgentState {
    pub(super) stopped: bool,
    pub(super) plan_mode: bool,
    pub(super) user_plan_mode: bool,
    pub(super) team_worker: bool,
    pub(super) design_only_lead: bool,
    pub(super) sandboxed_design_worker: bool,
}

pub(super) fn live_agent_state_from(
    agent: &crate::RunningAgent,
    db: &crate::storage::Store,
    session_id: &str,
) -> LiveAgentState {
    let live_design_only = !agent.team_worker
        && crate::is_design_only_lead_fail_closed(db, session_id);
    let live_plan = db
        .session(session_id)
        .is_ok_and(|session| session.mode == "plan");
    let user_plan_mode = agent.user_plan_mode || (!agent.team_worker && live_plan);
    let design_only_lead = agent.design_only_lead || live_design_only;
    LiveAgentState {
        stopped: agent.stopped.load(std::sync::atomic::Ordering::SeqCst),
        plan_mode: agent.plan_mode || live_plan || design_only_lead,
        user_plan_mode,
        team_worker: agent.team_worker,
        design_only_lead,
        sandboxed_design_worker: agent.sandboxed_design_worker,
    }
}

pub(super) fn live_agent_state(session_id: &str) -> Option<LiveAgentState> {
    use tauri::Manager;
    let app = crate::cloud_agents::app()?;
    let state = app.state::<crate::AppState>();
    // Lock order: agents -> store (never store -> agents).
    let agents = crate::run_requests::lock_agents(&state.agents).ok()?;
    let Some(agent) = agents.get(session_id) else {
        return Some(LiveAgentState {
            stopped: true,
            ..LiveAgentState::default()
        });
    };
    let Ok(db) = state.store.lock() else {
        return Some(LiveAgentState {
            stopped: true,
            ..LiveAgentState::default()
        });
    };
    Some(live_agent_state_from(agent, &db, session_id))
}

/// Host tools that only read state or coordinate within the caller's own team
/// (never cross-thread scheduling, cross-bot messaging, shell/VM/simulator mutations,
/// or checkout writes). Read-only `pandacode_design_system` (`action: "read"`) is
/// additionally matched in [`is_plan_safe_host_call`].
pub(super) fn is_plan_safe_host_tool(tool: &str) -> bool {
    crate::architect::team_tool(tool)
        || matches!(
            tool,
            "pandacode_title"
                | "pandacode_list_projects"
                | "pandacode_list_tasks"
                | "pandacode_read_task"
                | "pandacode_search_tasks"
                | "pandacode_list_subagents"
                | "pandacode_list_queue"
                | "pandacode_list_local_servers"
                | "pandacode_list_moodboards"
                | "pandacode_read_moodboard"
                | "pandacode_read_moodboard_image"
                | "pandacode_code_search"
                | "pandacode_list_schedules"
                | "pandacode_colab_status"
                | "pandacode_vm_list"
                | "pandacode_vm_screenshot"
                | "pandacode_simulator_devices"
                | "pandacode_simulator_describe"
                | "pandacode_simulator_screenshot"
                | "pandacode_jev_read"
                | "pandacode_jev_wait"
                | "pandacode_jev_list"
                | "pandacode_jev_screenshot"
                | "pandacode_jev_assessments"
                | "pandacode_bot_recall"
                | "pandacode_bot_list_schedules"
                | "pandacode_machine_list"
                | "pandacode_machine_capabilities"
                | "pandacode_machine_wait"
                | "pandacode_machine_read"
                | "pandacode_design_list"
                | "pandacode_design_comments"
                | "pandacode_design_inspect"
                | "pandacode_design_screenshot"
        )
}

pub(super) fn is_plan_safe_host_call(tool: &str, args: &Value) -> bool {
    is_plan_safe_host_tool(tool)
        || (crate::worker_approvals::is_bare_design_tool_name(tool)
            && !crate::design::requires_approval(tool, args))
}

pub(super) fn live_agent_refusal(
    live: Option<LiveAgentState>,
    name: &str,
    args: &Value,
) -> Option<String> {
    let live = live?;
    if live.stopped {
        return Some("Agent has stopped.".into());
    }
    let is_design_tool = crate::worker_approvals::is_bare_design_tool_name(name);
    let design_write = crate::design::requires_approval(name, args);
    if live.user_plan_mode {
        return Some("This host action is unavailable in Plan mode".into());
    }
    if live.design_only_lead && !is_design_tool {
        return Some(
            "Design-only mode only permits pandacode_design_* tool calls; non-design actions cannot run."
                .into(),
        );
    }
    if live.sandboxed_design_worker && (!is_design_tool || !design_write) {
        return Some("This host action is unavailable in Plan mode".into());
    }
    if live.plan_mode && !live.design_only_lead && !live.sandboxed_design_worker {
        return Some("This host action is unavailable in Plan mode".into());
    }
    None
}

fn slot_wait(limit: Duration, normal_wait: Duration) -> Duration {
    normal_wait.min((MCP_TOOL_TIMEOUT - MCP_REPLY_RESERVE).saturating_sub(limit))
}

struct Context {
    client_timeout_secs: AtomicU64,
    authority: String,
    authorization: String,
    host: ToolHost,
    session_id: String,
    sink: Sink,
    calls: Semaphore,
    active: Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    mode: String,
    approvals: Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>,
    /// Serve `schema::portable_tools` in `tools/list`; the full catalog still validates calls.
    portable: bool,
    portable_noted: AtomicBool,
}

impl Context {
    fn new(authority: String, authorization: String, host: ToolHost, session_id: String, sink: Sink, mode: &str, portable: bool) -> Self {
        Self {
            authority,
            authorization,
            host,
            session_id,
            sink,
            calls: Semaphore::new(host_tools::MAX_CALLS),
            client_timeout_secs: AtomicU64::new(DEFAULT_MCP_CLIENT_TIMEOUT.as_secs()),
            active: Mutex::new(HashMap::new()),
            mode: mode.into(),
            approvals: Mutex::new(HashMap::new()),
            portable,
            portable_noted: AtomicBool::new(false),
        }
    }

    /// A request line fit for a log: the bearer token removed, control characters dropped, bounded.
    fn redact_line(&self, line: &str) -> String {
        let token = self.authorization.trim_start_matches("Bearer ");
        let mut line = if token.is_empty() { line.to_owned() } else { line.replace(token, "[redacted]") };
        // Query strings can carry credentials of other tools: keep only that one was there.
        if let Some(start) = line.find('?') {
            let end = line[start..].find(' ').map_or(line.len(), |at| start + at);
            line.replace_range(start..end, "?[query]");
        }
        let line: String = line.chars().filter(|c| !c.is_control()).take(160).collect();
        if line.is_empty() { "an unreadable request".into() } else { line }
    }
}

struct PendingApproval<'a> {
    context: &'a Context,
    id: String,
}
impl Drop for PendingApproval<'_> {
    fn drop(&mut self) {
        if let Ok(mut pending) = self.context.approvals.lock() {
            pending.remove(&self.id);
        }
        (self.context.sink)(AgentEvent {
            session_id: self.context.session_id.clone(),
            kind: "approval_cancelled".into(),
            text: String::new(),
            request_id: Some(self.id.clone()),
            data: None,
            tool: None,
        });
    }
}
struct ActiveRequest<'a> {
    active: &'a Mutex<HashMap<String, Arc<tokio::sync::Notify>>>,
    key: String,
}
impl Drop for ActiveRequest<'_> {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.key);
        }
    }
}
struct HttpResponse {
    status: u16,
    body: Vec<u8>,
}
impl HttpResponse {
    fn empty(status: u16) -> Self {
        Self {
            status,
            body: Vec::new(),
        }
    }
    fn json(body: Value) -> Self {
        Self {
            status: 200,
            body: serde_json::to_vec(&body).unwrap_or_default(),
        }
    }
    fn error(id: Value, code: i32, message: &str) -> Self {
        Self::json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
    }
    async fn write(self, stream: &mut TcpStream) -> std::io::Result<()> {
        let reason = match self.status {
            200 => "OK",
            202 => "Accepted",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            413 => "Payload Too Large",
            429 => "Too Many Requests",
            503 => "Service Unavailable",
            _ => "Error",
        };
        let header = format!("HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n", self.status, reason, self.body.len());
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(&self.body).await?;
        stream.shutdown().await
    }
}

/// Returns once the client closes the connection (or it fails). It only peeks, so bytes the
/// client sends during a call stay in the socket. EOF can't be seen past unread bytes, so a
/// client that sends some stops being watched and the call ends on its own limits.
async fn closed(stream: &TcpStream) {
    let mut byte = [0; 1];
    if matches!(stream.peek(&mut byte).await, Ok(1..)) {
        std::future::pending::<()>().await;
    }
}

/// How much of a rejected request's unread body is discarded before the socket closes. Closing
/// with unread bytes makes the OS (notably Windows) send RST, which can destroy the error reply
/// before the client reads it (#720).
const DRAIN_LIMIT: usize = 64 * 1024;

/// Reads and discards what the client still sends, up to `DRAIN_LIMIT` bytes or one second,
/// so the reply already written is followed by FIN rather than RST.
async fn drain(stream: &mut TcpStream) {
    let mut left = DRAIN_LIMIT;
    let mut chunk = [0; 4096];
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        while left > 0 {
            match stream.read(&mut chunk[..left.min(4096)]).await {
                Ok(0) | Err(_) => break,
                Ok(count) => left -= count,
            }
        }
    }).await;
}

/// `line` receives the request line once it is read, for the rejection diagnostic.
async fn read_request(
    stream: &mut TcpStream, context: &Context, line: &mut Cow<'static, str>, connection: &mut Connection<'_>,
) -> Result<Vec<u8>, u16> {
    // Every connection, regular or probe, must finish its headers (and so
    // authenticate) within PROBE_TIMEOUT: a silent client cannot hold a slot.
    let length = tokio::time::timeout(PROBE_TIMEOUT, read_headers(stream, context, line, connection))
        .await.map_err(|_| 408u16)??;
    connection.admit_body(length)?;
    let mut body = vec![0; length];
    // One request per connection prevents HTTP pipelining ambiguity.
    stream.read_exact(&mut body).await.map_err(|_| 400u16)?;
    Ok(body)
}

async fn read_headers(
    stream: &mut TcpStream, context: &Context, line: &mut Cow<'static, str>, connection: &mut Connection<'_>,
) -> Result<usize, u16> {
    // Peek to locate the boundary, consuming only headers until admission.
    // Search the last three bytes again for a delimiter split across packets.
    // A peek can expose a body prefix. connect() already charged the scratch.
    let mut bytes = vec![0; HEADER_LIMIT];
    let mut used: usize = 0;
    let (header_end, pending) = loop {
        if used == HEADER_LIMIT {
            return Err(413);
        }
        let count = stream.peek(&mut bytes[used..]).await.map_err(|_| 400u16)?;
        if count == 0 {
            return Err(400);
        }
        let start = used.saturating_sub(3);
        let end = bytes[start..used + count].windows(4)
            .position(|s| s == b"\r\n\r\n").map(|i| start + i + 4);
        let consume = end.unwrap_or(used + count);
        stream.read_exact(&mut bytes[used..consume]).await.map_err(|_| 400u16)?;
        if let Some(end) = end {
            break (end, used + count - end);
        }
        used = consume;
    };
    let header = std::str::from_utf8(&bytes[..header_end]).map_err(|_| 400u16)?;
    let mut lines = header.split("\r\n");
    let request = lines.next().ok_or(400u16)?;
    let count = lines.clone().filter(|line| !line.is_empty()).count();
    let budget = header_budget(count);
    if budget > HEADER_RESERVE && !connection.resize_regular(budget) {
        return Err(503);
    }
    // Only this exact line can survive admission. Use static storage for it
    // so the header reservation can be replaced by the body reservation.
    *line = match request {
        "POST /mcp HTTP/1.1" => Cow::Borrowed("POST /mcp HTTP/1.1"),
        other => Cow::Owned(other.to_owned()),
    };
    let mut fields = request.split(' ');
    let method = fields.next().unwrap_or_default();
    let path = fields.next();
    if fields.next() != Some("HTTP/1.1") || fields.next().is_some() {
        return Err(400);
    }
    // Probes for other paths (`/`, `/.well-known/oauth-*`) get a plain 404 with no
    // `WWW-Authenticate`: this bridge has no OAuth flow to discover.
    if path != Some("/mcp") {
        return Err(404);
    }
    let mut headers = HashMap::with_capacity(count);
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(400);
        }
        if headers
            .insert(name.to_ascii_lowercase(), value.trim())
            .is_some()
        {
            return Err(400);
        }
    }
    if headers.contains_key("origin") || headers.get("host") != Some(&context.authority.as_str()) {
        return Err(403);
    }
    if headers.get("authorization") != Some(&context.authorization.as_str()) {
        return Err(401);
    }
    // A browser cannot send this authenticated JSON POST without a preflight,
    // which is rejected. DNS rebinding cannot match the literal loopback Host.
    if method != "POST" {
        return Err(405);
    }
    if headers
        .get("mcp-protocol-version")
        .is_some_and(|version| !MCP_VERSIONS.contains(version))
    {
        return Err(400);
    }
    if headers.contains_key("transfer-encoding") || headers.contains_key("expect") {
        return Err(400);
    }
    if headers.get("content-type").is_none_or(|value| {
        value.split(';').next().unwrap_or_default().trim() != "application/json"
    }) {
        return Err(400);
    }
    let length = headers
        .get("content-length")
        .ok_or(400u16)?
        .parse::<usize>()
        .map_err(|_| 400u16)?;
    if length > host_tools::REQUEST_LIMIT {
        return Err(413);
    }
    if pending > length {
        return Err(400);
    }
    Ok(length)
}

impl Context {
    /// `caller` None (tests, an unknown sender) refuses computer tools.
    #[cfg(test)]
    async fn respond(&self, bytes: Vec<u8>, caller: Option<&Caller>) -> HttpResponse {
        self.respond_at(bytes, tokio::time::Instant::now(), caller).await
    }

    fn client_tool_budget(&self) -> Duration {
        Duration::from_secs(self.client_timeout_secs.load(Ordering::Relaxed)) - MCP_REPLY_RESERVE
    }

    #[cfg(test)]
    async fn respond_at(&self, bytes: Vec<u8>, ingress: tokio::time::Instant, caller: Option<&Caller>) -> HttpResponse {
        let request: Value = match serde_json::from_slice(&bytes) {
            Ok(request) => request,
            Err(_) => return HttpResponse::error(Value::Null, -32700, "Invalid JSON"),
        };
        drop(bytes);
        self.dispatch(request, ingress, caller, |_| true).await
    }

    async fn dispatch(
        &self, mut request: Value, ingress: tokio::time::Instant, caller: Option<&Caller>,
        mut reserve_nested: impl FnMut(&str) -> bool,
    ) -> HttpResponse {
        let id = request.get_mut("id").map(Value::take).unwrap_or(Value::Null);
        if request.is_object()
            && request["jsonrpc"] == "2.0"
            && request.get("method").is_none()
            && (request.get("result").is_some() || request.get("error").is_some())
        {
            return HttpResponse::empty(202);
        }
        if !request.is_object() || request["jsonrpc"] != "2.0" || !request["method"].is_string() {
            return HttpResponse::error(Value::Null, -32600, "Invalid JSON-RPC request");
        }
        if request.get("id").is_none() {
            if request["method"] == "notifications/cancelled" && valid_request_id(&request["params"]["requestId"]) {
                if let Ok(active) = self.active.lock() {
                    if let Some(cancel) = active.get(&request["params"]["requestId"].to_string()) {
                        cancel.notify_one();
                    }
                }
            }
            // Notifications never invoke tool handlers.
            return HttpResponse::empty(202);
        }
        if !valid_request_id(&id) {
            return HttpResponse::error(Value::Null, -32600, "Invalid request ID");
        }
        let result = match request["method"].as_str().unwrap() {
            "initialize" => {
                let version = request["params"]["protocolVersion"]
                    .as_str()
                    .filter(|version| MCP_VERSIONS.contains(version))
                    .unwrap_or("2025-03-26");
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"PandaCode architect","version":"0.1.0"}})
            }
            // ZCode (2026-07-28 revision) probes every HTTP server with
            // `server/discover` and drops the ones that cannot name a version it
            // speaks; it never falls back to `initialize` for them. The cache
            // hints are part of that revision's discover result: ttl 0 is
            // immediately stale, and private keeps the answer on this bearer.
            "server/discover" => {
                json!({"resultType":"complete","ttlMs":0,"cacheScope":"private",
                       "supportedVersions":MCP_VERSIONS,
                       "capabilities":{"tools":{"listChanged":false}},
                       "serverInfo":{"name":"PandaCode architect","version":"0.1.0"}})
            }
            "ping" => json!({}),
            // Results carry the revision's wire fields unconditionally: modern
            // clients reject a `tools/list` or `tools/call` without
            // `resultType` outright, and legacy SDKs ignore the extra keys.
            // `ttlMs: 0` means immediately stale, so a client must not replay a
            // host-tool call from cache. Each tool is name, description and
            // input schema from this run's catalog (see `listed_tool`).
            "tools/list" => {
                let catalog: Vec<Value> = self.host.tools.iter().map(|spec| {
                    let mut tool = listed_tool(spec);
                    if spec["name"] == "pandacode_colab_run_python" {
                        tool["inputSchema"]["properties"]["timeoutSeconds"] =
                            crate::cloud::colab_tools::http_python_timeout_schema(self.client_tool_budget());
                    }
                    tool
                }).collect();
                let tools = if self.portable {
                    let (tools, names) = schema::portable_tools(&catalog);
                    if !names.is_empty() && !self.portable_noted.swap(true, Ordering::Relaxed) {
                        let mut shown = names.len().min(6);
                        let text = loop {
                            let suffix = if shown < names.len() { format!(", +{} more", names.len() - shown) } else { String::new() };
                            let text = format!("{} tools were simplified for this harness (large choice lists and nested argument lists cannot be represented): {}{}", names.len(), names[..shown].join(", "), suffix);
                            if text.chars().count() < 400 || shown == 0 { break text; }
                            shown -= 1;
                        };
                        (self.sink)(AgentEvent { session_id: self.session_id.clone(), kind: "status".into(), text, request_id: None, data: None, tool: None });
                    }
                    tools
                } else { catalog };
                json!({"resultType":"complete","ttlMs":0,"cacheScope":"private","tools":tools})
            }
            "tools/call" => {
                let mut args = request.get_mut("params")
                    .and_then(|params| params.get_mut("arguments"))
                    .map(Value::take)
                    .unwrap_or_else(|| json!({}));
                let name = request["params"]["name"].as_str().unwrap_or_default();
                let Some(spec) = self.host.tools.iter().find(|spec| spec["name"] == name) else {
                    return HttpResponse::error(id, -32602, "Unknown architect tool");
                };
                // A tool definition's own `timeoutSecs` wins over the host's per-name limit.
                let declared = spec.get(crate::agent_tools::TIMEOUT_FIELD).is_some().then(|| crate::agent_tools::tool_timeout(spec));
                if !args.is_object() {
                    return HttpResponse::error(id, -32602, "Tool arguments must be an object");
                }
                // The process-table walk (~1 ms) runs on the blocking pool, not this worker. It
                // starts nothing, so no unattended scope needs carrying; a failed join refuses.
                if name.starts_with("pandacode_computer_") || name == crate::pandadive::TOOL {
                    let in_run = match caller.copied() {
                        Some(caller) => tokio::task::spawn_blocking(move || caller.in_run()).await.unwrap_or(false),
                        None => false,
                    };
                    if !in_run {
                        return HttpResponse::error(id, -32603, PEER_REFUSED);
                    }
                }
                // A portable listing sent arrays of objects as JSON strings; undo that for every
                // such parameter before the handler validates against the full catalog.
                if self.portable {
                    match schema::decode_portable_args(&spec["inputSchema"], &mut args, &mut reserve_nested) {
                        Ok(()) => {}
                        Err(schema::DecodeError::Budget) => return HttpResponse::empty(503),
                        Err(schema::DecodeError::Invalid(error)) => return HttpResponse::error(id, -32602, &error),
                    }
                }
                if name == "pandacode_dispatch_workers" {
                    // The architect also accepts encoded assignments from
                    // nonportable clients. Already decoded objects cost nothing here.
                    if let Some(assignments) = args["assignments"].as_array() {
                        if !assignments.iter().filter_map(Value::as_str).all(reserve_nested) {
                            return HttpResponse::empty(503);
                        }
                    }
                    if let Err(error) = crate::architect::normalize_dispatch_assignments(&mut args) {
                        return HttpResponse::error(id, -32602, &error);
                    }
                }
                let key = id.to_string();
                let cancel = Arc::new(tokio::sync::Notify::new());
                {
                    let Ok(mut active) = self.active.lock() else {
                        return HttpResponse::error(id, -32603, "Architect tools unavailable");
                    };
                    if active.contains_key(&key) {
                        return HttpResponse::error(id, -32600, "Duplicate active request ID");
                    }
                    active.insert(key.clone(), cancel.clone());
                }
                let _active = ActiveRequest {
                    active: &self.active,
                    key,
                };
                let call_id = format!("mcp-host:{}", uuid::Uuid::new_v4());
                let input = preview_json(&args, TOOL_INPUT_LIMIT);
                self.activity(&call_id, name, "running", &input, "");
                // Computer calls count the harness's approval wait against their own budget.
                let arrived = std::time::Instant::now();
                let colab_deadline = crate::cloud::colab_tools::host_timeout(name, &args)
                    .or_else(|| (name == "pandacode_colab_status").then_some(host_tools::HOST_TOOL_TIMEOUT))
                    .map(|limit| ingress + limit.min(self.client_tool_budget()));
                let result = tokio::select! {
                    result = crate::computer::tools::arrived(arrived, async {
                        if let Some(deadline) = colab_deadline {
                            return tokio::time::timeout_at(deadline, async {
                                if tokio::time::Instant::now() >= deadline {
                                    return Err(crate::cloud::colab_tools::DEADLINE_ERROR.into());
                                }
                                self.authorize(name, &args).await?;
                                let Ok(Ok(_permit)) = tokio::time::timeout(SLOT_WAIT, self.calls.acquire()).await else {
                                    return Err("Too many PandaCode tools are running at once; retry this call in a moment.".into());
                                };
                                if tokio::time::Instant::now() >= deadline {
                                    return Err(crate::cloud::colab_tools::DEADLINE_ERROR.into());
                                }
                                crate::cloud::colab_tools::CALL_DEADLINE
                                    .scope(deadline, (self.host.handler)(name.into(), args)).await
                            }).await.unwrap_or_else(|_| Err(crate::cloud::colab_tools::DEADLINE_ERROR.into()));
                        }
                        self.authorize(name, &args).await?;
                        // Models often read several workers at once: wait briefly for a slot,
                        // which a call waiting on the user's approval does not take up.
                        let limit = declared.unwrap_or_else(|| host_tools::tool_timeout(name, &args));
                        let Ok(Ok(_permit)) = tokio::time::timeout(slot_wait(limit, SLOT_WAIT), self.calls.acquire()).await else {
                            return Err("Too many PandaCode tools are running at once; retry this call in a moment.".to_string());
                        };
                        tokio::time::timeout(limit,(self.host.handler)(name.into(),args)).await
                            .unwrap_or_else(|_|Err("PandaCode tool timed out".into()))
                    }) => result,
                    _ = cancel.notified() => Err("Architect tool canceled".into()),
                };
                let result = result.and_then(|value| {
                    if let Some((mime, data, text)) = host_tools::image_content(&value)? {
                        Ok((
                            text.clone(),
                            vec![
                                json!({"type":"text","text":text}),
                                json!({"type":"image","mimeType":mime,"data":data}),
                            ],
                        ))
                    } else {
                        host_tools::bounded_json(&value, RESULT_LIMIT)
                            .map(|text| (text.clone(), vec![json!({"type":"text","text":text})]))
                    }
                });
                let (error, output, content) = match result {
                    Ok((output, content)) => (false, output, content),
                    Err(message) => {
                        let output = limited(&message, 8192);
                        (
                            true,
                            output.clone(),
                            vec![json!({"type":"text","text":output})],
                        )
                    }
                };
                self.activity(
                    &call_id,
                    name,
                    if error { "failed" } else { "completed" },
                    &input,
                    &output,
                );
                // Same cache hints as tools/list. ttl 0 keeps a call from being
                // served again; the spec's call result allows the extra keys.
                json!({"resultType":"complete","ttlMs":0,"cacheScope":"private","content":content,"isError":error})
            }
            _ => return HttpResponse::error(id, -32601, "Method not found"),
        };
        HttpResponse::json(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
    async fn authorize(&self, name: &str, args: &Value) -> Result<(), String> {
        self.authorize_with_checks(
            name,
            args,
            host_tools::plan_design_tool_policy,
            live_agent_state,
        )
        .await
    }

    #[cfg(test)]
    async fn authorize_with(
        &self,
        name: &str,
        args: &Value,
        plan_policy: impl Fn(&str, &str, &Value) -> host_tools::PlanDesignToolPolicy,
    ) -> Result<(), String> {
        self.authorize_with_checks(name, args, plan_policy, |_| None)
            .await
    }

    async fn authorize_with_checks(
        &self,
        name: &str,
        args: &Value,
        plan_policy: impl Fn(&str, &str, &Value) -> host_tools::PlanDesignToolPolicy,
        live_agent: impl Fn(&str) -> Option<LiveAgentState>,
    ) -> Result<(), String> {
        // A team worker never gets an always-ask tool, however the harness words the prompt.
        // A Python run that may create a paid Colab runtime counts as managing one.
        let always_ask = crate::cloud::deploy::always_ask_as(name, args);
        if let Some(reason) = crate::providers::worker_tool_refusal(&self.session_id, always_ask.unwrap_or(name)) {
            return Err(reason);
        }
        if let Some(reason) = crate::design::read_only_refusal(&self.host.tools, name, args) {
            return Err(reason);
        }
        let design_write = crate::design::requires_approval(name, args);
        let approval_required = self.host.approval_tools.contains(name) || design_write;
        let plan_safe = is_plan_safe_host_call(name, args);
        let live = live_agent(&self.session_id);
        if live.is_some_and(|state| state.stopped) {
            return Err("Agent has stopped.".into());
        }
        if !approval_required && plan_safe {
            return Ok(());
        }
        if let Some(reason) = live_agent_refusal(live, name, args) {
            return Err(reason);
        }
        if self.mode == "plan" {
            match plan_policy(&self.session_id, name, args) {
                host_tools::PlanDesignToolPolicy::Allow => return Ok(()),
                host_tools::PlanDesignToolPolicy::Prompt => {}
                host_tools::PlanDesignToolPolicy::Deny => {
                    return Err("This host action is unavailable in Plan mode".into());
                }
            }
        } else if !approval_required
            || (self.mode == "full"
                && always_ask.is_none()
                && !host_tools::asks_in_full_mode(&self.session_id, name, args))
        {
            return Ok(());
        }
        let id = format!("mcp-approval:{}", uuid::Uuid::new_v4());
        let (send, receive) = tokio::sync::oneshot::channel();
        {
            let mut pending = self
                .approvals
                .lock()
                .map_err(|_| "Approval state is unavailable")?;
            pending.insert(id.clone(), send);
        }
        let _pending = PendingApproval {
            context: self,
            id: id.clone(),
        };
        (self.sink)(AgentEvent {
            session_id: self.session_id.clone(),
            kind: "approval".into(),
            text: format!("Allow {name}?\n{}", preview_json(args, TOOL_INPUT_LIMIT)),
            request_id: Some(id.clone()),
            data: design_write.then(|| {
                let mut data = json!({ crate::worker_approvals::DESIGN_APPROVAL_REQUIRED: true });
                if crate::worker_approvals::is_bare_design_tool_name(name) {
                    data[crate::worker_approvals::VERIFIED_DESIGN_TOOL] = json!(true);
                }
                data
            }),
            tool: None,
        });
        let wait = crate::remote::orchestrate::approval_wait(name).unwrap_or(Duration::from_secs(300));
        match tokio::time::timeout(wait, receive).await {
            Ok(Ok(false)) => Err(crate::providers::decline_text(&self.session_id, &id)),
            outcome => {
                crate::providers::take_decline_reason(&self.session_id, &id);
                match outcome {
                    Ok(Ok(true)) => {
                        if let Some(reason) = crate::providers::worker_tool_refusal(
                            &self.session_id,
                            always_ask.unwrap_or(name),
                        ) {
                            return Err(reason);
                        }
                        if let Some(reason) =
                            crate::design::read_only_refusal(&self.host.tools, name, args)
                        {
                            return Err(reason);
                        }
                        if let Some(reason) =
                            live_agent_refusal(live_agent(&self.session_id), name, args)
                        {
                            return Err(reason);
                        }
                        if self.mode == "plan"
                            && matches!(
                                plan_policy(&self.session_id, name, args),
                                host_tools::PlanDesignToolPolicy::Deny
                            )
                        {
                            return Err("This host action is unavailable in Plan mode".into());
                        }
                        Ok(())
                    }
                    _ => Err("App approval expired or was cancelled".into()),
                }
            }
        }
    }
    fn activity(&self, id: &str, name: &str, status: &str, input: &str, output: &str) {
        // Sidebar metadata is not part of the conversation transcript. Native
        // mirrors are already filtered by the per-run MCP tool catalog.
        if optional_metadata_tool(name) { return; }
        (self.sink)(AgentEvent {
            session_id: self.session_id.clone(),
            kind: "tool".into(),
            text: format!("{name} · {status}"),
            request_id: None,
            data: None,
            tool: Some(ToolActivity {
                id: id.into(),
                name: name.into(),
                status: status.into(),
                input: input.into(),
                output: limited(output, TOOL_OUTPUT_LIMIT),
                write_paths: None,
            }),
        });
    }
}

/// Which process holds a loopback TCP client socket, from libproc (what `lsof` reads).
#[cfg(target_os = "macos")]
mod peer {
    use std::ffi::c_void;
    use std::mem::size_of;

    const PROC_PIDFDSOCKETINFO: i32 = 3;
    const SOCKINFO_TCP: i32 = 2;
    /// `struct socket_fdinfo` (sys/proc_info.h) as 8-byte words: 792 bytes.
    const SOCKET_FDINFO_WORDS: usize = 99;
    // Byte offsets in it: `proc_fileinfo` (24) then `socket_info`.
    const FAMILY: usize = 24 + 160;
    const KIND: usize = 24 + 232;
    const FOREIGN_PORT: usize = 24 + 240;
    const LOCAL_PORT: usize = 24 + 244;
    /// `in_sockinfo.insi_vflag`: `INI_IPV4` or `INI_IPV6`, which form `insi_faddr` holds.
    const VFLAG: usize = 24 + 240 + 24;
    const INI_IPV4: u8 = 0x1;
    const INI_IPV6: u8 = 0x2;
    /// `in_sockinfo.insi_faddr` (16 bytes): `in4in6_addr` (12 zero bytes, then the IPv4
    /// address) when `INI_IPV4`, which a dual-stack AF_INET6 socket to 127.0.0.1 also uses;
    /// `in6_addr` when `INI_IPV6`.
    const FOREIGN_ADDR: usize = 24 + 240 + 32;

    /// Whether `root` or a process under it holds the TCP socket from `port` to our
    /// `server_port`. Anything unreadable counts as not: the caller refuses.
    pub(super) fn in_tree(root: u32, port: u16, server_port: u16) -> bool {
        root != 0 && tree(root as i32).into_iter().any(|pid| holds(pid, port, server_port))
    }

    /// `root` and its descendants, by walking every process's parent chain.
    fn tree(root: i32) -> Vec<i32> {
        let parents: std::collections::HashMap<i32, i32> = all_pids().into_iter().filter_map(|pid| Some((pid, parent(pid)?))).collect();
        let under = |mut pid: i32| {
            for _ in 0..64 {
                if pid == root { return true; }
                match parents.get(&pid) {
                    Some(&next) if next > 1 && next != pid => pid = next,
                    _ => return false,
                }
            }
            false
        };
        parents.keys().copied().filter(|&pid| under(pid)).collect()
    }

    fn all_pids() -> Vec<i32> {
        // SAFETY: a null buffer asks only for the count.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 { return Vec::new(); }
        let mut pids = vec![0i32; count as usize + 64];
        let bytes = (pids.len() * size_of::<i32>()) as i32;
        // SAFETY: fills at most `bytes` of `pids`; returns how many pids it wrote.
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(filled.max(0) as usize);
        pids
    }

    fn parent(pid: i32) -> Option<i32> {
        // SAFETY: a plain struct the call fills; the size passed is its size.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        (filled == size).then_some(info.pbi_ppid as i32)
    }

    fn holds(pid: i32, port: u16, server_port: u16) -> bool {
        // SAFETY: a null buffer asks only for the size the list needs.
        let needed = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if needed <= 0 { return false; }
        let mut fds = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; needed as usize / size_of::<libc::proc_fdinfo>() + 16];
        let bytes = (fds.len() * size_of::<libc::proc_fdinfo>()) as i32;
        // SAFETY: fills at most `bytes` of `fds`; returns the bytes written.
        let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), bytes) };
        fds.truncate(filled.max(0) as usize / size_of::<libc::proc_fdinfo>());
        fds.iter().filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32).any(|fd| {
            let mut info = [0u64; SOCKET_FDINFO_WORDS];
            let size = size_of::<[u64; SOCKET_FDINFO_WORDS]>() as i32;
            // SAFETY: fills at most `size` bytes of `info`.
            let filled = unsafe { libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDSOCKETINFO, info.as_mut_ptr() as *mut c_void, size) };
            if filled != size { return false; }
            // SAFETY: `info` is `size` initialized bytes.
            let bytes = unsafe { std::slice::from_raw_parts(info.as_ptr().cast::<u8>(), size as usize) };
            let int = |at: usize| i32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap_or_default());
            // Ports are stored in network order.
            let port_at = |at: usize| u16::from_be(int(at) as u16);
            // The listener is IPv4-only, but a dual-stack client reaches it from an AF_INET6
            // socket through ::ffff:127.0.0.1; `in_sockinfo` keeps its ports at the same offsets.
            let foreign: [u8; 16] = bytes[FOREIGN_ADDR..FOREIGN_ADDR + 16].try_into().unwrap_or_default();
            int(KIND) == SOCKINFO_TCP && loopback_peer(int(FAMILY), bytes[VFLAG], foreign)
                && port_at(LOCAL_PORT) == port && port_at(FOREIGN_PORT) == server_port
        })
    }

    /// Whether a TCP socket's foreign address (`FOREIGN_ADDR`, in the form `vflag` names) is
    /// our 127.0.0.1 listener, for an AF_INET or AF_INET6 socket. Anything else refuses.
    pub(super) fn loopback_peer(family: i32, vflag: u8, foreign: [u8; 16]) -> bool {
        let loopback = std::net::Ipv4Addr::LOCALHOST;
        let mut in4 = [0u8; 16];
        in4[12..].copy_from_slice(&loopback.octets());
        (family == libc::AF_INET || family == libc::AF_INET6)
            && ((vflag & INI_IPV4 != 0 && foreign == in4) || (vflag & INI_IPV6 != 0 && foreign == loopback.to_ipv6_mapped().octets()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn ingress_pair(length: usize, prefix: &[u8]) -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        client.write_all(format!("POST /mcp HTTP/1.1\r\nHost: a\r\nAuthorization: b\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n").as_bytes()).await.unwrap();
        client.write_all(prefix).await.unwrap();
        (client, server)
    }

    #[tokio::test]
    async fn header_map_and_request_line_are_charged_before_parsing() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let context = Context::new("a".into(), "b".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        // A noncanonical request line needs an owned diagnostic. The missing
        // Host rejects this after building the table if admission succeeds.
        let mut request = String::from("GET /mcp HTTP/1.1\r\n");
        for i in 0..200 {
            request.push_str(&format!("X-{i}: value\r\n"));
        }
        request.push_str("\r\n");
        for denied in [true, false] {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            client.write_all(request.as_bytes()).await.unwrap();
            let mut connection = pool.connect().unwrap();
            assert_eq!(g.snapshot().used, HEADER_RESERVE);
            let held = denied.then(|| g.try_acquire(MemoryClass::McpIngress,
                64 * 1024 * 1024 - header_budget(200) + 1).unwrap());
            let mut line = Cow::default();
            let result = read_request(&mut socket, &context, &mut line, &mut connection).await;
            drop(held);
            if denied {
                assert_eq!(result, Err(503));
                assert!(line.is_empty());
                assert_eq!(g.snapshot().used, HEADER_RESERVE);
            } else {
                assert_eq!(result, Err(403));
                assert_eq!(line, "GET /mcp HTTP/1.1");
                assert_eq!(g.snapshot().used, header_budget(200));
            }
            drop((line, connection));
            assert_eq!(g.snapshot().used, 0);
            assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES);
        }
    }

    #[tokio::test]
    async fn ingress_rejects_before_body_and_refunds_success_error_and_cancellation() {
        async fn read<'a>(socket: &mut TcpStream, context: &Context, line: &mut Cow<'static, str>, pool: &'a Ingress<'a>) -> Result<(Vec<u8>, Connection<'a>), u16> {
            let mut connection = pool.connect().unwrap();
            let body = read_request(socket, context, line, &mut connection).await?;
            Ok((body, connection))
        }
        let context = Context::new("a".into(), "b".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let mut line = Cow::default();
        let mut held: Vec<_> = (0..4).map(|_| g.try_acquire(MemoryClass::McpIngress, host_tools::REQUEST_LIMIT).unwrap()).collect();
        assert_eq!(g.snapshot().used, 64 * 1024 * 1024);
        assert!(g.try_acquire(MemoryClass::McpIngress, 1).is_none());
        held[0].shrink(host_tools::REQUEST_LIMIT - HEADER_RESERVE);
        let control = pool.control.try_acquire_many(CONTROL_SLOTS as u32).unwrap();
        for (length, expected) in [(HEADER_RESERVE + 1, 503), (host_tools::REQUEST_LIMIT + 1, 413)] {
            let (_open, mut socket) = ingress_pair(length, b"").await;
            let result = tokio::time::timeout(Duration::from_secs(2), read(&mut socket, &context, &mut line, &pool)).await.unwrap();
            assert_eq!(result.err(), Some(expected));
            assert_eq!(g.snapshot().used, 64 * 1024 * 1024 - HEADER_RESERVE);
        }
        drop(held);
        drop(control);
        let (_open, mut socket) = ingress_pair(2, b"{}").await;
        let request = read(&mut socket, &context, &mut line, &pool).await.unwrap();
        assert_eq!(request.0, b"{}");
        assert_eq!(g.snapshot().used, 2);
        drop(request);
        let (client, mut socket) = ingress_pair(9, b"x").await;
        drop(client);
        assert_eq!(read(&mut socket, &context, &mut line, &pool).await.err(), Some(400));
        assert_eq!(g.snapshot().used, 0);
        let (_open, mut socket) = ingress_pair(10, b"x").await;
        let mut pending = Box::pin(read(&mut socket, &context, &mut line, &pool));
        tokio::time::timeout(Duration::from_secs(2), async {
            while g.snapshot().used != 10 {
                assert!(futures_util::poll!(&mut pending).is_pending());
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert_eq!(g.snapshot().used, 10);
        drop(pending);
        assert_eq!(g.snapshot().used, 0);
    }

    async fn submit(pool: &Ingress<'_>, context: &Context, body: &[u8]) -> HttpResponse {
        let (_client, mut socket) = ingress_pair(body.len(), body).await;
        let mut connection = pool.connect().unwrap();
        let mut line = Cow::default();
        let body = read_request(&mut socket, context, &mut line, &mut connection).await.unwrap();
        connection.respond(context, body, tokio::time::Instant::now(), None).await
    }

    #[tokio::test]
    async fn cancellation_survives_saturated_ingress() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let count = Arc::new(AtomicUsize::new(0));
        let called = count.clone();
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        protected.handler = Arc::new(move |_, args| {
            called.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move { Ok(args) })
        });
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        let context = Context::new("a".into(), "b".into(), protected, "s".into(),
            Arc::new(move |event| { let _ = tx.send(event); }), "ask", false);
        let held: Vec<_> = (0..4).map(|_| g.try_acquire(MemoryClass::McpIngress, host_tools::REQUEST_LIMIT).unwrap()).collect();
        let call = serde_json::to_vec(&call(json!("wait"), json!({}))).unwrap();
        let mut pending = Box::pin(context.respond(call.clone(), None));
        let approval = loop {
            tokio::select! {
                _ = &mut pending => panic!("approval did not wait"),
                event = events.recv() => {
                    let event = event.unwrap();
                    if event.kind == "approval" { break event.request_id.unwrap(); }
                }
            }
        };
        assert!(context.approvals.lock().unwrap().contains_key(&approval));
        assert_eq!(submit(&pool, &context, &call).await.status, 503);
        let slots = pool.connections.try_acquire_many(pool.connections.available_permits() as u32).unwrap();
        let cancel = br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"wait"}}"#;
        assert_eq!(submit(&pool, &context, cancel).await.status, 202);
        let response = tokio::time::timeout(Duration::from_secs(2), pending).await.unwrap();
        assert!(String::from_utf8_lossy(&response.body).contains("canceled"));
        assert!(context.approvals.lock().unwrap().is_empty());
        assert!(context.active.lock().unwrap().is_empty());
        assert_eq!(events.recv().await.unwrap().kind, "approval_cancelled");
        assert_eq!(count.load(Ordering::SeqCst), 0);
        drop(held);
        // Connection pressure alone must still restrict this lane to control.
        assert_eq!(submit(&pool, &context, &call).await.status, 503);
        drop(slots);
        assert_eq!(g.snapshot().used, 0);
        assert_eq!(pool.control.available_permits(), CONTROL_SLOTS);
        assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES);
        assert_eq!(pool.connections.available_permits(), 4 * host_tools::MAX_CALLS);
    }

    #[tokio::test]
    async fn cancellation_bypasses_eight_stalled_unauthenticated_probes() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let context = Context::new("a".into(), "b".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        let cancelled = Arc::new(tokio::sync::Notify::new());
        context.active.lock().unwrap().insert("7".into(), cancelled.clone());
        let _slots = pool.connections.try_acquire_many(pool.connections.available_permits() as u32).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut stalled = Vec::new();
        for _ in 0..8 {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            client.write_all(b"POST /mcp HTTP/1.1\r\nHost: a\r\n").await.unwrap();
            let mut connection = pool.connect().unwrap();
            let context = &context;
            stalled.push(Box::pin(async move {
                let _client = client;
                read_request(&mut socket, context, &mut Cow::default(), &mut connection).await
            }));
        }
        for read in &mut stalled {
            assert!(futures_util::poll!(read).is_pending());
        }
        assert_eq!(pool.probes.available_permits(), CONTROL_PROBES - 8);
        assert_eq!(pool.control.available_permits(), CONTROL_SLOTS);
        let cancel = br#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#;
        assert_eq!(submit(&pool, &context, cancel).await.status, 202);
        assert!(futures_util::poll!(Box::pin(cancelled.notified())).is_ready());
        // Pause only now: submit() reads a real loopback socket, and a paused
        // clock auto-advances past its probe deadline while that read waits.
        tokio::time::pause();
        tokio::time::advance(PROBE_TIMEOUT).await;
        for read in stalled {
            assert_eq!(read.await, Err(408));
        }
        assert_eq!(pool.probes.available_permits(), CONTROL_PROBES);
        assert_eq!(pool.control.available_permits(), CONTROL_SLOTS);
        assert_eq!(g.snapshot().used, 0);
    }

    #[tokio::test]
    async fn unauthenticated_regular_slots_are_released_at_the_header_deadline() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let context = Context::new("a".into(), "b".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slots = 4 * host_tools::MAX_CALLS;
        let mut stalled = Vec::new();
        for _ in 0..slots {
            let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (mut socket, _) = listener.accept().await.unwrap();
            client.write_all(b"POST /mcp HTTP/1.1\r\nHost: a\r\n").await.unwrap();
            let mut connection = pool.connect().unwrap();
            assert!(connection.regular.is_some());
            let context = &context;
            stalled.push(Box::pin(async move {
                let _client = client;
                read_request(&mut socket, context, &mut Cow::default(), &mut connection).await
            }));
        }
        assert_eq!(pool.connections.available_permits(), 0);
        assert!(pool.connect().unwrap().regular.is_none());
        tokio::time::pause();
        for read in &mut stalled {
            assert!(futures_util::poll!(read).is_pending());
        }
        tokio::time::advance(PROBE_TIMEOUT + Duration::from_millis(1)).await;
        for read in stalled {
            assert_eq!(read.await, Err(408));
        }
        assert_eq!(pool.connections.available_permits(), slots);
        assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn concurrent_escaped_bodies_cannot_exceed_ingress_class_limit() {
        let g = MemoryGovernor::standard();
        // Independent semaphores isolate the 64 MiB governor limit from
        // the tighter regular lane. Hold both raw wires during admission.
        let (a, b) = (Ingress::new(&g), Ingress::new(&g));
        let mut first = a.connect().unwrap();
        let mut second = b.connect().unwrap();
        let len = 9 * 1024 * 1024;
        let mut body = vec![b'x'; len];
        body[..3].copy_from_slice(b"\"\\n");
        body[len - 1] = b'"';
        first.admit_body(len).unwrap();
        second.admit_body(len).unwrap();
        assert_eq!(first.admit_decode(&body), Ok(3 * len));
        assert_eq!(g.snapshot().used, 5 * len);
        assert_eq!(second.admit_decode(&body), Err(503));
        assert_eq!(g.snapshot().used, 5 * len);
        drop(first);
        assert_eq!(second.admit_decode(&body), Ok(3 * len));
        assert_eq!(g.snapshot().used, 4 * len);
        drop(second);
        assert_eq!(g.snapshot().used, 0);
    }

    #[tokio::test]
    async fn embedded_json_is_charged_before_portable_and_assignment_decoding() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let mut tools = host();
        tools.tools.push(json!({"name":"pandacode_dispatch_workers","inputSchema":{"properties":{
            "assignments":{"items":{"properties":{}}}
        }}}));
        // The wire and outer object fit easily. Even one unescaped value
        // would need more than the entire 64 MiB ingress budget.
        let dense = format!(r#"{{"items":[{}0]}}"#, "0,".repeat(524_288));
        assert!(decoded_budget(dense.as_bytes()) > 64 * 1024 * 1024);
        for portable in [true, false] {
            let context = Context::new("a".into(), "b".into(), tools.clone(), "s".into(), Arc::new(|_| {}), "full", portable);
            // A malformed suffix would produce -32602 if parsing ran first.
            for suffix in ["", "!"] {
                let body = serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                    "params":{"name":"pandacode_dispatch_workers","arguments":{"assignments":[format!("{dense}{suffix}")]}}
                })).unwrap();
                assert!(body.len() + decoded_budget(&body) < REGULAR_BYTES);
                let mut connection = pool.connect().unwrap();
                connection.admit_body(body.len()).unwrap();
                assert_eq!(connection.respond(&context, body, tokio::time::Instant::now(), None).await.status, 503);
                drop(connection);
                assert_eq!(g.snapshot().used, 0);
                assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES);
            }
        }
    }

    #[tokio::test]
    async fn nested_portable_charges_accumulate_until_dispatch_returns() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let mut tools = host();
        tools.tools[0]["inputSchema"]["properties"]["tasks"] = json!({"items":{"properties":{
            "steps":{"items":{"properties":{}}}
        }}});
        let context = Context::new("a".into(), "b".into(), tools, "s".into(), Arc::new(|_| {}), "full", true);
        let step = r#"{"items":[0,1,2]}"#;
        let task = json!({"steps":[step,step]}).to_string();
        let body = serde_json::to_vec(&call(json!(1), json!({"tasks":[task]}))).unwrap();
        let expected = decoded_budget(&body) + decoded_budget(task.as_bytes()) + 2 * decoded_budget(step.as_bytes());
        let mut connection = pool.connect().unwrap();
        connection.admit_body(body.len()).unwrap();
        assert_eq!(connection.respond(&context, body, tokio::time::Instant::now(), None).await.status, 200);
        assert_eq!(g.snapshot().used, expected);
        assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES - expected);
        drop(connection);
        assert_eq!(g.snapshot().used, 0);
    }

    #[tokio::test]
    async fn control_lane_preserves_authentication_and_rejects_large_frames_before_reading() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let context = Context::new("a".into(), "b".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        let mut held: Vec<_> = (0..4).map(|_| pool.connect().unwrap()).collect();
        for connection in &mut held {
            connection.reserve(REGULAR_BYTES / 4, REGULAR_BYTES / 4).unwrap();
        }
        assert_eq!(g.snapshot().used, REGULAR_BYTES);
        let wrong_auth = Context::new("a".into(), "other".into(), host(), "s".into(), Arc::new(|_| {}), "full", false);
        for (context, length, expected) in [(&wrong_auth, 42, 401), (&context, CONTROL_LIMIT + 1, 503)] {
            let (_client, mut socket) = ingress_pair(length, b"").await;
            let mut connection = pool.connect().unwrap();
            assert!(connection.regular.is_none());
            let mut line = Cow::default();
            let read = read_request(&mut socket, context, &mut line, &mut connection);
            assert_eq!(tokio::time::timeout(Duration::from_secs(2), read).await.unwrap().unwrap_err(), expected);
        }
        drop(held);
        assert_eq!(g.snapshot().used, 0);
        assert_eq!(pool.control.available_permits(), CONTROL_SLOTS);
    }

    #[tokio::test]
    async fn decoded_charge_lives_through_approval_and_refunds_on_drop() {
        let g = MemoryGovernor::standard();
        let pool = Ingress::new(&g);
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        let context = Context::new("a".into(), "b".into(), protected, "s".into(), Arc::new(|_| {}), "ask", false);
        let body = serde_json::to_vec(&call(json!(1), json!({"prompt":"x".repeat(4096)}))).unwrap();
        let mut pending = Box::pin(submit(&pool, &context, &body));
        tokio::time::timeout(Duration::from_secs(2), async {
            while context.approvals.lock().unwrap().is_empty() {
                assert!(futures_util::poll!(&mut pending).is_pending());
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        assert_eq!(g.snapshot().used, decoded_budget(&body));
        assert!(g.snapshot().used >= body.len() * 3);
        drop(pending);
        assert_eq!(g.snapshot().used, 0);
        assert_eq!(pool.bytes.available_permits(), REGULAR_BYTES);
    }
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn computer_tools_answer_only_the_runs_process_tree() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = listener.local_addr().unwrap().port();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let port = client.local_addr().unwrap().port();
        let caller = |root| Caller { port, server_port, root };
        assert!(caller(std::process::id()).in_run(), "this process holds the client socket");
        let mut other = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
        assert!(!caller(other.id().unwrap()).in_run(), "another process tree is refused");
        assert!(!caller(0).in_run(), "an agent not yet started is refused");
        assert!(!caller(u32::MAX / 2).in_run(), "an unknown pid is refused");
        other.kill().await.unwrap();
        let tools = ToolHost {
            tools: vec![json!({"type":"function","name":"pandacode_computer_snapshot","description":"look","inputSchema":{"type":"object"}})],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
        };
        let context = Context::new("a".into(), "b".into(), tools, "s".into(), Arc::new(|_| {}), "full", false);
        let request = || serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"pandacode_computer_snapshot","arguments":{}}})).unwrap();
        let refused = context.respond(request(), Some(&caller(0))).await;
        assert!(String::from_utf8_lossy(&refused.body).contains(PEER_REFUSED));
        let unknown = context.respond(request(), None).await;
        assert!(String::from_utf8_lossy(&unknown.body).contains(PEER_REFUSED));
        let answered = context.respond(request(), Some(&caller(std::process::id()))).await;
        assert!(!String::from_utf8_lossy(&answered.body).contains(PEER_REFUSED));
    }
    /// PandaDive drives apps like the computer tools, so a caller outside the run is refused too.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn pandadive_tool_answers_only_the_runs_process_tree() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = listener.local_addr().unwrap().port();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let port = client.local_addr().unwrap().port();
        let caller = |root| Caller { port, server_port, root };
        let tools = ToolHost {
            tools: vec![json!({"type":"function","name":crate::pandadive::TOOL,"description":"drive","inputSchema":{"type":"object"}})],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
        };
        let context = Context::new("a".into(), "b".into(), tools, "s".into(), Arc::new(|_| {}), "full", false);
        let request = || serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":crate::pandadive::TOOL,"arguments":{}}})).unwrap();
        let refused = context.respond(request(), Some(&caller(0))).await;
        assert!(String::from_utf8_lossy(&refused.body).contains(PEER_REFUSED));
        let unknown = context.respond(request(), None).await;
        assert!(String::from_utf8_lossy(&unknown.body).contains(PEER_REFUSED));
        let answered = context.respond(request(), Some(&caller(std::process::id()))).await;
        assert!(!String::from_utf8_lossy(&answered.body).contains(PEER_REFUSED));
    }
    /// A run's end forgets its agent's pid, so a process that later gets the same pid is refused.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn a_stopped_or_dropped_server_forgets_the_agent_pid() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = listener.local_addr().unwrap().port();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let port = client.local_addr().unwrap().port();
        let host = || ToolHost { tools: vec![json!({"type":"function","name":crate::session_titles::TOOL,"description":"d","inputSchema":{"type":"object"}})], approval_tools: HashSet::new(), handler: Arc::new(|_, _| Box::pin(async { Ok(json!({})) })) };
        let in_run = |root: &Arc<std::sync::atomic::AtomicU32>| Caller { port, server_port, root: root.load(Ordering::SeqCst) }.in_run();
        let server = Server::start_for_run(host(), "task".into(), Arc::new(|_| {}), "ask").await.unwrap().unwrap();
        server.set_root(Some(std::process::id()));
        assert!(in_run(&server.root), "the live agent (this process) is answered");
        server.stop();
        assert!(!in_run(&server.root), "after stop the same pid is refused");
        let dropped = Server::start_for_run(host(), "task".into(), Arc::new(|_| {}), "ask").await.unwrap().unwrap();
        dropped.set_root(Some(std::process::id()));
        let root = dropped.root.clone();
        drop(dropped);
        assert!(!in_run(&root), "after drop (an early return) the same pid is refused");
    }
    /// The listener binds only 127.0.0.1 (`Server::start`), so `[::1]` can't reach it, but a
    /// dual-stack client's AF_INET6 socket can, through the IPv4-mapped address.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn computer_tools_accept_a_dual_stack_client_in_the_tree() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = listener.local_addr().unwrap().port();
        let v6 = std::net::Ipv6Addr::LOCALHOST;
        assert!(TcpStream::connect((v6, server_port)).await.is_err(), "the IPv4 listener is unreachable over ::1");
        let mapped = std::net::Ipv4Addr::LOCALHOST.to_ipv6_mapped();
        let client = TcpStream::connect((mapped, server_port)).await.unwrap();
        assert!(client.local_addr().unwrap().is_ipv6(), "the client socket is AF_INET6");
        let caller = |root| Caller { port: client.local_addr().unwrap().port(), server_port, root };
        assert!(caller(std::process::id()).in_run(), "this process holds the client socket");
        let mut other = Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
        assert!(!caller(other.id().unwrap()).in_run(), "another process tree is refused");
        other.kill().await.unwrap();
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn the_caller_check_wants_a_loopback_peer() {
        use std::net::{Ipv4Addr, Ipv6Addr};
        use libc::{AF_INET, AF_INET6, AF_UNIX};
        // As the kernel reports them: an IPv4 peer (also a dual-stack AF_INET6 socket's) in
        // `in4in6_addr` form with `INI_IPV4`, an IPv6 peer with `INI_IPV6`.
        let v4 = |ip: Ipv4Addr| { let mut a = [0u8; 16]; a[12..].copy_from_slice(&ip.octets()); a };
        let (lo, other) = (Ipv4Addr::LOCALHOST, Ipv4Addr::new(10, 0, 0, 1));
        assert!(peer::loopback_peer(AF_INET, 1, v4(lo)));
        assert!(peer::loopback_peer(AF_INET6, 1, v4(lo)), "a dual-stack client");
        assert!(peer::loopback_peer(AF_INET6, 2, lo.to_ipv6_mapped().octets()));
        assert!(!peer::loopback_peer(AF_INET, 1, v4(other)));
        assert!(!peer::loopback_peer(AF_INET6, 1, v4(other)), "a non-loopback dual-stack peer");
        assert!(!peer::loopback_peer(AF_INET6, 2, other.to_ipv6_mapped().octets()), "a non-loopback mapped peer");
        assert!(!peer::loopback_peer(AF_INET6, 2, "2001:db8::1".parse::<Ipv6Addr>().unwrap().octets()), "a non-loopback v6 peer");
        assert!(!peer::loopback_peer(AF_INET6, 2, Ipv6Addr::LOCALHOST.octets()), "::1 is not our listener");
        assert!(!peer::loopback_peer(AF_INET6, 2, v4(lo)), "the form must match the flag");
        assert!(!peer::loopback_peer(AF_INET6, 0, v4(lo)), "no flag: unreadable");
        assert!(!peer::loopback_peer(AF_UNIX, 1, v4(lo)), "another family");
    }
    #[tokio::test]
    async fn the_claude_config_is_a_private_file_not_an_argument() {
        let server = Server::start(host(), "s".into(), Arc::new(|_| {})).await.unwrap();
        let root = std::env::temp_dir().join(format!("pandacode-mcp-config-test-{}", uuid::Uuid::new_v4()));
        let folder = write_config(&root, &server.claude_config()).unwrap();
        let path = folder.0.join(CONFIG_FILE);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&server.token), "the file carries the token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&folder.0).unwrap().permissions().mode() & 0o777, 0o700);
        }
        drop(folder);
        for _ in 0..50 {
            if !path.exists() { break; }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!path.exists(), "the file goes with the run");
        let _ = std::fs::remove_dir_all(&root);
    }
    fn host() -> ToolHost {
        ToolHost {
            tools: vec![
                json!({"type":"function","name":"pandacode_delegate","description":"Assign a scoped worker","inputSchema":{"type":"object","properties":{"prompt":{"type":"string"}}}}),
            ],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
        }
    }
    #[tokio::test]
    async fn closed_sees_eof_and_leaves_pipelined_bytes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        client.write_all(b"pipelined").await.unwrap();
        // Bytes pending: not closed, and nothing consumed while it watches.
        assert!(tokio::time::timeout(Duration::from_millis(50), closed(&stream)).await.is_err());
        let mut bytes = [0; 9];
        stream.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"pipelined");
        // Nothing pending: it waits, then a close ends it.
        assert!(tokio::time::timeout(Duration::from_millis(50), closed(&stream)).await.is_err());
        drop(client);
        tokio::time::timeout(Duration::from_secs(5), closed(&stream)).await.expect("the client closed");
    }

    async fn server() -> Server {
        Server::start(host(), "parent".into(), Arc::new(|_| {}))
            .await
            .unwrap()
    }
    #[tokio::test]
    async fn claude_config_always_loads_team_tools() {
        let server = server().await;
        let config = server.claude_config();
        let entry = &config["mcpServers"][SERVER_NAME];
        assert_eq!(entry["alwaysLoad"], true);
        assert_eq!(entry["type"], "http");
        assert_eq!(entry["url"], format!("http://{}/mcp", server.authority));
        assert_eq!(entry["headers"], json!({"Authorization": format!("Bearer {}", server.token)}));
    }

    /// A portable listing serves the projection and says so once; other harnesses see the catalog verbatim.
    #[tokio::test]
    async fn portable_listing_notes_once_and_preserves_calls() {
        for (portable, changed) in [(true, true), (false, true), (true, false)] {
            let events = Arc::new(Mutex::new(Vec::<AgentEvent>::new()));
            let captured = events.clone();
            let mut host = host();
            if changed { host.tools[0]["inputSchema"]["properties"]["prompt"]["minLength"] = json!(1); }
            let original = host.tools[0]["inputSchema"].clone();
            let server = Server::start_with_approvals_portable(host, "parent".into(), Arc::new(move |event| captured.lock().unwrap().push(event)), "full", portable).await.unwrap();
            for _ in 0..2 {
                let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
                let served = &reply["result"]["tools"][0]["inputSchema"];
                assert_eq!(served == &original, !(portable && changed));
            }
            let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":{"prompt":"hello"}}}), "").await;
            assert!(reply.to_string().contains("hello"));
            let events = events.lock().unwrap();
            let notes: Vec<_> = events.iter().filter(|e| e.kind == "status").collect();
            assert_eq!(notes.len(), usize::from(portable && changed));
            if let Some(note) = notes.first() {
                assert!(note.text.starts_with("1 tools were simplified"));
                assert!(note.text.contains("pandacode_delegate"));
                assert!(note.text.len() < 400);
            }
        }
    }

    #[tokio::test]
    async fn dispatch_calls_receive_objects_from_both_wire_formats() {
        let mut host = host();
        host.tools.push(json!({"type":"function","name":"pandacode_dispatch_workers","description":"Dispatch workers","inputSchema":{"type":"object","properties":{
            "assignments":{"type":"array","items":{"type":"object","properties":{"key":{"type":"string"}}}}
        }}}));
        let server = Server::start_with_approvals_portable(host, "parent".into(), Arc::new(|_| {}), "full", true).await.unwrap();
        let assignment = json!({"key":"a","name":"A","prompt":"Review","files":[]});
        for (id, wire) in [(1, assignment.clone()), (2, json!(assignment.to_string()))] {
            let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
                "params":{"name":"pandacode_dispatch_workers","arguments":{"assignments":[wire]}}}), "").await;
            let value: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(value["assignments"], json!([assignment]));
        }
        let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"pandacode_dispatch_workers","arguments":{"assignments":["{"]}}}), "").await;
        assert_eq!(reply["error"]["code"], -32602);
        assert!(reply["error"]["message"].as_str().unwrap().contains("assignments[0]: invalid JSON"));
    }

    /// #720: probes of other paths get a bare 404 (no OAuth challenge), and a rejected request's
    /// body is drained so the reply ends in FIN, not a reset that can eat it.
    #[tokio::test]
    async fn unknown_paths_get_a_bare_404_and_a_clean_close() {
        let server = server().await;
        for path in ["/.well-known/oauth-protected-resource", "/", "/mcp/extra"] {
            let body = vec![b'x'; 32 * 1024];
            let mut stream = TcpStream::connect(&server.authority).await.unwrap();
            stream.write_all(format!("POST {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", server.authority, body.len()).as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response)).await.unwrap().expect("closed with FIN, not a reset");
            let text = String::from_utf8(response).unwrap();
            assert!(text.starts_with("HTTP/1.1 404 Not Found\r\n"), "{path}: {text}");
            assert!(text.contains("\r\nContent-Length: 0\r\n"));
            assert!(!text.to_ascii_lowercase().contains("www-authenticate"));
        }
        assert_eq!(raw(&server, format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", server.authority), vec![]).await.0, 404);
    }

    #[tokio::test]
    async fn drain_is_bounded() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        client.write_all(&vec![0; DRAIN_LIMIT + 10]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        drain(&mut stream).await;
        let mut rest = [0; 64];
        let count = tokio::time::timeout(Duration::from_secs(1), stream.read(&mut rest)).await.unwrap().unwrap();
        assert_eq!(count, 10, "drain stops at its limit");
    }

    #[tokio::test]
    async fn rejection_diagnostics_redact_the_token_and_query() {
        let server = server().await;
        let context = server.current();
        let line = context.redact_line(&format!("GET /x?key=secret{}\u{7} HTTP/1.1", server.token));
        assert_eq!(line, "GET /x?[query] HTTP/1.1");
        assert!(context.redact_line(&format!("GET /{} HTTP/1.1", server.token)).contains("[redacted]"));
    }

    /// #707: every array-of-objects parameter a portable listing turned into strings is decoded
    /// back for the handler; other sessions pass arguments through untouched.
    #[tokio::test]
    async fn portable_calls_decode_every_array_of_objects() {
        for portable in [true, false] {
            let mut host = host();
            host.tools.push(json!({"type":"function","name":"pandacode_route_models","description":"Route","inputSchema":{"type":"object","properties":{
                "tasks":{"type":"array","items":{"type":"object","required":["prompt"],"properties":{"prompt":{"type":"string"}}}}
            }}}));
            let server = Server::start_with_approvals_portable(host, "parent".into(), Arc::new(|_| {}), "full", portable).await.unwrap();
            let task = json!({"prompt":"Plan"});
            let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                "params":{"name":"pandacode_route_models","arguments":{"tasks":[task.to_string(), task]}}}), "").await;
            let value: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            let expected = if portable { json!([task, task]) } else { json!([task.to_string(), task]) };
            assert_eq!(value["tasks"], expected);
            let (_, reply) = request(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":"pandacode_route_models","arguments":{"tasks":["{"]}}}), "").await;
            if portable {
                assert_eq!(reply["error"]["code"], -32602);
                assert!(reply["error"]["message"].as_str().unwrap().contains("tasks[0]: invalid JSON"));
            } else {
                assert!(reply.get("error").is_none());
            }
        }
    }

    async fn request(server: &Server, body: Value, extra: &str) -> (u16, Value) {
        let bytes = serde_json::to_vec(&body).unwrap();
        raw(server,format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{}\r\n",server.authority,server.token,bytes.len(),extra),bytes).await
    }

    /// ZCode (2026-07-28 revision) probes HTTP servers with `server/discover`,
    /// and its tool results must carry the revision's wire fields.
    #[tokio::test]
    async fn discover_and_result_fields_satisfy_the_2026_revision() {
        let server = server().await;
        // Discover is the same authenticated loopback POST as every other method.
        let (denied, _) = raw(
            &server,
            format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\n\r\n", server.authority),
            vec![],
        )
        .await;
        assert_eq!(denied, 401);
        let (_, discover) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{}}), "").await;
        assert_eq!(discover["result"]["supportedVersions"].as_array().unwrap().as_slice(), [json!("2026-07-28"), json!("2025-06-18"), json!("2025-03-26")].as_slice());
        assert_eq!(discover["result"]["resultType"], "complete");
        assert_eq!(discover["result"]["ttlMs"], 0);
        assert_eq!(discover["result"]["cacheScope"], "private");
        assert_eq!(discover["result"]["capabilities"]["tools"]["listChanged"], false);
        // A client that negotiated 2026-07-28 sends that header. It must not be
        // rejected, and initialize echoes the version instead of downgrading it.
        let (status, initialized) = request(
            &server,
            json!({"jsonrpc":"2.0","id":4,"method":"initialize","params":{"protocolVersion":"2026-07-28"}}),
            "MCP-Protocol-Version: 2026-07-28\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(initialized["result"]["protocolVersion"], "2026-07-28");
        let (status, list) = request(
            &server,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            "MCP-Protocol-Version: 2026-07-28\r\n",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(list["result"]["resultType"], "complete");
        assert_eq!(list["result"]["ttlMs"], 0);
        assert_eq!(list["result"]["cacheScope"], "private");
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1, "the bridge lists this run's catalog and nothing else");
        assert_eq!(tools[0]["name"], "pandacode_delegate");
        let fields = tools[0].as_object().unwrap();
        assert_eq!(fields.len(), 3);
        assert!(fields.contains_key("name") && fields.contains_key("description") && fields.contains_key("inputSchema"));
        let (rejected, _) = request(&server, json!({"jsonrpc":"2.0","id":9,"method":"ping"}), "MCP-Protocol-Version: 2099-01-01\r\n").await;
        assert_eq!(rejected, 400);
        let (_, call) = request(
            &server,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":{"prompt":"Bridge 🐼"}}}),
            "",
        )
        .await;
        assert_eq!(call["result"]["resultType"], "complete");
        // ttl 0 is immediately stale: a host-tool result is not replayed.
        assert_eq!(call["result"]["ttlMs"], 0);
        assert_eq!(call["result"]["cacheScope"], "private");
        // The entry ZCode rides in session/create. It is the Kimi entry plus
        // session isolation and always-load: same loopback URL, same bearer,
        // no second credential and no command or env.
        let entry = server.zcode_config();
        let kimi = server.kimi_config();
        assert_eq!(entry["name"], SERVER_NAME);
        assert_eq!(entry["type"], "http");
        assert_eq!(entry["url"], kimi["url"]);
        assert_eq!(entry["headers"], kimi["headers"]);
        assert_eq!(entry["isolation"], "session");
        assert_eq!(entry["alwaysLoad"], true);
        let url = entry["url"].as_str().unwrap();
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert!(url.ends_with("/mcp"));
        assert_eq!(entry["headers"].as_array().unwrap().len(), 1);
        assert_eq!(entry["headers"][0]["name"], "Authorization");
        assert_eq!(entry["headers"][0]["value"], format!("Bearer {}", server.token));
        assert!(entry.get("env").is_none());
        assert!(entry.get("command").is_none());
    }
    async fn raw(server: &Server, header: String, body: Vec<u8>) -> (u16, Value) {
        let mut stream = TcpStream::connect(&server.authority).await.unwrap();
        stream.write_all(header.as_bytes()).await.unwrap();
        tokio::task::yield_now().await;
        stream.write_all(&body).await.unwrap();
        let mut response = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
            .await
            .unwrap();
        let boundary = response.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4;
        let header = std::str::from_utf8(&response[..boundary]).unwrap();
        (
            header.split_whitespace().nth(1).unwrap().parse().unwrap(),
            serde_json::from_slice(&response[boundary..]).unwrap_or(Value::Null),
        )
    }
    fn call(id: Value, args: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":args}})
    }
    #[tokio::test]
    async fn a_warm_server_keeps_its_address_and_serves_the_turn_it_is_rebound_to() {
        let spec = json!({"type":"function","name":crate::session_titles::TOOL,"description":"Sidebar metadata","inputSchema":{"type":"object"}});
        let placeholder = ToolHost {
            tools: vec![spec.clone()],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, _| Box::pin(async { Err("not started".to_string()) })),
        };
        let server = Server::start_for_run(placeholder, "task".into(), Arc::new(|_| {}), "ask").await.unwrap().unwrap();
        let address = server.claude_config();
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":crate::session_titles::TOOL,"arguments":{"title":"Topic"}}});
        let (_, before) = request(&server, call.clone(), "").await;
        assert_eq!(before["result"]["isError"], true);
        let live = ToolHost {
            tools: vec![spec],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, _| Box::pin(async { Ok(json!({"staged":true})) })),
        };
        server.rebind(live, "task".into(), Arc::new(|_| {}), "ask").unwrap();
        assert_eq!(server.claude_config(), address, "the agent already holds this address and token");
        let (_, after) = request(&server, call, "").await;
        assert_eq!(after["result"]["isError"], false);
    }
    #[tokio::test]
    async fn only_the_title_tool_is_listed_as_always_loaded() {
        let tool = |name: &str| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}});
        let catalog = ToolHost {
            tools: vec![tool(crate::session_titles::TOOL), tool(crate::turn_changes::TRACK_TOOL), tool("pandacode_delegate")],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, _| Box::pin(async { Ok(json!({})) })),
        };
        let server = Server::start_for_run(catalog, "task".into(), Arc::new(|_| {}), "ask").await.unwrap().unwrap();
        let (_, list) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools[0]["_meta"], json!({"anthropic/alwaysLoad":true}));
        assert_eq!(tools[0].as_object().unwrap().len(), 4);
        for deferred in &tools[1..] {
            assert_eq!(deferred.as_object().unwrap().len(), 3, "{deferred}");
            assert!(deferred.get("type").is_none() && deferred.get("_meta").is_none());
        }
    }
    #[tokio::test]
    async fn title_metadata_is_optional_and_does_not_emit_transcript_activity() {
        let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
        let title_host = ToolHost {
            tools: vec![json!({"type":"function","name":crate::session_titles::TOOL,"description":"Sidebar metadata","inputSchema":{"type":"object"}})],
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, _| Box::pin(async { Ok(json!({"staged":true})) })),
        };
        let server = Server::start_for_run(title_host, "task".into(), Arc::new(move |e| { let _ = send.send(e); }), "plan").await.unwrap().unwrap();
        assert_eq!(server.codex_config()[SERVER_NAME]["required"], false);
        assert_eq!(server.codex_config()[SERVER_NAME]["tool_timeout_sec"], 360, "tools without their own timeout keep 360 s");
        let (_, response) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":crate::session_titles::TOOL,"arguments":{"title":"Current topic"}}}), "").await;
        assert_eq!(response["result"]["isError"], false);
        assert!(events.try_recv().is_err());
        let handoff = json!({"type":"function","name":"pandacode_computer_handoff","description":"wait","inputSchema":{"type":"object"},"timeoutSecs":300});
        server.rebind(ToolHost { tools: vec![handoff], approval_tools: HashSet::new(), handler: Arc::new(|_, _| Box::pin(async { Ok(json!(null)) })) }, "task".into(), Arc::new(|_| {}), "plan").unwrap();
        assert_eq!(server.codex_config()[SERVER_NAME]["tool_timeout_sec"], 600, "the longest declared timeout plus approval room");
        let (_, listed) = request(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), "").await;
        assert!(!listed.to_string().contains("timeoutSecs"), "{listed}");
    }
    #[tokio::test]
    async fn title_tool_reference_survives_review_retry_and_manual_rename() {
        use crate::{session_titles, storage::Store};

        let db = Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = db.add_project(&std::env::temp_dir()).unwrap();
        let sid = db.create_session(&project.id, "claude", "sonnet", "ask").unwrap().id;
        db.resume(&sid, "saved-claude-session").unwrap();
        let saved_reference = json!({"type":"tool_reference","tool_name":"mcp__pandacode_architect__pandacode_title"});
        let mut original_spec = None;

        for turn_kind in ["user", "review", "retry", "manual"] {
            if turn_kind == "manual" {
                db.update(&sid, Some("My parser investigation".into()), None, None, None).unwrap();
            }
            let coordination = matches!(turn_kind, "review" | "retry")
                .then_some(crate::architect::internal_turns::CoordinationKind::WorkerReview);
            let turn = db.begin_task_turn_with_kind(&sid, "Inspect the parser architecture", coordination).unwrap();
            let run = session_titles::TitleRun::prepare(&db, &sid, turn).unwrap();
            assert_eq!(run.is_some(), turn_kind == "user");
            let previous_title = db.session(&sid).unwrap().title;
            let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let catalog = session_titles::with_host(run.as_ref(), Some(host()), stopped.clone());
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_for_run(catalog, sid.clone(), Arc::new(move |event| { let _ = send.send(event); }), "ask")
                .await.unwrap().unwrap();
            let (_, initialized) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), "").await;
            assert_eq!(initialized["result"]["protocolVersion"], "2025-06-18");
            let (status, list) = request(&server, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), "").await;
            assert_eq!(status, 200);
            let config = server.claude_config();
            let server_name = config["mcpServers"].as_object().unwrap().keys().next().unwrap();
            let title_spec = list["result"]["tools"].as_array().unwrap().iter().find(|tool| {
                format!("mcp__{server_name}__{}", tool["name"].as_str().unwrap()) == saved_reference["tool_name"].as_str().unwrap()
            }).expect("saved title reference must resolve in every resumed catalog");
            if let Some(spec) = &original_spec {
                assert_eq!(title_spec, spec);
            } else {
                original_spec = Some(title_spec.clone());
            }
            let suggested_title = if run.is_some() { "Parser architecture" } else { "Internal review update" };
            let (_, response) = request(&server, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":title_spec["name"],"arguments":{"title":suggested_title}}}), "").await;
            assert_eq!(response["result"]["isError"], false);
            let result: Value = serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(result["staged"], run.is_some());
            assert!(events.try_recv().is_err(), "metadata must not emit activity or approval");
            assert!(server.current().approvals.lock().unwrap().is_empty());
            assert_eq!(db.session(&sid).unwrap().title, previous_title);
            db.message(&sid, "assistant", "Parser inspection finished.").unwrap();
            db.finish_task_turn(&sid, true, false).unwrap();
            if let Some(run) = run {
                assert!(run.finish(&db, true).unwrap());
                assert_eq!(db.session(&sid).unwrap().title, "Parser architecture");
            } else {
                assert_eq!(db.session(&sid).unwrap().title, previous_title);
            }
            let (_, delegated) = request(&server, call(json!(4), json!({"prompt":"Check parser tests"})), "").await;
            assert_eq!(delegated["result"]["isError"], false);
            let result: Value = serde_json::from_str(delegated["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(result["prompt"], "Check parser tests");
            assert_eq!(db.session(&sid).unwrap().resume_id.as_deref(), Some("saved-claude-session"));
            stopped.store(true, Ordering::SeqCst);
            drop(server);
        }
    }
    #[tokio::test]
    async fn optional_preview_mcp_keeps_approval_plan_restrictions_and_visible_activity() {
        for name in ["pandacode_run_project", "pandacode_preview_file"] {
            for mode in ["ask", "auto", "plan", "full"] {
                let count = Arc::new(AtomicUsize::new(0));
                let called = count.clone();
                let protected = ToolHost {
                    tools: vec![json!({"type":"function","name":name,"description":"Preview","inputSchema":{"type":"object"}})],
                    approval_tools: [name.into()].into(),
                    handler: Arc::new(move |_, _| {
                        called.fetch_add(1, Ordering::SeqCst);
                        Box::pin(async { Ok(json!({"opened":true})) })
                    }),
                };
                let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
                let server = Server::start_for_run(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), mode).await.unwrap().unwrap();
                assert!(!server.required(), "preview availability must not block ordinary turns");
                let request = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}), "");
                let answer = async {
                    if matches!(mode, "ask" | "auto") {
                        let pending = loop {
                            let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                            if event.kind == "approval" { break event.request_id.unwrap(); }
                        };
                        assert_eq!(count.load(Ordering::SeqCst), 0);
                        // Declining even the static-file preview must prevent UI access.
                        assert!(server.approve(&pending, false));
                    }
                };
                let ((code, result), ()) = tokio::join!(request, answer);
                assert_eq!(code, 200);
                assert_eq!(result["result"]["isError"], mode != "full");
                assert_eq!(count.load(Ordering::SeqCst), usize::from(mode == "full"));
                assert!(server.current().approvals.lock().unwrap().is_empty());
                let mut activity = false;
                while let Ok(event) = events.try_recv() {
                    assert_ne!(event.kind, "approval");
                    activity |= event.kind == "tool";
                }
                assert!(activity, "preview actions must remain visible in the transcript");
            }
        }
    }

    #[tokio::test]
    async fn protected_mcp_tools_wait_for_scoped_approval_and_honor_denial() {
        for mode in ["ask", "auto", "accept"] {
            for approved in [true, false] {
                let count = Arc::new(AtomicUsize::new(0));
                let called = count.clone();
                let mut protected = host();
                protected.approval_tools.insert("pandacode_delegate".into());
                protected.handler = Arc::new(move |_, _| {
                    called.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { Ok(json!({"started":true})) })
                });
                let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
                let server = Server::start_with_approvals(
                    protected,
                    "task".into(),
                    Arc::new(move |event| {
                        let _ = sender.send(event);
                    }),
                    mode,
                )
                .await
                .unwrap();
                let request = request(&server, call(json!(1), json!({})), "");
                let answer = async {
                    let pending = loop {
                        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                            .await
                            .unwrap()
                            .unwrap();
                        if event.kind == "approval" {
                            break event.request_id.unwrap();
                        }
                    };
                    assert_eq!(
                        count.load(Ordering::SeqCst),
                        0,
                        "callback must not precede approval"
                    );
                    assert!(!server.approve("different-request", true));
                    assert!(server.approve(&pending, approved));
                    assert!(!server.approve(&pending, true), "approval is single use");
                };
                let ((code, result), ()) = tokio::join!(request, answer);
                assert_eq!(code, 200);
                assert_eq!(result["result"]["isError"], !approved);
                assert_eq!(count.load(Ordering::SeqCst), usize::from(approved));
                assert!(server.current().approvals.lock().unwrap().is_empty());
            }
        }
    }
    #[tokio::test]
    async fn a_team_worker_decline_reaches_the_tool_result_and_a_user_decline_is_unchanged() {
        let reason = "Declined: team workers cannot run pandacode_delegate; ask your lead to run it or decide, then continue with the rest of your work.";
        for worker in [false, true] {
            let mut protected = host();
            protected.approval_tools.insert("pandacode_delegate".into());
            let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| {
                let _ = sender.send(event);
            }), "ask")
            .await
            .unwrap();
            let request = request(&server, call(json!(1), json!({})), "");
            let answer = async {
                let pending = loop {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                    if event.kind == "approval" {
                        break event.request_id.unwrap();
                    }
                };
                if worker {
                    crate::providers::set_decline_reason("task", &pending, reason);
                }
                assert!(server.approve(&pending, false));
            };
            let ((_, result), ()) = tokio::join!(request, answer);
            let text = result["result"].to_string();
            assert_eq!(result["result"]["isError"], true);
            if worker {
                assert!(text.contains(reason) && !text.contains(crate::providers::USER_DECLINE), "{text}");
            } else {
                assert!(text.contains(crate::providers::USER_DECLINE) && !text.contains("team workers"), "{text}");
            }
        }
    }
    #[tokio::test]
    async fn protected_mcp_tools_never_execute_in_plan_and_full_mode_needs_no_prompt() {
        for mode in ["plan", "full"] {
            let count = Arc::new(AtomicUsize::new(0));
            let called = count.clone();
            let mut protected = host();
            protected.approval_tools.insert("pandacode_delegate".into());
            protected.handler = Arc::new(move |_, _| {
                called.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Ok(json!({})) })
            });
            let server = Server::start_with_approvals(
                protected,
                "task".into(),
                Arc::new(|event| assert_ne!(event.kind, "approval")),
                mode,
            )
            .await
            .unwrap();
            let (_, result) = request(&server, call(json!(1), json!({})), "").await;
            assert_eq!(result["result"]["isError"], mode == "plan");
            assert_eq!(count.load(Ordering::SeqCst), usize::from(mode == "full"));
        }
    }
    #[tokio::test]
    async fn plan_workers_and_design_only_leads_follow_three_way_design_tool_policy() {
        let make_design_host = |read_only: bool| {
            let mut design = host();
            design.approval_tools.insert("pandacode_delegate".into());
            for name in ["pandacode_design_list", "pandacode_design_system", "pandacode_design_write"] {
                if !(read_only && name == "pandacode_design_write") {
                    design.tools.push(json!({"type":"function","name":name,"description":"Design tool","inputSchema":{"type":"object"}}));
                }
            }
            design
        };
        let desktop_worker = host_tools::PlanDesignAgent {
            sandboxed_design_worker: true,
            design_only_lead: false,
            design_tool_auto_approve: true,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let bot_worker = host_tools::PlanDesignAgent {
            sandboxed_design_worker: true,
            design_only_lead: false,
            design_tool_auto_approve: false,
            design_approval_required: true,
            user_plan_mode: false,
        };
        let user_plan = host_tools::PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: false,
            design_tool_auto_approve: false,
            design_approval_required: false,
            user_plan_mode: true,
        };
        let user_plan_design_lead = host_tools::PlanDesignAgent {
            design_only_lead: true,
            ..user_plan
        };
        let full_desktop_lead = host_tools::PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: true,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let ask_desktop_lead = host_tools::PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: false,
            design_approval_required: false,
            user_plan_mode: false,
        };
        let bot_full_lead = host_tools::PlanDesignAgent {
            sandboxed_design_worker: false,
            design_only_lead: true,
            design_tool_auto_approve: false,
            design_approval_required: true,
            user_plan_mode: false,
        };

        let args = json!({"action":"write"});
        // 1. Allow & Deny cases never emit approval prompts.
        for (agent, read_only, expect_allow) in [
            (desktop_worker, false, true),
            (full_desktop_lead, false, true),
            (user_plan, false, false),
            (user_plan_design_lead, false, false),
            (bot_worker, false, false),
            (user_plan, true, false),
        ] {
            let server = Server::start_with_approvals(
                make_design_host(read_only),
                "task".into(),
                Arc::new(|event| assert_ne!(event.kind, "approval")),
                "plan",
            )
            .await
            .unwrap();
            let context = server.current();
            let policy = |_: &str, name: &str, args: &Value| {
                host_tools::plan_design_tool_policy_with(name, args, || Some(agent))
            };
            for tool in ["pandacode_design_write", "pandacode_design_system"] {
                let result = context.authorize_with(tool, &args, policy).await;
                if expect_allow {
                    assert!(result.is_ok(), "{tool} {agent:?}: {result:?}");
                } else {
                    let error = result.unwrap_err();
                    assert!(
                        error.contains(if read_only { "read-only" } else { "unavailable in Plan mode" }),
                        "{error}"
                    );
                }
            }
            assert!(
                context
                    .authorize_with("pandacode_delegate", &args, policy)
                    .await
                    .unwrap_err()
                    .contains("unavailable in Plan mode")
            );
        }

        // 2. Prompt cases (ask/auto desktop Design-only lead & bot Design-only lead) emit interactive approval.
        for agent in [ask_desktop_lead, bot_full_lead] {
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_with_approvals(
                make_design_host(false),
                "task".into(),
                Arc::new(move |event| {
                    let _ = send.send(event);
                }),
                "plan",
            )
            .await
            .unwrap();
            let context = server.current();
            let policy = |_: &str, name: &str, args: &Value| {
                host_tools::plan_design_tool_policy_with(name, args, || Some(agent))
            };
            for (tool, approve) in [("pandacode_design_write", true), ("pandacode_design_system", false)] {
                let answer = async {
                    let event = tokio::time::timeout(Duration::from_secs(2), async {
                        loop {
                            let event = events.recv().await.unwrap();
                            if event.kind == "approval" {
                                break event;
                            }
                        }
                    })
                    .await
                    .unwrap();
                    assert_eq!(event.data.as_ref().unwrap()["designApprovalRequired"], true);
                    assert_eq!(event.data.as_ref().unwrap()[crate::worker_approvals::VERIFIED_DESIGN_TOOL], true);
                    assert!(crate::worker_approvals::is_design_tool_approval(&event));
                    assert!(server.approve(event.request_id.as_deref().unwrap(), approve));
                };
                let (result, ()) = tokio::join!(context.authorize_with(tool, &args, policy), answer);
                assert_eq!(result.is_ok(), approve, "{tool} approve={approve}: {result:?}");
            }
            // Non-design protected tool still refuses immediately without prompting.
            assert!(
                context
                    .authorize_with("pandacode_delegate", &args, policy)
                    .await
                    .unwrap_err()
                    .contains("unavailable in Plan mode")
            );
        }
    }
    #[tokio::test]
    async fn a_call_the_client_gave_up_on_expires_its_approval() {
        let count = Arc::new(AtomicUsize::new(0));
        let called = count.clone();
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        protected.handler = Arc::new(move |_, _| {
            called.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(json!({})) })
        });
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "ask").await.unwrap();
        let body = serde_json::to_vec(&call(json!(1), json!({}))).unwrap();
        let mut stream = TcpStream::connect(&server.authority).await.unwrap();
        stream.write_all(format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", server.authority, server.token, body.len()).as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
        async fn next(events: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>, kind: &str) -> String {
            loop {
                let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                if event.kind == kind { break event.request_id.unwrap(); }
            }
        }
        let pending = next(&mut events, "approval").await;
        // The harness timed out the call and closed its connection.
        drop(stream);
        assert_eq!(next(&mut events, "approval_cancelled").await, pending);
        assert!(!server.approve(&pending, true), "a late Approve finds nothing");
        tokio::task::yield_now().await;
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn calls_waiting_for_approval_leave_slots_free_and_requests_have_no_cap() {
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "ask").await.unwrap();
        let context = current(&server.context);
        // Past the old cap of 8 pending approvals, and past the 64 running calls too.
        const WAITING: usize = 70;
        let waiting: Vec<_> = (0..WAITING).map(|id| Box::pin(context.respond(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"pandacode_delegate","arguments":{}}})).unwrap(), None))).collect();
        let mut waiting = futures_util::future::join_all(waiting);
        let mut asked = Vec::new();
        while asked.len() < WAITING {
            tokio::select! {
                _ = &mut waiting => panic!("the calls wait for the user"),
                event = events.recv() => { let event = event.unwrap(); if event.kind == "approval" { asked.push(event.request_id.unwrap()); } }
            }
        }
        assert_eq!(context.calls.available_permits(), host_tools::MAX_CALLS, "a call waiting for the user holds no slot");
        // Past the old cap of 4096 requests, on a server with every approval slot in use.
        for _ in 0..4100 {
            let answer = context.respond(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":100,"method":"ping"})).unwrap(), None).await;
            assert_eq!(answer.status, 200);
        }
        for pending in &asked {
            assert!(server.approve(pending, false));
        }
        waiting.await;
    }
    /// Through real sockets: past the old 16-connection cap (which reset the connection) and the
    /// old 8 slots, every call runs at once, here released only when all of them are running.
    #[tokio::test]
    async fn every_concurrent_client_is_served_up_to_64_running_calls() {
        let barrier = Arc::new(tokio::sync::Barrier::new(host_tools::MAX_CALLS));
        let mut slow = host();
        slow.handler = Arc::new(move |_, args| {
            let barrier = barrier.clone();
            Box::pin(async move {
                barrier.wait().await;
                Ok(args)
            })
        });
        let server = server_from_host(slow).await;
        let replies = futures_util::future::join_all((0..host_tools::MAX_CALLS).map(|id| request(&server, call(json!(id), json!({"prompt":"x"})), "")));
        let replies = tokio::time::timeout(Duration::from_secs(20), replies).await.expect("all 64 run at once");
        for (status, body) in replies {
            assert_eq!(status, 200);
            assert_eq!(body["result"]["isError"], false, "{body}");
        }
    }
    /// A call past every slot says so plainly, whatever the tool is.
    #[tokio::test]
    async fn a_call_past_every_slot_gets_a_neutral_retry_error() {
        let mut slow = host();
        slow.handler = Arc::new(|_, _| Box::pin(std::future::pending()));
        let server = server_from_host(slow).await;
        let context = current(&server.context);
        let _held = context.calls.acquire_many(host_tools::MAX_CALLS as u32).await.unwrap();
        let answer = context.respond(serde_json::to_vec(&call(json!(1), json!({}))).unwrap(), None).await;
        let body = String::from_utf8_lossy(&answer.body).into_owned();
        assert!(body.contains("Too many PandaCode tools are running at once") && !body.contains("architect"), "{body}");
    }
    #[tokio::test]
    async fn cloud_cli_asks_even_in_full_mode() {
        let name = "pandacode_cloud_cli";
        let count = Arc::new(AtomicUsize::new(0));
        let called = count.clone();
        let protected = ToolHost {
            tools: vec![json!({"type":"function","name":name,"description":"Deploy","inputSchema":{"type":"object"}})],
            approval_tools: [name.into()].into(),
            handler: Arc::new(move |_, _| {
                called.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Ok(json!({})) })
            }),
        };
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "full").await.unwrap();
        let request = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}), "");
        let answer = async {
            let pending = loop {
                let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                if event.kind == "approval" { break event.request_id.unwrap(); }
            };
            assert_eq!(count.load(Ordering::SeqCst), 0);
            assert!(server.approve(&pending, false));
        };
        let ((_, result), ()) = tokio::join!(request, answer);
        assert_eq!(result["result"]["isError"], true);
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn read_only_design_changes_are_refused_before_any_approval_prompt() {
        let design = |names: &[&str]| ToolHost {
            tools: names.iter().map(|name| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}})).collect(),
            ..host()
        };
        let args = json!({"action":"write"});
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(design(&["pandacode_design_list", "pandacode_design_system"]), "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "ask").await.unwrap();
        let reason = server.current().authorize("pandacode_design_system", &args).await.unwrap_err();
        assert!(reason.contains("read-only"), "{reason}");
        assert!(events.try_recv().is_err(), "no approval was asked");
        // Reads stay allowed for the read-only worker.
        assert!(server.current().authorize("pandacode_design_system", &json!({"action":"read"})).await.is_ok());
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(design(&["pandacode_design_list", "pandacode_design_system", "pandacode_design_write"]), "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "ask").await.unwrap();
        let context = server.current();
        let answer = async {
            let pending = loop {
                let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                if event.kind == "approval" { break event.request_id.unwrap(); }
            };
            assert!(server.approve(&pending, false));
        };
        let (result, ()) = tokio::join!(context.authorize("pandacode_design_system", &args), answer);
        assert!(!result.unwrap_err().contains("read-only"));
    }
    #[tokio::test]
    async fn a_full_mode_design_write_with_an_unknown_owner_asks_first() {
        // Unit tests have no app, so the bot-owner lookup fails: the thread may be a bot's,
        // whose design writes stay behind approval in every run mode.
        let mut design = host();
        design.tools = ["pandacode_design_write", "pandacode_delegate"].iter().map(|name| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}})).collect();
        design.approval_tools.extend(["pandacode_design_write".to_owned(), "pandacode_delegate".to_owned()]);
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(design, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "full").await.unwrap();
        let context = server.current();
        // Other protected tools run directly in Full mode.
        assert!(context.authorize("pandacode_delegate", &json!({})).await.is_ok());
        assert!(events.try_recv().is_err(), "no approval was asked");
        let answer = async {
            let pending = loop {
                let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
                if event.kind == "approval" { break event.request_id.unwrap(); }
            };
            assert!(server.approve(&pending, true));
        };
        let args = json!({});
        let (result, ()) = tokio::join!(context.authorize("pandacode_design_write", &args), answer);
        assert!(result.is_ok());
    }
    #[tokio::test]
    async fn a_team_workers_always_ask_tool_is_refused_at_the_host_before_any_prompt() {
        let session = format!("mcp-worker-{}", uuid::Uuid::new_v4());
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(host(), session.clone(), Arc::new(move |event| {
            let _ = sender.send(event);
        }), "full")
        .await
        .unwrap();
        crate::providers::mark_worker_run(&session, "run", true);
        let refused = server.current().authorize("pandacode_schedule_message", &json!({})).await;
        crate::providers::clear_worker_run(&session, "run");
        let reason = refused.unwrap_err();
        assert!(reason.contains("team workers cannot run pandacode_schedule_message") && reason.contains("ask your lead"), "{reason}");
        assert!(events.try_recv().is_err(), "no approval was asked");
        // Other tools and non-workers are unaffected by the host check.
        assert!(crate::providers::worker_tool_refusal(&session, "pandacode_schedule_message").is_none());
        crate::providers::mark_worker_run(&session, "run", true);
        assert!(crate::providers::worker_tool_refusal(&session, "pandacode_delegate").is_none());
        // A Python run that may create a paid Colab runtime counts as managing one.
        let refused = server.current().authorize("pandacode_colab_run_python", &json!({"code":"1","autoCreate":true})).await;
        assert!(refused.unwrap_err().contains("pandacode_colab_manage"));
        assert!(server.current().authorize("pandacode_colab_run_python", &json!({"code":"1"})).await.is_ok());
        crate::providers::clear_worker_run(&session, "run");
        assert!(events.try_recv().is_err(), "no approval was asked");
    }
    #[tokio::test]
    async fn colab_autocreate_asks_even_in_full_mode() {
        let name = "pandacode_colab_run_python";
        let protected = ToolHost {
            tools: vec![json!({"type":"function","name":name,"description":"Run","inputSchema":{"type":"object"}})],
            approval_tools: [name.into()].into(),
            handler: Arc::new(|_, _| Box::pin(async { Ok(json!({})) })),
        };
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(protected, "task".into(), Arc::new(move |event| { let _ = sender.send(event); }), "full").await.unwrap();
        // On an existing runtime full access runs it unasked.
        assert!(server.current().authorize(name, &json!({"code":"1"})).await.is_ok());
        assert!(events.try_recv().is_err());
        let context = server.current();
        let args = json!({"code":"1","autoCreate":true});
        let asking = context.authorize(name, &args);
        let answer = async {
            let event = tokio::time::timeout(Duration::from_secs(2), events.recv()).await.unwrap().unwrap();
            assert_eq!(event.kind, "approval");
            assert!(event.text.starts_with("Allow pandacode_colab_run_python?"));
            assert!(server.approve(event.request_id.as_ref().unwrap(), false));
        };
        let (result, ()) = tokio::join!(asking, answer);
        assert!(result.is_err());
    }
    #[tokio::test(start_paused = true)]
    async fn colab_approval_and_slot_wait_use_the_ingress_deadline() {
        use crate::cloud::colab_tools::{CALL_DEADLINE, DEADLINE_ERROR};
        let name = "pandacode_colab_run_python";
        let host = ToolHost {
            tools: vec![json!({"type":"function","name":name,"description":"Run","inputSchema":{"type":"object"}})],
            approval_tools: [name.into()].into(),
            handler: Arc::new(|_, _| Box::pin(async {
                Ok(json!(CALL_DEADLINE.with(|deadline| (*deadline - tokio::time::Instant::now()).as_secs())))
            })),
        };
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let context = Context::new("localhost".into(), "Bearer test".into(), host, "task".into(),
            Arc::new(move |event| { let _ = sender.send(event); }), "ask", false);
        let request = |id| serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":{"code":"1","timeoutSeconds":if id == 1 {120} else {300}}}})).unwrap();
        let all_slots = context.calls.acquire_many(host_tools::MAX_CALLS as u32).await.unwrap();
        let reply = context.respond(request(1), None);
        let approve = async {
            while events.recv().await.unwrap().kind != "approval" {}
            tokio::time::advance(Duration::from_secs(40)).await;
            let (_, approval) = context.approvals.lock().unwrap().drain().next().unwrap();
            approval.send(true).unwrap();
            // Give the handler a chance to queue for its permit.
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_millis(100)).await;
            drop(all_slots);
        };
        let (reply, ()) = tokio::join!(reply, approve);
        let reply: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(reply["result"]["content"][0]["text"], "139");

        let reply = context.respond_at(request(2), tokio::time::Instant::now() - Duration::from_secs(295), None).await;
        let reply: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(reply["result"]["content"][0]["text"], DEADLINE_ERROR);
        assert!(context.approvals.lock().unwrap().is_empty());

        let reply = context.respond(request(3), None).await;
        let reply: Value = serde_json::from_slice(&reply.body).unwrap();
        assert_eq!(reply["result"]["content"][0]["text"], DEADLINE_ERROR);
        assert!(context.approvals.lock().unwrap().is_empty(), "an expired approval cannot be answered");
    }

    #[tokio::test(start_paused = true)]
    async fn default_http_colab_python_advertises_a_budget_that_fits_after_setup() {
        use crate::cloud::colab_tools::{self, CALL_DEADLINE};
        let name = "pandacode_colab_run_python";
        let host = ToolHost {
            tools: colab_tools::catalog(),
            approval_tools: Default::default(),
            handler: Arc::new(|_, args| Box::pin(async move {
                let setup = Duration::from_secs(args["setupSeconds"].as_u64().unwrap());
                tokio::time::advance(setup).await;
                let deadline = CALL_DEADLINE.with(|deadline| *deadline) - colab_tools::REPLY_RESERVE;
                let requested = Duration::from_secs(args["timeoutSeconds"].as_u64().unwrap());
                colab_tools::python_execution_deadline(tokio::time::Instant::now(), deadline, requested)?;
                Ok(json!(requested.as_secs()))
            })),
        };
        let context = Context::new("localhost".into(), "Bearer test".into(), host, "task".into(),
            Arc::new(|_| {}), "full", false);
        let list = context.respond(serde_json::to_vec(&json!({
            "jsonrpc":"2.0","id":1,"method":"tools/list"
        })).unwrap(), None).await;
        let list: Value = serde_json::from_slice(&list.body).unwrap();
        let python = list["result"]["tools"].as_array().unwrap().iter()
            .find(|tool| tool["name"] == name).unwrap();
        let timeout = &python["inputSchema"]["properties"]["timeoutSeconds"];
        let max = timeout["maximum"].as_u64().unwrap();
        assert_eq!(max, 268);
        assert!(timeout["description"].as_str().unwrap().contains("1–268"));

        for (seconds, setup, fits) in [(max, 10, true), (max + 1, 10, false), (max + 1, 9, true)] {
            let response = context.respond(serde_json::to_vec(&json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{"name":name,"arguments":{"code":"1","timeoutSeconds":seconds,"setupSeconds":setup}}
            })).unwrap(), None).await;
            let response: Value = serde_json::from_slice(&response.body).unwrap();
            assert_eq!(response["result"]["isError"] == true, !fits);
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            if fits {
                assert_eq!(text, seconds.to_string());
            } else {
                assert!(text.contains("no longer fits"));
            }
        }
    }

    #[test]
    fn colab_calls_outlast_the_usual_host_limit() {
        assert_eq!(host_tools::tool_timeout("pandacode_delegate", &json!({})), host_tools::HOST_TOOL_TIMEOUT);
        assert_eq!(host_tools::tool_timeout("pandacode_colab_status", &json!({})), host_tools::HOST_TOOL_TIMEOUT);
        assert_eq!(host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"create","provider":"local"})), host_tools::HOST_TOOL_TIMEOUT);
        assert_eq!(host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"stop","name":"colab:ep"})), host_tools::HOST_TOOL_TIMEOUT);
        let vm_colab = host_tools::tool_timeout("pandacode_vm_manage", &json!({"action":"create","provider":"colab"}));
        assert!(vm_colab > Duration::from_secs(110) && vm_colab < Duration::from_secs(360));
        assert!(host_tools::tool_timeout("pandacode_colab_run_python", &json!({"timeoutSeconds":250})) > Duration::from_secs(250));
        assert!(host_tools::tool_timeout("pandacode_colab_manage", &json!({"action":"create"})) > Duration::from_secs(180));
        // Never past Codex's per-run `tool_timeout_sec` (360).
        let longest = host_tools::tool_timeout("pandacode_colab_run_python", &json!({"timeoutSeconds":300,"autoCreate":true}));
        let normal_wait = Duration::from_secs(30);
        assert!(longest + normal_wait > MCP_TOOL_TIMEOUT);
        assert_eq!(longest + slot_wait(longest, normal_wait) + MCP_REPLY_RESERVE, MCP_TOOL_TIMEOUT);
    }

    #[tokio::test]
    async fn post_approval_recheck_refuses_when_policy_or_agent_state_tightens_while_pending() {
        // 1. Plan-mode design write: plan_policy transitions Prompt -> Deny while pending.
        {
            let mut design = host();
            design.tools.push(json!({
                "type": "function",
                "name": "pandacode_design_write",
                "description": "Write artboard",
                "inputSchema": {"type": "object"}
            }));
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_with_approvals(
                design,
                "plan-tighten".into(),
                Arc::new(move |event| {
                    let _ = send.send(event);
                }),
                "plan",
            )
            .await
            .unwrap();
            let context = server.current();
            let policy_state = Arc::new(Mutex::new(host_tools::PlanDesignToolPolicy::Prompt));
            let policy_reader = policy_state.clone();
            let args = json!({"name": "home.html", "html": "<h1>hi</h1>"});
            let answer = async {
                let pending = loop {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    if event.kind == "approval" {
                        break event.request_id.unwrap();
                    }
                };
                *policy_state.lock().unwrap() = host_tools::PlanDesignToolPolicy::Deny;
                assert!(server.approve(&pending, true));
            };
            let (result, ()) = tokio::join!(
                context.authorize_with_checks(
                    "pandacode_design_write",
                    &args,
                    move |_, _, _| *policy_reader.lock().unwrap(),
                    |_| None,
                ),
                answer
            );
            assert!(
                result.unwrap_err().contains("unavailable in Plan mode"),
                "tightening plan_policy to Deny while pending must refuse execution"
            );
        }

        // 2. Live agent transitions while approval is pending:
        //    (a) stopped -> refuses,
        //    (b) design_only_lead -> refuses non-design tool,
        //    (c) user_plan_mode -> refuses design write.
        for (tool, next_state, expected_err) in [
            (
                "pandacode_delegate",
                LiveAgentState {
                    stopped: true,
                    ..LiveAgentState::default()
                },
                "Agent has stopped",
            ),
            (
                "pandacode_delegate",
                LiveAgentState {
                    design_only_lead: true,
                    plan_mode: true,
                    ..LiveAgentState::default()
                },
                "Design-only mode",
            ),
            (
                "pandacode_design_write",
                LiveAgentState {
                    user_plan_mode: true,
                    plan_mode: true,
                    ..LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
        ] {
            let mut protected = host();
            protected.approval_tools.insert("pandacode_delegate".into());
            protected.tools.push(json!({
                "type": "function",
                "name": "pandacode_design_write",
                "description": "Write artboard",
                "inputSchema": {"type": "object"}
            }));
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_with_approvals(
                protected,
                "live-tighten".into(),
                Arc::new(move |event| {
                    let _ = send.send(event);
                }),
                "ask",
            )
            .await
            .unwrap();
            let context = server.current();
            let live_state = Arc::new(Mutex::new(LiveAgentState::default()));
            let live_reader = live_state.clone();
            let args = json!({});
            let answer = async {
                let pending = loop {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    if event.kind == "approval" {
                        break event.request_id.unwrap();
                    }
                };
                *live_state.lock().unwrap() = next_state;
                assert!(server.approve(&pending, true));
            };
            let (result, ()) = tokio::join!(
                context.authorize_with_checks(
                    tool,
                    &args,
                    |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                    move |_| Some(*live_reader.lock().unwrap()),
                ),
                answer
            );
            let err = result.unwrap_err();
            assert!(
                err.contains(expected_err),
                "expected '{expected_err}' for {tool} with {next_state:?}, got: {err}"
            );
        }

        // 3. Full HTTP tools/call path: worker_tool_refusal activates while an always-ask
        //    approval is pending -> Ok(Ok(true)) still refuses and handler never runs.
        {
            let session = format!("mcp-post-worker-{}", uuid::Uuid::new_v4());
            let count = Arc::new(AtomicUsize::new(0));
            let called = count.clone();
            let name = "pandacode_cloud_cli";
            let protected = ToolHost {
                tools: vec![json!({
                    "type": "function",
                    "name": name,
                    "description": "Deploy",
                    "inputSchema": {"type": "object"}
                })],
                approval_tools: [name.into()].into(),
                handler: Arc::new(move |_, _| {
                    called.fetch_add(1, Ordering::SeqCst);
                    Box::pin(async { Ok(json!({})) })
                }),
            };
            let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
            let server = Server::start_with_approvals(
                protected,
                session.clone(),
                Arc::new(move |event| {
                    let _ = send.send(event);
                }),
                "ask",
            )
            .await
            .unwrap();
            let req = request(
                &server,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}}),
                "",
            );
            let session_for_answer = session.clone();
            let answer = async {
                let pending = loop {
                    let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
                        .await
                        .unwrap()
                        .unwrap();
                    if event.kind == "approval" {
                        break event.request_id.unwrap();
                    }
                };
                crate::providers::mark_worker_run(&session_for_answer, "run", true);
                assert!(server.approve(&pending, true));
            };
            let ((_, result), ()) = tokio::join!(req, answer);
            crate::providers::clear_worker_run(&session, "run");
            assert_eq!(result["result"]["isError"], true);
            assert!(
                result["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("team workers cannot run"),
                "{result}"
            );
            assert_eq!(count.load(Ordering::SeqCst), 0, "handler must not run after post-approval refusal");
        }
    }

    #[tokio::test]
    async fn non_approval_mutating_host_tools_are_refused_in_plan_workers_and_design_only_leads() {
        let mutating = [
            "pandacode_schedule_message",
            "pandacode_schedule_wakeup",
            "pandacode_cancel_schedule",
            "pandacode_bot_message_bot",
            "pandacode_bot_schedule",
            "pandacode_bot_remember",
            "pandacode_bot_forget",
            "pandacode_bot_cancel_schedule",
            "pandacode_bot_notify",
        ];
        let safe = [
            "pandacode_list_schedules",
            "pandacode_bot_recall",
            "pandacode_bot_list_schedules",
            "pandacode_dispatch_workers",
            "pandacode_checkpoint_worker",
            "pandacode_send_team_message",
            "pandacode_design_list",
        ];
        // None of these are in `approval_tools` (simulating `ask_before_messaging_other_tasks == false` and bot tools).
        let catalog = ToolHost {
            tools: mutating
                .iter()
                .chain(safe.iter())
                .chain(["pandacode_design_system"].iter())
                .map(|name| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}}))
                .collect(),
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
        };

        let states = [
            (
                "plan task",
                "plan",
                LiveAgentState {
                    user_plan_mode: true,
                    plan_mode: true,
                    ..LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "read-only worker",
                "plan",
                LiveAgentState {
                    plan_mode: true,
                    ..LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "sandboxed design worker",
                "plan",
                LiveAgentState {
                    plan_mode: true,
                    sandboxed_design_worker: true,
                    ..LiveAgentState::default()
                },
                "unavailable in Plan mode",
            ),
            (
                "design-only lead (plan)",
                "plan",
                LiveAgentState {
                    plan_mode: true,
                    design_only_lead: true,
                    ..LiveAgentState::default()
                },
                "Design-only mode",
            ),
            (
                "design-only lead (full)",
                "full",
                LiveAgentState {
                    plan_mode: true,
                    design_only_lead: true,
                    ..LiveAgentState::default()
                },
                "Design-only mode",
            ),
        ];

        for (label, mode, live, expected_err) in states {
            let server = Server::start_with_approvals(
                catalog.clone(),
                "task".into(),
                Arc::new(|event| assert_ne!(event.kind, "approval")),
                mode,
            )
            .await
            .unwrap();
            let context = server.current();
            for tool in mutating {
                let err = context
                    .authorize_with_checks(
                        tool,
                        &json!({}),
                        |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                        |_| Some(live),
                    )
                    .await
                    .unwrap_err();
                assert!(err.contains(expected_err), "{label} {tool}: {err}");
            }
            // Even when live_agent is None (e.g. session mode == "plan"), Plan mode denies mutating non-approval tools.
            if mode == "plan" {
                for tool in mutating {
                    let err = context
                        .authorize_with_checks(
                            tool,
                            &json!({}),
                            |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                            |_| None,
                        )
                        .await
                        .unwrap_err();
                    assert!(err.contains("unavailable in Plan mode"), "{label} (no live) {tool}: {err}");
                }
            }
            // Read-only and in-team coordination tools remain allowed.
            for tool in safe {
                assert!(
                    context
                        .authorize_with_checks(
                            tool,
                            &json!({}),
                            |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                            |_| Some(live),
                        )
                        .await
                        .is_ok(),
                    "{label} {tool} must remain allowed"
                );
            }
            // Read-only pandacode_design_system remains allowed.
            assert!(
                context
                    .authorize_with_checks(
                        "pandacode_design_system",
                        &json!({"action":"read"}),
                        |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                        |_| Some(live),
                    )
                    .await
                    .is_ok(),
                "{label} pandacode_design_system(read) must remain allowed"
            );
        }

        // Normal ask/full mode (not plan, not design-only) still runs non-approval schedule/bot tools without prompting.
        for mode in ["ask", "full"] {
            let server = Server::start_with_approvals(
                catalog.clone(),
                "task".into(),
                Arc::new(|event| assert_ne!(event.kind, "approval")),
                mode,
            )
            .await
            .unwrap();
            let context = server.current();
            for tool in mutating {
                assert!(
                    context
                        .authorize_with_checks(
                            tool,
                            &json!({}),
                            |_, _, _| host_tools::PlanDesignToolPolicy::Deny,
                            |_| Some(LiveAgentState::default()),
                        )
                        .await
                        .is_ok(),
                    "normal {mode} {tool} must stay allowed"
                );
            }
        }
    }

    #[tokio::test]
    async fn stopped_agent_refuses_even_plan_safe_read_only_host_tools() {
        let safe_tools = [
            ("pandacode_design_list", json!({})),
            ("pandacode_code_search", json!({"query": "main"})),
            ("pandacode_dispatch_workers", json!({})),
            ("pandacode_design_system", json!({"action": "read"})),
        ];
        let catalog = ToolHost {
            tools: safe_tools
                .iter()
                .map(|(name, _)| json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object"}}))
                .collect(),
            approval_tools: HashSet::new(),
            handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
        };
        let stopped = LiveAgentState {
            stopped: true,
            ..LiveAgentState::default()
        };
        for mode in ["plan", "ask", "full"] {
            let server = Server::start_with_approvals(
                catalog.clone(),
                "task".into(),
                Arc::new(|event| assert_ne!(event.kind, "approval")),
                mode,
            )
            .await
            .unwrap();
            let context = server.current();
            for (tool, args) in &safe_tools {
                let err = context
                    .authorize_with_checks(
                        tool,
                        args,
                        |_, _, _| host_tools::PlanDesignToolPolicy::Allow,
                        |_| Some(stopped),
                    )
                    .await
                    .unwrap_err();
                assert_eq!(err, "Agent has stopped.", "{mode} {tool}");
            }
        }
    }
    #[tokio::test]
    async fn cancelling_pending_mcp_approval_revokes_it_without_calling_handler() {
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
        let server = Server::start_with_approvals(
            protected,
            "task".into(),
            Arc::new(move |event| {
                let _ = sender.send(event);
            }),
            "ask",
        )
        .await
        .unwrap();
        let args = json!({});
        let context = server.current();
        let mut authorization = Box::pin(context.authorize("pandacode_delegate", &args));
        let event = tokio::select! {
            _ = &mut authorization => panic!("Approval resolved before user input"),
            event = events.recv() => event.unwrap(),
        };
        let id = event.request_id.unwrap();
        drop(authorization);
        assert!(!server.approve(&id, true));
        assert!(server.current().approvals.lock().unwrap().is_empty());
        assert_eq!(events.recv().await.unwrap().kind, "approval_cancelled");
    }
    #[tokio::test]
    async fn initializes_lists_calls_and_emits_bounded_real_results() {
        let observed = Arc::new(Mutex::new(Vec::new()));
        let saved = observed.clone();
        let server = Server::start(
            host(),
            "parent".into(),
            Arc::new(move |e| saved.lock().unwrap().push(e)),
        )
        .await
        .unwrap();
        let (_,init)=request(&server,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),"").await;
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        let (_, list) = request(
            &server,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            "",
        )
        .await;
        assert_eq!(list["result"]["tools"][0]["name"], "pandacode_delegate");
        assert!(list["result"]["tools"][0].get("type").is_none());
        let (_, result) = request(
            &server,
            call(json!("job"), json!({"prompt":"Implement 🐼"})),
            "",
        )
        .await;
        assert_eq!(result["id"], "job");
        assert_eq!(result["result"]["isError"], false);
        assert_eq!(
            serde_json::from_str::<Value>(result["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap()["prompt"],
            "Implement 🐼"
        );
        let events = observed.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].session_id, "parent");
        assert_eq!(events[1].tool.as_ref().unwrap().status, "completed");
        assert_eq!(
            events[0].tool.as_ref().unwrap().id,
            events[1].tool.as_ref().unwrap().id
        );
        assert!(server.claude_config()["mcpServers"][SERVER_NAME].is_object());
        assert_eq!(server.kimi_config()["type"], "http");
    }
    #[tokio::test]
    async fn rejects_auth_origin_host_smuggling_and_oversized_frames() {
        let server = server().await;
        let other = self::server().await;
        for (header,code) in [
            (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\n\r\n",server.authority),401),
            (format!("POST /mcp HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer {}\r\n\r\n",server.token),403),
            (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\r\n",server.authority,other.token),401),
            (format!("POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: 99999999\r\n\r\n",server.authority,server.token),413),
        ] { assert_eq!(raw(&server,header,vec![]).await.0,code); }
        for (extra, code) in [
            ("Origin: https://evil.example\r\n", 403),
            ("Transfer-Encoding: chunked\r\n", 400),
            ("Content-Length: 1\r\n", 400),
            ("MCP-Protocol-Version: invalid\r\n", 400),
        ] {
            assert_eq!(
                request(&server, call(json!(1), json!({})), extra).await.0,
                code
            );
        }
    }
    #[tokio::test]
    async fn rejects_protected_catalog_and_unknown_calls_and_reports_tool_errors() {
        let mut protected = host();
        protected.approval_tools.insert("pandacode_delegate".into());
        assert!(Server::start(protected, "p".into(), Arc::new(|_| {}))
            .await
            .is_err());
        let mut failing = host();
        failing.handler = Arc::new(|_, _| Box::pin(async { Err("Worker unavailable".into()) }));
        let server = Server::start(failing, "p".into(), Arc::new(|_| {}))
            .await
            .unwrap();
        let (_, failed) = request(&server, call(json!(1), json!({})), "").await;
        assert_eq!(failed["result"]["isError"], true);
        assert_eq!(failed["result"]["content"][0]["text"], "Worker unavailable");
        let mut unknown = call(json!(2), json!({}));
        unknown["params"]["name"] = json!("pandacode_open_browser");
        assert_eq!(
            request(&server, unknown, "").await.1["error"]["code"],
            -32602
        );
        assert_eq!(
            request(&server, call(json!(3), json!([])), "").await.1["error"]["code"],
            -32602
        );
        let mut oversized = host();
        oversized.handler =
            Arc::new(|_, _| Box::pin(async { Ok(json!("x".repeat(RESULT_LIMIT + 1))) }));
        let big = Server::start(oversized, "p".into(), Arc::new(|_| {}))
            .await
            .unwrap();
        assert_eq!(
            request(&big, call(json!(4), json!({})), "").await.1["result"]["isError"],
            true
        );
    }
    #[tokio::test]
    async fn moodboard_visual_is_returned_as_mcp_image_not_base64_text() {
        let mut visual = host();
        visual.handler = Arc::new(|_, _| {
            Box::pin(async {
                Ok(
                    json!({"_pandacodeImage":{"mimeType":"image/jpeg","data":"/9j/2Q==","text":"Reference screenshot"}}),
                )
            })
        });
        let server = Server::start(
            visual,
            "p".into(),
            Arc::new(|event| {
                if event.kind == "tool_result" {
                    assert!(!event.text.contains("/9j/"));
                }
            }),
        )
        .await
        .unwrap();
        let (_, response) = request(&server, call(json!(1), json!({})), "").await;
        assert_eq!(response["result"]["isError"], false);
        assert_eq!(response["result"]["content"][1]["type"], "image");
        assert_eq!(response["result"]["content"][1]["mimeType"], "image/jpeg");
    }
    #[tokio::test]
    async fn cancellation_and_drop_release_waiting_callbacks_without_blocking_other_requests() {
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        struct Guard(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let signal = dropped.clone();
        let mut waiting = host();
        waiting.handler = Arc::new(move |_, _| {
            let guard = Guard(signal.clone());
            Box::pin(async move {
                let _guard = guard;
                std::future::pending().await
            })
        });
        let server = server_from_host(waiting).await;
        let cancelled = async {
            let result = request(&server, call(json!("wait"), json!({})), "").await.1;
            assert_eq!(result["result"]["isError"], true);
            assert!(result["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("canceled"));
        };
        let interrupt = async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(
                request(&server, call(json!("wait"), json!({})), "").await.1["error"]["code"],
                -32600
            );
            assert!(request(
                &server,
                json!({"jsonrpc":"2.0","id":"ping","method":"ping"}),
                ""
            )
            .await
            .1["result"]
                .is_object());
            assert_eq!(request(&server,json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"wait"}}),"").await.0,202);
        };
        tokio::join!(cancelled, interrupt);
        assert!(dropped.load(Ordering::SeqCst));
        dropped.store(false, Ordering::SeqCst);
        let call = request(&server, call(json!("next"), json!({})), "");
        tokio::pin!(call);
        tokio::select! {_=&mut call=>panic!("pending tool finished"),_=tokio::time::sleep(Duration::from_millis(30))=>{}}
        let address = server.authority.clone();
        server.stop();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(dropped.load(Ordering::SeqCst));
        assert!(TcpStream::connect(address).await.is_err());
    }
    async fn server_from_host(host: ToolHost) -> Server {
        Server::start(host, "p".into(), Arc::new(|_| {}))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn ephemeral_server_names_are_generated_per_run_for_dynamic_mcp_providers() {
        for provider in [
            "opencode",
            "kilo",
            "cursor",
            "grok",
            "github-copilot",
            "hermes",
            "antigravity",
            "commandcode",
            "devin",
            "kimi",
            "zcode",
            "muse",
            "deepseek",
        ] {
            assert!(uses_ephemeral_server_name(provider), "{provider}");
            let first = Server::start_for_provider(provider, host(), "s".into(), Arc::new(|_| {}), "plan")
                .await
                .unwrap()
                .unwrap();
            let second = Server::start_for_provider(provider, host(), "s".into(), Arc::new(|_| {}), "plan")
                .await
                .unwrap()
                .unwrap();
            assert_ne!(first.server_name(), SERVER_NAME, "{provider}");
            let prefix = if provider == "antigravity" { "pandacode_" } else { "pandacode_architect_" };
            let suffix = first.server_name().strip_prefix(prefix).unwrap_or_else(|| panic!("{provider}"));
            assert_eq!(suffix.len(), if provider == "antigravity" { 12 } else { 16 }, "{provider}");
            assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()), "{provider}");
            assert_eq!(first.server_name(), second.server_name(), "{provider} must keep one name per task within a launch");
            let other = Server::start_for_provider(provider, host(), "t".into(), Arc::new(|_| {}), "plan")
                .await
                .unwrap()
                .unwrap();
            assert_ne!(first.server_name(), other.server_name(), "{provider} must name another task differently");
            if provider == "antigravity" {
                assert!(first.server_name().len() <= 22, "agy needs room for 37-character tool names");
            }
            assert_eq!(first.kimi_config()["name"], first.server_name());
            assert_eq!(first.zcode_config()["name"], first.server_name());
            assert_eq!(first.muse_config()["name"], first.server_name());
        }
        for provider in ["claude", "glm", "mimo", "alibaba", "codex", "cline"] {
            assert!(!uses_ephemeral_server_name(provider), "{provider}");
            let server = Server::start_for_provider(provider, host(), "s".into(), Arc::new(|_| {}), "plan")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(server.server_name(), SERVER_NAME, "{provider}");
            assert_eq!(server.kimi_config()["name"], SERVER_NAME);
        }
    }

    /// #732: the name is HMAC-SHA256 of `(provider, session_id)` under a per-launch key, so a
    /// task's turns keep one name (and the harness's prompt cache) while anything else differs.
    #[test]
    fn ephemeral_server_names_derive_from_task_provider_and_launch_key() {
        let launch = [7u8; 32];
        let next_launch = [8u8; 32];
        for provider in ["opencode", "antigravity", "kimi", "zcode", "deepseek"] {
            let name = server_name_with(&launch, provider, "task-1");
            assert_eq!(name, server_name_with(&launch, provider, "task-1"), "{provider}: same task, same launch");
            assert_ne!(name, server_name_with(&launch, provider, "task-2"), "{provider}: another task");
            assert_ne!(name, server_name_with(&next_launch, provider, "task-1"), "{provider}: a new launch");
            let suffix = name.rsplit('_').next().unwrap();
            assert!(suffix.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
        }
        assert_eq!(server_name_with(&launch, "antigravity", "task-1").len(), 22, "#707: agy keeps its short name");
        assert_eq!(server_name_with(&launch, "opencode", "task-1").len(), SERVER_NAME.len() + 17);
        // Different providers get different suffixes for the same task, not only different prefixes.
        let suffix = |provider: &str| server_name_suffix(&launch, provider, "task-1");
        assert_ne!(suffix("opencode"), suffix("kilo"));
        assert_ne!(suffix("opencode"), suffix("antigravity"));
        // Length-prefixed parts: shifting bytes between provider and task id changes the name.
        assert_ne!(server_name_suffix(&launch, "ab", "c"), server_name_suffix(&launch, "a", "bc"));
        // Without a task id there is nothing to keep: every run gets a fresh name.
        assert_ne!(server_name_with(&launch, "opencode", ""), server_name_with(&launch, "opencode", ""));
        // Fixed-name providers are unaffected.
        assert_eq!(server_name_with(&launch, "claude", "task-1"), SERVER_NAME);
        assert_eq!(server_name_with(&launch, "codex", "task-1"), SERVER_NAME);
        // The launch key is drawn once and kept.
        assert!(std::ptr::eq(server_name_key(), server_name_key()));
        assert_eq!(server_name_for("opencode", "task-1"), server_name_for("opencode", "task-1"));
    }

    /// agy declares each MCP tool to Gemini as `mcp_<server>_<tool>` and saves any name
    /// that breaks `^[a-zA-Z0-9_-]{1,64}$` with `"parameters": null`, out of the model's
    /// reach. Every catalog an Antigravity run can get must list names that fit.
    #[tokio::test]
    async fn every_tool_antigravity_lists_fits_its_64_character_declaration_name() {
        let mut tools = crate::base_tool_catalog_with_design(crate::design::DesignTools::Full);
        for catalog in [
            crate::architect::coordination::architect_tool_catalog(),
            crate::architect::coordination::worker_tool_catalog(),
            crate::agent_tools::preview_catalog(),
            crate::agent_tools::jev_catalog(),
            crate::agent_tools::jev_assist_catalog(),
            crate::bots::tools::catalog(),
            crate::cloud::colab_tools::catalog(),
            crate::cloud::deploy::catalog(),
            crate::simulator::tools::catalog(),
            crate::vm::tools::catalog(),
            crate::remote::orchestrate::catalog().to_vec(),
        ] {
            tools.extend(catalog);
        }
        for name in [crate::session_titles::TOOL, crate::turn_changes::TRACK_TOOL] {
            tools.push(json!({"type":"function","name":name,"description":"d","inputSchema":{"type":"object","properties":{}}}));
        }
        let mut seen = HashSet::new();
        tools.retain(|tool| seen.insert(tool["name"].as_str().unwrap().to_owned()));
        assert!(tools.len() > 100, "{} tools", tools.len());
        let host = ToolHost { tools, approval_tools: HashSet::new(), handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })) };
        let server = Server::start_for_provider_portable("antigravity", host, "s".into(), Arc::new(|_| {}), "plan", true)
            .await
            .unwrap()
            .unwrap();
        let (_, list) = request(&server, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), "").await;
        let listed = list["result"]["tools"].as_array().unwrap();
        assert_eq!(listed.len(), seen.len());
        for tool in listed {
            let declared = format!("mcp_{}_{}", server.server_name(), tool["name"].as_str().unwrap());
            assert!(
                declared.len() <= 64 && declared.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "agy drops {declared} ({} characters)",
                declared.len()
            );
        }
    }

    /// Live smoke (ignored by default, like `installed_zcode_lists_models`):
    /// the installed ZCode CLI accepts the bridge entry and connects. `mcp/list`
    /// in connect mode revalidates the strict 2026-07-28 wire — discover,
    /// `resultType`, `ttlMs`, `cacheScope` — so `connected` with tools means the
    /// whole handshake held. Recorded working against CLI 0.17.1 on 2026-11-13.
    #[tokio::test]
    #[ignore = "spawns the installed ZCode CLI"]
    async fn installed_zcode_connects_the_native_bridge() {
        let Some(path) = zcode::bundled().or_else(|| launch::find("zcode")) else {
            panic!("ZCode CLI is not installed");
        };
        let server = server().await;
        let entry = server.zcode_config();
        let workspace = std::env::temp_dir();
        let mut command = provider_command("zcode", &path, true).unwrap();
        command
            .arg("app-server")
            .current_dir(&workspace)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("zcode app-server starts");
        use tokio::io::AsyncBufReadExt as _;
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let workspace = json!({"workspacePath": workspace, "workspaceKey": workspace});
        let result = tokio::time::timeout(Duration::from_secs(90), async {
            write_json(&mut stdin, &json!({"id": 1, "method": "session/create", "params": {
                "workspace": workspace, "mode": "build", "persistence": "deferred",
                "titleGenerationEnabled": false, "mcpServers": [entry],
            }})).await?;
            loop {
                let mut line = Vec::new();
                stdout.read_until(b'\n', &mut line).await.map_err(|e| e.to_string())?;
                let frame: Value = serde_json::from_slice(&line).map_err(|_| "invalid JSON".to_string())?;
                if frame.get("method").is_some() && frame.get("id").is_some() {
                    write_json(&mut stdin, &json!({"id": frame["id"], "error": {"code": -32601, "message": "Method not found"}})).await?;
                    continue;
                }
                if frame["id"] == 1 {
                    if let Some(error) = frame.get("error") {
                        return Err(format!("create failed: {error}"));
                    }
                    write_json(&mut stdin, &json!({"id": 2, "method": "mcp/list", "params": {
                        "workspace": workspace, "mode": "connect", "mcpServers": [entry],
                    }})).await?;
                }
                if frame["id"] == 2 {
                    return match frame.get("error") {
                        Some(error) => Err(format!("mcp/list failed: {error}")),
                        None => Ok(frame["result"]["statuses"][SERVER_NAME].clone()),
                    };
                }
            }
        }).await;
        drop(stdin);
        let _ = child.start_kill();
        // A failure can echo the per-run bearer. Redact it before it reaches the panic.
        let status = match result {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => panic!("{}", server.redact(&error)),
            Err(_) => panic!("the bridge check finished in time"),
        };
        let shown = server.redact(&status.to_string());
        assert_eq!(status["status"], "connected", "{shown}");
        assert!(status["toolCount"].as_u64().unwrap_or(0) > 0, "{shown}");
    }
}

#[cfg(test)]
mod protocol_tests {
    use super::*;

    fn colab() -> Vec<Stdio> {
        vec![Stdio::new(COLAB_MCP, "/bin/uvx".into(), vec!["colab-mcp".into()])]
    }

    #[test]
    fn disabled_extra_servers_leave_every_config_untouched() {
        let claude = json!({"mcpServers":{SERVER_NAME:{"type":"http","url":"http://127.0.0.1:1/mcp","headers":{"Authorization":"Bearer t"}}}});
        let codex = json!({SERVER_NAME:{"url":"http://127.0.0.1:1/mcp","enabled":true,"required":false}});
        assert_eq!(claude_mcp_config(Some(claude.clone()), &[]).unwrap().to_string(), claude.to_string());
        assert_eq!(codex_mcp_servers(Some(codex.clone()), &[]).unwrap().to_string(), codex.to_string());
        assert_eq!(claude_mcp_config(None, &[]), None);
        assert_eq!(codex_mcp_servers(None, &[]), None);
        assert!(acp_mcp_servers(&[]).is_empty());
    }

    #[test]
    fn colab_mcp_joins_claude_and_codex_beside_the_bridge_or_alone() {
        let claude = json!({"mcpServers":{SERVER_NAME:{"type":"http","url":"http://127.0.0.1:1/mcp"}}});
        let merged = claude_mcp_config(Some(claude.clone()), &colab()).unwrap();
        assert_eq!(merged["mcpServers"][SERVER_NAME], claude["mcpServers"][SERVER_NAME]);
        assert_eq!(merged["mcpServers"]["colab-mcp"], json!({"command":"/bin/uvx","args":["colab-mcp"]}));
        assert_eq!(
            claude_mcp_config(None, &colab()).unwrap(),
            json!({"mcpServers":{"colab-mcp":{"command":"/bin/uvx","args":["colab-mcp"]}}})
        );
        let codex_entry = json!({"command":"/bin/uvx","args":["colab-mcp"],"enabled":true,"required":false,"startup_timeout_sec":90,"tool_timeout_sec":300});
        let codex = json!({SERVER_NAME:{"url":"http://127.0.0.1:1/mcp"}});
        let merged = codex_mcp_servers(Some(codex.clone()), &colab()).unwrap();
        assert_eq!(merged[SERVER_NAME], codex[SERVER_NAME]);
        assert_eq!(merged["colab-mcp"], codex_entry);
        assert_eq!(codex_mcp_servers(None, &colab()).unwrap(), json!({"colab-mcp":codex_entry}));
        // Codex applies each one as a dotted override, so the user's servers stay.
        let mut protocol = Protocol::new(super::super::tests::config("codex"));
        protocol.codex_mcp_servers = codex_mcp_servers(None, &colab());
        let step = protocol.receive(json!({"id":1,"result":{}})).unwrap();
        let thread = step.write.iter().find(|frame| frame["id"] == 2).expect("thread/start");
        assert_eq!(thread["method"], "thread/start");
        assert_eq!(thread["params"]["config"]["mcp_servers.colab-mcp"], codex_entry);
    }

    #[test]
    fn colab_mcp_reaches_kimi_even_without_http_mcp() {
        let mut protocol = Protocol::new(super::super::tests::config("kimi"));
        protocol.mcp_server = Some(json!({"type":"http","name":SERVER_NAME,"url":"http://127.0.0.1:1/mcp","headers":[]}));
        protocol.extra_mcp_servers = acp_mcp_servers(&colab());
        let step = protocol
            .receive(json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":{"mcpCapabilities":{"http":true}}}}))
            .unwrap();
        let servers = &step.write[0]["params"]["mcpServers"];
        assert_eq!(servers[0]["name"], SERVER_NAME);
        assert_eq!(servers[1], json!({"name":"colab-mcp","command":"/bin/uvx","args":["colab-mcp"],"env":[]}));
        let mut protocol = Protocol::new(super::super::tests::config("kimi"));
        protocol.mcp_server = Some(json!({"type":"http","name":SERVER_NAME}));
        protocol.mcp_required = false;
        protocol.extra_mcp_servers = acp_mcp_servers(&colab());
        let step = protocol
            .receive(json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .unwrap();
        assert_eq!(step.write[0]["params"]["mcpServers"], json!(acp_mcp_servers(&colab())));
    }
    #[test]
    fn kimi_requires_http_capability_and_injects_on_new_load_and_resume() {
        for (saved, resume, method) in [
            (false, false, "session/new"),
            (true, false, "session/load"),
            (true, true, "session/resume"),
        ] {
            let mut config = super::super::tests::config("kimi");
            config.resume_id = saved.then(|| "saved".into());
            let mut protocol = Protocol::new(config);
            protocol.mcp_server = Some(
                json!({"type":"http","name":SERVER_NAME,"url":"http://127.0.0.1:1/mcp","headers":[]}),
            );
            let mut capabilities = json!({"mcpCapabilities":{"http":true}});
            if resume {
                capabilities["sessionCapabilities"] = json!({"resume":{}});
            }
            let step = protocol
                .receive(
                    json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":capabilities}}),
                )
                .unwrap();
            assert_eq!(step.write[0]["method"], method);
            assert_eq!(
                step.write[0]["params"]["mcpServers"][0]["name"],
                SERVER_NAME
            );
            assert_eq!(step.write[0]["params"]["cwd"], "/tmp");
        }
        let mut protocol = Protocol::new(super::super::tests::config("kimi"));
        protocol.mcp_server = Some(json!({}));
        assert!(protocol
            .receive(json!({"id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}))
            .is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn claude_and_kimi_fixture_processes_invoke_the_authenticated_native_bridge() {
        let _lock = concurrent_process_tests::process_test_lock().lock().await;
        const FIXTURE: &str = r#"
import sys,os,json,urllib.request
provider=sys.argv[1]
def receive():
    return json.loads(sys.stdin.readline())
def emit(value):
    print(json.dumps(value),flush=True)
receive()
if provider == 'claude':
    assert '--strict-mcp-config' not in sys.argv
    path=sys.argv[sys.argv.index('--mcp-config')+1]
    assert oct(os.stat(path).st_mode & 0o777)=='0o600'
    server=json.load(open(path))['mcpServers']['pandacode_architect']
    headers=server['headers']
    assert all(headers['Authorization'] not in arg for arg in sys.argv), 'the token stays off the command line'
    emit({'type':'control_response','response':{'request_id':'pandacode-init','subtype':'success','response':{}}})
    receive()
else:
    emit({'id':1,'result':{'protocolVersion':1,'agentCapabilities':{'mcpCapabilities':{'http':True}}}})
    session=receive()
    server=session['params']['mcpServers'][0]
    assert server['type']=='http'
    headers={entry['name']:entry['value'] for entry in server['headers']}
    emit({'id':2,'result':{'sessionId':'fixture','modes':{'availableModes':[{'id':'default'}]}}})
    assert receive()['method']=='session/set_mode'
    emit({'id':4,'result':{}})
    assert receive()['method']=='session/prompt'
headers['Content-Type']='application/json'
headers['Accept']='application/json, text/event-stream'
for request in [
    {'jsonrpc':'2.0','id':1,'method':'initialize','params':{'protocolVersion':'2025-06-18'}},
    {'jsonrpc':'2.0','id':2,'method':'tools/list'},
    {'jsonrpc':'2.0','id':3,'method':'tools/call','params':{'name':'pandacode_delegate','arguments':{'prompt':provider}}}
]:
    req=urllib.request.Request(server['url'],data=json.dumps(request).encode(),headers=headers)
    with urllib.request.urlopen(req,timeout=5) as response:
        result=json.load(response)
assert json.loads(result['result']['content'][0]['text'])['prompt']==provider
if provider=='claude':
    emit({'type':'assistant','message':{'id':'message','content':[{'type':'tool_use','id':'native','name':'mcp__pandacode_architect__pandacode_delegate','input':{}},{'type':'text','text':'Worker dispatched'}]}})
    emit({'type':'user','message':{'content':[{'type':'tool_result','tool_use_id':'native','content':'dispatched'}]}})
    emit({'type':'result','subtype':'success','result':'Worker dispatched'})
else:
    emit({'method':'session/update','params':{'sessionId':'fixture','update':{'sessionUpdate':'tool_call','toolCallId':'native','title':'pandacode_delegate','status':'in_progress'}}})
    emit({'method':'session/update','params':{'sessionId':'fixture','update':{'sessionUpdate':'tool_call_update','toolCallId':'native','status':'completed'}}})
    emit({'method':'session/update','params':{'sessionId':'fixture','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Worker dispatched'}}}})
    emit({'id':3,'result':{'stopReason':'end_turn'}})
"#;
        for provider in ["claude", "kimi"] {
            let config = super::super::tests::config(provider);
            let host = ToolHost {
                tools: vec![
                    json!({"type":"function","name":"pandacode_delegate","description":"delegate","inputSchema":{"type":"object"}}),
                ],
                approval_tools: HashSet::new(),
                handler: Arc::new(|_, args| Box::pin(async move { Ok(args) })),
            };
            let observed = Arc::new(Mutex::new(Vec::new()));
            let saved = observed.clone();
            let sink: Sink = Arc::new(move |event| saved.lock().unwrap().push(event));
            let (_sender, input) = tokio::sync::mpsc::unbounded_channel();
            let mut command = Command::new("/usr/bin/python3");
            command.args(["-c", FIXTURE, provider]);
            tokio::time::timeout(
                Duration::from_secs(15),
                run_process_with_tools(config, sink, input, command, vec![], Some(host)),
            )
            .await
            .unwrap()
            .unwrap();
            let events = observed.lock().unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "text")
                    .map(|event| event.text.as_str())
                    .collect::<String>(),
                "Worker dispatched"
            );
            assert_eq!(
                events.iter().filter(|event| event.kind == "tool").count(),
                2,
                "native and MCP tool events must not duplicate"
            );
        }
    }
}
