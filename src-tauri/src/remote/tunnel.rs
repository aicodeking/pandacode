//! The SSH tunnel to a PandaOS relay reached over SSH: one supervised `ssh -N` per target that
//! forwards to the relay's tunnel socket on the server (`--tunnel-socket`, default
//! [`DEFAULT_TUNNEL_SOCKET`](super::config::DEFAULT_TUNNEL_SOCKET)), restarted when it dies.
//!
//! On Unix, `ssh` forwards only a local Unix socket in a fresh `0700` directory, so only this user
//! can reach it. Every relay call and the WebSocket (the token, the pairing verifier, the proof of
//! the connect secret) go through it. The browser's approval page needs a TCP port, which any local
//! user could open: [`browser_end`] opens one (`127.0.0.1:<port>`, proxied in-process to the Unix
//! end) only while a pairing waits, and it closes when the pairing ends. The relay approves without
//! a code only requests started with a proof of its connect secret (`--secret-file`, read over SSH
//! with [`read_secret`]; the secret itself is never sent, see `auth::connect_proof_mac`), so a local
//! process on that port still needs a code.
//!
//! Where reqwest has no Unix sockets (Windows), `ssh` forwards a TCP port for everything, used
//! only after its id matches the relay id read over SSH from the id file beside the socket
//! (`--id-file`). That check only catches a port that another program or another relay answers
//! by mistake: the relay id is public (`GET /v1/relay`), so a local process that took the port on
//! purpose could repeat it. It is not authentication; the connect-secret proof is still required there.
//! TLS is not used inside the tunnel (SSH protects it); frames stay end-to-end encrypted.
//!
//! Errors that the UI tells apart start with a kind: [`SSH_MISSING`] (no `ssh` command),
//! [`RELAY_PERMISSION`] (SSH signed in, but the user may not use the relay), and
//! [`HOST_KEY_UNKNOWN`] / [`HOST_KEY_CHANGED`] (`ssh` stopped at the server's host key: every `ssh`
//! here passes `StrictHostKeyChecking=yes`, which overrides an `accept-new` or `no` in the user's
//! `~/.ssh/config`, so a new or changed key always stops; the dialog confirms it with the user,
//! `host_key.rs`).
use super::config::{Build, SshTarget};
use super::gate::Gates;
use crate::Result;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

/// How long `ssh` gets to authenticate and open the forward.
const READY: Duration = Duration::from_secs(20);
/// The last stderr bytes kept to explain a failed `ssh`.
const STDERR_TAIL: usize = 2048;
/// The local Unix socket's name inside its private directory.
const LOCAL_SOCKET: &str = "relay.sock";
/// The base URL (and `Host`) of relay calls through the Unix end; the relay accepts loopback names.
#[cfg_attr(not(unix), allow(dead_code))]
const UNIX_BASE: &str = "http://127.0.0.1";
/// Browser connections the approval forward serves at once. Past it, new ones wait in the listen
/// backlog until a slot frees (an idle connection closes after [`FORWARD_IDLE`]), never dropped.
#[cfg_attr(not(unix), allow(dead_code))]
const FORWARD_CONNECTIONS: usize = 32;
/// A forwarded browser connection with no bytes either way for this long is closed (browsers keep
/// idle keep-alive connections open, which would otherwise hold slots for good).
#[cfg_attr(not(unix), allow(dead_code))]
const FORWARD_IDLE: Duration = Duration::from_secs(30);
/// After a failed `ssh` start for the forward, the next try waits this long, doubling per failure
/// up to [`RETRY_MAX`], so a browser reloading the page cannot make PandaCode spawn `ssh` in a loop.
#[cfg_attr(not(unix), allow(dead_code))]
const RETRY_FIRST: Duration = Duration::from_secs(1);
#[cfg_attr(not(unix), allow(dead_code))]
const RETRY_MAX: Duration = Duration::from_secs(30);

/// Error kind: the `ssh` command is not installed.
pub(crate) const SSH_MISSING: &str = "ssh_missing";
/// Error kind: SSH signed in, but that user may not use the relay (not in its connect group).
pub(crate) const RELAY_PERMISSION: &str = "relay_permission";
/// Error kind: this computer does not know the server's SSH host key yet.
pub(crate) const HOST_KEY_UNKNOWN: &str = "host_key_unknown";
/// Error kind: the server's SSH host key differs from the one saved (or is revoked).
pub(crate) const HOST_KEY_CHANGED: &str = "host_key_changed";

/// `<kind>: <text>`, the form the UI classifies.
fn kind_error(kind: &str, text: &str) -> String {
    format!("{kind}: {text}")
}

