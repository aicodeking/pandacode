//! A Colab runtime's Jupyter server, reached through its runtime proxy with the proxy token:
//! one persistent Python kernel per runtime (`/api/kernels`, messages over the kernel's
//! WebSocket channels, protocol 5.3), and files through the Contents API (`/api/contents`,
//! the same requests as `google-colab-cli`'s `contents.py`; the server's root is `/`).
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, Weak},
    time::Duration,
};
use tokio::time::Instant;
use tauri::Url;
use tokio_tungstenite::tungstenite::Message;

use super::store::SessionRecord;
use super::tunnel::{is_websocket_tls_error, open, proxy_base, wait_for_stop, Refused, WS_TLS_ERROR};
use super::{parse, send_text, Colab, Failure, CLIENT_AGENT};

type Result<T> = std::result::Result<T, String>;

const SERVICE: &str = "The Colab runtime";
/// Text kept per stream; a long training log keeps its end.
const TEXT_CAP: usize = 256 * 1024;
const IMAGES_MAX: usize = 8;
/// Raw bytes per Contents API save, so each request stays well under proxy limits.
const CHUNK: usize = 8 << 20;
/// The largest file moved through the Contents API.
pub const FILE_MAX: usize = 256 << 20;
/// Headless runs cannot answer Colab's own prompts (Drive mounts, auth, `input()`).
pub const INTERACTIVE: &str = "Interactive Colab prompts such as drive.mount() or auth are not supported in headless runs. Use a service account, gsutil or a public URL instead.";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KernelError {
    pub name: String,
    pub value: String,
    pub traceback: Vec<String>,
}

/// What one execution produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    /// `text/plain` of execute results (and of displays without an image).
    pub results: Vec<String>,
    /// PNG bytes of plots and other image displays.
    pub images: Vec<Vec<u8>>,
    pub error: Option<KernelError>,
    pub timed_out: bool,
    /// Whether interrupting the kernel after a timeout worked; `None` when no code was sent.
    pub interrupted: Option<bool>,
}

/// `{proxy}/api/<segments…>?authuser=0&colab-runtime-proxy-token=…[&params]`.
/// The proxy must be HTTPS on a Colab domain (`tunnel::proxy_base`): the token goes with it.
fn proxy_url(record: &SessionRecord, segments: &[&str], params: &[(&str, &str)]) -> Result<Url> {
    let mut url = proxy_base(&record.url)?;
    url.path_segments_mut().map_err(|_| "Google Colab sent an invalid runtime URL.".to_string())?.pop_if_empty().push("api").extend(segments);
    url.query_pairs_mut().append_pair("authuser", "0").append_pair("colab-runtime-proxy-token", &record.token).extend_pairs(params);
    Ok(url)
}

async fn call(record: &SessionRecord, method: reqwest::Method, url: Url, body: Option<Value>, limit: usize, timeout: Duration) -> std::result::Result<Value, Failure> {
    #[cfg(test)]
    let client = match tests::HTTPS_ROOT.try_with(Clone::clone) {
        Ok(root) => super::super::http::client_with_root(timeout, root),
        Err(_) => super::super::http::client(timeout),
    }?;
    #[cfg(not(test))]
    let client = super::super::http::client(timeout)?;
    let mut request = client.request(method, url).header("X-Colab-Client-Agent", CLIENT_AGENT).header("X-Colab-Runtime-Proxy-Token", &record.token).header(reqwest::header::ACCEPT, "application/json");
    if let Some(body) = body {
        request = request.json(&body);
    }
    parse(SERVICE, &send_text(SERVICE, request, limit).await?)
}

// Poll cancellation while the request is in flight. Dropping the future stops
// waiting locally, but a mutation already received by Jupyter can still finish.
async fn guarded<T>(
    deadline: Instant, running: &impl Fn() -> Result<()>, operation: impl std::future::Future<Output = T>,
) -> Result<T> {
    running()?;
    if Instant::now() >= deadline {
        return Err(crate::cloud::colab_tools::DEADLINE_ERROR.into());
    }
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => Err(crate::cloud::colab_tools::DEADLINE_ERROR.into()),
        error = wait_for_stop(running) => Err(error),
        result = operation => Ok(result),
    }
}

#[cfg(test)]
async fn ensure_kernel(record: &SessionRecord) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut submitted = false;
    match probe_kernel_guarded(record, deadline, &|| Ok(())).await? {
        Some(id) => Ok(id),
        None => create_kernel_guarded(record, deadline, &|| Ok(()), &mut submitted).await,
    }
}

pub(super) async fn probe_kernel_guarded(
    record: &SessionRecord, deadline: Instant, running: &impl Fn() -> Result<()>,
) -> Result<Option<String>> {
    running()?;
    let Some(id) = record.kernel_id.as_deref().filter(|id| valid_id(id)) else {
        return Ok(None);
    };
    let url = proxy_url(record, &["kernels", id], &[])?;
    let request = call(record, reqwest::Method::GET, url, None, 1 << 20, Duration::from_secs(30));
    match guarded(deadline, running, request).await? {
        Ok(_) => Ok(Some(id.to_string())),
        Err(Failure { status: Some(404), tls: false, .. }) => Ok(None),
        Err(failure) => Err(failure.message),
    }
}

pub(super) async fn create_kernel_guarded(
    record: &SessionRecord, deadline: Instant, running: &impl Fn() -> Result<()>, submitted: &mut bool,
) -> Result<String> {
    let url = proxy_url(record, &["kernels"], &[])?;
    let reply = guarded(deadline, running, async {
        *submitted = true;
        call(record, reqwest::Method::POST, url, Some(json!({"name": "python3"})), 1 << 20, Duration::from_secs(120)).await
    }).await?;
    if matches!(&reply, Err(Failure { connect: true, .. } | Failure { status: Some(400..500), tls: false, .. })) {
        // The request never reached Jupyter, or Jupyter refused it: no kernel was made.
        *submitted = false;
    }
    let reply = reply?;
    reply["id"].as_str().filter(|id| valid_id(id)).map(str::to_string).ok_or_else(|| "The Colab runtime did not start a kernel.".into())
}

