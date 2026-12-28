//! Local group conversations shared by bots. Channel records stay in the bot database;
//! assignments use each member's ordinary desktop task and the existing gateway queue.

use super::{gateway, Bot, DESKTOP};
use crate::{message_queue, storage::{RollbackGuard, Store}, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tauri::{Emitter, Manager, State};

const MAX_NAME: usize = 48;
const MAX_TEXT: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedChannel {
    pub id: String,
    pub name: String,
    pub member_ids: Vec<String>,
    pub lead_bot_id: Option<String>,
    pub archived: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedChannelMessage {
    pub id: String,
    pub kind: String,
    pub author_bot_id: Option<String>,
    pub text: String,
    pub status: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedChannelDetail {
    #[serde(flatten)]
    pub channel: SharedChannel,
    pub messages: Vec<SharedChannelMessage>,
    pub active_bot_ids: Vec<String>,
    /// Older rows exist beyond the `limit` returned.
    pub has_more: bool,
}

/// Channel history rows returned per page; the window asks for more as the user scrolls back.
pub(crate) const HISTORY_PAGE: usize = 100;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotMessageMarker {
    pub id: String,
    /// `sent`, `received`, or `update`.
    pub kind: String,
    pub bot_id: String,
    pub bot_name: String,
    pub avatar: String,
    pub color: String,
    pub text: String,
    pub result: Option<String>,
    pub status: String,
    pub created_at: i64,
}

fn clean_name(value: &str) -> Result<String> {
    let name = value.trim().trim_start_matches('#').trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err("Use a channel name up to 48 characters.".into());
    }
    Ok(name.to_owned())
}

fn validate_members(store: &Store, members: &[String]) -> Result<Vec<String>> {
    if members.len() > 64 { return Err("A channel can have up to 64 bots.".into()); }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in members {
        if !seen.insert(id.as_str()) { continue; }
        super::get(store, id)?;
        out.push(id.clone());
    }
    Ok(out)
}

/// Deterministic member routing. Explicit mentions win; otherwise the lead receives the post.
pub(crate) fn route_recipients(members: &[String], lead: Option<&str>, requested: &[String]) -> Result<Vec<String>> {
    let chosen = if requested.is_empty() {
        vec![lead.ok_or("Add a bot in channel settings before posting.")?.to_owned()]
    } else {
        requested.to_vec()
    };
    if chosen.len() > 2 { return Err("Mention up to two bots in one post.".into()); }
    let mut seen = HashSet::new();
    let mut recipients = Vec::new();
    for id in chosen {
        if !members.contains(&id) { return Err("Choose bots that belong to this channel.".into()); }
        if seen.insert(id.clone()) { recipients.push(id); }
    }
    if recipients.is_empty() { return Err("Choose a channel member to assign this post.".into()); }
    Ok(recipients)
}

fn member_ids(store: &Store, channel_id: &str) -> Result<Vec<String>> {
    let mut statement = store.db.prepare_cached("SELECT bot_id FROM bot_shared_channel_members WHERE channel_id=?1 ORDER BY position,bot_id").map_err(|e| e.to_string())?;
    let rows = statement.query_map([channel_id], |row| row.get(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// The room row with its ordered members; shared with the Connect bridge (`remote/methods/rooms.rs`).
pub(crate) fn get(store: &Store, id: &str) -> Result<SharedChannel> {
    shared_channel(store, id)
}

fn shared_channel(store: &Store, id: &str) -> Result<SharedChannel> {
    let row: (String, String, Option<String>, bool, i64) = store.db
        .prepare_cached("SELECT id,name,lead_bot_id,archived,updated_at FROM bot_shared_channels WHERE id=?1")
        .and_then(|mut statement| statement.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).optional())
        .map_err(|e| e.to_string())?.ok_or("This channel no longer exists.")?;
    Ok(SharedChannel { id: row.0.clone(), name: row.1, lead_bot_id: row.2, archived: row.3, updated_at: row.4, member_ids: member_ids(store, &row.0)? })
}

/// Every channel with its members: one query for the channels and one for all members.
pub(crate) fn list(store: &Store) -> Result<Vec<SharedChannel>> {
    let mut members: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut statement = store.db.prepare_cached("SELECT channel_id,bot_id FROM bot_shared_channel_members ORDER BY channel_id,position,bot_id").map_err(|e| e.to_string())?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
        for row in rows {
            let (channel_id, bot_id) = row.map_err(|e| e.to_string())?;
            members.entry(channel_id).or_default().push(bot_id);
        }
    }
    let mut statement = store.db.prepare_cached("SELECT id,name,lead_bot_id,archived,updated_at FROM bot_shared_channels ORDER BY archived,name COLLATE NOCASE").map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, bool>(3)?, r.get::<_, i64>(4)?)))
        .map_err(|e| e.to_string())?;
    rows.map(|row| {
        let (id, name, lead_bot_id, archived, updated_at) = row.map_err(|e| e.to_string())?;
        let member_ids = members.remove(&id).unwrap_or_default();
        Ok(SharedChannel { id, name, member_ids, lead_bot_id, archived, updated_at })
    })
    .collect()
}

pub(crate) fn create(store: &Store, raw_name: &str, requested: &[String]) -> Result<SharedChannel> {
    let name = clean_name(raw_name)?;
    let members = validate_members(store, requested)?;
    let id = crate::storage::id();
    let now = crate::storage::now();
    let lead = members.first().cloned();
    store.in_transaction(|| {
        store.db.prepare_cached("INSERT INTO bot_shared_channels(id,name,lead_bot_id,created_at,updated_at) VALUES(?1,?2,?3,?4,?4)").and_then(|mut statement| statement.execute(params![id,name,lead,now])).map_err(|e| e.to_string())?;
        insert_members(store, &id, &members)
    })?;
    shared_channel(store, &id)
}