pub(crate) fn relay_permission_error() -> String {
    kind_error(
        RELAY_PERMISSION,
        "SSH signed in, but this user may not use the PandaOS relay. On the server, add the user to services.panda-relay.connectUsers, rebuild, then connect again.",
    )
}

/// Where relay calls go: `base` is the URL (also the `Host` the relay sees), `socket` the Unix
/// socket every connection goes through instead of TCP, when there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Route {
    pub base: String,
    /// Always none where reqwest has no Unix sockets (Windows).
    #[cfg_attr(not(unix), allow(dead_code))]
    pub socket: Option<PathBuf>,
}

impl Route {
    pub(crate) fn direct(base: impl Into<String>) -> Self {
        Self { base: base.into(), socket: None }
    }
}

struct Running {
    target: SshTarget,
    /// The TCP forward's port: only without a Unix end (Windows).
    port: Option<u16>,
    /// The relay id the TCP end answered with when it was checked (none with a Unix end).
    relay_id: Option<String>,
    route: Route,
    /// Killed when dropped (`kill_on_drop`), before the directory goes.
    child: tokio::process::Child,
    _dir: Option<PrivateDir>,
}

/// A fresh `0700` directory for the local socket, removed when dropped (Unix only).
#[cfg_attr(not(unix), allow(dead_code))]
struct PrivateDir(PathBuf);

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The running tunnels, and what the last [`retain`] kept. The lock is only ever held briefly (never
/// while `ssh` starts or the relay is asked something), so a cancel never waits for a slow start.
#[derive(Default)]
struct Tunnels {
    running: Vec<Running>,
    /// Bumped by every [`retain`]; with `kept`, its targets. A start in flight across a retain keeps
    /// its tunnel only if the latest retain kept its target (a cancelled attempt's does not).
    retains: u64,
    kept: Vec<SshTarget>,
}

fn tunnels() -> &'static Mutex<Tunnels> {
    static TUNNELS: std::sync::OnceLock<Mutex<Tunnels>> = std::sync::OnceLock::new();
    TUNNELS.get_or_init(Default::default)
}

/// One `ssh` start per destination at a time (a second caller waits, then finds the first's tunnel).
fn starts() -> &'static Gates {
    static STARTS: std::sync::OnceLock<Gates> = std::sync::OnceLock::new();
    STARTS.get_or_init(Default::default)
}

/// Where relay calls go: the relay itself, or the live tunnel's local end.
/// The relay's host socket (`Build::host_socket`) is used as is: never the TCP port beside it.
pub(crate) async fn route(build: &Build) -> Result<Route> {
    match (&build.tunnel, &build.host_socket) {
        (Some(target), _) => ensure(target).await,
        (None, Some(socket)) => host_socket_route(socket),
        (None, None) => Ok(Route::direct(build.relay.clone())),
    }
}

/// Calls through the relay's host socket on this server (plain HTTP: the socket never leaves it).
#[cfg(unix)]
fn host_socket_route(socket: &str) -> Result<Route> {
    Ok(Route { base: UNIX_BASE.to_owned(), socket: Some(PathBuf::from(socket)) })
}

#[cfg(not(unix))]
fn host_socket_route(_socket: &str) -> Result<Route> {
    Err("PANDACODE_RELAY_SOCKET needs Unix sockets, which this system does not have.".into())
}

