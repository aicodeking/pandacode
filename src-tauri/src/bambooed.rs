//! Bambooed (https://bambooed.ai), the user's model gateway: one-click sign-in and the key.
//!
//! Sign-in listens on `127.0.0.1:<random port>`, opens `<base>/connect?client=pandacode&port=..&state=..`
//! in the system browser and waits up to 10 minutes for Bambooed to send the browser back to
//! `GET /bambooed/callback?state=..&key=..`. The key goes straight to `secret_store`; the webview
//! only ever hears `bambooed-sign-in` {state, message?}. Nothing talks to Bambooed before the user
//! clicks Connect: afterwards only the usage and PandaDive quota fetches in `bambooed_status`, the
//! agent tools in [`api`] and PandaDive runs (`crate::pandadive`) do. `BAMBOOED_BASE_URL` overrides the origin for tests and self-hosting.
use crate::Result;
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::Emitter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

mod api;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use api::{clean, error_message, exchange, design_catalog, design_summary, host_timeout, with_write, DesignRequest, DESIGN_TOOL};

const SERVICE: &str = "app.pandacode.bambooed";
const ACCOUNT: &str = "api-key";
const EVENT: &str = "bambooed-sign-in";
const DEFAULT_BASE: &str = "https://bambooed.ai";
const CALLBACK_PATH: &str = "/bambooed/callback";
const TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Longest request head the callback listener reads; the key and state fit many times over.
const MAX_HEAD: usize = 8 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);

/// The saved key, read from `secret_store` once; `None` until first read.
static KEY: Mutex<Option<Option<String>>> = Mutex::new(None);
/// Cancels the running sign-in. One at a time.
static SIGN_IN: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);

/// The saved API key. Never logged, never sent to the webview.
pub(crate) fn key() -> Option<String> {
    let mut cached = KEY.lock().ok()?;
    cached.get_or_insert_with(|| crate::secret_store::get(SERVICE, ACCOUNT)).clone()
}

/// Whether Bambooed is connected: its tools and instruction line are offered only then.
pub(crate) fn connected() -> bool {
    key().is_some()
}

/// The app-instruction line while connected; it rides every turn's cache prefix, so short.
pub(crate) fn instruction(connected: bool, design_writes: bool) -> &'static str {
    match (connected, design_writes) {
        (false, _) => "",
        (true, true) => "\n\nBambooed: prefer pandacode_design_generate for first drafts of new artboards, then refine with pandacode_design_patch; write or rewrite prose with pandacode_bambooed_write.",
        (true, false) => "\n\nBambooed: write or rewrite prose (emails, posts, docs copy, stories) with pandacode_bambooed_write.",
    }
}

fn save_key(value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => crate::secret_store::set(SERVICE, ACCOUNT, value)?,
        None => crate::secret_store::try_remove(SERVICE, ACCOUNT)?,
    }
    *KEY.lock().map_err(|e| e.to_string())? = Some(value.map(str::to_owned));
    Ok(())
}

/// The gateway origin: `BAMBOOED_BASE_URL` or https://bambooed.ai.
pub(crate) fn base_url() -> Result<String> {
    base_from(std::env::var("BAMBOOED_BASE_URL").ok())
}

/// https only, except plain http to this machine (a local gateway or test server).
fn base_from(value: Option<String>) -> Result<String> {
    let raw = value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| DEFAULT_BASE.to_owned());
    let invalid = || "BAMBOOED_BASE_URL must be an https URL (plain http only for localhost).".to_owned();
    let url = tauri::Url::parse(&raw).map_err(|_| invalid())?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    let ok = (url.scheme() == "https" || (url.scheme() == "http" && loopback))
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    if !ok {
        return Err(invalid());
    }
    Ok(raw.trim_end_matches('/').to_owned())
}

/// 64 characters from two v4 UUIDs (the OS CSPRNG through `getrandom`).
fn new_state() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

fn valid_state(state: &str) -> bool {
    (32..=128).contains(&state.len()) && state.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Constant-time equality (for equal lengths; the length of our own state is no secret).
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A key is one token of printable ASCII, shorter than 512 characters.
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() < 512 && key.bytes().all(|b| b.is_ascii_graphic())
}

fn connect_url(base: &str, port: u16, state: &str) -> String {
    format!("{base}/connect?client=pandacode&port={port}&state={state}")
}

/// The key from a callback request head, or the HTTP status to refuse it with. Only
/// `GET /bambooed/callback` with our exact state and a valid key is accepted.
fn parse_callback(head: &str, state: &str) -> std::result::Result<String, u16> {
    let mut parts = head.lines().next().unwrap_or_default().split(' ');
    let (method, target) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if !target.starts_with('/') {
        return Err(400);
    }
    let url = tauri::Url::parse(&format!("http://127.0.0.1{target}")).map_err(|_| 400u16)?;
    if url.path() != CALLBACK_PATH {
        return Err(404);
    }
    if method != "GET" {
        return Err(405);
    }
    let (mut got_state, mut key) = (None, None);
    for (name, value) in url.query_pairs() {
        match name.as_ref() {
            "state" => got_state = Some(value.into_owned()),
            "key" => key = Some(value.into_owned()),
            _ => {}
        }
    }
    if !got_state.is_some_and(|got| valid_state(&got) && same(&got, state)) {
        return Err(403);
    }
    key.filter(|key| valid_key(key)).ok_or(400)
}

const PAGE_DONE: &str = "PandaCode is connected. You can close this tab.";
const PAGE_FAILED: &str = "PandaCode could not save the Bambooed key. Go back to PandaCode and try again.";