fn insert_members(store: &Store, channel_id: &str, members: &[String]) -> Result<()> {
    let mut statement = store.db.prepare_cached("INSERT INTO bot_shared_channel_members(channel_id,bot_id,position) VALUES(?1,?2,?3)").map_err(|e| e.to_string())?;
    for (position, bot_id) in members.iter().enumerate() {
        statement.execute(params![channel_id,bot_id,position as i64]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn update(store: &Store, id: &str, raw_name: &str, requested: &[String], requested_lead: Option<&str>) -> Result<SharedChannel> {
    if shared_channel(store, id)?.archived { return Err("This channel is deleted. Restore it to change it.".into()); }
    let name = clean_name(raw_name)?;
    let members = validate_members(store, requested)?;
    if requested_lead.is_some_and(|lead| !members.iter().any(|id| id == lead)) {
        return Err("Choose a lead from the channel members.".into());
    }
    let lead = requested_lead.map(str::to_owned).or_else(|| members.first().cloned());
    let tx = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute("UPDATE bot_shared_channels SET name=?2,lead_bot_id=?3,updated_at=?4 WHERE id=?1", params![id,name,lead,crate::storage::now()]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM bot_shared_channel_members WHERE channel_id=?1", [id]).map_err(|e| e.to_string())?;
    insert_members(store, id, &members)?;
    tx.commit().map_err(|e| e.to_string())?;
    shared_channel(store, id)
}

pub(crate) fn set_archived(store: &Store, id: &str, archived: bool) -> Result<()> {
    let changed = store.db.execute("UPDATE bot_shared_channels SET archived=?2,updated_at=?3 WHERE id=?1", params![id,archived,crate::storage::now()]).map_err(|e| e.to_string())?;
    if changed == 0 { return Err("This channel no longer exists.".into()); }
    Ok(())
}

/// A channel's latest assignments, newest first (index `bot_shared_channel_deliveries_channel`).
pub(crate) const CHANNEL_DELIVERIES_SQL: &str = "SELECT d.id,d.bot_id,b.name,d.status,d.created_at FROM bot_shared_channel_deliveries d JOIN bots b ON b.id=d.bot_id WHERE d.channel_id=?1 ORDER BY d.created_at DESC,d.id DESC LIMIT ?2";
/// A post's deliveries, oldest first (index `bot_shared_channel_deliveries_message`).
pub(crate) const MESSAGE_DELIVERIES_SQL: &str = "SELECT status,created_at,updated_at FROM bot_shared_channel_deliveries WHERE message_id=?1 ORDER BY created_at,id";
/// Posts with unfinished work for a bot (index `bot_shared_channel_deliveries_bot_status`).
pub(crate) const OPEN_POSTS_SQL: &str = "SELECT DISTINCT message_id FROM bot_shared_channel_deliveries WHERE bot_id=?1 AND status IN ('queued','in_progress')";

/// The channel and its latest `limit` history rows (posts, replies and assignments), oldest first.
pub(crate) fn detail(store: &Store, id: &str, limit: usize) -> Result<SharedChannelDetail> {
    let limit = limit.clamp(1, 10_000);
    let channel = shared_channel(store, id)?;
    let mut messages = Vec::new();
    {
        let mut statement = store.db.prepare_cached("SELECT id,kind,author_bot_id,text,status,created_at FROM bot_shared_channel_messages WHERE channel_id=?1 ORDER BY created_at DESC,id DESC LIMIT ?2").map_err(|e| e.to_string())?;
        let rows = statement.query_map(params![id,limit as i64+1], |r| Ok(SharedChannelMessage { id:r.get(0)?, kind:r.get(1)?, author_bot_id:r.get(2)?, text:r.get(3)?, status:r.get::<_,Option<String>>(4)?.map(status_label), created_at:r.get(5)? })).map_err(|e| e.to_string())?;
        messages.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?);
    }
    {
        let mut statement = store.db.prepare_cached(CHANNEL_DELIVERIES_SQL).map_err(|e| e.to_string())?;
        let rows = statement.query_map(params![id,limit as i64+1], |r| {
            let bot_id: String = r.get(1)?; let bot_name: String = r.get(2)?;
            Ok(SharedChannelMessage { id:r.get(0)?, kind:"assigned".into(), author_bot_id:Some(bot_id), text:format!("Assigned to {bot_name}"), status:Some(status_label(r.get::<_,String>(3)?)), created_at:r.get(4)? })
        }).map_err(|e| e.to_string())?;
        messages.extend(rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?);
    }
    messages.sort_by(|a,b| a.created_at.cmp(&b.created_at).then_with(|| {
        let rank = |kind: &str| match kind { "user" => 0, "assigned" => 1, "reply" => 2, _ => 3 };
        rank(&a.kind).cmp(&rank(&b.kind))
    }).then_with(|| a.id.cmp(&b.id)));
    let has_more = messages.len() > limit;
    let messages = messages.split_off(messages.len().saturating_sub(limit));
    let active_bot_ids = {
        let mut statement=store.db.prepare_cached("SELECT DISTINCT bot_id FROM bot_shared_channel_deliveries WHERE channel_id=?1 AND status='in_progress' ORDER BY bot_id").map_err(|e|e.to_string())?;
        let rows=statement.query_map([id],|r|r.get(0)).map_err(|e|e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e|e.to_string())?
    };
    Ok(SharedChannelDetail { channel, messages, active_bot_ids, has_more })
}

fn status_label(status: String) -> String {
    match status.as_str() { "queued" => "Queued", "in_progress" => "In progress", "completed" => "Completed", "failed" => "Failed", "stopped" => "Stopped", _ => "Failed" }.into()
}

/// A post's status from its deliveries. A stop or failure is superseded by any attempt made
/// after it (Continue or Reassign), and a post left with no deliveries (its bot was deleted) is
/// stopped, so it can be continued.
fn message_status(store: &Store, message_id: &str) -> rusqlite::Result<&'static str> {
    let rows: Vec<(String, i64, i64)> = {
        let mut statement = store.db.prepare_cached(MESSAGE_DELIVERIES_SQL)?;
        let rows = statement.query_map([message_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if rows.is_empty() { return Ok("stopped"); }
    let statuses: Vec<&str> = rows.iter()
        .filter(|(status, _, ended_at)| !matches!(status.as_str(), "stopped" | "failed") || !rows.iter().any(|(_, created, _)| created > ended_at))
        .map(|(status, _, _)| status.as_str()).collect();
    let status = if statuses.contains(&"in_progress") { "in_progress" }
        else if statuses.contains(&"queued") { "queued" }
        else if statuses.contains(&"failed") { "failed" }
        else if statuses.contains(&"stopped") { "stopped" }
        else { "completed" };
    Ok(status)
}

fn update_message_status(store: &Store, message_id: &str) -> Result<()> {
    settle_post(store, message_id).map_err(|error| error.to_string())
}

fn settle_post(store: &Store, message_id: &str) -> rusqlite::Result<()> {
    let status = message_status(store, message_id)?;
    store.db.prepare_cached("UPDATE bot_shared_channel_messages SET status=?2 WHERE id=?1")?
        .execute(params![message_id, status])?;
    Ok(())
}

/// Posts with unfinished work for `bot_id`, read before a reset or delete cascades its deliveries away.
pub(crate) fn open_posts(store: &Store, bot_id: &str) -> Result<Vec<String>> {
    let mut statement = store.db.prepare_cached(OPEN_POSTS_SQL).map_err(|e| e.to_string())?;
    let rows = statement.query_map([bot_id], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

/// Recomputes those posts once the cascade is done, so none stays In progress with nothing behind it.
pub(crate) fn settle_posts(store: &Store, message_ids: &[String]) -> Result<()> {
    for id in message_ids { update_message_status(store, id)?; }
    Ok(())
}

/// Runs are not restored for bot deliveries, so a process restart must not leave
/// old assignments permanently marked as active.
pub(crate) fn reconcile_in_progress(store: &Store) -> Result<()> {
    let direct = store.in_transaction_immediate(|| {
        store.db.execute("UPDATE bot_messages SET status='failed',result='Interrupted when PandaCode closed.',updated_at=?1 WHERE status='in_progress'", [crate::storage::now()]).map_err(|e| e.to_string())?;
        // Legacy queues may use unrelated ids. Only check a direct message's own row.
        let rollback = RollbackGuard::new(&store.db);
        let mut errors = Vec::new();
        let mut statement = store.db.prepare(
            "SELECT m.id,m.text,q.text FROM bot_messages m JOIN queued_messages q
             ON q.id=m.id AND q.session_id=m.target_session_id WHERE m.status='queued'"
        ).map_err(|e| e.to_string())?;
        let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).map_err(|e| e.to_string())?;
        for (id, body, prompt) in collect_recovery_rows(rows, &rollback, &mut errors)? {
            if !entry_matches(&prompt, true, &body) {
                fail_edited_message(store, &id).map_err(|e| e.to_string())?;
            }
        }
        Ok(errors)
    });
    // Commit interrupted deliveries and their posts before decoding any queued messages.
    let interrupted = store.in_transaction_immediate(|| reconcile_interrupted_deliveries(store));
    let queued = store.in_transaction_immediate(|| reconcile_queued_deliveries(store));
    let recovery_error = |result: Result<Vec<String>>| match result {
        Ok(errors) if errors.is_empty() => None,
        Ok(errors) => Some(errors.join("; ")),
        Err(error) => Some(error),
    };
    let errors: Vec<_> = [
        ("direct bot messages", recovery_error(direct)),
        ("interrupted shared-channel deliveries", recovery_error(interrupted)),
        ("queued shared-channel deliveries", recovery_error(queued)),
    ].into_iter().filter_map(|(phase, error)| error.map(|error| (phase, error))).collect();
    match errors.as_slice() {
        [] => Ok(()),
        [(_, error)] => Err(error.clone()),
        _ => Err(errors.into_iter().map(|(phase, error)| format!("{phase}: {error}")).collect::<Vec<_>>().join("; ")),
    }
}

fn reconcile_interrupted_deliveries(store: &Store) -> Result<Vec<String>> {
    let rollback = RollbackGuard::new(&store.db);
    let mut errors = Vec::new();
    let posts = recovery_posts(
        store,
        "SELECT id FROM bot_shared_channel_messages WHERE kind='user'
         AND (status='in_progress' OR id IN (
             SELECT message_id FROM bot_shared_channel_deliveries WHERE status='in_progress'
         ))",
        &rollback,
        &mut errors,
    )?;
    store.db.execute("UPDATE bot_shared_channel_deliveries SET status='failed',updated_at=?1 WHERE status='in_progress'", [crate::storage::now()]).map_err(|e| e.to_string())?;
    settle_recovery_posts(store, posts, errors)
}

fn reconcile_queued_deliveries(store: &Store) -> Result<Vec<String>> {
    let rollback = RollbackGuard::new(&store.db);
    let mut session_errors = Vec::new();
    // A queued assignment whose queue entry is gone was taken just before PandaCode closed.
    let queued: Vec<(String,String,String,String)> = {
        let mut statement = store.db.prepare("SELECT d.id,d.session_id,c.name,m.text FROM bot_shared_channel_deliveries d JOIN bot_shared_channel_messages m ON m.id=d.message_id JOIN bot_shared_channels c ON c.id=d.channel_id WHERE d.status='queued'").map_err(|e| e.to_string())?;
        let rows = statement.query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).map_err(|e| e.to_string())?;
        collect_recovery_rows(rows, &rollback, &mut session_errors)?
    };
    for (id, session_id, name, text) in queued {
        let queue = match message_queue::list(store, Some(&session_id)) {
            Ok(queue) => queue,
            // list returns strings. Only rusqlite row-decoding errors are safe to skip.
            Err(error) if !rollback.rolled_back()
                && (error.starts_with("Invalid column type ")
                    || error.starts_with("Conversion error from type ")) =>
            {
                session_errors.push(error);
                continue;
            }
            Err(error) => return Err(error),
        };
        let prefix = format!("Work requested in #{name}:");
        if queued_assignment(store, &queue, &id, &prefix, &text)?.is_none() {
            store.db.prepare_cached("UPDATE bot_shared_channel_deliveries SET status='failed',updated_at=?2 WHERE id=?1").and_then(|mut statement| statement.execute(params![id,crate::storage::now()])).map_err(|e| e.to_string())?;
        }
    }
    let posts = recovery_posts(
        store,
        "SELECT id FROM bot_shared_channel_messages WHERE kind='user' AND status IN ('queued','in_progress')",
        &rollback,
        &mut session_errors,
    )?;
    settle_recovery_posts(store, posts, session_errors)
}

fn settle_recovery_posts(store: &Store, posts: Vec<String>, mut errors: Vec<String>) -> Result<Vec<String>> {
    // Keep SQLite failures distinct from malformed delivery fields.
    for id in posts {
        match settle_post(store, &id) {
            Ok(()) => {}
            Err(error @ (rusqlite::Error::InvalidColumnType(..) | rusqlite::Error::FromSqlConversionFailure(..)))
                if !store.db.is_autocommit() => errors.push(format!("Post {id}: {error}")),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(errors)
}

fn recovery_posts(store: &Store, sql: &str, rollback: &RollbackGuard<'_>, errors: &mut Vec<String>) -> Result<Vec<String>> {
    let mut statement = store.db.prepare(sql).map_err(|error| error.to_string())?;
    let rows = statement.query_map([], |row| row.get(0)).map_err(|error| error.to_string())?;
    collect_recovery_rows(rows, rollback, errors)
}

fn collect_recovery_rows<T>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
    rollback: &RollbackGuard<'_>,
    errors: &mut Vec<String>,
) -> Result<Vec<T>> {
    let mut decoded = Vec::new();
    for row in rows {
        match row {
            Ok(row) => decoded.push(row),
            Err(error @ (rusqlite::Error::InvalidColumnType(..) | rusqlite::Error::FromSqlConversionFailure(..)))
                if !rollback.rolled_back() => errors.push(error.to_string()),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(decoded)
}

#[cfg(test)]
#[path = "shared_channels_tests.rs"]
mod tests;

#[cfg(test)]
mod startup_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn deferred_bot_start_preserves_deliveries_created_after_startup_recovery() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let session = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        store.db.execute(
            "INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at)
             VALUES('bot','Scout',?1,'claude','default','ask',1,1)", [&project.id],
        ).unwrap();
        let channel = create(&store, "launch", &["bot".into()]).unwrap();
        let start_delivery = |id: &str| {
            store.db.execute(
                "INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at)
                 VALUES(?1,?2,'user','draft it','in_progress',1)", params![id, channel.id],
            ).unwrap();
            store.db.execute(
                "INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at)
                 VALUES(?1,?2,?1,'bot',?3,'in_progress',1,1)", params![id, channel.id, session.id],
            ).unwrap();
        };
        let status = |id: &str| store.db.query_row(
            "SELECT status FROM bot_shared_channel_deliveries WHERE id=?1", [id], |r| r.get::<_, String>(0),
        ).unwrap();

        start_delivery("previous");
        super::super::recover_at_startup(&store).unwrap();
        assert_eq!(status("previous"), "failed");
        start_delivery("current");
        // The deferred scheduler startup checks recovery through the same entry point.
        super::super::recover_at_startup(&store).unwrap();
        assert_eq!(status("current"), "in_progress");
    }
}
/// The post, then the channel's latest other posts and replies, so the assigned bot can build on
/// what the user and other members already said.
fn text_for_assignment(channel: &SharedChannel, text: &str, history: &str) -> String {
    if history.is_empty() { return format!("Work requested in #{}:\n\n{}", channel.name, text); }
    format!("Work requested in #{}:\n\n{}\n\nRecent messages in #{} (context, oldest first):\n{}", channel.name, text, channel.name, history)
}

const HISTORY_CONTEXT: usize = 8;
const HISTORY_CHARS: usize = 600;

/// The channel's latest posts and replies other than `message_id`, oldest first, one per line.
pub(crate) fn recent_history(store: &Store, channel_id: &str, message_id: &str) -> Result<String> {
    let mut statement = store.db.prepare("SELECT b.name,m.text FROM bot_shared_channel_messages m LEFT JOIN bots b ON b.id=m.author_bot_id WHERE m.channel_id=?1 AND m.id<>?2 AND m.kind IN ('user','reply') ORDER BY m.created_at DESC,m.id DESC LIMIT ?3").map_err(|e| e.to_string())?;
    let rows = statement.query_map(params![channel_id,message_id,HISTORY_CONTEXT as i64], |r| Ok((r.get::<_,Option<String>>(0)?, r.get::<_,String>(1)?))).map_err(|e| e.to_string())?;
    let mut lines = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?.into_iter().map(|(author, text)| {
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let clipped: String = text.chars().take(HISTORY_CHARS).collect();
        format!("- {}: {}{}", author.unwrap_or_else(|| "You".into()), clipped, if clipped.len() < text.len() { "…" } else { "" })
    }).collect::<Vec<_>>();
    lines.reverse();
    Ok(lines.join("\n"))
}

fn prompt_matches(content: &str, sender_prefix: &str, text: &str) -> bool {
    let Some((header, body)) = content.split_once("\n\n") else { return false };
    if header != sender_prefix { return false; }
    body == text || body.strip_prefix(text).and_then(|tail| tail.strip_prefix("\n\n")).is_some_and(|context| {
        context.starts_with("Bot brief:\n")
            || ["Attached image: ", "Document context: ", "Folder context: ", "File: "].iter().any(|prefix| context.starts_with(prefix))
            || header.strip_prefix("Work requested in ").and_then(|name| name.strip_suffix(':'))
                .is_some_and(|name| context == "Brief" || context.starts_with(&format!("Recent messages in {name} (context, oldest first):\n")))
    })
}

/// `created_at` is shared by every delivery of one post or retry, so a failure early in a
/// post's fan-out never counts as superseded by its sibling (see `message_status`).
async fn send_channel_assignment(app: &tauri::AppHandle, channel_id: &str, message_id: &str, bot_id: &str, text: &str, created_at: i64) -> Result<()> {
    let state = app.state::<AppState>();
    // The delivery starts queued; the gateway marks it in progress when its turn launches
    // (`promote_taken`), so a finished run is credited only to the work it actually ran.
    let delivery_id = crate::storage::id();
    let (channel, bot, history) = {
        let store = crate::task_mode_gate::write_then_lock(&state.store)?;
        let channel = shared_channel(&store, channel_id)?;
        if channel.archived { return Err("This channel is deleted.".into()); }
        if !channel.member_ids.iter().any(|id| id == bot_id) { return Err("Choose a bot that belongs to this channel.".into()); }
        let bot = super::get(&store, bot_id)?;
        if bot.paused { return Err(format!("{} is paused.", bot.name)); }
        let (session_id, _) = super::thread_session(&store, &bot, DESKTOP, DESKTOP, &format!("{} · You", bot.name))?;
        let history = recent_history(&store, channel_id, message_id)?;
        store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'queued',?6,?6)", params![delivery_id,channel_id,message_id,bot_id,session_id,created_at]).map_err(|e| e.to_string())?;
        (channel, bot, history)
    };
    let inbound = gateway::Inbound { bot_id: bot.id.clone(), channel_id: DESKTOP.into(), thread: DESKTOP.into(), sender_id: format!("channel:{channel_id}"), sender_name: format!("#{}", channel.name), text: text_for_assignment(&channel, text, &history), trusted: true, image_ids: None, moodboard_ids: None };
    if let Err(error) = gateway::deliver_request(app, inbound, &delivery_id).await {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        store.db.execute("UPDATE bot_shared_channel_deliveries SET status='failed',updated_at=?2 WHERE id=?1 AND status IN ('queued','in_progress')", params![delivery_id,crate::storage::now()]).map_err(|e|e.to_string())?;
        update_message_status(&store, message_id)?;
        return Err(error);
    }
    // A Stop, archive or member removal that landed while this was being handed over found no
    // queue entry or run yet; stop what the hand-over just queued or started.
    // If the hand-over already launched the turn, stop that run directly: its queue entry is gone,
    // so re-queuing the row would let `stop_pending` miss the live session.
    let stopped_session: Option<String> = state.store.lock().map_err(|e| e.to_string())
        .and_then(|store| store.db.query_row("SELECT session_id FROM bot_shared_channel_deliveries WHERE id=?1 AND status='stopped'", [&delivery_id], |r| r.get(0)).optional().map_err(|e| e.to_string()))?;
    if let Some(session_id) = stopped_session {
        let running = crate::run_requests::lock_agents(&state.agents).map_err(|e| e.to_string())?.contains_key(&session_id);
        if running {
            let _ = crate::stop_session(app.clone(), app.state::<AppState>(), session_id).await;
        } else {
            state.store.lock().map_err(|e| e.to_string())
                .and_then(|store| store.db.execute("UPDATE bot_shared_channel_deliveries SET status='queued' WHERE id=?1 AND status='stopped'", [&delivery_id]).map_err(|e| e.to_string()))?;
            stop_pending(app, channel_id, Some(&[bot_id.to_owned()])).await?;
        }
    }
    let _ = app.emit("bot-shared-channel-changed", serde_json::json!({"channelId":channel_id}));
    Ok(())
}

pub(crate) async fn deliver_bot_message(app: &tauri::AppHandle, source: &Bot, source_thread: &super::Thread, target: &Bot, text: &str, depth: u8) -> Result<String> {
    let text = text.trim();
    if text.is_empty() { return Err("Write a message for the other bot.".into()); }
    if text.chars().count() > MAX_TEXT { return Err("Keep bot messages under 16,384 characters.".into()); }
    let state = app.state::<AppState>();
    let session_id = {
        let store = crate::task_mode_gate::write_then_lock(&state.store)?;
        let (session, _) = super::thread_session(&store, target, DESKTOP, DESKTOP, &format!("{} · You", target.name))?;
        session
    };
    // Queued until the gateway launches its turn (`promote_taken`).
    let id = crate::storage::id();
    {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        store.db.execute("INSERT INTO bot_messages(id,source_bot_id,target_bot_id,source_session_id,target_session_id,source_channel_id,source_external_id,text,status,depth,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'queued',?9,?10,?10)", params![id,source.id,target.id,source_thread.session_id,session_id,source_thread.channel_id,source_thread.external_id,text,depth as i64,crate::storage::now()]).map_err(|e| e.to_string())?;
    }
    let inbound = gateway::Inbound { bot_id: target.id.clone(), channel_id: DESKTOP.into(), thread: DESKTOP.into(), sender_id: format!("bot:{}", source.id), sender_name: format!("Message from {}", source.name), text: format!("Message from {}:\n\n{}", source.name, text), trusted: true, image_ids: None, moodboard_ids: None };
    if let Err(error) = gateway::deliver_request(app, inbound, &id).await {
        if let Ok(store) = state.store.lock() { let _ = store.db.execute("UPDATE bot_messages SET status='failed',updated_at=?2 WHERE id=?1", params![id,crate::storage::now()]); }
        let _=app.emit("bot-messages-changed", ());
        return Err(error);
    }
    let _ = app.emit("bot-messages-changed", ());
    let _ = app.emit("bots-changed", ());
    Ok(id)
}

pub(crate) fn current_hop_depth(store: &Store, session_id: &str) -> Result<u8> {
    let direct: i64 = store.db.prepare_cached("SELECT COALESCE(MAX(depth),0) FROM bot_messages WHERE target_session_id=?1 AND status='in_progress'").and_then(|mut statement| statement.query_row([session_id], |r| r.get(0))).map_err(|e| e.to_string())?;
    let channel: i64 = store.db.prepare_cached("SELECT COALESCE(MAX(d.depth),0) FROM bot_shared_channel_deliveries d WHERE d.session_id=?1 AND d.status='in_progress'").and_then(|mut statement| statement.query_row([session_id], |r| r.get(0))).map_err(|e| e.to_string())?;
    // A delegated bot's result becomes a new user message in the sender's ordinary task.
    // Recover that request's depth from the matching "Update from …" message so a queued
    // follow-up cannot reset the three-hop guard when a reply starts another turn.
    let latest_user: Option<String> = store.db.query_row("SELECT content FROM messages WHERE session_id=?1 AND role='user' ORDER BY id DESC LIMIT 1", [session_id], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
    let update_depth = if let Some(content) = latest_user {
        let mut statement = store.db.prepare("SELECT b.name,m.result,m.depth FROM bot_messages m JOIN bots b ON b.id=m.target_bot_id WHERE m.source_session_id=?1 AND m.result IS NOT NULL ORDER BY m.updated_at DESC").map_err(|e| e.to_string())?;
        let rows = statement.query_map([session_id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?.into_iter().find_map(|(name,result,depth)| {
            content.starts_with(&format!("Update from {name}:\n\n{result}")).then_some(depth)
        }).unwrap_or(0)
    } else { 0 };
    Ok(direct.max(channel).max(update_depth).clamp(0, 3) as u8)
}

pub(crate) fn markers(store: &Store, session_id: &str) -> Result<Vec<BotMessageMarker>> {
    let sql = "SELECT m.id,'sent',b.id,b.name,b.avatar,b.color,m.text,m.result,m.status,m.created_at FROM bot_messages m JOIN bots b ON b.id=m.target_bot_id WHERE m.source_session_id=?1 \
      UNION ALL SELECT m.id,'received',b.id,b.name,b.avatar,b.color,m.text,NULL,m.status,m.created_at FROM bot_messages m JOIN bots b ON b.id=m.source_bot_id WHERE m.target_session_id=?1 \
      UNION ALL SELECT m.id,'update',b.id,b.name,b.avatar,b.color,m.result,m.result,m.status,m.updated_at FROM bot_messages m JOIN bots b ON b.id=m.target_bot_id WHERE m.source_session_id=?1 AND m.result IS NOT NULL AND trim(m.result)<>'' \
      ORDER BY 10,1,2";
    let mut statement=store.db.prepare(sql).map_err(|e|e.to_string())?;
    let rows=statement.query_map([session_id],|r|Ok(BotMessageMarker{id:r.get(0)?,kind:r.get(1)?,bot_id:r.get(2)?,bot_name:r.get(3)?,avatar:r.get(4)?,color:r.get(5)?,text:r.get(6)?,result:r.get(7)?,status:status_label(r.get(8)?),created_at:r.get(9)?})).map_err(|e|e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e|e.to_string())
}

pub(crate) fn latest_reply(store: &Store, session_id: &str, turn: i64) -> Result<String> {
    // A steer is another user row, even while the same agent is running.
    let mut statement = store.db.prepare(
        "SELECT id,role,content FROM messages WHERE session_id=?1 AND id>?2 AND id<=?3
         AND role IN ('user','assistant') ORDER BY id"
    ).map_err(|e|e.to_string())?;
    let rows = statement.query_map(params![session_id,turn,message_queue::public_reply_end(session_id)], |r|
        Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?))
    ).map_err(|e|e.to_string())?;
    let mut replies = Vec::new();
    for row in rows {
        let (id, role, content) = row.map_err(|e|e.to_string())?;
        if role == "assistant" { replies.push(content); }
        else if !continuation(store, session_id, id, &content) { break; }
    }
    Ok(replies.join("\n\n").trim().to_owned())
}

/// What a usage limit's resume sends (the window's `continueAfterLimit`, `headless.rs`, a retry).
const RESUME: &str = "Continue where you left off.";

/// Match the whole continueOnConnection notice. Both slots can contain arbitrary punctuation
/// or even the delimiter. Unknown names (including deleted connections) stay private.
fn continuation(store: &Store, session_id: &str, id: i64, content: &str) -> bool {
    if content == RESUME { return true; }
    let Some(body) = content.strip_prefix(RESUME)
        .and_then(|s| s.strip_prefix(" (Moved to the connection “"))
        .and_then(|s| s.strip_suffix(" reached its usage limit.)")) else { return false };
    let Ok(provider) = store.provider_at_message(session_id, id) else { return false };
    let label = crate::providers::PROVIDERS.iter().find(|(key, _)| *key == provider).map_or(provider.as_str(), |(_, name)| *name);
    let defaults = [label, &provider].map(|name| format!("the default {name} setup"));
    let names = crate::connections::pool_members(&provider).into_iter().map(|c| c.name);
    // Gateway fixtures run without the process-wide connection configuration.
    #[cfg(test)]
    let names = names.chain(["Work".to_owned(), "“Home” because %_".to_owned()]);
    let names: HashSet<_> = names.collect();
    names.iter().any(|target| {
        body.strip_prefix(target.as_str()).and_then(|rest| rest.strip_prefix("” because "))
            .is_some_and(|from| defaults.iter().any(|name| name == from) || names.contains(from))
    })
}

/// Follow consecutive resumes back to their prompt, from the ending turn or the latest user row for Stop.
fn request_prompt(store: &Store, session_id: &str, turn: Option<i64>) -> Result<Option<String>> {
    let mut statement = store.db.prepare(
        "SELECT id,content FROM messages WHERE session_id=?1 AND role='user' AND id<=?2 ORDER BY id DESC"
    ).map_err(|e|e.to_string())?;
    let rows = statement.query_map(params![session_id,turn.unwrap_or(i64::MAX)], |r|
        Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?))
    ).map_err(|e|e.to_string())?;
    for (index, row) in rows.enumerate() {
        let (id, content) = row.map_err(|e|e.to_string())?;
        if index == 0 && turn.is_some_and(|turn| turn != id) { return Ok(None); }
        if !continuation(store, session_id, id, &content) { return Ok(Some(content)); }
    }
    Ok(None)
}

/// The request the run that just ended carried, if any, and the older ones it superseded. Decide it
/// before anything can start the session's next turn. A run carries a request only when its own
/// prompt `turn` has that request's words, or resumes the turn that had them: a person's private
/// message carries none, so its reply is never credited. A request held for a backup model or a
/// reset cannot run again once another prompt follows it (the card and the reset both act on the
/// latest one), so the caller settles it as failed. A stopped or already settled request is
/// dropped. When the work is `over` the record is taken, as it always settles; a failed run keeps
/// it for the backup run or hold that may continue the work, until [`settle_ended`].
pub(crate) fn ended_request(store: &Store, session_id: &str, turn: i64, over: bool) -> (Option<Running>, Vec<Running>) {
    // A goal control has no prompt and changes nothing for a held request.
    if turn == 0 { return (None, Vec::new()); }
    let prompt = request_prompt(store, session_id, Some(turn)).ok().flatten();
    let Ok(mut map) = running().lock() else { return (None, Vec::new()) };
    // Nothing recorded for the session: only a saved request with the prompt's own words is this run's.
    let Some(list) = map.remove(session_id) else {
        return (prompt.and_then(|prompt| find_request(store, session_id, &prompt, None, "in_progress", "updated_at DESC,created_at DESC,id DESC")), Vec::new());
    };
    let mut ended = None;
    let mut superseded = Vec::new();
    for mut claim in list.claims.into_iter().rev() {
        let (table, id) = match &claim.request {
            Running::Message(id) => ("bot_messages", id),
            Running::Delivery(id) => ("bot_shared_channel_deliveries", id),
        };
        if store.db.query_row(&format!("SELECT 1 FROM {table} WHERE id=?1 AND status='in_progress'"), [id], |_| Ok(())).is_err() { continue; }
        if !list.private_edit && ended.is_none() && prompt.as_deref().map(str::trim) == Some(claim.prompt.as_str()) {
            ended = Some(claim.request.clone());
            if !over {
                claim.held = true;
                map.insert(session_id.to_owned(), SessionClaims { claims: vec![claim], private_edit: false });
            }
        } else {
            superseded.push(claim.request);
        }
    }
    (ended, superseded)
}

/// Finalizes a request still in progress with its run's outcome (`completed`, `failed` or
/// `stopped`): the reply goes into its channel, or into the update returned for the bot that sent
/// it, which a stopped one does not get. Also returns the channel that changed.
pub(super) fn settle(store: &Store, request: &Running, status: &str, reply: &str) -> (Option<gateway::Inbound>, Option<String>) {
    let successful = status == "completed";
    match request {
        Running::Message(id) if status == "stopped" => {
            let _=store.db.execute("UPDATE bot_messages SET status='stopped',updated_at=?2 WHERE id=?1 AND status='in_progress'",params![id,crate::storage::now()]);
            (None,None)
        }
        Running::Message(id) => {
            let Ok((source_bot_id,target_bot_id,source_channel_id,source_external_id)) = store.db.query_row("SELECT source_bot_id,target_bot_id,source_channel_id,source_external_id FROM bot_messages WHERE id=?1 AND status='in_progress'", [id], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))) else { return (None,None) };
            let result = if !successful { "I couldn't finish that message. Check PandaCode for details." } else if reply.trim().is_empty() { "The bot finished without a text reply." } else { reply.trim() };
            let _=store.db.execute("UPDATE bot_messages SET status=?2,result=?3,updated_at=?4 WHERE id=?1",params![id,status,result,crate::storage::now()]);
            let (Ok(source),Ok(target)) = (super::get(store,&source_bot_id),super::get(store,&target_bot_id)) else { return (None,None) };
            let text=format!("Update from {}:\n\n{}",target.name,result);
            (Some(gateway::Inbound{bot_id:source.id,channel_id:source_channel_id,thread:source_external_id,sender_id:format!("bot-update:{id}"),sender_name:format!("Update from {}",target.name),text,trusted:true,image_ids:None,moodboard_ids:None}),None)
        }
        Running::Delivery(id) => {
            let Ok((channel_id,message_id,bot_id)) = store.db.query_row("SELECT channel_id,message_id,bot_id FROM bot_shared_channel_deliveries WHERE id=?1 AND status='in_progress'", [id], |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))) else { return (None,None) };
            let _=store.db.execute("UPDATE bot_shared_channel_deliveries SET status=?2,updated_at=?3 WHERE id=?1",params![id,status,crate::storage::now()]);
            if successful && !reply.trim().is_empty() {
                let _=store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,author_bot_id,text,created_at) VALUES(?1,?2,'reply',?3,?4,?5)",params![crate::storage::id(),channel_id,bot_id,reply.trim(),crate::storage::now()]);
            }
            let _=update_message_status(store,&message_id);
            (None,Some(channel_id))
        }
    }
}