/// The IDs of the runtime's kernels, read before a kernel POST so that a POST whose outcome
/// is unknown can be settled by what is new since then.
pub(super) async fn kernel_ids_guarded(
    record: &SessionRecord, deadline: Instant, running: &impl Fn() -> Result<()>,
) -> Result<Vec<String>> {
    let url = proxy_url(record, &["kernels"], &[])?;
    let request = call(record, reqwest::Method::GET, url, None, 1 << 20, Duration::from_secs(30));
    let reply = guarded(deadline, running, request).await?.map_err(String::from)?;
    let unreadable = || "The Colab runtime sent an unreadable kernel list.".to_string();
    reply.as_array().ok_or_else(unreadable)?.iter()
        .map(|kernel| kernel["id"].as_str().filter(|id| valid_id(id)).map(str::to_string).ok_or_else(unreadable))
        .collect()
}

/// The kernel an earlier POST of unknown outcome made: the one kernel in `now` that was not
/// in `before`. Kernels that were already there (such as the user's notebook in the browser)
/// are never adopted; none new means no kernel was made.
pub(super) fn new_kernel(before: &[String], now: &[String]) -> Result<Option<String>> {
    match now.iter().filter(|id| !before.contains(id)).collect::<Vec<_>>().as_slice() {
        [] => Ok(None),
        [id] => Ok(Some((*id).clone())),
        _ => Err("Colab could not confirm which kernel the previous request created. Run the code again to start a fresh kernel.".into()),
    }
}

/// Kernel IDs are UUIDs; anything else never goes into a URL path.
fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(test)]
async fn restart(record: &SessionRecord, kernel: &str) -> Result<()> {
    restart_guarded(record, kernel, Instant::now() + Duration::from_secs(120), &|| Ok(())).await
}

pub(super) async fn restart_guarded(record: &SessionRecord, kernel: &str, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<()> {
    let lock = execution_lock(&record.endpoint, kernel);
    let Some(_turn) = execution_turn(&lock, deadline, running).await? else {
        return Err("Timed out waiting for the Colab kernel.".into());
    };
    running()?;
    let url = proxy_url(record, &["kernels", kernel, "restart"], &[])?;
    let timed_out = || "Timed out restarting the Colab kernel.".to_string();
    if Instant::now() >= deadline {
        return Err(timed_out());
    }
    tokio::select! {
        biased;
        error = wait_for_stop(running) => Err(error),
        _ = tokio::time::sleep_until(deadline) => Err(timed_out()),
        result = call(record, reqwest::Method::POST, url, Some(json!({})), 1 << 20, Duration::from_secs(120)) => {
            result.map(|_| ()).map_err(String::from)
        }
    }
}

pub(crate) const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(15);

/// Whether the kernel accepted the interrupt.
async fn interrupt(record: &SessionRecord, kernel: &str) -> bool {
    match proxy_url(record, &["kernels", kernel, "interrupt"], &[]) {
        Ok(url) => call(record, reqwest::Method::POST, url, Some(json!({})), 1 << 20, INTERRUPT_TIMEOUT).await.is_ok(),
        Err(_) => false,
    }
}

/// `wss://<proxy>/api/kernels/<id>/channels?…`.
pub fn channels_url(record: &SessionRecord, kernel: &str, session: &str) -> Result<String> {
    let mut url = proxy_url(record, &["kernels", kernel, "channels"], &[("session_id", session)])?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).map_err(|_| "Google Colab sent an invalid runtime URL.".to_string())?;
    Ok(url.to_string())
}

pub fn execute_request(code: &str, msg_id: &str, session: &str) -> Value {
    json!({
        "header": {"msg_id": msg_id, "username": "pandacode", "session": session, "msg_type": "execute_request", "version": "5.3", "date": chrono::Utc::now().to_rfc3339()},
        "parent_header": {},
        "metadata": {},
        "content": {"code": code, "silent": false, "store_history": true, "user_expressions": {}, "allow_stdin": false, "stop_on_error": true},
        "channel": "shell",
        "buffers": [],
    })
}

/// Gathers the replies to one `execute_request`.
pub struct Collector {
    msg_id: String,
    pub output: Output,
}

fn push_capped(text: &mut String, more: &str) {
    text.push_str(more);
    if text.len() > TEXT_CAP {
        let cut = text.len() - TEXT_CAP;
        let boundary = (cut..text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(text.len());
        text.replace_range(..boundary, "");
    }
}

fn strip_ansi(text: &str) -> String {
    static ANSI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    ANSI.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;]*[A-Za-z]").expect("static regex")).replace_all(text, "").into_owned()
}

impl Collector {
    pub fn new(msg_id: &str) -> Self {
        Collector { msg_id: msg_id.to_string(), output: Output::default() }
    }

    /// Take one kernel message; true once the kernel is idle again after this request. A
    /// dead or restarting kernel (whoever's request it was) and prompts a headless run cannot
    /// answer end the wait at once with an error.
    pub fn feed(&mut self, message: &Value) -> Result<bool> {
        let kind = message["header"]["msg_type"].as_str().or(message["msg_type"].as_str()).unwrap_or_default();
        let content = &message["content"];
        if kind == "status" {
            match content["execution_state"].as_str() {
                Some("dead") => return Err("The Colab kernel died (often out of memory). Run the code again to start a new kernel.".into()),
                Some("restarting") => return Err("The Colab kernel restarted while the code ran (often out of memory). Run the code again.".into()),
                _ => {}
            }
        }
        let parent = message["parent_header"]["msg_id"].as_str().filter(|id| !id.is_empty());
        if matches!(kind, "colab_request" | "input_request") && parent.is_none_or(|id| id == self.msg_id) {
            return Err(INTERACTIVE.into());
        }
        if parent != Some(self.msg_id.as_str()) {
            return Ok(false);
        }
        match kind {
            "stream" => {
                let text = content["text"].as_str().unwrap_or_default();
                if content["name"] == "stderr" { push_capped(&mut self.output.stderr, text) } else { push_capped(&mut self.output.stdout, text) }
            }
            "execute_result" | "display_data" => {
                let data = &content["data"];
                let image = data["image/png"].as_str().and_then(|b64| STANDARD.decode(b64.split_whitespace().collect::<String>()).ok());
                let had_image = image.is_some();
                if let Some(png) = image.filter(|_| self.output.images.len() < IMAGES_MAX) {
                    self.output.images.push(png);
                }
                if let Some(text) = data["text/plain"].as_str().filter(|_| kind == "execute_result" || !had_image) {
                    self.output.results.push(text.chars().take(TEXT_CAP).collect());
                }
            }
            "error" => self.output.error = Some(kernel_error(content)),
            "execute_reply" if content["status"] == "error" && self.output.error.is_none() => self.output.error = Some(kernel_error(content)),
            "status" => return Ok(content["execution_state"] == "idle"),
            _ => {}
        }
        Ok(false)
    }
}

