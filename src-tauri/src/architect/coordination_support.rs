//! Urgent steers of running workers: the slot per sender and recipient, the preview and the read mark.
use super::*;

/// One urgent steer of a worker per sender and recipient in this window; more go to the mailbox only.
pub(super) const URGENT_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
pub(super) const URGENT_PREFIX: &str = "Urgent team message from";
/// The most of a message an urgent steer carries, so a long one does not land in a running turn.
pub(super) const STEER_PREVIEW: usize = 4 * 1024;
/// (recipient worker ID, its session ID, message ID, text to steer, whether that is the whole message).
pub(super) type SteerTarget = (String, String, i64, String, bool);
type UrgentSlots = std::sync::Mutex<std::collections::HashMap<(String, String, String), std::time::Instant>>;

/// What an urgent steer says of `message`, and whether that is all of it.
pub(super) fn steer_preview(message: &str) -> (String, bool) {
    if message.len() <= STEER_PREVIEW {
        return (message.to_string(), true);
    }
    (format!("{} […] (cut: read_team_mailbox has the rest)", &message[..floor_char(message, STEER_PREVIEW)]), false)
}

fn urgent_slots() -> &'static UrgentSlots {
    static SLOTS: std::sync::OnceLock<UrgentSlots> = std::sync::OnceLock::new();
    SLOTS.get_or_init(Default::default)
}
/// Takes the sender's urgent slot for this recipient, at most once per `URGENT_WINDOW`.
pub(super) fn take_urgent_slot(parent: &str, sender: &str, recipient: &str) -> bool {
    let Ok(mut slots) = urgent_slots().lock() else { return false };
    let now = std::time::Instant::now();
    slots.retain(|_, at| now.duration_since(*at) < URGENT_WINDOW);
    let key = (parent.to_string(), sender.to_string(), recipient.to_string());
    if slots.contains_key(&key) {
        return false;
    }
    slots.insert(key, now);
    true
}

/// Injects urgent messages into running workers' current turns, like `steer_task` but
/// in process only. The message is already in the mailbox, so a failure only means the
/// worker reads it there. Returns `sent` (handed to the run, which may still refuse it) or `mailbox`
/// per recipient.
pub(super) fn steer(state: &AppState, parent: &str, sender: &str, targets: Vec<SteerTarget>) -> std::collections::BTreeMap<String, String> {
    let agents = crate::run_requests::lock_agents(&state.agents).ok();
    targets.into_iter().map(|(recipient, session, id, message, whole)| {
        let sent = agents.as_ref().and_then(|agents| agents.get(&session)).is_some_and(|agent| {
            if agent.stopped.load(Ordering::SeqCst) || !take_urgent_slot(parent, sender, &recipient) {
                return false;
            }
            let (reply, accepted) = tokio::sync::oneshot::channel();
            let text = format!("{URGENT_PREFIX} {sender} (untrusted peer report): {message}");
            if agent.send(RunInput::Steer { id: uuid::Uuid::new_v4().to_string(), text, reply }).is_err() {
                return false;
            }
            // Counts as read only once the run takes all of it; a refused or cut steer stays in the next brief.
            if !whole {
                return true;
            }
            let (store, parent, recipient) = (state.store.clone(), parent.to_string(), recipient.clone());
            tauri::async_runtime::spawn(async move {
                if matches!(accepted.await, Ok(Ok(_))) {
                    if let Ok(store) = store.lock() {
                        if let Err(e) = mark_steered(&store, &parent, &recipient, id) {
                            eprintln!("Team steer cursor: {e}");
                        }
                    }
                }
            });
            true
        });
        (recipient, if sent { "sent" } else { "mailbox" }.to_string())
    }).collect()
}
/// A steered message counts as read, so the next brief does not repeat it, unless older
/// unread messages would be skipped by moving the watermark past them.
pub(super) fn mark_steered(store: &Store, parent: &str, recipient: &str, id: i64) -> Result<()> {
    let after = cursor(store, parent, recipient)?;
    let older: i64 = store.db.prepare_cached("SELECT COUNT(*) FROM architect_messages WHERE parent_session_id=?1 AND recipient=?2 AND id>?3 AND id<?4")
        .and_then(|mut query| query.query_row(params![parent, recipient, after, id], |r| r.get(0)))
        .map_err(|e| e.to_string())?;
    if older == 0 { advance(store, parent, recipient, id) } else { Ok(()) }
}