/// The browser's local TCP way to the approval page while a pairing waits (Unix): a listener on
/// `127.0.0.1:<port>` whose connections go to the tunnel's Unix end. Dropping it closes the port
/// and every connection through it. Never made on Windows, where `ssh` forwards a TCP port.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct BrowserForward {
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl BrowserForward {
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    pub(crate) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for BrowserForward {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Where the browser opens the approval page, and what keeps that address open: the relay itself;
/// over SSH on Unix a [`BrowserForward`] (hold it for exactly as long as the pairing waits); on
/// Windows the tunnel's own TCP end.
pub(crate) async fn browser_end(build: &Build) -> Result<(String, Option<BrowserForward>)> {
    let Some(target) = &build.tunnel else { return Ok((build.relay.clone(), None)) };
    let route = ensure(target).await?;
    #[cfg(unix)]
    if route.socket.is_some() {
        let target = super::config::validate_ssh(target)?;
        let backoff = Arc::new(Backoff::default());
        let forward = forward_to(move || {
            let (target, backoff) = (target.clone(), backoff.clone());
            // Per connection, so a restarted tunnel (a new private socket) keeps working; a failing
            // `ssh` is retried only after a growing pause.
            async move {
                if !backoff.ready() {
                    return None;
                }
                let socket = ensure(&target).await.ok().and_then(|route| route.socket);
                backoff.record(socket.is_some());
                socket
            }
        }, FORWARD_IDLE)
        .await?;
        return Ok((format!("http://127.0.0.1:{}", forward.port), Some(forward)));
    }
    Ok((route.base, None))
}

/// Exponential pause between failed `ssh` starts for the browser forward.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Default)]
struct Backoff(std::sync::Mutex<(u32, Option<std::time::Instant>)>);

#[cfg_attr(not(unix), allow(dead_code))]
impl Backoff {
    /// Whether a new try may run now.
    fn ready(&self) -> bool {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.1.is_none_or(|next| std::time::Instant::now() >= next)
    }
    fn record(&self, ok: bool) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *state = if ok { (0, None) } else { (state.0 + 1, Some(std::time::Instant::now() + Self::pause(state.0 + 1))) };
    }
    /// The pause after `failures` failures in a row: 1 s, 2 s, 4 s … capped at [`RETRY_MAX`].
    fn pause(failures: u32) -> Duration {
        RETRY_FIRST.saturating_mul(1 << failures.saturating_sub(1).min(16)).min(RETRY_MAX)
    }
}

/// Copies both ways between a browser connection and the relay socket until either side closes,
/// or nothing moves either way for `idle`.
#[cfg(unix)]
async fn pipe_until_idle(tcp: tokio::net::TcpStream, unix: tokio::net::UnixStream, idle: Duration) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let (mut unix_read, mut unix_write) = unix.into_split();
    let (mut up, mut down) = (vec![0u8; 16 * 1024], vec![0u8; 16 * 1024]);
    let (mut browser_open, mut relay_open) = (true, true);
    while browser_open || relay_open {
        tokio::select! {
            read = tcp_read.read(&mut up), if browser_open => match read {
                Ok(0) | Err(_) => { browser_open = false; let _ = unix_write.shutdown().await; }
                Ok(n) => if unix_write.write_all(&up[..n]).await.is_err() { return },
            },
            read = unix_read.read(&mut down), if relay_open => match read {
                Ok(0) | Err(_) => { relay_open = false; let _ = tcp_write.shutdown().await; }
                Ok(n) => if tcp_write.write_all(&down[..n]).await.is_err() { return },
            },
            _ = tokio::time::sleep(idle) => return,
        }
    }
}