fn kernel_error(content: &Value) -> KernelError {
    KernelError {
        name: content["ename"].as_str().unwrap_or("Error").to_string(),
        value: content["evalue"].as_str().unwrap_or_default().to_string(),
        traceback: content["traceback"].as_array().into_iter().flatten().filter_map(Value::as_str).map(strip_ansi).take(200).collect(),
    }
}

/// The native tool checks the remaining budget before and after kernel setup.
pub(crate) fn execute_python_until(
    colab: &Colab,
    runtime: &str,
    code: &str,
    deadline: Instant,
    execution_deadline: impl Fn() -> Result<Instant>,
    running: impl Fn() -> Result<()>,
) -> Result<Output> {
    execution_deadline()?;
    let record = colab.runtime_until(runtime, deadline, &running)?;
    execution_deadline()?;
    let kernel = colab.kernel_guarded(&record, deadline, &running)?;
    super::super::http::block(execute_until(&record, &kernel, code, deadline, running, execution_deadline))
}

type ExecutionLock = tokio::sync::Mutex<()>;
type ExecutionLocks = HashMap<(String, String), Weak<ExecutionLock>>;
static EXECUTION_LOCKS: LazyLock<Mutex<ExecutionLocks>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn execution_lock(endpoint: &str, kernel: &str) -> Arc<ExecutionLock> {
    let mut locks = EXECUTION_LOCKS.lock().unwrap_or_else(|error| error.into_inner());
    let key = (endpoint.to_owned(), kernel.to_owned());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() > 0);
    let lock = Arc::new(ExecutionLock::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

async fn execution_turn<'a>(lock: &'a ExecutionLock, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<Option<tokio::sync::MutexGuard<'a, ()>>> {
    if Instant::now() >= deadline {
        return Ok(None);
    }
    tokio::select! {
        biased;
        error = wait_for_stop(running) => Err(error),
        _ = tokio::time::sleep_until(deadline) => Ok(None),
        turn = lock.lock() => Ok(Some(turn)),
    }
}

async fn execute_until(
    record: &SessionRecord, kernel: &str, code: &str, deadline: Instant, running: impl Fn() -> Result<()>,
    execution_deadline: impl Fn() -> Result<Instant>,
) -> Result<Output> {
    running()?;
    let lock = execution_lock(&record.endpoint, kernel);
    let Some(_turn) = execution_turn(&lock, deadline, &running).await? else {
        return Ok(Output { timed_out: true, ..Output::default() });
    };
    execution_deadline()?;
    let session = uuid::Uuid::new_v4().simple().to_string();
    let url = channels_url(record, kernel, &session)?;
    let mut submitted = false;
    let request = ExecutionRequest {
        url: &url,
        headers: &[("X-Colab-Runtime-Proxy-Token", &record.token)],
        code,
        session: &session,
    };
    let output = execute_at_until(request, deadline, &running, &execution_deadline, &mut submitted).await;
    let needs_interrupt = match &output {
        Ok(output) => output.timed_out,
        Err(_) => true,
    };
    if !(submitted && needs_interrupt) {
        return output;
    }
    let interrupted = tokio::time::timeout(INTERRUPT_TIMEOUT, interrupt(record, kernel)).await.unwrap_or(false);
    output.map(|output| Output { interrupted: Some(interrupted), ..output })
}

#[cfg(test)]
async fn execute_at(url: &str, headers: &[(&str, &str)], code: &str, session: &str, timeout: Duration) -> Result<Output> {
    let mut submitted = false;
    let deadline = Instant::now() + timeout;
    let request = ExecutionRequest { url, headers, code, session };
    execute_at_until(request, deadline, &|| Ok(()), &|| Ok(deadline), &mut submitted).await
}

struct ExecutionRequest<'a> {
    url: &'a str,
    headers: &'a [(&'a str, &'a str)],
    code: &'a str,
    session: &'a str,
}

async fn execute_at_until(
    request: ExecutionRequest<'_>,
    deadline: Instant,
    running: &impl Fn() -> Result<()>, execution_deadline: &impl Fn() -> Result<Instant>, submitted: &mut bool,
) -> Result<Output> {
    running()?;
    let mut collector = Collector::new(&uuid::Uuid::new_v4().simple().to_string());
    let result = tokio::select! {
        biased;
        error = wait_for_stop(running) => return Err(error),
        result = tokio::time::timeout_at(deadline, collect(request, running, execution_deadline, submitted, &mut collector)) => result,
    };
    match result {
        Ok(result) => result?,
        Err(_) => collector.output.timed_out = true,
    }
    Ok(collector.output)
}