/// Settles the request of a dismissed hold, whose last prompt is `turn`, as failed: no run end
/// will. When a newer run is already at work, its end does it (`ended_request`).
pub(crate) async fn hold_dismissed(app: &tauri::AppHandle, session_id: &str, turn: i64) {
    let state = app.state::<AppState>();
    if crate::run_requests::lock_agents(&state.agents).map_or(true, |agents| agents.contains_key(session_id)) { return; }
    let (request, superseded) = state.store.lock().map(|store| ended_request(&store, session_id, turn, true)).unwrap_or_default();
    for request in request.into_iter().chain(superseded) { settle_ended(app, session_id, Some(request), "failed", "").await; }
}

/// Finalize the assignment whose turn just ended ([`ended_request`]), copy its result into the
/// channel or sender thread, then promote the next queued collaboration request if the ordinary
/// gateway started it.
pub(crate) async fn settle_ended(app: &tauri::AppHandle, session_id: &str, request: Option<Running>, status: &str, reply: &str) {
    let state=app.state::<AppState>();
    if let Some(request) = &request {
        forget(session_id, request);
        let (update,channel_id) = match state.store.lock() { Ok(store)=>settle(&store,request,status,reply), Err(_)=>return };
        if let Some(update) = update { let _=gateway::deliver(app,update).await; }
        if let Some(channel_id) = channel_id { let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel_id})); }
    }
    // The window may have sent the next queued entry itself; credit it to its request.
    let running=crate::run_requests::lock_agents(&state.agents).map(|agents|agents.contains_key(session_id)).unwrap_or(false);
    if running {
        if let Ok(store)=state.store.lock() {
            promote_current(&store, session_id);
        }
    }
    let _=app.emit("bot-messages-changed",());
}

