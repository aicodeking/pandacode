//! A queued message goes to its host under one `sendId`, which the host runs once and answers again
//! when it is repeated (`host::once_per_send`): a delivery whose reply was lost can be retried.
use super::{client, route, subscribe_reconnected};
use crate::{AppState, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

/// What became of an entry's earlier sends, by its id; gone once it is delivered.
#[derive(Default)]
struct Tried {
    /// How often its host answered with an error. The host may remember one (a prompt it saved but
    /// could not run), so the next deliberate try goes under a new id.
    refused: u32,
    /// A reply was lost: the message may have run there already.
    lost: bool,
}

static TRIED: LazyLock<Mutex<HashMap<String, Tried>>> = LazyLock::new(Default::default);

/// The `sendId` for the next try of entry `queued`.
pub(in crate::remote) fn next_id(queued: &str) -> String {
    let tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    match tried.get(queued).map_or(0, |tried| tried.refused) {
        0 => queued.to_owned(),
        refused => format!("{queued}.{refused}"),
    }
}

/// Notes how a try ended. True when it went through after a lost reply: the host may have run it back
/// then, and ended it, so nothing more is coming that would end the mirror's turn.
pub(in crate::remote) fn note(queued: &str, error: Option<&str>) -> bool {
    let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(error) = error else { return tried.remove(queued).is_some_and(|tried| tried.lost) };
    let entry = tried.entry(queued.to_owned()).or_default();
    if client::unanswered(error) {
        entry.lost |= client::maybe_ran(error);
    } else {
        (entry.refused, entry.lost) = (entry.refused + 1, false);
    }
    false
}

/// [`route`] for `queued`'s message: the same `sendId` on every retry, from the window and from the
/// headless queue. Older hosts ignore it.
pub(crate) async fn route_once(app: &tauri::AppHandle, state: &AppState, local: &str, method: &str, mut params: Value, queued: Option<&str>) -> Result<Option<Value>> {
    let Some(queued) = queued else { return route(app, state, local, method, params).await };
    params["sendId"] = json!(next_id(queued));
    let reply = route(app, state, local, method, params).await;
    if note(queued, reply.as_ref().err().map(String::as_str)) {
        subscribe_reconnected(app);
    }
    reply
}
