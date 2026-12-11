//! Per-app lease: one task at a time acts in an app. Held for each act batch and app action
//! (activate, hide, quit) until its work ends; a call of another session for the same app
//! fails fast instead of interleaving its input with the holder's. Calls of the holding
//! session share the lease. Within that session, `exclusive` runs its calls for one app one
//! at a time: concurrent calls of one task (subagents, parallel tool calls) never mix their
//! typing, keys or held modifiers in an app.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// Bundle id → (holding session, calls holding it).
static LEASES: Mutex<Option<HashMap<String, (String, usize)>>> = Mutex::new(None);

/// Released when dropped: the batch or app action ended, however it ended.
#[derive(Debug)]
pub struct Lease {
    bundle: String,
}

/// The lease on `bundle` for `session`; an error naming the app (`name`) while another
/// session holds it.
pub fn take(session: &str, bundle: &str, name: &str) -> Result<Lease, String> {
    let mut guard = LEASES.lock().unwrap_or_else(|p| p.into_inner());
    let held = guard.get_or_insert_with(HashMap::new).entry(bundle.to_string()).or_insert_with(|| (session.to_string(), 0));
    if held.0 != session {
        return Err(format!("{name} is being used by another task; try again shortly."));
    }
    held.1 += 1;
    Ok(Lease { bundle: bundle.to_string() })
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut guard = LEASES.lock().unwrap_or_else(|p| p.into_inner());
        let Some(map) = guard.as_mut() else { return };
        if let Some(held) = map.get_mut(&self.bundle) {
            held.1 = held.1.saturating_sub(1);
            if held.1 == 0 {
                map.remove(&self.bundle);
            }
        }
    }
}

/// (session, bundle id) → the turn of the calls of that session in that app.
type Turns = HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>;
static TURNS: Mutex<Option<Turns>> = Mutex::new(None);

/// This call's turn in `bundle` for `session`: released when dropped. Held around an act
/// batch or app action, inside its `Lease`.
#[derive(Debug)]
pub struct Exclusive {
    key: (String, String),
    turn: Option<tokio::sync::OwnedMutexGuard<()>>,
}

/// Waits (until `deadline`) for the other calls of `session` in `bundle` to end; a call that
/// is not concurrent goes at once. On timeout, not done, naming the app (`name`). Calls of
/// other sessions are not held here: their `take` fails fast as before.
pub async fn exclusive(session: &str, bundle: &str, name: &str, deadline: std::time::Instant) -> Result<Exclusive, String> {
    let key = (session.to_string(), bundle.to_string());
    let turn = TURNS.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).entry(key.clone()).or_default().clone();
    let held = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), turn.lock_owned()).await;
    // A timed-out waiter dropped its clone of `turn`; one with no holder left is forgotten.
    let Ok(turn) = held else {
        forget_idle(&key);
        return Err(crate::computer::activity::Failure::not_done(format!("another action from this task is still running in {name}.")).message);
    };
    Ok(Exclusive { key, turn: Some(turn) })
}

/// Drops the entry for `key` when nobody holds or waits for it (only the map's `Arc` is left).
fn forget_idle(key: &(String, String)) {
    let mut guard = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(map) = guard.as_mut() {
        if map.get(key).is_some_and(|turn| Arc::strong_count(turn) == 1) {
            map.remove(key);
        }
    }
}

impl Drop for Exclusive {
    fn drop(&mut self) {
        // Released first, so the count below no longer includes this call's own `Arc`.
        drop(self.turn.take());
        forget_idle(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_session_waits_for_the_lease() {
        let bundle = "com.example.lease-test";
        let first = take("session-a", bundle, "TextEdit").unwrap();
        assert_eq!(take("session-b", bundle, "TextEdit").unwrap_err(), "TextEdit is being used by another task; try again shortly.");
        let again = take("session-a", bundle, "TextEdit").expect("the holding session shares it");
        drop(first);
        assert!(take("session-b", bundle, "TextEdit").is_err(), "held until the last call of the session ends");
        drop(again);
        let other = take("session-b", bundle, "TextEdit").expect("released when the batch ended");
        assert!(take("session-a", "com.example.lease-other", "Notes").is_ok(), "per app");
        drop(other);
    }

    #[tokio::test]
    async fn a_second_call_of_the_same_task_waits_for_the_first() {
        let bundle = "com.example.exclusive-wait";
        let deadline = || std::time::Instant::now() + std::time::Duration::from_secs(5);
        let first = exclusive("task-a", bundle, "TextEdit", deadline()).await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let second = tokio::spawn({
            let order = order.clone();
            async move {
                let held = exclusive("task-a", bundle, "TextEdit", deadline()).await.unwrap();
                order.lock().unwrap().push("second");
                held
            }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(order.lock().unwrap().is_empty(), "the second call waits while the first runs");
        order.lock().unwrap().push("first ends");
        drop(first);
        let second = second.await.unwrap();
        assert_eq!(*order.lock().unwrap(), ["first ends", "second"]);
        drop(second);
        let again = exclusive("task-a", bundle, "TextEdit", deadline()).await.expect("a call that is not concurrent goes at once");
        drop(again);
        assert!(TURNS.lock().unwrap().as_ref().is_none_or(|m| !m.contains_key(&("task-a".to_string(), bundle.to_string()))), "an idle turn is forgotten");
    }

    #[tokio::test]
    async fn a_call_that_waits_past_its_deadline_is_not_done() {
        let bundle = "com.example.exclusive-timeout";
        let first = exclusive("task-t", bundle, "Notes", std::time::Instant::now() + std::time::Duration::from_secs(5)).await.unwrap();
        let error = exclusive("task-t", bundle, "Notes", std::time::Instant::now() + std::time::Duration::from_millis(30)).await.unwrap_err();
        assert_eq!(error, "Not done: another action from this task is still running in Notes.");
        drop(first);
    }

    #[tokio::test]
    async fn other_tasks_and_apps_do_not_wait() {
        let bundle = "com.example.exclusive-other";
        let soon = || std::time::Instant::now() + std::time::Duration::from_millis(30);
        let first = exclusive("task-x", bundle, "Notes", soon()).await.unwrap();
        let other_task = exclusive("task-y", bundle, "Notes", soon()).await.expect("another task has its own turn (the lease keeps it out)");
        let other_app = exclusive("task-x", "com.example.exclusive-other-2", "Mail", soon()).await.expect("per app");
        drop((first, other_task, other_app));
    }
}