pub(super) fn promote_current(store: &Store, session_id: &str) {
    // Only a window launch needs attribution here. Native launches already own their prompt.
    let current: Option<String> = store.db.query_row("SELECT content FROM messages WHERE session_id=?1 AND role='user' ORDER BY id DESC LIMIT 1", [session_id], |r| r.get(0)).ok();
    let Some(current) = current else { return };
    if running().lock().is_ok_and(|map| map.get(session_id).is_some_and(|session| {
        session.private_edit || session.claims.iter().any(|claim| !claim.held || claim.prompt == current.trim())
    })) { return; }
    promote_taken(store, session_id, &current);
}

#[tauri::command]
pub async fn bot_shared_channels(state: State<'_,AppState>) -> Result<Vec<SharedChannel>> {
    let store = state.store.lock().map_err(|e|e.to_string())?;
    list(&store)
}

#[tauri::command]
pub async fn bot_shared_channel_detail(state: State<'_,AppState>, channel_id:String, limit:Option<usize>) -> Result<SharedChannelDetail> {
    let store = state.store.lock().map_err(|e|e.to_string())?;
    detail(&store,&channel_id,limit.unwrap_or(HISTORY_PAGE))
}

#[tauri::command]
pub async fn bot_shared_channel_create(app:tauri::AppHandle,state:State<'_,AppState>,name:String,member_ids:Vec<String>) -> Result<SharedChannel> {
    let store = state.store.lock().map_err(|e|e.to_string())?;
    let channel=create(&store,&name,&member_ids)?;
    drop(store);
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel.id}));
    Ok(channel)
}