fn page(status: u16, text: &str) -> Vec<u8> {
    let reason = match status { 200 => "OK", 400 => "Bad Request", 403 => "Forbidden", 404 => "Not Found", 405 => "Method Not Allowed", _ => "Internal Server Error" };
    let body = format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>PandaCode</title><style>:root{{color-scheme:light dark}}body{{font:16px/1.5 system-ui,sans-serif;display:grid;place-items:center;min-height:90vh;margin:0;background:Canvas;color:CanvasText}}</style></head><body><p>{text}</p></body></html>");
    format!("HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
}

/// The request head (through the blank line), bounded in size; `None` when it never completes.
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut buffer = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.ok().filter(|&n| n > 0)?;
        head.extend_from_slice(&buffer[..read]);
        if head.len() > MAX_HEAD {
            return None;
        }
    }
    String::from_utf8(head).ok()
}

/// Serves the callback port until a valid callback arrives (returning the key and its open
/// connection), the sign-in is cancelled, or `timeout` passes. Other requests are refused.
async fn wait_for_key(listener: TcpListener, state: &str, cancel: oneshot::Receiver<()>, timeout: Duration) -> std::result::Result<(String, TcpStream), &'static str> {
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline, cancel);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((mut stream, _)) = accepted else { continue };
                let Ok(Some(head)) = tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await else { continue };
                match parse_callback(&head, state) {
                    Ok(key) => return Ok((key, stream)),
                    Err(status) => { let _ = stream.write_all(&page(status, "This link is not a valid PandaCode sign-in.")).await; }
                }
            }
            _ = &mut cancel => return Err("Sign-in cancelled."),
            () = &mut deadline => return Err("Sign-in timed out after 10 minutes. Start it again."),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Update {
    /// `waiting`, `done`, `failed` or `cancelled`.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// Waits for the callback, saves the key and answers the browser; the final update.
async fn finish(listener: TcpListener, state: String, cancel: oneshot::Receiver<()>, timeout: Duration, save: impl FnOnce(&str) -> Result<()>) -> Update {
    match wait_for_key(listener, &state, cancel, timeout).await {
        Ok((key, mut stream)) => {
            let saved = save(&key);
            let _ = stream.write_all(&page(if saved.is_ok() { 200 } else { 500 }, if saved.is_ok() { PAGE_DONE } else { PAGE_FAILED })).await;
            let _ = stream.shutdown().await;
            match saved {
                Ok(()) => Update { state: "done", message: None },
                Err(error) => Update { state: "failed", message: Some(error) },
            }
        }
        Err("Sign-in cancelled.") => Update { state: "cancelled", message: None },
        Err(reason) => Update { state: "failed", message: Some(reason.to_owned()) },
    }
}

fn signing_in() -> bool {
    SIGN_IN.lock().is_ok_and(|slot| slot.as_ref().is_some_and(|sender| !sender.is_closed()))
}

#[tauri::command]
pub async fn bambooed_sign_in_start(app: tauri::AppHandle) -> Result<()> {
    let base = base_url()?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|_| "Could not open a local port for the sign-in.")?;
    let port = listener.local_addr().map_err(|_| "Could not open a local port for the sign-in.")?.port();
    let state = new_state();
    let (sender, cancel) = oneshot::channel();
    {
        let mut slot = SIGN_IN.lock().map_err(|e| e.to_string())?;
        if slot.as_ref().is_some_and(|running| !running.is_closed()) {
            return Err("A Bambooed sign-in is already running.".into());
        }
        *slot = Some(sender);
    }
    if let Err(error) = crate::open_external_url(connect_url(&base, port, &state)).await {
        if let Ok(mut slot) = SIGN_IN.lock() { *slot = None; }
        return Err(error);
    }
    let _ = app.emit(EVENT, Update { state: "waiting", message: None });
    tauri::async_runtime::spawn(async move {
        let update = finish(listener, state, cancel, TIMEOUT, |key| save_key(Some(key))).await;
        // A newer sign-in's sender is still open; only clear our own.
        if let Ok(mut slot) = SIGN_IN.lock() {
            if slot.as_ref().is_some_and(oneshot::Sender::is_closed) { *slot = None; }
        }
        let _ = app.emit(EVENT, update);
    });
    Ok(())
}

#[tauri::command]
pub async fn bambooed_sign_in_cancel() -> Result<()> {
    if let Some(sender) = SIGN_IN.lock().map_err(|e| e.to_string())?.take() {
        let _ = sender.send(());
    }
    Ok(())
}

#[tauri::command]
pub async fn bambooed_sign_out() -> Result<()> {
    crate::blocking(|| save_key(None)).await
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    connected: bool,
    signing_in: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<api::Usage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_error: Option<String>,
    /// PandaDive steps used of the monthly allowance (`GET /v1/pandadive/quota`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pandadive: Option<crate::pandadive::Quota>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pandadive_error: Option<String>,
}

/// Connection state, plus plan and usage from `GET /v1/billing/usage` only when connected.
#[tauri::command]
pub async fn bambooed_status() -> Result<Status> {
    let signing_in = signing_in();
    let Some(key) = crate::blocking(|| Ok(key())).await? else {
        return Ok(Status { signing_in, ..Status::default() });
    };
    let base = base_url()?;
    let (usage, quota) = tokio::join!(api::usage(&base, &key), crate::pandadive::quota(&base, &key));
    let (usage, usage_error) = match usage {
        Ok(usage) => (Some(usage), None),
        Err(error) => (None, Some(error)),
    };
    let (pandadive, pandadive_error) = match quota {
        Ok(quota) => (Some(quota), None),
        Err(error) => (None, Some(error)),
    };
    Ok(Status { connected: true, signing_in, usage, usage_error, pandadive, pandadive_error })
}
