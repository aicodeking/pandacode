//! Calls from this computer to a task host on another computer.
use super::{remote, socket};
use crate::Result;
use serde_json::{json, Value};
use std::time::Duration;

pub(crate) const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_PARAMS: usize = 110 * 1024;
/// A call that outlived its timeout, or lost the socket while waiting: the host may still
/// have run it (unlike [`super::socket::OFFLINE`], which was never delivered).
pub(crate) const TIMED_OUT: &str = "That computer did not answer in time.";
pub(crate) const LOST: &str = "The connection to the relay was lost.";

/// Whether a failed call may still have reached the host and run there.
pub(crate) fn maybe_ran(error: &str) -> bool {
    error == TIMED_OUT || error == LOST
}

/// Whether a failed call got no answer from the host: it may have run there, or never left this
/// computer. Such an error says nothing about the host's task. A host that doesn't list this computer
/// yet answers [`super::UNKNOWN_DEVICE`] too, which settles nothing either.
pub(crate) fn unanswered(error: &str) -> bool {
    maybe_ran(error) || [socket::OFFLINE, socket::RATE_LIMITED, socket::NOT_CONNECTED, socket::BACKLOG, super::UNKNOWN_DEVICE].contains(&error)
}

pub(crate) async fn call(app: &tauri::AppHandle, device_id: &str, method: &str, params: Value) -> Result<Value> {
    call_within(app, device_id, method, params, TIMEOUT).await
}

pub(crate) async fn call_within(app: &tauri::AppHandle, device_id: &str, method: &str, params: Value, timeout: Duration) -> Result<Value> {
    // Built-in or registry methods: a newer host serves both (an older one answers 'Unknown method.').
    if !super::host::is_method(method) {
        return Err("Unknown remote method.".into());
    }
    if params.to_string().len() > MAX_PARAMS {
        return Err("That request is too large.".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let (reply, answer) = tokio::sync::oneshot::channel();
    {
        let state = remote(app);
        let mut inner = state.lock();
        if inner.token.is_none() {
            return Err("Sign in to PandaCode Connect first.".into());
        }
        if device_id == inner.settings.device_id {
            return Err("That is this computer.".into());
        }
        inner.callable(device_id)?;
        inner.pending.insert(id.clone(), (device_id.to_owned(), reply));
    }
    let forget = || {
        super::routes::settled(&id);
        remote(app).lock().pending.remove(&id)
    };
    // Sealing adds `ts` and a fresh `nonce`, so the host can refuse replays.
    let request = json!({"type": "req", "id": id, "method": method, "params": params});
    if let Err(error) = socket::send_to_device(app, device_id, &request) {
        forget();
        return Err(error);
    }
    match tokio::time::timeout(timeout, answer).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(LOST.into()),
        Err(_) => {
            forget();
            Err(TIMED_OUT.into())
        }
    }
}

/// Settles a pending call with a host's response; only the device it was sent to may answer.
pub(crate) fn resolve(app: &tauri::AppHandle, from: &str, message: &Value) {
    let Some(id) = message["id"].as_str() else { return };
    let state = remote(app);
    let mut inner = state.lock();
    if inner.pending.get(id).is_none_or(|(device, _)| device != from) {
        return;
    }
    // Answered on whichever route: a failing direct link no longer retries it.
    super::routes::settled(id);
    let Some((_, reply)) = inner.pending.remove(id) else { return };
    let result = if message["ok"].as_bool() == Some(true) {
        Ok(message["result"].clone())
    } else {
        Err(message["error"].as_str().unwrap_or("The other computer refused the request.").chars().take(1000).collect())
    };
    let _ = reply.send(result);
}