#[tauri::command]
pub async fn bot_shared_channel_update(app:tauri::AppHandle,state:State<'_,AppState>,channel_id:String,name:String,member_ids:Vec<String>,lead_bot_id:Option<String>) -> Result<SharedChannel> {
    let (channel,removed)={
        let store = state.store.lock().map_err(|e|e.to_string())?;
        let before=shared_channel(&store,&channel_id)?.member_ids;
        let channel=update(&store,&channel_id,&name,&member_ids,lead_bot_id.as_deref())?;
        let removed:Vec<String>=before.into_iter().filter(|id| !channel.member_ids.contains(id)).collect();
        (channel,removed)
    };
    // A removed member's pending work stops; its posts can be continued by the others.
    if !removed.is_empty() { stop_pending(&app,&channel_id,Some(&removed)).await?; }
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel.id}));
    Ok(channel)
}

#[tauri::command]
pub async fn bot_shared_channel_archive(app:tauri::AppHandle,state:State<'_,AppState>,channel_id:String,archived:bool) -> Result<()> {
    // Archive first, so no post is admitted while its pending work stops.
    set_archived(&*state.store.lock().map_err(|e|e.to_string())?,&channel_id,archived)?;
    if archived { stop_pending(&app,&channel_id,None).await?; }
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel_id}));
    Ok(())
}

#[tauri::command]
pub async fn bot_shared_channel_post(app:tauri::AppHandle,_state:State<'_,AppState>,channel_id:String,text:String,recipients:Option<Vec<String>>) -> Result<()> {
    post(&app,&channel_id,&text,recipients).await
}