async fn collect(
    request: ExecutionRequest<'_>, running: &impl Fn() -> Result<()>,
    execution_deadline: &impl Fn() -> Result<Instant>, submitted: &mut bool, collector: &mut Collector,
) -> Result<()> {
    let mut socket = open(request.url, request.headers).await.map_err(|refused| match refused {
        Refused::Status(404, _) => "The Colab kernel is gone. Try again to start a new one.".to_string(),
        Refused::Status(status, _) => format!("The Colab runtime refused the kernel connection (HTTP {status})."),
        Refused::Tls => WS_TLS_ERROR.into(),
        Refused::Other(message) => message,
    })?;
    running()?;
    let deadline = execution_deadline()?;
    if Instant::now() >= deadline {
        collector.output.timed_out = true;
        return Ok(());
    }
    let execution = async {
        running()?;
        // Once the send begins, cancellation cannot tell whether the kernel received it.
        *submitted = true;
        socket.send(Message::text(execute_request(request.code, &collector.msg_id, request.session).to_string())).await.map_err(|error| if is_websocket_tls_error(&error) { WS_TLS_ERROR } else { "Could not send code to the Colab kernel." }.to_string())?;
        loop {
            let next = socket.next().await;
            let text = match next {
                Some(Ok(Message::Text(text))) => text.to_string(),
                Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                Some(Ok(Message::Close(_))) | None => return Err("The Colab kernel connection closed before the code finished.".into()),
                Some(Ok(_)) => continue,
                Some(Err(error)) if is_websocket_tls_error(&error) => return Err(WS_TLS_ERROR.into()),
                Some(Err(_)) => return Err("The Colab kernel connection failed.".into()),
            };
            let Ok(message) = serde_json::from_str::<Value>(&text) else { continue };
            if collector.feed(&message)? {
                return Ok(());
            }
        }
    };
    match tokio::time::timeout_at(deadline, execution).await {
        Ok(result) => result,
        Err(_) => {
            collector.output.timed_out = true;
            Ok(())
        }
    }
}

/// A remote path as the Contents API wants it: relative to `/`, no `..`.
pub fn contents_path(remote: &str) -> Result<String> {
    let trimmed = remote.trim().trim_matches('/');
    if remote.contains('\0') || trimmed.split('/').any(|part| part == "..") || remote.len() > 4096 {
        return Err("Use an absolute runtime path such as /content/data.csv.".into());
    }
    Ok(trimmed.split('/').filter(|part| !part.is_empty() && *part != ".").collect::<Vec<_>>().join("/"))
}

fn contents_url(record: &SessionRecord, remote: &str, params: &[(&str, &str)]) -> Result<Url> {
    let path = contents_path(remote)?;
    let mut segments = vec!["contents"];
    segments.extend(path.split('/').filter(|part| !part.is_empty()));
    proxy_url(record, &segments, params)
}

fn missing(remote: &str) -> impl Fn(Failure) -> String + '_ {
    move |failure| {
        if failure.status == Some(404) && !failure.tls {
            format!("{remote} does not exist on the Colab runtime.")
        } else {
            failure.message
        }
    }
}

/// A folder's entries (name, path, type, size, modified).
#[cfg(test)]
pub async fn list(record: &SessionRecord, remote: &str) -> Result<Value> {
    list_guarded(record, remote, Instant::now() + Duration::from_secs(60), &|| Ok(())).await
}