/// Listens on a fresh loopback port and pipes each connection to the Unix socket `resolve` names,
/// closing a connection idle for `idle`.
#[cfg(unix)]
async fn forward_to<F, Fut>(resolve: F, idle: Duration) -> Result<BrowserForward>
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Option<PathBuf>> + Send + 'static,
{
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(|e| format!("Could not open a local port for the approval page: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let resolve = Arc::new(resolve);
    let task = tokio::spawn(async move {
        // Owned here: aborting this task drops the set, which aborts every connection.
        let mut connections = tokio::task::JoinSet::new();
        loop {
            // At the cap, stop accepting: new connections wait in the backlog until one ends.
            let room = connections.len() < FORWARD_CONNECTIONS;
            tokio::select! {
                accepted = listener.accept(), if room => {
                    let Ok((tcp, _)) = accepted else {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    };
                    let resolve = resolve.clone();
                    connections.spawn(async move {
                        let Some(socket) = resolve().await else { return };
                        if let Ok(unix) = tokio::net::UnixStream::connect(socket).await {
                            pipe_until_idle(tcp, unix, idle).await;
                        }
                    });
                }
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    });
    Ok(BrowserForward { port, task })
}

/// `ssh`'s arguments: never a prompt (BatchMode), never trust a host key that is not already in
/// known_hosts (`StrictHostKeyChecking=yes`, even if `~/.ssh/config` says `accept-new`: the command
/// line wins), fail instead of running without a forward,
/// notice a dead server, and `--` before the destination so it is never an option. One forward:
/// the private Unix socket (Unix), or `127.0.0.1:<port>` where there is none (Windows).
pub(crate) fn argv(target: &SshTarget, local_port: Option<u16>, local_socket: Option<&Path>) -> Vec<String> {
    let remote = target.remote_socket();
    let mut args: Vec<String> = ["-N", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3", "-o", "ConnectTimeout=15"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    match (local_socket, local_port) {
        (Some(local), _) => args.extend(["-L".to_owned(), format!("{}:{remote}", local.display())]),
        (None, Some(port)) => args.extend(["-L".to_owned(), format!("127.0.0.1:{port}:{remote}")]),
        (None, None) => {}
    }
    // PandaCode's own key for PandaOS servers, once "Set up this server" made it, with IdentitiesOnly so a long agent
    // list cannot use up MaxAuthTries first (server_setup.rs `identity_args`).
    args.extend(super::server_setup::identity_args());
    args.extend(["-p".to_owned(), target.port.to_string(), "--".to_owned(), destination(target)]);
    args
}

pub(super) fn destination(target: &SshTarget) -> String {
    let host = target.host.trim_start_matches('[').trim_end_matches(']');
    if target.user.is_empty() {
        host.to_owned()
    } else {
        format!("{}@{host}", target.user)
    }
}

/// `ssh … -- dest env LC_ALL=C cat -- <file>`: a file as the server has it (keys only, strict host
/// keys, as [`argv`]: the relay secret is never read from a host whose key was not confirmed). The
/// path is built from a validated socket path (`config::validate_socket_path`), so the remote shell
/// sees no metacharacters.
fn cat_argv(target: &SshTarget, path: String) -> Vec<String> {
    let port = target.port.to_string();
    ["-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ConnectTimeout=15"]
        .into_iter()
        .map(str::to_owned)
        .chain(super::server_setup::identity_args())
        .chain(["-p", port.as_str(), "--"].into_iter().map(str::to_owned))
        .chain(std::iter::once(destination(target)))
        .chain(remote_cat(path))
        .collect()
}

/// The command the server runs to read a relay file. `LC_ALL=C` (through `env`, which every login
/// shell runs the same way) keeps `cat`'s errors in the C locale's English, so [`cat_failure`] tells
/// a missing file from a refused one on a server set to any language.
fn remote_cat(path: String) -> [String; 5] {
    ["env".to_owned(), "LC_ALL=C".to_owned(), "cat".to_owned(), "--".to_owned(), path]
}

/// The relay id file (`--id-file`).
pub(crate) fn id_argv(target: &SshTarget) -> Vec<String> {
    cat_argv(target, target.remote_id_file())
}

/// The relay's connect secret file (`--secret-file`).
pub(crate) fn secret_argv(target: &SshTarget) -> Vec<String> {
    cat_argv(target, target.remote_secret_file())
}

/// The live tunnel to `target`, starting (or restarting) `ssh` when needed.
pub(crate) async fn ensure(target: &SshTarget) -> Result<Route> {
    ensure_in(tunnels(), starts(), target, |target, previous| async move { start(&target, previous).await }).await
}

/// A start that was in flight when its target stopped being wanted (its attempt was cancelled).
const TUNNEL_DROPPED: &str = "The SSH tunnel was closed while it started.";

/// [`ensure`] against `state`, starting with `start`. A start runs under its destination's gate
/// only, never the list's lock, so [`retain`] (a cancel) and other destinations never wait on it.
async fn ensure_in<S, Fut>(state: &Mutex<Tunnels>, gates: &Gates, target: &SshTarget, start: S) -> Result<Route>
where
    S: FnOnce(SshTarget, Option<u16>) -> Fut,
    Fut: std::future::Future<Output = Result<Running>>,
{
    let target = super::config::validate_ssh(target)?;
    let _starting = gates.enter(&format!("{target:?}")).await;
    let (previous, retains) = {
        let mut tunnels = state.lock().await;
        let mut previous = None;
        if let Some(index) = tunnels.running.iter().position(|t| t.target == target) {
            let running = &mut tunnels.running[index];
            if matches!(running.child.try_wait(), Ok(None)) {
                return Ok(running.route.clone());
            }
            previous = running.port;
            tunnels.running.remove(index);
            super::diagnostics::record("tunnel.exit", "The SSH tunnel ended; restarting it");
        }
        (previous, tunnels.retains)
    };
    let running = start(target.clone(), previous).await?;
    let mut tunnels = state.lock().await;
    if tunnels.retains != retains && !tunnels.kept.contains(&target) {
        // Not wanted any more: `running` drops here, which kills its `ssh`.
        return Err(TUNNEL_DROPPED.into());
    }
    let route = running.route.clone();
    tunnels.running.retain(|t| t.target != target);
    tunnels.running.push(running);
    super::diagnostics::record("tunnel.open", "");
    Ok(route)
}

/// The live tunnel's route to `build`'s relay without ever starting `ssh` (the relay itself when it
/// needs no tunnel); None when that tunnel is not running. For best-effort calls after a cancel,
/// which must not bring back a tunnel that was just stopped.
pub(crate) async fn live_route(build: &Build) -> Option<Route> {
    let Some(target) = &build.tunnel else { return route(build).await.ok() };
    let target = super::config::validate_ssh(target).ok()?;
    let mut tunnels = tunnels().lock().await;
    let running = tunnels.running.iter_mut().find(|t| t.target == target)?;
    matches!(running.child.try_wait(), Ok(None)).then(|| running.route.clone())
}

/// Where a call that carries a secret goes (the token, or a pairing verifier, which the approval
/// trades for a token). Over a TCP end (Windows), which another local process could have taken,
/// the port is re-checked first ([`recheck`]); a private Unix end (macOS, Linux) needs nothing more.
pub(crate) async fn secret_route(build: &Build) -> Result<Route> {
    let route = route(build).await?;
    if let (Some(target), None) = (&build.tunnel, &route.socket) {
        recheck(target).await?;
    }
    Ok(route)
}

/// Whether a tunnel error may clear up by itself (the server briefly unreachable, `ssh` restarting),
/// so a poll waiting for approval tries again. Never a stop the user must act on (no `ssh`, a refused
/// key or user, a host key stop) or a local port another program answered on.
pub(crate) fn transient(error: &str) -> bool {
    let kind = error.split_once(": ").map(|(kind, _)| kind);
    let stops = [SSH_MISSING, RELAY_PERMISSION, HOST_KEY_UNKNOWN, HOST_KEY_CHANGED];
    !stops.iter().any(|stop| kind == Some(*stop)) && ![PORT_TAKEN, PORT_CHANGED, "Permission denied", "Too many authentication failures"].iter().any(|text| error.contains(text))
}

/// Stops every tunnel except those to `keep` (the active relay's, a pairing attempt's).
pub(crate) async fn retain(keep: &[SshTarget]) {
    retain_at(tunnels(), keep).await;
}

async fn retain_at(state: &Mutex<Tunnels>, keep: &[SshTarget]) {
    let mut tunnels = state.lock().await;
    tunnels.retains += 1;
    tunnels.kept = keep.to_vec();
    retain_in(&mut tunnels.running, keep);
}

fn retain_in(tunnels: &mut Vec<Running>, keep: &[SshTarget]) {
    tunnels.retain(|t| keep.contains(&t.target));
}

/// Tests: stops the tunnel to `target` only, leaving other tests' tunnels alone.
#[cfg(all(test, unix))]
pub(crate) async fn forget(target: &SshTarget) {
    tunnels().lock().await.running.retain(|t| &t.target != target);
}

/// Starts `ssh`: a Unix forward where there are Unix sockets, else a TCP one ([`start_tcp`]).
async fn start(target: &SshTarget, previous: Option<u16>) -> Result<Running> {
    if cfg!(unix) {
        return spawn(target, None).await;
    }
    start_tcp(previous, free_port, |port| spawn(target, Some(port))).await
}

/// Fresh ports a TCP forward tries when another process got the picked one first.
const BIND_TRIES: usize = 3;

/// A TCP forward (Windows). OpenSSH cannot choose the port itself (`-L 127.0.0.1:0:…` is refused), so
/// a port free a moment ago is picked here: the last one first, so a reconnect keeps the address,
/// then fresh ones. A process that binds the port first makes `ssh` exit (ExitOnForwardFailure), and
/// one that answers on it fails the identity check ([`confirm_identity`]); either way the next fresh
/// port is tried and checked again, up to [`BIND_TRIES`] times. Any other failure is final.
async fn start_tcp<T, S, Fut>(previous: Option<u16>, pick: impl Fn() -> Result<u16>, spawn: S) -> Result<T>
where
    S: Fn(u16) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    if let Some(port) = previous {
        if let Ok(running) = spawn(port).await {
            return Ok(running);
        }
    }
    let mut last = String::new();
    for _ in 0..BIND_TRIES {
        match spawn(pick()?).await {
            Ok(running) => return Ok(running),
            Err(error) if port_raced(&error) => {
                super::diagnostics::record("tunnel.port", "Another process took the tunnel's local port; trying another");
                last = error;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

/// Whether `ssh` lost its local port to another process (it could not bind it), or something other
/// than this relay answered there.
fn port_raced(error: &str) -> bool {
    ["Address already in use", "cannot listen to port", "Could not request local forwarding", PORT_TAKEN].iter().any(|text| error.contains(text))
}

/// Kills every tunnel at once; for app exit, where nothing awaits.
pub(crate) fn kill_all() {
    if let Ok(mut tunnels) = tunnels().try_lock() {
        for running in tunnels.running.iter_mut() {
            let _ = running.child.start_kill();
        }
        tunnels.running.clear();
    }
}

/// A port that was free a moment ago. `ssh` may lose it to another process before binding; then
/// it exits. The identity check after that only spots a port answered by something that is not
/// this relay: the id it compares is public, so it does not stop a process that copies it.
fn free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("Could not pick a local port for the SSH tunnel: {e}"))?;
    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())
}

/// A new `0700` directory for the local socket, short enough for `sun_path` (104 bytes).
#[cfg(unix)]
fn private_dir() -> Result<PrivateDir> {
    use std::os::unix::fs::DirBuilderExt;
    let name = format!("pandacode-ssh-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let temp = std::env::temp_dir();
    let base = if temp.join(&name).join(LOCAL_SOCKET).as_os_str().len() < 100 { temp } else { PathBuf::from("/tmp") };
    let dir = base.join(name);
    // Not recursive: an existing path (someone else's) is an error, never reused.
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| format!("Could not make a private directory for the SSH tunnel: {e}"))?;
    Ok(PrivateDir(dir))
}

async fn spawn(target: &SshTarget, port: Option<u16>) -> Result<Running> {
    #[cfg(unix)]
    let dir = Some(private_dir()?);
    #[cfg(not(unix))]
    let dir: Option<PrivateDir> = None;
    let local_socket = dir.as_ref().map(|dir| dir.0.join(LOCAL_SOCKET));
    let port = if local_socket.is_some() { None } else { port };
    let mut child = start_ssh(&argv(target, port, local_socket.as_deref()))?;
    let tail = collect_stderr(&mut child);
    let deadline = tokio::time::Instant::now() + READY;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            // Let the reader catch the last line.
            tokio::time::sleep(Duration::from_millis(50)).await;
            let text = String::from_utf8_lossy(&tail.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
            return Err(failure(&text, status.code()));
        }
        if ready(port, local_socket.as_deref()).await {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("The SSH connection to the server timed out.".into());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    checked(target, port, local_socket, child, dir, Some(tail)).await
}

type Tail = Arc<std::sync::Mutex<Vec<u8>>>;

/// A started tunnel, once its relay answers (and, over TCP, is confirmed to be this relay) and
/// `ssh` is still running. A refused forward is explained: SSH signed in, but the relay socket was
/// not reachable for this user.
async fn checked(target: &SshTarget, port: Option<u16>, local_socket: Option<PathBuf>, mut child: tokio::process::Child, dir: Option<PrivateDir>, tail: Option<Tail>) -> Result<Running> {
    let (route, relay_id) = match confirm_identity(target, port, local_socket).await {
        Ok(confirmed) => confirmed,
        Err(error) => {
            // Let the reader catch `ssh`'s "open failed" line.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let stderr = tail.map(|tail| String::from_utf8_lossy(&tail.lock().unwrap_or_else(|e| e.into_inner())).into_owned()).unwrap_or_default();
            return Err(if channel_refused(&stderr) { diagnose_refused(target).await } else { error });
        }
    };
    if !matches!(child.try_wait(), Ok(None)) {
        return Err("The SSH tunnel closed while it was being checked.".into());
    }
    Ok(Running { target: target.clone(), port, relay_id, route, child, _dir: dir })
}

/// Checks, right before something secret goes out (the proof of the connect secret, the token, a
/// pairing verifier), that the tunnel to `target` is still the one that was checked: its `ssh` is
/// alive and, over a TCP end (Windows, where another local program could take a port `ssh` lost),
/// the port still answers as the same relay. Over a Unix end only this user's `ssh` can make the
/// socket, so the live child is enough. The list is not locked while the relay is asked.
pub(crate) async fn recheck(target: &SshTarget) -> Result<()> {
    let target = super::config::validate_ssh(target)?;
    let (port, expected, route) = {
        let mut tunnels = tunnels().lock().await;
        let running = tunnels.running.iter_mut().find(|t| t.target == target).ok_or(TUNNEL_GONE)?;
        if !matches!(running.child.try_wait(), Ok(None)) {
            return Err(TUNNEL_GONE.into());
        }
        let (Some(port), Some(expected)) = (running.port, running.relay_id.clone()) else { return Ok(()) };
        (port, expected, running.route.clone())
    };
    if !ready(Some(port), None).await {
        return Err(TUNNEL_GONE.into());
    }
    let seen = super::auth::relay_info_at(&route).await.map(|info| info.id).unwrap_or_default();
    let same_tunnel = {
        let mut tunnels = tunnels().lock().await;
        tunnels.running.iter_mut().find(|t| t.target == target).is_some_and(|t| t.port == Some(port) && matches!(t.child.try_wait(), Ok(None)))
    };
    if !ids_match(&expected, &seen) || !same_tunnel {
        super::diagnostics::record("tunnel.identity", "The local tunnel port changed hands before something secret was sent");
        return Err(format!("{PORT_CHANGED}, so nothing secret was sent. Try connecting again."));
    }
    Ok(())
}

/// The tunnel ended between its check and its use.
const TUNNEL_GONE: &str = "The SSH tunnel closed before anything secret was sent. Try connecting again.";
/// [`recheck`]: the TCP end no longer answers as the relay it was checked as.
const PORT_CHANGED: &str = "The SSH tunnel's local port changed hands";
/// [`confirm_identity`]: something other than this relay answered on a new TCP end.
const PORT_TAKEN: &str = "Another program answered on the SSH tunnel's local port";

/// Whether `ssh` reported that the server refused to open the forward to the relay socket.
fn channel_refused(stderr: &str) -> bool {
    stderr.lines().any(|line| line.contains("open failed"))
}

/// Why the server refused the forward: the relay files beside the socket tell a user outside the
/// connect group ([`RELAY_PERMISSION`]) from a relay that is not there or not running.
async fn diagnose_refused(target: &SshTarget) -> String {
    match ssh_cat(&id_argv(target)).await {
        Ok(_) => format!("SSH signed in, but the PandaOS relay did not answer on {}. Check that the relay is running on the server.", target.remote_socket()),
        Err(error) => error.unwrap_or_else(|| format!("SSH signed in, but the server has no PandaOS relay at {}. Check that it runs its own relay, and the relay socket under Advanced.", target.remote_socket())),
    }
}

/// Tests: makes `child` the tunnel to `target`, as if `ssh` had forwarded `socket` (a relay's
/// real tunnel socket) to a private Unix socket, after the same check.
#[cfg(all(test, unix))]
pub(crate) async fn adopt(target: &SshTarget, socket: PathBuf, child: tokio::process::Child) -> Result<Route> {
    let target = super::config::validate_ssh(target)?;
    let running = checked(&target, None, Some(socket), child, None, None).await?;
    let route = running.route.clone();
    let mut tunnels = tunnels().lock().await;
    tunnels.running.retain(|t| t.target != target);
    tunnels.running.push(running);
    Ok(route)
}

/// Whether the forward is up: the private Unix socket (only `ssh` can make it), else the port.
async fn ready(port: Option<u16>, local_socket: Option<&Path>) -> bool {
    match (local_socket, port) {
        #[cfg(unix)]
        (Some(socket), _) => tokio::net::UnixStream::connect(socket).await.is_ok(),
        #[cfg(not(unix))]
        (Some(_), _) => false,
        (None, Some(port)) => tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok(),
        (None, None) => false,
    }
}

/// The route for relay calls: the private Unix end once the relay answers there (only this
/// user's `ssh` can make that socket), or the TCP end once its `GET /v1/relay` id equals the id
/// file read over SSH (a check against mix-ups, not an impostor: the id is public).
/// Returns the route and, for the TCP end, the relay id it answered with ([`recheck`] compares it again).
async fn confirm_identity(target: &SshTarget, port: Option<u16>, local_socket: Option<PathBuf>) -> Result<(Route, Option<String>)> {
    if let Some(socket) = local_socket {
        let route = Route { base: UNIX_BASE.to_owned(), socket: Some(socket) };
        super::auth::relay_info_at(&route).await?;
        return Ok((route, None));
    }
    let tcp = Route::direct(format!("http://127.0.0.1:{}", port.unwrap_or_default()));
    let expected = read_id_over_ssh(target).await?;
    let seen = super::auth::relay_info_at(&tcp).await.map(|info| info.id).unwrap_or_default();
    if !ids_match(&expected, &seen) {
        super::diagnostics::record("tunnel.identity", "The local tunnel port answered as another relay");
        return Err(format!("{PORT_TAKEN}, so nothing was sent. Try connecting again."));
    }
    Ok((tcp, Some(seen)))
}

fn ids_match(expected: &str, seen: &str) -> bool {
    !expected.is_empty() && expected == seen
}

/// The relay id from the server's id file (`ssh … cat`), for a tunnel without a Unix end.
async fn read_id_over_ssh(target: &SshTarget) -> Result<String> {
    let id = match ssh_cat(&id_argv(target)).await {
        Ok(id) => id,
        Err(Some(error)) => return Err(error),
        Err(None) => return Err(format!("SSH signed in, but the server has no PandaOS relay id at {}. Check that it runs its own relay, and the relay socket under Advanced.", target.remote_id_file())),
    };
    super::auth::valid_relay_id(&id).map(str::to_owned).ok_or_else(|| "The server's relay id file is not readable.".to_string())
}

/// The relay's connect secret (`--secret-file`), read over SSH like the id. It never leaves this
/// computer and is never logged: `POST /v1/pair/start` carries only an HMAC of a relay nonce keyed
/// by it (`auth::connect_proof_mac`). None when the relay has no secret file (an older
/// PandaOS): pairing then still works, with a code on the approval page.
pub(crate) async fn read_secret(target: &SshTarget) -> Result<Option<String>> {
    let target = super::config::validate_ssh(target)?;
    let secret = match ssh_cat(&secret_argv(&target)).await {
        Ok(secret) => secret,
        Err(Some(error)) => return Err(error),
        Err(None) => return Ok(None),
    };
    valid_secret(&secret).map(|secret| Some(secret.to_owned())).ok_or_else(|| "The server's relay secret file is not readable.".to_string())
}

/// A connect secret: 43 base64url characters (256 bits).
fn valid_secret(secret: &str) -> Option<&str> {
    (secret.len() == 43 && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(secret)
}

/// Runs `ssh … cat <file>`: the trimmed content, `Err(None)` when the file does not exist, or
/// `Err(Some(why))` (an SSH failure, [`RELAY_PERMISSION`], [`SSH_MISSING`]).
async fn ssh_cat(args: &[String]) -> std::result::Result<String, Option<String>> {
    let mut command = tokio::process::Command::new(ssh_program());
    crate::child_env::sanitize(&mut command);
    command.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(READY, command.output()).await.map_err(|_| Some("The SSH connection to the server timed out.".to_string()))?.map_err(|e| Some(spawn_error(e)))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    Err(cat_failure(&String::from_utf8_lossy(&output.stderr), output.status.code()))
}

/// Why `ssh … cat` failed. `ssh` itself exits 255 (login, network, host key); otherwise the
/// remote `cat` failed: no such file (None), or a permission error, which means the SSH user is
/// not in the relay's connect group. The remote `cat` runs with `LC_ALL=C` ([`remote_cat`]), so
/// its `strerror` text is the C locale's whatever language the server is set to.
fn cat_failure(stderr: &str, code: Option<i32>) -> Option<String> {
    if code == Some(255) || code.is_none() {
        return Some(failure(stderr, code));
    }
    if stderr.contains("Permission denied") {
        return Some(relay_permission_error());
    }
    if stderr.contains("No such file") {
        return None;
    }
    Some(failure(stderr, code))
}

pub(super) fn ssh_program() -> &'static str {
    if cfg!(windows) {
        "ssh.exe"
    } else {
        "ssh"
    }
}

pub(super) fn spawn_error(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        kind_error(SSH_MISSING, "Connecting over SSH needs the ssh command, which was not found. Install OpenSSH (on Windows: Settings → Optional features → OpenSSH Client), then try again.")
    } else {
        format!("Could not start ssh: {e}")
    }
}

fn start_ssh(args: &[String]) -> Result<tokio::process::Child> {
    let mut command = tokio::process::Command::new(ssh_program());
    crate::child_env::sanitize(&mut command);
    command.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    command.spawn().map_err(spawn_error)
}

/// Keeps only the tail of stderr, so a chatty server can't fill the pipe or memory.
fn collect_stderr(child: &mut tokio::process::Child) -> Tail {
    use tokio::io::AsyncReadExt;
    let tail = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
    if let Some(mut stderr) = child.stderr.take() {
        let tail = tail.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                tail.extend_from_slice(&buf[..n]);
                let excess = tail.len().saturating_sub(STDERR_TAIL);
                tail.drain(..excess);
            }
        });
    }
    tail
}

/// A user-facing reason from `ssh`'s last stderr line (printable ASCII only). A host key stop
/// gets its kind ([`HOST_KEY_UNKNOWN`], [`HOST_KEY_CHANGED`]) so the dialog can confirm the key.
fn failure(stderr: &str, code: Option<i32>) -> String {
    if let Some(kind) = host_key_kind(stderr) {
        return kind_error(kind, if kind == HOST_KEY_CHANGED {
            "The server's SSH host key is not the one this computer saved, so SSH stopped before signing in."
        } else {
            "This computer has not seen the server's SSH host key yet, so SSH stopped before signing in."
        });
    }
    let last = stderr.lines().rev().map(|line| line.chars().filter(|c| (' '..='~').contains(c)).take(200).collect::<String>()).find(|line| !line.trim().is_empty());
    let hint = if super::server_setup::keys_refused(stderr) {
        " Check that ssh signs in to the server with your key, without a password prompt."
    } else {
        ""
    };
    match last {
        Some(line) => format!("SSH could not open the tunnel: {}.{hint}", line.trim().trim_end_matches('.')),
        None => format!("SSH could not open the tunnel (exit {}).{hint}", code.map_or("unknown".to_owned(), |c| c.to_string())),
    }
}

/// Which host key stop `ssh` reported, if any: a changed or revoked key, or one not known yet.
pub(super) fn host_key_kind(stderr: &str) -> Option<&'static str> {
    let changed = ["IDENTIFICATION HAS CHANGED", "has changed and you have requested strict checking", "REVOKED HOST KEY", "marked as revoked"];
    if changed.iter().any(|text| stderr.contains(text)) {
        Some(HOST_KEY_CHANGED)
    } else if stderr.contains("Host key verification failed") || stderr.contains("host key is known for") {
        Some(HOST_KEY_UNKNOWN)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