/// Posts to a room: stores the post, then assigns it to the routed members. The desktop
/// command and the Connect bridge (`remote/methods/rooms.rs`) both come through here, so a
/// phone post and a composer post behave identically.
pub(crate) async fn post(app:&tauri::AppHandle,channel_id:&str,text:&str,recipients:Option<Vec<String>>) -> Result<()> {
    let state=app.state::<AppState>();
    let text=text.trim().to_owned();
    if text.is_empty() || text.chars().count()>MAX_TEXT { return Err("Write a channel message under 16,384 characters.".into()); }
    let channel_id=channel_id.to_owned();
    let (channel,message_id,recipients)={
        let store=state.store.lock().map_err(|e|e.to_string())?;
        let channel=shared_channel(&store,&channel_id)?;
        if channel.archived { return Err("This channel is deleted.".into()); }
        let recipients=route_recipients(&channel.member_ids,channel.lead_bot_id.as_deref(),recipients.as_deref().unwrap_or_default())?;
        let message_id=crate::storage::id();
        store.db.execute("INSERT INTO bot_shared_channel_messages(id,channel_id,kind,text,status,created_at) VALUES(?1,?2,'user',?3,'in_progress',?4)",params![message_id,channel_id,text,crate::storage::now()]).map_err(|e|e.to_string())?;
        (channel,message_id,recipients)
    };
    let posted_at=crate::storage::now();
    for bot_id in recipients {
        if let Err(error)=send_channel_assignment(app,&channel_id,&message_id,&bot_id,&text,posted_at).await {
            if let Ok(store)=state.store.lock() {
                // send_channel_assignment already recorded the failure once it had a delivery row.
                let _=store.db.execute("INSERT INTO bot_shared_channel_deliveries(id,channel_id,message_id,bot_id,session_id,status,created_at,updated_at) SELECT ?1,?2,?3,?4,session_id,'failed',?5,?5 FROM bot_threads WHERE bot_id=?4 AND channel_id=?6 AND NOT EXISTS (SELECT 1 FROM bot_shared_channel_deliveries WHERE message_id=?3 AND bot_id=?4) LIMIT 1",params![crate::storage::id(),channel_id,message_id,bot_id,posted_at,DESKTOP]);
                let _=update_message_status(&store,&message_id);
            }
            super::note(app,&bot_id,"error",&format!("Channel assignment failed: {}",error.chars().take(160).collect::<String>()),serde_json::json!({"channelId":channel.id,"messageId":message_id}));
        }
    }
    {
        let store=state.store.lock().map_err(|e|e.to_string())?;
        update_message_status(&store,&message_id)?;
    }
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel_id}));
    Ok(())
}

pub(super) fn matches_delivery(store: &Store, session_id: &str, delivery_id: &str, assignment_prefix: &str, text: &str) -> Result<bool> {
    let latest = request_prompt(store, session_id, None)?;
    Ok(latest.as_deref().is_some_and(|content| {
        let map = self::running().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let claim = map.get(session_id).and_then(|session| session.claims.iter().rev().find(|claim| claim.prompt == content.trim()));
        claim.map_or_else(|| prompt_matches(content, assignment_prefix, text), |claim| claim.request == Running::Delivery(delivery_id.to_owned()))
    }))
}