pub(crate) async fn list_guarded(record: &SessionRecord, remote: &str, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<Value> {
    let request = call(record, reqwest::Method::GET, contents_url(record, remote, &[])?, None, 16 << 20, Duration::from_secs(60));
    let reply = guarded(deadline, running, request).await?.map_err(missing(remote))?;
    Ok(summarize(&reply))
}

pub fn summarize(reply: &Value) -> Value {
    let entry = |item: &Value| json!({"name": item["name"], "path": format!("/{}", item["path"].as_str().unwrap_or_default()), "type": item["type"], "size": item["size"], "modified": item["last_modified"]});
    match reply["content"].as_array() {
        Some(items) if reply["type"] == "directory" => json!({"path": format!("/{}", reply["path"].as_str().unwrap_or_default()), "type": "directory", "entries": items.iter().map(entry).collect::<Vec<_>>()}),
        _ => entry(reply),
    }
}

/// The save requests for a file: one, or numbered chunks with the last as -1 (Jupyter's
/// large-file protocol: chunk 1 creates, later chunks append).
pub fn upload_bodies(bytes: &[u8], remote: &str) -> Result<Vec<Value>> {
    let path = contents_path(remote)?;
    let name = path.rsplit('/').next().filter(|n| !n.is_empty()).ok_or("Name the file to write, such as /content/data.csv.")?.to_string();
    let pieces: Vec<&[u8]> = if bytes.is_empty() { vec![&[][..]] } else { bytes.chunks(CHUNK).collect() };
    let count = pieces.len();
    Ok(pieces.into_iter().enumerate().map(|(index, piece)| {
        let chunk: i64 = if count > 1 && index + 1 == count { -1 } else { index as i64 + 1 };
        json!({"name": name, "path": path, "type": "file", "format": "base64", "content": STANDARD.encode(piece), "chunk": chunk})
    }).collect())
}

/// The folders above a file, outermost first (`a/b/c.txt` → `a`, `a/b`).
pub fn parent_dirs(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    (1..parts.len()).map(|n| parts[..n].join("/")).collect()
}

/// Make the file's folder when it is missing (the Contents API will not), outermost
/// first; saving a folder that exists changes nothing.
async fn ensure_parents(record: &SessionRecord, remote: &str, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<()> {
    let dirs = parent_dirs(&contents_path(remote)?);
    let Some(parent) = dirs.last() else { return Ok(()) };
    let probe = call(record, reqwest::Method::GET, contents_url(record, parent, &[("content", "0")])?, None, 1 << 20, Duration::from_secs(60));
    let probe = guarded(deadline, running, probe).await?;
    match probe {
        Ok(reply) if reply["type"] == "directory" => return Ok(()),
        Ok(_) => return Err(format!("/{parent} is a file on the Colab runtime, not a folder.")),
        Err(Failure { status: Some(404), tls: false, .. }) => {}
        Err(failure) => return Err(failure.message),
    }
    for dir in &dirs {
        let body = json!({"type": "directory"});
        let request = call(record, reqwest::Method::PUT, contents_url(record, dir, &[])?, Some(body), 1 << 20, Duration::from_secs(60));
        guarded(deadline, running, request).await?.map_err(|failure| format!("Could not create /{dir} on the Colab runtime: {}", failure.message))?;
    }
    Ok(())
}

#[cfg(test)]
pub async fn upload(record: &SessionRecord, bytes: &[u8], remote: &str) -> Result<()> {
    upload_guarded(record, bytes, remote, Instant::now() + Duration::from_secs(600), &|| Ok(())).await
}

pub(crate) async fn upload_guarded(record: &SessionRecord, bytes: &[u8], remote: &str, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<()> {
    running()?;
    if bytes.len() > FILE_MAX {
        return Err(format!("Files over {} MiB do not go through the Contents API; use pandacode_colab_exec with curl or gsutil instead.", FILE_MAX >> 20));
    }
    ensure_parents(record, remote, deadline, running).await?;
    let url = contents_url(record, remote, &[])?;
    for body in upload_bodies(bytes, remote)? {
        let request = call(record, reqwest::Method::PUT, url.clone(), Some(body), 1 << 20, Duration::from_secs(600));
        guarded(deadline, running, request).await?.map_err(missing(remote))?;
    }
    Ok(())
}

pub fn decode_download(reply: &Value) -> Result<Vec<u8>> {
    if reply["type"] == "directory" {
        return Err("That path is a folder; list it, or download one file at a time.".into());
    }
    let content = &reply["content"];
    match reply["format"].as_str() {
        Some("base64") => STANDARD.decode(content.as_str().unwrap_or_default().split_whitespace().collect::<String>()).map_err(|_| "The Colab runtime sent a file PandaCode could not read.".into()),
        Some("json") => serde_json::to_vec_pretty(content).map_err(|e| e.to_string()),
        _ => Ok(content.as_str().map_or_else(|| content.to_string(), str::to_string).into_bytes()),
    }
}

/// The file's exact bytes: `type=file&format=base64` makes Jupyter send notebooks and text
/// as stored, never re-serialized.
#[cfg(test)]
pub async fn download(record: &SessionRecord, remote: &str) -> Result<Vec<u8>> {
    download_guarded(record, remote, Instant::now() + Duration::from_secs(600), &|| Ok(())).await
}

pub(crate) async fn download_guarded(record: &SessionRecord, remote: &str, deadline: Instant, running: &impl Fn() -> Result<()>) -> Result<Vec<u8>> {
    let url = contents_url(record, remote, &[("type", "file"), ("format", "base64"), ("content", "1")])?;
    let request = call(record, reqwest::Method::GET, url, None, FILE_MAX / 3 * 4 + (1 << 20), Duration::from_secs(600));
    let reply = guarded(deadline, running, request).await?.map_err(missing(remote))?;
    decode_download(&reply)
}

#[cfg(test)]
async fn delete(record: &SessionRecord, remote: &str) -> Result<()> {
    delete_guarded(record, remote, Instant::now() + Duration::from_secs(60), &|| Ok(())).await
}

pub(crate) async fn delete_guarded(
    record: &SessionRecord, remote: &str, deadline: Instant, running: &impl Fn() -> Result<()>,
) -> Result<()> {
    let request = call(record, reqwest::Method::DELETE, contents_url(record, remote, &[])?, None, 1 << 20, Duration::from_secs(60));
    guarded(deadline, running, request).await?.map(|_| ()).map_err(missing(remote))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::http::mock;

    tokio::task_local! {
        pub(super) static HTTPS_ROOT: reqwest::Certificate;
    }

    fn record(url: &str) -> SessionRecord {
        SessionRecord { endpoint: "gpu-t4-s-1".into(), url: url.into(), token: "proxy/tok".into(), ..SessionRecord::default() }
    }

    #[tokio::test]
    async fn kernel_websocket_reports_tls_without_exposing_credentials() {
        let (base, _) = mock::serve_https_raw(|_, _| Vec::new());
        let record = record(&base);
        let url = channels_url(&record, "kernel-1", "session-1").unwrap();
        let result = execute_at(&url, &[("X-Colab-Runtime-Proxy-Token", &record.token)], "pass", "session-1", Duration::from_secs(5)).await;
        assert_eq!(result.err().unwrap(), WS_TLS_ERROR);
    }

    #[tokio::test]
    async fn restart_deadline_includes_the_in_flight_post() {
        let (received, request) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let (base, _) = mock::serve(move |req, _| {
            let _ = received.send((req.method.clone(), req.path.clone()));
            let _ = released.recv_timeout(Duration::from_secs(20));
            (200, "{}")
        });
        let record = record(&base);
        let start = Instant::now();
        let result = restart_guarded(&record, "kernel-1", start + Duration::from_secs(2), &|| Ok(())).await;
        let elapsed = start.elapsed();
        let _ = release.send(());
        let (method, path) = request.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(method, "POST");
        assert_eq!(path.split('?').next(), Some("/api/kernels/kernel-1/restart"));
        assert_eq!(result.unwrap_err(), "Timed out restarting the Colab kernel.");
        // The server holds the POST for 20 s: only the deadline ends the call this soon.
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    }

    fn https_not_found() -> (String, mock::Seen) {
        mock::serve_https_mid_body_tls_corruption(|_, _| {
            (b"HTTP/1.1 404 Not Found\r\nContent-Length: 200\r\nConnection: close\r\n\r\npartial".to_vec(), true)
        })
    }

    #[tokio::test]
    async fn kernel_probe_404_with_tls_corruption_does_not_create_a_kernel() {
        let (base, seen) = https_not_found();
        let record = SessionRecord { kernel_id: Some("old".into()), ..record(&base) };
        let result = HTTPS_ROOT.scope(mock::loopback_root_cert(), ensure_kernel(&record)).await;
        let log = seen.lock().unwrap();
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0].method, "GET");
        assert_eq!(log[0].path.split('?').next(), Some("/api/kernels/old"));
        assert_eq!(result.unwrap_err(), "The Colab runtime request failed (TLS error).");
    }

    #[tokio::test]
    async fn stopped_kernel_probe_does_not_create_a_kernel() {
        let (base, seen) = mock::serve(|_, _| -> (u16, String) {
            (404, r#"{"message":"Kernel does not exist"}"#.into())
        });
        let record = SessionRecord { kernel_id: Some("old".into()), ..record(&base) };
        let running = || {
            if seen.lock().unwrap().is_empty() {
                Ok(())
            } else {
                Err("Task has stopped.".into())
            }
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(probe_kernel_guarded(&record, deadline, &|| Ok(())).await.unwrap(), None);
        let mut submitted = false;
        assert_eq!(create_kernel_guarded(&record, deadline, &running, &mut submitted).await.unwrap_err(), "Task has stopped.");
        assert!(!submitted);
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
    }

    #[tokio::test]
    async fn stalled_contents_put_obeys_cancellation_and_deadline() {
        use std::cell::Cell;
        use tokio::io::{AsyncBufReadExt, BufReader};

        for cancel in [true, false] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let record = record(&format!("http://{}", listener.local_addr().unwrap()));
            let received = Cell::new(false);
            let server = async {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut request = String::new();
                stream.read_line(&mut request).await.unwrap();
                assert!(request.starts_with("PUT /api/contents/file.txt?"));
                received.set(true);
                std::future::pending::<()>().await;
            };
            let deadline = Instant::now() + Duration::from_secs(if cancel { 10 } else { 1 });
            let running = || {
                if cancel && received.get() {
                    return Err("Task has stopped.".into());
                }
                Ok(())
            };
            let upload = upload_guarded(&record, b"file", "/file.txt", deadline, &running);
            let result = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::select! {
                    result = upload => result,
                    () = server => unreachable!(),
                }
            }).await.unwrap();
            assert!(received.get());
            let expected = if cancel { "Task has stopped." } else { crate::cloud::colab_tools::DEADLINE_ERROR };
            assert_eq!(result.unwrap_err(), expected);
        }
    }

    #[tokio::test]
    async fn expired_deadline_does_not_take_an_available_kernel_lock() {
        let lock = ExecutionLock::new(());
        let deadline = Instant::now() - Duration::from_secs(1);
        assert!(execution_turn(&lock, deadline, &|| Ok(())).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn parent_probe_404_with_tls_corruption_does_not_write_to_the_runtime() {
        let (base, seen) = https_not_found();
        let record = record(&base);
        let result = HTTPS_ROOT.scope(
            mock::loopback_root_cert(),
            upload(&record, b"file", "/content/subdir/file.txt"),
        ).await;
        let log = seen.lock().unwrap();
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!(log[0].method, "GET");
        assert_eq!(log[0].path.split('?').next(), Some("/api/contents/content/subdir"));
        assert_eq!(result.unwrap_err(), "The Colab runtime request failed (TLS error).");
    }

    #[tokio::test]
    async fn contents_404_with_tls_corruption_reports_tls_for_list_download_and_delete() {
        let (base, seen) = https_not_found();
        let record = record(&base);
        HTTPS_ROOT.scope(mock::loopback_root_cert(), async {
            for error in [
                list(&record, "/content").await.unwrap_err(),
                download(&record, "/content/file.txt").await.unwrap_err(),
                delete(&record, "/content/file.txt").await.unwrap_err(),
            ] {
                assert_eq!(error, "The Colab runtime request failed (TLS error).");
            }
        }).await;
        let log = seen.lock().unwrap();
        assert_eq!(log.iter().map(|r| r.method.as_str()).collect::<Vec<_>>(), ["GET", "GET", "DELETE"]);
    }
    fn reply(kind: &str, parent: &str, content: Value) -> Value {
        json!({"header": {"msg_type": kind}, "parent_header": {"msg_id": parent}, "content": content})
    }

    #[test]
    fn builds_proxy_urls_with_the_token() {
        let r = record("https://8080-gpu.prod.colab.dev");
        assert_eq!(proxy_url(&r, &["kernels"], &[]).unwrap().as_str(), "https://8080-gpu.prod.colab.dev/api/kernels?authuser=0&colab-runtime-proxy-token=proxy%2Ftok");
        assert_eq!(channels_url(&r, "k-1", "s1").unwrap(), "wss://8080-gpu.prod.colab.dev/api/kernels/k-1/channels?authuser=0&colab-runtime-proxy-token=proxy%2Ftok&session_id=s1");
        assert_eq!(contents_url(&r, "/content/my file.txt", &[]).unwrap().path(), "/api/contents/content/my%20file.txt");
        assert!(proxy_url(&record("file:///etc"), &["kernels"], &[]).is_err());
        assert!(proxy_url(&record("https://attacker.example"), &["kernels"], &[]).is_err(), "the proxy token never leaves Colab's domains");
    }

    #[test]
    fn execute_requests_follow_protocol_5_3() {
        let request = execute_request("print(1)", "m1", "s1");
        assert_eq!(request["header"]["msg_type"], "execute_request");
        assert_eq!(request["header"]["version"], "5.3");
        assert_eq!(request["content"]["code"], "print(1)");
        assert_eq!(request["channel"], "shell");
    }

    #[test]
    fn collects_streams_results_images_and_errors_for_its_own_request() {
        let png = STANDARD.encode(b"\x89PNG fake");
        let mut collector = Collector::new("m1");
        assert!(!collector.feed(&reply("stream", "other", json!({"name": "stdout", "text": "not mine"}))).unwrap());
        assert!(!collector.feed(&reply("status", "other", json!({"execution_state": "idle"}))).unwrap());
        assert!(!collector.feed(&reply("input_request", "other", json!({"prompt": "?"}))).unwrap(), "another client's prompt");
        for message in [
            reply("status", "m1", json!({"execution_state": "busy"})),
            reply("stream", "m1", json!({"name": "stdout", "text": "loss 0.1\n"})),
            reply("stream", "m1", json!({"name": "stderr", "text": "warning\n"})),
            reply("display_data", "m1", json!({"data": {"image/png": format!("{}\n", png), "text/plain": "<Figure>"}})),
            reply("execute_result", "m1", json!({"data": {"text/plain": "42"}})),
            reply("error", "m1", json!({"ename": "ValueError", "evalue": "bad", "traceback": ["\u{1b}[31mValueError\u{1b}[0m: bad"]})),
        ] {
            assert!(!collector.feed(&message).unwrap());
        }
        assert!(collector.feed(&reply("status", "m1", json!({"execution_state": "idle"}))).unwrap());
        let output = collector.output;
        assert_eq!(output.stdout, "loss 0.1\n");
        assert_eq!(output.stderr, "warning\n");
        assert_eq!(output.images, vec![b"\x89PNG fake".to_vec()]);
        assert_eq!(output.results, vec!["42".to_string()]);
        assert_eq!(output.error.unwrap().traceback, vec!["ValueError: bad".to_string()]);
    }

    #[test]
    fn dead_kernels_and_interactive_prompts_end_the_wait() {
        let mut collector = Collector::new("m1");
        // Jupyter reports a dead kernel without our request as its parent.
        assert!(collector.feed(&reply("status", "", json!({"execution_state": "dead"}))).unwrap_err().contains("kernel died"));
        assert!(collector.feed(&reply("status", "other", json!({"execution_state": "restarting"}))).unwrap_err().contains("restarted"));
        assert_eq!(collector.feed(&reply("colab_request", "m1", json!({"request": {"authType": "dfs_ephemeral"}}))).unwrap_err(), INTERACTIVE);
        assert_eq!(collector.feed(&json!({"msg_type": "colab_request", "content": {}})).unwrap_err(), INTERACTIVE);
        assert_eq!(collector.feed(&reply("input_request", "m1", json!({"prompt": "Enter code"}))).unwrap_err(), INTERACTIVE);
    }

    #[test]
    fn parent_folders_are_listed_outermost_first() {
        assert_eq!(parent_dirs("content/a/b/c.txt"), vec!["content", "content/a", "content/a/b"]);
        assert!(parent_dirs("top.txt").is_empty());
    }

    #[tokio::test]
    async fn uploads_create_missing_folders_first() {
        let (base, seen) = mock::serve(|request, _| -> (u16, String) {
            match (request.method.as_str(), request.path.split('?').next().unwrap()) {
                ("GET", "/api/contents/content/new/deep") => (404, r#"{"message":"No such file"}"#.into()),
                ("PUT", _) => (201, r#"{"type":"directory"}"#.into()),
                ("GET", "/api/contents/content/file.txt") => (200, r#"{"type":"file"}"#.into()),
                _ => (500, "{}".into()),
            }
        });
        let r = record(&base);
        upload(&r, b"x", "/content/new/deep/a.txt").await.unwrap();
        assert!(upload(&r, b"x", "/content/file.txt/a.txt").await.unwrap_err().contains("is a file"));
        let log = seen.lock().unwrap();
        let puts: Vec<(&str, Value)> = log.iter().filter(|r| r.method == "PUT").map(|r| (r.path.split('?').next().unwrap(), serde_json::from_str(&r.body).unwrap())).collect();
        let paths: Vec<&str> = puts.iter().map(|(path, _)| *path).collect();
        assert_eq!(paths, ["/api/contents/content", "/api/contents/content/new", "/api/contents/content/new/deep", "/api/contents/content/new/deep/a.txt"]);
        assert_eq!(puts[0].1, json!({"type": "directory"}));
        assert_eq!(puts[3].1["type"], "file");
    }

    #[tokio::test]
    async fn an_interactive_prompt_fails_fast_over_the_websocket() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = server.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let Some(Ok(Message::Text(text))) = socket.next().await else { return };
            let request: Value = serde_json::from_str(&text).unwrap();
            let id = request["header"]["msg_id"].as_str().unwrap().to_string();
            socket.send(Message::text(reply("colab_request", &id, json!({"request": {"authType": "dfs_ephemeral"}})).to_string())).await.unwrap();
            while socket.next().await.is_some() {}
        });
        let started = Instant::now();
        let error = execute_at(&format!("ws://{address}/k"), &[], "from google.colab import drive; drive.mount('/content/drive')", "s", Duration::from_secs(30)).await.unwrap_err();
        assert_eq!(error, INTERACTIVE);
        assert!(started.elapsed() < Duration::from_secs(5), "no waiting out the timeout");
    }

    #[test]
    fn long_streams_keep_their_end() {
        let mut text = String::new();
        push_capped(&mut text, &"é".repeat(TEXT_CAP));
        push_capped(&mut text, "end");
        assert!(text.len() <= TEXT_CAP && text.ends_with("end"));
    }

    #[test]
    fn contents_paths_stay_rooted_and_uploads_chunk() {
        assert_eq!(contents_path("/content/a/b.csv").unwrap(), "content/a/b.csv");
        assert_eq!(contents_path("/content/./x//y").unwrap(), "content/x/y");
        assert!(contents_path("/content/../etc/passwd").is_err());
        let small = upload_bodies(b"hi", "/content/x.txt").unwrap();
        assert_eq!(small.len(), 1);
        assert_eq!(small[0]["chunk"], 1);
        assert_eq!(small[0]["name"], "x.txt");
        assert_eq!(small[0]["content"], "aGk=");
        let big = upload_bodies(&vec![1u8; CHUNK * 2 + 1], "/content/big.bin").unwrap();
        assert_eq!(big.iter().map(|b| b["chunk"].as_i64().unwrap()).collect::<Vec<_>>(), vec![1, 2, -1]);
        assert!(upload_bodies(b"x", "/").is_err());
    }

    #[test]
    fn decodes_downloads_by_format() {
        assert_eq!(decode_download(&json!({"type": "file", "format": "base64", "content": "aGk="})).unwrap(), b"hi");
        assert_eq!(decode_download(&json!({"type": "file", "format": "text", "content": "plain"})).unwrap(), b"plain");
        assert!(decode_download(&json!({"type": "notebook", "format": "json", "content": {"cells": []}})).unwrap().starts_with(b"{"));
        assert!(decode_download(&json!({"type": "directory", "content": []})).is_err());
    }

    #[tokio::test]
    async fn kernels_and_contents_go_through_the_proxy() {
        let (base, seen) = mock::serve(|request, _| -> (u16, String) {
            match (request.method.as_str(), request.path.split('?').next().unwrap()) {
                ("GET", "/api/kernels/old") => (404, r#"{"message":"Kernel does not exist"}"#.into()),
                ("POST", "/api/kernels") => (201, r#"{"id":"4c5d-new","name":"python3"}"#.into()),
                ("POST", "/api/kernels/4c5d-new/restart") => (200, r#"{"id":"4c5d-new"}"#.into()),
                ("GET", "/api/contents/content") => (200, r#"{"type":"directory","path":"content","content":[{"name":"a.csv","path":"content/a.csv","type":"file","size":3,"last_modified":"2026-01-01"}]}"#.into()),
                ("GET", "/api/contents/content/a.csv") => (200, r#"{"type":"file","format":"base64","content":"YWJj"}"#.into()),
                ("GET", "/api/contents/content/missing") => (404, r#"{"message":"No such file"}"#.into()),
                ("PUT", "/api/contents/content/b.txt") => (201, r#"{"type":"file"}"#.into()),
                ("DELETE", "/api/contents/content/b.txt") => (204, String::new()),
                _ => (500, "{}".into()),
            }
        });
        let r = SessionRecord { kernel_id: Some("old".into()), ..record(&base) };
        let kernel = ensure_kernel(&r).await.unwrap();
        assert_eq!(kernel, "4c5d-new");
        restart(&r, &kernel).await.unwrap();
        let listing = list(&r, "/content").await.unwrap();
        assert_eq!(listing["entries"][0]["path"], "/content/a.csv");
        assert_eq!(download(&r, "/content/a.csv").await.unwrap(), b"abc");
        assert!(download(&r, "/content/missing").await.unwrap_err().contains("does not exist"));
        upload(&r, b"hello", "/content/b.txt").await.unwrap();
        delete(&r, "/content/b.txt").await.unwrap();
        let log = seen.lock().unwrap();
        assert!(log.iter().all(|request| request.path.contains("colab-runtime-proxy-token=proxy%2Ftok") && request.path.contains("authuser=0")));
        assert!(log.iter().all(|request| request.headers.iter().any(|(n, v)| n == "x-colab-runtime-proxy-token" && v == "proxy/tok")));
        let put = log.iter().find(|request| request.method == "PUT").unwrap();
        let body: Value = serde_json::from_str(&put.body).unwrap();
        assert_eq!((body["format"].as_str(), body["content"].as_str(), body["path"].as_str()), (Some("base64"), Some("aGVsbG8="), Some("content/b.txt")));
        let get = log.iter().find(|request| request.path.starts_with("/api/contents/content/a.csv?")).unwrap();
        assert!(get.path.contains("type=file") && get.path.contains("format=base64") && get.path.contains("content=1"), "{}", get.path);
    }

    #[tokio::test]
    async fn executes_over_the_kernel_websocket_until_idle() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = server.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let Some(Ok(Message::Text(text))) = socket.next().await else { return };
            let request: Value = serde_json::from_str(&text).unwrap();
            let id = request["header"]["msg_id"].as_str().unwrap().to_string();
            let png = STANDARD.encode(b"PNG");
            for message in [
                reply("status", &id, json!({"execution_state": "busy"})),
                reply("stream", "someone-else", json!({"name": "stdout", "text": "ignored"})),
                reply("stream", &id, json!({"name": "stdout", "text": "hello\n"})),
                reply("display_data", &id, json!({"data": {"image/png": png}})),
                reply("execute_result", &id, json!({"data": {"text/plain": "3"}})),
                reply("status", &id, json!({"execution_state": "idle"})),
            ] {
                socket.send(Message::text(message.to_string())).await.unwrap();
            }
            let _ = socket.next().await;
        });
        let output = execute_at(&format!("ws://{address}/api/kernels/k/channels"), &[], "print('hello'); 1+2", "s", Duration::from_secs(10)).await.unwrap();
        assert_eq!(output.stdout, "hello\n");
        assert_eq!(output.results, vec!["3".to_string()]);
        assert_eq!(output.images, vec![b"PNG".to_vec()]);
        assert!(!output.timed_out);
    }

    #[tokio::test]
    async fn cancellation_interrupts_submitted_python() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let record = record(&format!("http://{}", listener.local_addr().unwrap()));
        let stopped = std::sync::Arc::new(AtomicBool::new(false));
        let server_stopped = stopped.clone();
        let lock = execution_lock(&record.endpoint, "kernel");
        let server = async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let request = socket.next().await.unwrap().unwrap();
            assert!(request.to_text().unwrap().contains("execute_request"));
            server_stopped.store(true, Ordering::SeqCst);

            let (stream, _) = listener.accept().await.unwrap();
            let mut http = BufReader::new(stream);
            let mut request_line = String::new();
            http.read_line(&mut request_line).await.unwrap();
            assert!(request_line.starts_with("POST /api/kernels/kernel/interrupt?"));
            assert!(lock.try_lock().is_err(), "the next execution must wait for the interrupt response");
            loop {
                let mut header = String::new();
                if http.read_line(&mut header).await.unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            http.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await.unwrap();
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        let execution = execute_until(&record, "kernel", "while True: pass", deadline, || {
            if stopped.load(Ordering::SeqCst) {
                Err("Task has stopped.".into())
            } else {
                Ok(())
            }
        }, || Ok(deadline));
        let (output, ()) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(execution, server) }).await.unwrap();
        assert_eq!(output.unwrap_err(), "Task has stopped.");
    }

    #[tokio::test]
    async fn insufficient_budget_after_handshake_sends_no_code() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/api/kernels/k/channels", listener.local_addr().unwrap());
        let server = async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            assert!(!matches!(socket.next().await, Some(Ok(Message::Text(_)))));
        };
        let mut submitted = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        let request = ExecutionRequest { url: &url, headers: &[], code: "print(1)", session: "session" };
        let execution = execute_at_until(request, deadline, &|| Ok(()),
            &|| Err("execution no longer fits".into()), &mut submitted);
        let (output, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(execution, server)
        }).await.unwrap();
        assert_eq!(output.unwrap_err(), "execution no longer fits");
        assert!(!submitted);
    }

    #[tokio::test]
    async fn a_stalled_websocket_handshake_counts_against_the_deadline() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = async {
            let (_stream, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        };
        let url = format!("ws://{address}/k");
        let mut submitted = false;
        let deadline = Instant::now() + Duration::from_millis(100);
        let running = || Ok(());
        let execution_deadline = || Ok(deadline);
        let request = ExecutionRequest { url: &url, headers: &[], code: "print(1)", session: "s" };
        let execution = execute_at_until(request, deadline, &running, &execution_deadline, &mut submitted);
        let output = tokio::select! {
            output = execution => output.unwrap(),
            () = server => unreachable!(),
        };
        assert!(output.timed_out);
        assert!(!submitted);
    }

    #[tokio::test]
    async fn a_silent_kernel_times_out() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = server.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            while socket.next().await.is_some() {}
        });
        let output = execute_at(&format!("ws://{address}/k"), &[], "while True: pass", "s", Duration::from_millis(200)).await.unwrap();
        assert!(output.timed_out);
    }
}