/// Stops a channel's unfinished deliveries (only `bots`' ones, when given). A queued assignment
/// leaves its bot's queue; one already taken from the queue or running stops that bot's turn
/// when the turn is this assignment. The records stay, marked stopped.
async fn stop_pending(app:&tauri::AppHandle,channel_id:&str,bots:Option<&[String]>) -> Result<()> {
    let state=app.state::<AppState>();
    let mut cancelled_holds=false;
    let mut changed_queues = HashSet::new();
    let stop_sessions = (|| -> Result<HashSet<String>> {
        let running: HashSet<String> = crate::run_requests::lock_agents(&state.agents).map_err(|e|e.to_string())?.keys().cloned().collect();
        let store=state.store.lock().map_err(|e|e.to_string())?;
        let channel=shared_channel(&store,channel_id)?;
        let deliveries: Vec<(String,String,String,String,String,String)> = {
            let mut statement=store.db.prepare("SELECT d.id,d.message_id,d.session_id,d.status,m.text,d.bot_id FROM bot_shared_channel_deliveries d JOIN bot_shared_channel_messages m ON m.id=d.message_id WHERE d.channel_id=?1 AND d.status IN ('queued','in_progress') ORDER BY d.created_at,d.id").map_err(|e|e.to_string())?;
            let rows=statement.query_map([channel_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).map_err(|e|e.to_string())?;
            rows.collect::<rusqlite::Result<_>>().map_err(|e|e.to_string())?
        };
        let assignment_prefix=format!("Work requested in #{}:",channel.name);
        let mut stop_sessions=HashSet::new();
        let mut stopped_messages=HashSet::new();
        for (delivery_id,message_id,session_id,status,text,bot_id) in deliveries {
            if bots.is_some_and(|bots| !bots.contains(&bot_id)) { continue; }
            if status == "queued" {
                let queue = message_queue::list(&store, Some(&session_id))?;
                if let Some(queued) = queued_assignment(&store, &queue, &delivery_id, &assignment_prefix, &text)? {
                    let _=message_queue::remove_delivered(&store,&queued.id);
                    changed_queues.insert(session_id.clone());
                }
            } else if status == "in_progress"
                && matches_delivery(&store, &session_id, &delivery_id, &assignment_prefix, &text)?
            {
                if running.contains(&session_id) {
                    stop_sessions.insert(session_id.clone());
                } else {
                    // Held by failover: no run will end for it, so drop the hold and its card.
                    forget(&session_id,&Running::Delivery(delivery_id.clone()));
                    super::failover::cancel(&session_id);
                    store.set_resume_at_reset(&session_id,false)?;
                    cancelled_holds=true;
                }
            }
            store.db.execute("UPDATE bot_shared_channel_deliveries SET status='stopped',updated_at=?2 WHERE id=?1",params![delivery_id,crate::storage::now()]).map_err(|e|e.to_string())?;
            stopped_messages.insert(message_id);
        }
        for message_id in &stopped_messages { update_message_status(&store,message_id)?; }
        Ok(stop_sessions)
    })();
    for sid in changed_queues {
        let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": sid }));
    }
    for id in stop_sessions? { let _=crate::stop_session(app.clone(),app.state::<AppState>(),id).await; }
    if cancelled_holds { let _=app.emit("bot-messages-changed",()); let _=app.emit("sessions-changed",()); }
    Ok(())
}

/// Marks the queued bot message or channel delivery a turn about to launch (or a just-taken queue
/// entry) belongs to as in progress, in the same store lock as the launch or take, so Stop never
/// sees it queued with no queue row and a finished run is credited to the work it ran. Returns
/// the request, also recorded as the session's next running request for [`ended_request`].
pub(crate) fn promote_taken(store: &Store, session_id: &str, text: &str) -> Option<Running> {
    promote_entry(store, session_id, text, None)
}

pub(crate) fn promote_entry(store: &Store, session_id: &str, text: &str, entry: Option<&str>) -> Option<Running> {
    let prompt = text.trim();
    if running().lock().ok()?.get(session_id).is_some_and(|session| session.claims.iter().any(|claim| !claim.held && claim.prompt == prompt)) {
        return None;
    }
    let promoted = promote(store, session_id, text, entry)?;
    let claim = Claim { request: promoted.clone(), prompt: prompt.to_owned(), held: false };
    if let Ok(mut map) = running().lock() {
        let session = map.entry(session_id.to_owned()).or_default();
        session.private_edit = false;
        session.claims.push(claim);
    }
    Some(promoted)
}

/// A bot request a turn carries: a `bot_messages` id or a channel delivery id.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Running { Message(String), Delivery(String) }

struct Claim {
    request: Running,
    prompt: String,
    held: bool,
}

/// Requests promoted per session, oldest first; a finished run settles the one its prompt carries.
#[derive(Default)]
struct SessionClaims {
    claims: Vec<Claim>,
    // Keep the native launch's decision through promote_current and ended_request,
    // even when the edit looks exactly like another request or a held turn's resume.
    private_edit: bool,
}

fn running() -> &'static Mutex<HashMap<String, SessionClaims>> {
    static RUNNING: std::sync::OnceLock<Mutex<HashMap<String, SessionClaims>>> = std::sync::OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

fn forget(session_id: &str, request: &Running) {
    if let Ok(mut map) = running().lock() {
        if let Some(session) = map.get_mut(session_id) {
            session.claims.retain(|item| &item.request != request);
            if session.claims.is_empty() && !session.private_edit { map.remove(session_id); }
        }
    }
}

/// A promoted request whose turn did not launch goes back to queued (its queue entry is
/// restored or its sender settles it), so Stop finds it and no later run is credited with it.
pub(crate) fn launch_failed(store: &Store, session_id: &str, request: &Running) {
    forget(session_id, request);
    let now = crate::storage::now();
    match request {
        Running::Message(id) => { let _ = store.db.execute("UPDATE bot_messages SET status='queued',updated_at=?2 WHERE id=?1 AND status='in_progress'", params![id,now]); }
        Running::Delivery(id) => {
            let _ = store.db.execute("UPDATE bot_shared_channel_deliveries SET status='queued',updated_at=?2 WHERE id=?1 AND status='in_progress'", params![id,now]);
            let message_id: Option<String> = store.db.query_row("SELECT message_id FROM bot_shared_channel_deliveries WHERE id=?1",[id],|r|r.get(0)).ok();
            if let Some(message_id) = message_id { let _ = update_message_status(store,&message_id); }
        }
    }
}

/// A queue entry taken by a process that was killed before its turn started is back in its queue
/// (`live_checkpoint`): the request [`promote_taken`] marked for it waits again too, or startup
/// would fail it and the resumed entry's reply would not reach its channel or sender.
/// Call it in the transaction that gives the entry back, before [`reconcile_in_progress`].
pub(crate) fn requeue_taken(store: &Store, session_id: &str, entry: &str, text: &str) {
    if let Some(request) = find_request(store, session_id, text, Some(entry), "in_progress", "updated_at DESC,created_at DESC,id DESC") {
        launch_failed(store, session_id, &request);
    }
}

// A rename changes the name in the header, never its kind or the request body.
fn entry_matches(prompt: &str, direct: bool, body: &str) -> bool {
    let Some((header, _)) = prompt.split_once("\n\n") else { return false };
    let prefix = if direct { "Message from " } else { "Work requested in #" };
    header.strip_prefix(prefix).and_then(|name| name.strip_suffix(':'))
        .is_some_and(|name| !name.trim().is_empty() && !name.contains(['\r', '\n']))
        && prompt_matches(prompt, header, body)
}

fn fail_edited_message(store: &Store, id: &str) -> rusqlite::Result<usize> {
    store.db.execute("UPDATE bot_messages SET status='failed',updated_at=?2 WHERE id=?1 AND status='queued'", params![id,crate::storage::now()])
}

/// The queue edit and the request losing its reply destination must commit together.
pub(crate) fn fail_edited_entry(store: &Store, session: &str, entry: &str) -> Result<()> {
    if let Some((request, status, _)) = entry_request(store, session, entry)? {
        if status == "queued" {
            fail_edited_request(store, &request)?;
        }
    }
    Ok(())
}

// The window supplies Undo's contents. Keep proof of the exact removed entry on
// this connection only, in the same transaction as its removal (including Connect).
pub(crate) fn remove_entry(store: &Store, entry: &message_queue::QueuedMessage) -> Result<()> {
    let Some((request, status, _)) = entry_request(store, &entry.session_id, &entry.id)? else { return Ok(()) };
    if status != "queued" { return Ok(()); }
    fail_edited_request(store, &request)?;
    let digest = crate::turn_origin::entry_digest(&entry.text, &entry.attachments);
    store.db.execute_batch("CREATE TEMP TABLE IF NOT EXISTS removed_requests(id TEXT PRIMARY KEY,session TEXT,digest BLOB)")
        .map_err(|e| e.to_string())?;
    store.db.execute("INSERT OR REPLACE INTO temp.removed_requests VALUES(?1,?2,?3)", params![entry.id,entry.session_id,&digest[..]])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn undo_remove(store: &Store, entry: &message_queue::QueuedMessage) -> Result<()> {
    let Some((request, status, _)) = entry_request(store, &entry.session_id, &entry.id)? else { return Ok(()) };
    if status != "failed" || !store.db.table_exists(Some("temp"), "removed_requests").map_err(|e| e.to_string())? {
        return Ok(());
    }
    let digest = crate::turn_origin::entry_digest(&entry.text, &entry.attachments);
    let exact = store.db.query_row("DELETE FROM temp.removed_requests WHERE id=?1 RETURNING session=?2 AND digest=?3",
        params![entry.id,entry.session_id,&digest[..]], |row| row.get::<_,bool>(0)).optional().map_err(|e| e.to_string())?;
    if exact != Some(true) { return Ok(()); }
    let now = crate::storage::now();
    match request {
        Running::Message(id) => {
            store.db.execute("UPDATE bot_messages SET status='queued',updated_at=?2 WHERE id=?1 AND status='failed'", params![id,now]).map_err(|e| e.to_string())?;
        }
        Running::Delivery(id) => {
            // A retry, archive or membership change can supersede the removal before Undo.
            let post = store.db.query_row(
                "UPDATE bot_shared_channel_deliveries AS d SET status='queued',updated_at=?2 WHERE id=?1 AND status='failed'
                 AND EXISTS(SELECT 1 FROM bot_shared_channels c JOIN bot_shared_channel_members b ON b.channel_id=c.id
                            WHERE c.id=d.channel_id AND c.archived=0 AND b.bot_id=d.bot_id)
                 AND NOT EXISTS(SELECT 1 FROM bot_shared_channel_deliveries newer WHERE newer.message_id=d.message_id AND newer.created_at>d.created_at)
                 RETURNING message_id", params![id,now], |row| row.get::<_,String>(0),
            ).optional().map_err(|e| e.to_string())?;
            if let Some(post) = post { update_message_status(store, &post)?; }
        }
    }
    Ok(())
}

fn fail_edited_request(store: &Store, request: &Running) -> Result<()> {
    match request {
        Running::Message(id) => {
            fail_edited_message(store, id).map_err(|e| e.to_string())?;
        }
        Running::Delivery(id) => {
            let post: String = store.db.query_row(
                "UPDATE bot_shared_channel_deliveries SET status='failed',updated_at=?2 WHERE id=?1 AND status='queued' RETURNING message_id",
                params![id,crate::storage::now()], |r| r.get(0),
            ).map_err(|e| e.to_string())?;
            update_message_status(store, &post)?;
        }
    }
    Ok(())
}

fn entry_request(store: &Store, session_id: &str, entry: &str) -> Result<Option<(Running, String, String)>> {
    store.db.prepare_cached(
        "SELECT 1,status,text FROM bot_messages WHERE id=?1 AND target_session_id=?2
         UNION ALL SELECT 0,d.status,m.text FROM bot_shared_channel_deliveries d
         JOIN bot_shared_channel_messages m ON m.id=d.message_id WHERE d.id=?1 AND d.session_id=?2"
    ).and_then(|mut query| query.query_row([entry, session_id], |row| {
        let request = if row.get::<_, bool>(0)? { Running::Message(entry.into()) } else { Running::Delivery(entry.into()) };
        Ok((request, row.get(1)?, row.get(2)?))
    }).optional()).map_err(|e| e.to_string())
}

fn queued_assignment<'a>(store: &Store, queue: &'a [message_queue::QueuedMessage], id: &str, prefix: &str, text: &str) -> Result<Option<&'a message_queue::QueuedMessage>> {
    if let Some(item) = queue.iter().find(|item| item.id == id) {
        return Ok(entry_matches(&item.text, false, text).then_some(item));
    }
    for item in queue {
        if prompt_matches(&item.text, prefix, text) && entry_request(store, &item.session_id, &item.id)?.is_none() {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

/// A queued id is authoritative after migration. Only old checkpoints may need
/// to find an already running request by text when giving an entry back.
fn find_request(store: &Store, session_id: &str, text: &str, entry: Option<&str>, status: &str, order: &str) -> Option<Running> {
    if let Some(entry) = entry {
        if let Some((request, current, body)) = entry_request(store, session_id, entry).ok()? {
            if current == status
                && entry_matches(text, matches!(request, Running::Message(_)), &body)
            {
                return Some(request);
            }
            // A saved edit already failed its request, even if its prompt still looks valid.
            // Older entries can still be detected by the text check above.
            if status == "queued" {
                running().lock().ok()?.entry(session_id.to_owned()).or_default().private_edit = true;
                if current == status {
                    fail_edited_request(store, &request).ok()?;
                }
            }
            return None;
        }
        if status == "queued" {
            if text.starts_with("Message from ") || text.starts_with("Work requested in #") {
                running().lock().ok()?.entry(session_id.to_owned()).or_default().private_edit = true;
            }
            return None;
        }
    }
    request_by_text(store, session_id, text, status, order).ok()?
}

/// Before 0.3.200 the queue assigned its own id. Bind the original prompt before
/// edits can change it. Reserve exact headers before considering renames.
/// Returns whether any restored entry needs its in-memory hold refreshed.
pub(super) fn link_legacy_queue(store: &Store) -> rusqlite::Result<bool> {
    let db = &store.db;
    if db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? > crate::storage::SCHEMA_VERSION {
        return Ok(false);
    }
    let mut query = db.prepare(
        "SELECT q.id,q.session_id,q.text FROM queued_messages q
         WHERE (q.text GLOB 'Message from *' OR q.text GLOB 'Work requested in #*')
         AND NOT EXISTS(SELECT 1 FROM bot_messages WHERE id=q.id)
         AND NOT EXISTS(SELECT 1 FROM bot_shared_channel_deliveries WHERE id=q.id)
         ORDER BY q.session_id,q.position,q.created_at,q.rowid"
    )?;
    let entries = query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let restored: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='restored_queue')", [], |row| row.get(0))?;
    // restored_queue references queued_messages without ON UPDATE CASCADE.
    if restored && !entries.is_empty() { db.execute_batch("PRAGMA defer_foreign_keys=ON")?; }
    let mut refresh = false;
    let mut link = |old: &str, id: &str| -> rusqlite::Result<()> {
        db.execute("UPDATE queued_messages SET id=?2 WHERE id=?1", [old, id])?;
        db.execute("UPDATE queue_deliveries SET id=?2 WHERE id=?1", [old, id])?;
        if restored {
            refresh |= db.execute("UPDATE restored_queue SET id=?2 WHERE id=?1", [old, id])? > 0;
        }
        Ok(())
    };
    // An old queue may be missing a removed twin. Pair complete groups in
    // order only. Overlapping groups (a body that looks like context) and
    // incomplete ones must not donate a request to the rename pass either.
    let mut groups = HashMap::<Vec<String>, Vec<String>>::new();
    let mut reserved = HashSet::new();
    let mut overlap = HashSet::new();
    let mut unmatched = Vec::new();
    for (old, session, text) in entries {
        let direct = text.starts_with("Message from ");
        let mut candidates = request_rows(store, &session, direct, "queued", "created_at,id")?;
        candidates.retain(|(_, header, body)| prompt_matches(&text, header, body));
        let different_bodies = candidates.windows(2).any(|pair| pair[0].2 != pair[1].2);
        let ids: Vec<_> = candidates.into_iter().map(|(id, _, _)| id).collect();
        if different_bodies { overlap.extend(ids.iter().cloned()); }
        if ids.is_empty() {
            unmatched.push((old, session, text));
            continue;
        }
        groups.entry(ids).or_default().push(old);
    }
    for id in groups.keys().flatten() {
        if !reserved.insert(id.clone()) { overlap.insert(id.clone()); }
    }
    for (ids, old) in groups {
        if ids.len() == old.len() && !ids.iter().any(|id| overlap.contains(id)) {
            for (old, id) in old.iter().zip(ids) { link(old, &id)?; }
        }
    }
    // A rename loses the header evidence. Require uniqueness in both directions,
    // counting even shorter bodies that could be followed by generated context.
    let mut claims = HashMap::new();
    for (old, session, text) in &unmatched {
        let direct = text.starts_with("Message from ");
        let mut candidates = request_rows(store, session, direct, "queued", "created_at,id")?;
        candidates.retain(|(_, _, body)| entry_matches(text, direct, body));
        let sole = (candidates.len() == 1 && !reserved.contains(&candidates[0].0)).then_some(old);
        for (id, _, _) in candidates {
            claims.entry(id).and_modify(|claim| *claim = None).or_insert(sole);
        }
    }
    for (id, old) in claims {
        if let Some(old) = old { link(old, &id)?; }
    }
    // Now only linked rows and deliveries owned by another live host can
    // still be queued. Never leave a removed or ambiguous request claimable
    // by a later private message, even after another restart.
    let now = crate::storage::now();
    db.execute("UPDATE bot_messages AS m SET status='failed',updated_at=?1 WHERE status='queued'
        AND NOT EXISTS(SELECT 1 FROM queued_messages WHERE id=m.id AND session_id=m.target_session_id)
        AND NOT EXISTS(SELECT 1 FROM queue_deliveries WHERE id=m.id AND session_id=m.target_session_id)", [now])?;
    let mut failed = db.prepare("UPDATE bot_shared_channel_deliveries AS d SET status='failed',updated_at=?1 WHERE status='queued'
        AND NOT EXISTS(SELECT 1 FROM queued_messages WHERE id=d.id AND session_id=d.session_id)
        AND NOT EXISTS(SELECT 1 FROM queue_deliveries WHERE id=d.id AND session_id=d.session_id)
        RETURNING message_id")?;
    let posts = failed.query_map([now], |row| row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for post in posts { settle_post(store, &post)?; }
    Ok(refresh)
}

fn request_by_text(store: &Store, session_id: &str, text: &str, status: &str, order: &str) -> rusqlite::Result<Option<Running>> {
    let Some((_, body)) = text.split_once("\n\n") else { return Ok(None) };
    let direct = text.starts_with("Message from ");
    if !direct && !text.starts_with("Work requested in #") { return Ok(None); }
    // Exact bodies win. Resolve appended context by longest matching body.
    let body_len = body.len();
    let best = request_rows(store, session_id, direct, status, order)?.into_iter()
        .filter(|(_, header, body)| prompt_matches(text, header, body))
        .min_by_key(|(_, _, body)| (body.len() != body_len, std::cmp::Reverse(body.len())));
    Ok(best.map(|(id, _, _)| if direct { Running::Message(id) } else { Running::Delivery(id) }))
}

fn request_rows(store: &Store, session_id: &str, direct: bool, status: &str, order: &str) -> rusqlite::Result<Vec<(String, String, String)>> {
    let sql = if direct {
        "SELECT m.id,'Message from '||b.name||':',m.text FROM bot_messages m JOIN bots b ON b.id=m.source_bot_id WHERE m.target_session_id=?1 AND m.status=?2"
    } else {
        "SELECT d.id,'Work requested in #'||c.name||':',m.text FROM bot_shared_channel_deliveries d JOIN bot_shared_channel_messages m ON m.id=d.message_id JOIN bot_shared_channels c ON c.id=d.channel_id WHERE d.session_id=?1 AND d.status=?2"
    };
    let alias = if direct { "m" } else { "d" };
    let order = order.split(',').map(|column| format!("{alias}.{column}")).collect::<Vec<_>>().join(",");
    let unclaimed = if status == "queued" {
        format!(" AND NOT EXISTS(SELECT 1 FROM queued_messages q WHERE q.id={alias}.id)")
    } else { String::new() };
    let mut statement = store.db.prepare(&format!("{sql}{unclaimed} ORDER BY {order}"))?;
    let rows = statement.query_map([session_id,status], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?;
    rows.collect()
}

fn promote(store: &Store, session_id: &str, text: &str, entry: Option<&str>) -> Option<Running> {
    let id = match find_request(store, session_id, text, entry, "queued", "created_at,id")? {
        Running::Message(id) => {
            if store.db.execute("UPDATE bot_messages SET status='in_progress',updated_at=?2 WHERE id=?1 AND status='queued'",params![id,crate::storage::now()]).ok()? != 1 { return None; }
            return Some(Running::Message(id));
        }
        Running::Delivery(id) => id,
    };
    if store.db.execute("UPDATE bot_shared_channel_deliveries SET status='in_progress',updated_at=?2 WHERE id=?1 AND status='queued'",params![id,crate::storage::now()]).ok()? != 1 { return None; }
    let message_id: Option<String> = store.db.query_row("SELECT message_id FROM bot_shared_channel_deliveries WHERE id=?1",[&id],|r|r.get(0)).ok();
    if let Some(message_id) = message_id { let _ = update_message_status(store,&message_id); }
    Some(Running::Delivery(id))
}

/// Whether a channel delivery was stopped, e.g. between its queue entry being taken and its turn starting.
pub(crate) fn delivery_stopped(store: &Store, request: &Running) -> bool {
    let Running::Delivery(id) = request else { return false };
    store.db.query_row("SELECT status='stopped' FROM bot_shared_channel_deliveries WHERE id=?1",[id],|r|r.get(0)).unwrap_or(false)
}

#[tauri::command]
pub async fn bot_shared_channel_stop(app:tauri::AppHandle,channel_id:String) -> Result<()> {
    stop_pending(&app,&channel_id,None).await?;
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel_id}));
    Ok(())
}

async fn continue_message(app:&tauri::AppHandle,state:&tauri::State<'_,AppState>,channel_id:&str,message_id:&str,requested_bot:Option<&str>) -> Result<()> {
    let (channel,text,bot_id)={
        let store=state.store.lock().map_err(|e|e.to_string())?;
        let channel=shared_channel(&store,channel_id)?;
        if channel.archived { return Err("This channel is deleted.".into()); }
        let (text,status):(String,String)=store.db.query_row("SELECT text,status FROM bot_shared_channel_messages WHERE id=?1 AND channel_id=?2 AND kind='user'",params![message_id,channel_id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|e|e.to_string())?.ok_or("This channel message no longer exists.")?;
        if status!="stopped" && status!="failed" { return Err("This message is no longer stopped.".into()); }
        let bot_id=requested_bot.map(str::to_owned).or(channel.lead_bot_id.clone()).or_else(||channel.member_ids.first().cloned()).ok_or("Add a bot in channel settings to continue.")?;
        if !channel.member_ids.contains(&bot_id) { return Err("Choose a bot that belongs to this channel.".into()); }
        store.db.execute("UPDATE bot_shared_channel_messages SET status='in_progress' WHERE id=?1",[message_id]).map_err(|e|e.to_string())?;
        (channel,text,bot_id)
    };
    if let Err(error)=send_channel_assignment(app,channel_id,message_id,&bot_id,&text,crate::storage::now()).await {
        // Recompute, so a retry that failed before its delivery existed keeps the post recoverable.
        if let Ok(store)=state.store.lock() { let _=update_message_status(&store,message_id); }
        let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel_id}));
        return Err(error);
    }
    update_message_status(&*state.store.lock().map_err(|e|e.to_string())?,message_id)?;
    let _=app.emit("bot-shared-channel-changed",serde_json::json!({"channelId":channel.id}));
    Ok(())
}

#[tauri::command]
pub async fn bot_shared_channel_continue(app:tauri::AppHandle,state:State<'_,AppState>,channel_id:String,message_id:String) -> Result<()> {
    continue_message(&app,&state,&channel_id,&message_id,None).await
}

#[tauri::command]
pub async fn bot_shared_channel_reassign(app:tauri::AppHandle,state:State<'_,AppState>,channel_id:String,message_id:String,bot_id:String) -> Result<()> {
    continue_message(&app,&state,&channel_id,&message_id,Some(&bot_id)).await
}

#[tauri::command]
pub async fn bot_message_markers(state:State<'_,AppState>,session_id:String) -> Result<Vec<BotMessageMarker>> {
    let store = state.store.lock().map_err(|e|e.to_string())?;
    markers(&store,&session_id)
}
