//! External triggers for schedules and durable per-workflow shared state.
//!
//! A `POST /api/schedules/webhook` on the local web server (same bearer token as every
//! other API call) carries one external event for one schedule. The route forwards it to
//! the `schedule_webhook_run` command, which claims the event and then delivers through
//! the same `advance` + `deliver` internals as `schedule_run_now`:
//!
//! 1. Mapping: the schedule's `trigger_config` decides whether the event runs it
//!    ([`should_run`]; GitHub issue opened/labeled, pull request opened/merged).
//! 2. Exactly-once: the `(schedule_id, event_id)` pair is recorded in
//!    `schedule_webhook_deliveries` (primary key, so a retried delivery is a no-op
//!    success). The claim, the dedup insert and the advance happen under one store
//!    lock, so two concurrent deliveries cannot both fire.
//! 3. Delivery: [`super::firing::deliver`] queues or starts the run like a manual run.
//!
//! `workflow_kv` is a durable per-workflow key-value store (one JSON value per key,
//! keyed by `workflow_id`) so a workflow's steps share state across restarts. All three
//! objects are additive: created with `IF NOT EXISTS` (the column behind a
//! `pragma_table_info` check), so databases keep `user_version`.

use super::{advance, get, ScheduleRun, TaskSchedule};
use crate::{storage::Store, AppState, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

/// Route the web server delivers external events on (same auth model as `/api/invoke`).
pub(crate) const WEBHOOK_PATH: &str = "/api/schedules/webhook";

/// New tables for exactly-once deliveries and workflow state. The schedule trigger
/// config lives on `task_schedules` itself (see [`TRIGGER_COLUMN_DDL`]).
pub(crate) const TRIGGER_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS schedule_webhook_deliveries(schedule_id TEXT NOT NULL REFERENCES task_schedules(id) ON DELETE CASCADE, event_id TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(schedule_id, event_id));
CREATE INDEX IF NOT EXISTS schedule_webhook_deliveries_schedule ON schedule_webhook_deliveries(schedule_id, at DESC);
CREATE TABLE IF NOT EXISTS workflow_kv(workflow_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL CHECK(json_valid(value)), updated_at INTEGER NOT NULL, PRIMARY KEY(workflow_id, key));";

/// The `task_schedules` column carrying the trigger config (JSON, `{}` when unset),
/// in the style of the `days` column.
pub(crate) const TRIGGER_COLUMN_DDL: &str =
    "ALTER TABLE task_schedules ADD COLUMN trigger_config TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(trigger_config));";

/// Bounds for ids and keys carried by the webhook and KV APIs.
const MAX_ID_LEN: usize = 128;
const MAX_WORKFLOW_ID_LEN: usize = 64;
const MAX_KV_KEY_LEN: usize = 256;
const MAX_KV_VALUE_BYTES: usize = 256 * 1024;
/// How many labels one trigger config may watch.
const MAX_TRIGGER_LABELS: usize = 32;
const MAX_TRIGGER_LABEL_LEN: usize = 128;

/// Which external events run a schedule.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TriggerConfig {
    /// A GitHub issue was opened.
    pub on_issue_opened: bool,
    /// A GitHub issue got one of these labels.
    pub on_issue_labeled: Vec<String>,
    /// A GitHub pull request was opened.
    pub on_pr_opened: bool,
    /// A GitHub pull request was merged.
    pub on_pr_merged: bool,
}

impl TriggerConfig {
    pub(crate) fn is_default(&self) -> bool {
        self == &TriggerConfig::default()
    }

    /// Trims labels, drops empties and duplicates, and rejects oversized configs.
    pub(crate) fn normalized(mut self) -> Result<Self> {
        let mut labels = Vec::with_capacity(self.on_issue_labeled.len());
        for label in self.on_issue_labeled {
            let label = label.trim().to_owned();
            if label.is_empty() {
                return Err("Drop the empty label from the trigger config.".into());
            }
            if label.chars().count() > MAX_TRIGGER_LABEL_LEN {
                return Err("Keep trigger labels under 128 characters.".into());
            }
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        if labels.len() > MAX_TRIGGER_LABELS {
            return Err("Watch up to 32 labels per schedule.".into());
        }
        self.on_issue_labeled = labels;
        Ok(self)
    }

    pub(crate) fn to_json(&self) -> Result<String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }

    pub(crate) fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }
}

/// One external event for one schedule: the normalized form of a GitHub issue or pull
/// request delivery (`kind` + `action`, with the label for `labeled` and the merge
/// flag for `closed`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerEvent {
    pub kind: TriggerKind,
    pub action: TriggerAction,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub merged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    Issue,
    PullRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerAction {
    Opened,
    Labeled,
    Closed,
    Merged,
}

/// Whether `event` runs a schedule carrying `config`: GitHub issue opened/labeled
/// and pull request opened/merged. A `closed` pull request with `merged` set counts
/// as merged (that is how GitHub delivers merges).
pub(crate) fn should_run(config: &TriggerConfig, event: &TriggerEvent) -> bool {
    match (event.kind, event.action) {
        (TriggerKind::Issue, TriggerAction::Opened) => config.on_issue_opened,
        (TriggerKind::Issue, TriggerAction::Labeled) => event
            .label
            .as_deref()
            .is_some_and(|label| config.on_issue_labeled.iter().any(|watched| watched == label)),
        (TriggerKind::PullRequest, TriggerAction::Opened) => config.on_pr_opened,
        (TriggerKind::PullRequest, TriggerAction::Merged) => config.on_pr_merged,
        (TriggerKind::PullRequest, TriggerAction::Closed) => event.merged && config.on_pr_merged,
        _ => false,
    }
}

fn check_id(name: &str, value: &str) -> Result<()> {
    if value.is_empty() || value.chars().count() > MAX_ID_LEN {
        return Err(format!("Give a non-empty {name} up to {MAX_ID_LEN} characters."));
    }
    Ok(())
}

/// The outcome of a webhook delivery: a run fired, the event was already seen, or it
/// matched nothing. Duplicates and non-matching events succeed as no-ops, so retried
/// webhook deliveries are safe.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WebhookOutcome {
    pub ran: bool,
    pub duplicate: bool,
    pub run: Option<ScheduleRun>,
    pub detail: String,
}

/// What claiming an event decided: skip it, report a duplicate, or fire the advanced
/// schedule.
pub(crate) enum WebhookDecision {
    Skip(String),
    Duplicate,
    Fire(Box<TaskSchedule>),
}

/// Maps the event against the schedule's trigger config, records `(schedule_id,
/// event_id)` for exactly-once delivery, and advances the schedule past this run.
/// Everything happens under the caller's store lock, so a retried delivery cannot
/// fire twice. Returns [`WebhookDecision::Fire`] with the advanced schedule for the
/// caller to deliver (delivery sends prompts and must run without the store locked).
pub(crate) fn claim_webhook_run(store: &Store, schedule_id: &str, event_id: &str, event: &TriggerEvent, now: i64) -> Result<WebhookDecision> {
    check_id("schedule ID", schedule_id)?;
    check_id("event ID", event_id)?;
    let schedule = get(store, schedule_id)?;
    if schedule.max_runs.is_some_and(|max| schedule.run_count >= max) {
        return Err("This schedule has used all its runs. Raise Max runs to run it again.".into());
    }
    let config = schedule.trigger_config.clone().unwrap_or_default();
    if !should_run(&config, event) {
        return Ok(WebhookDecision::Skip("This event does not match the schedule's triggers.".into()));
    }
    let claimed = store
        .db
        .prepare_cached("INSERT INTO schedule_webhook_deliveries(schedule_id,event_id,at) VALUES(?1,?2,?3) ON CONFLICT(schedule_id,event_id) DO NOTHING")
        .and_then(|mut insert| insert.execute(params![schedule_id, event_id, now]))
        .map_err(|e| e.to_string())?;
    if claimed == 0 {
        return Ok(WebhookDecision::Duplicate);
    }
    Ok(WebhookDecision::Fire(Box::new(advance(store, &schedule, now, true)?)))
}

/// Runs one schedule for one external event: the same advance + deliver internals as
/// `schedule_run_now`, after the trigger mapping and exactly-once dedup.
#[tauri::command]
pub async fn schedule_webhook_run(app: tauri::AppHandle, state: State<'_, AppState>, schedule_id: String, event_id: String, event: TriggerEvent) -> Result<WebhookOutcome> {
    let schedule = {
        let store = super::lock(&state)?;
        get(&store, &schedule_id)?
    };
    if super::firing::console_only(&state, &schedule.session_id) {
        return Err("This thread's harness console is open; close it, then deliver the event again.".into());
    }
    let decision = claim_webhook_run(&*super::lock(&state)?, &schedule_id, &event_id, &event, crate::storage::now())?;
    match decision {
        WebhookDecision::Skip(detail) => Ok(WebhookOutcome { ran: false, duplicate: false, run: None, detail }),
        WebhookDecision::Duplicate => Ok(WebhookOutcome {
            ran: false,
            duplicate: true,
            run: None,
            detail: "This event was already delivered.".into(),
        }),
        WebhookDecision::Fire(schedule) => {
            let run = super::firing::deliver(&app, &schedule, true).await?;
            Ok(WebhookOutcome { ran: true, duplicate: false, detail: format!("Ran {}", schedule.title), run: Some(run) })
        }
    }
}

/// Reads one workflow value (`None` when unset).
pub(crate) fn kv_get(store: &Store, workflow_id: &str, key: &str) -> Result<Option<Value>> {
    check_kv_key(workflow_id, key)?;
    store
        .db
        .query_row("SELECT value FROM workflow_kv WHERE workflow_id=?1 AND key=?2", params![workflow_id, key], |row| row.get::<_, String>(0))
        .optional()
        .map_err(|e| e.to_string())?
        .map(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
        .transpose()
}

/// Stores one workflow value (overwrites), surviving restarts with the database.
pub(crate) fn kv_set(store: &Store, workflow_id: &str, key: &str, value: &Value, now: i64) -> Result<()> {
    check_kv_key(workflow_id, key)?;
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if text.len() > MAX_KV_VALUE_BYTES {
        return Err("Keep workflow values under 256 KiB.".into());
    }
    store
        .db
        .execute(
            "INSERT INTO workflow_kv(workflow_id,key,value,updated_at) VALUES(?1,?2,?3,?4) ON CONFLICT(workflow_id,key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            params![workflow_id, key, text, now],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Removes one workflow value; a missing key is a no-op.
pub(crate) fn kv_delete(store: &Store, workflow_id: &str, key: &str) -> Result<()> {
    check_kv_key(workflow_id, key)?;
    store.db.execute("DELETE FROM workflow_kv WHERE workflow_id=?1 AND key=?2", params![workflow_id, key]).map_err(|e| e.to_string())?;
    Ok(())
}

fn check_kv_key(workflow_id: &str, key: &str) -> Result<()> {
    if workflow_id.is_empty() || workflow_id.chars().count() > MAX_WORKFLOW_ID_LEN {
        return Err(format!("Give a non-empty workflow ID up to {MAX_WORKFLOW_ID_LEN} characters."));
    }
    if key.is_empty() || key.chars().count() > MAX_KV_KEY_LEN {
        return Err(format!("Give a non-empty key up to {MAX_KV_KEY_LEN} characters."));
    }
    Ok(())
}

#[tauri::command]
pub async fn workflow_kv_get(state: State<'_, AppState>, workflow_id: String, key: String) -> Result<Option<Value>> {
    kv_get(&*super::lock(&state)?, &workflow_id, &key)
}

#[tauri::command]
pub async fn workflow_kv_set(state: State<'_, AppState>, workflow_id: String, key: String, value: Value) -> Result<()> {
    kv_set(&*super::lock(&state)?, &workflow_id, &key, &value, crate::storage::now())
}

#[tauri::command]
pub async fn workflow_kv_delete(state: State<'_, AppState>, workflow_id: String, key: String) -> Result<()> {
    kv_delete(&*super::lock(&state)?, &workflow_id, &key)
}

/// Creates the trigger tables and the schedule trigger-config column inside the
/// caller's transaction (the additive upgrade path; `user_version` is untouched).
pub(crate) fn create_trigger_objects(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(TRIGGER_SCHEMA).map_err(|e| e.to_string())?;
    let present: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name='trigger_config')", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if !present {
        db.execute_batch(TRIGGER_COLUMN_DDL).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Creates the trigger objects on every writable open, but only takes the write lock
/// when something is actually missing (healthy databases do two read-only checks).
pub(crate) fn ensure_trigger_objects(db: &mut rusqlite::Connection) -> Result<()> {
    let tables: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('schedule_webhook_deliveries','workflow_kv')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let column: bool = db
        .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('task_schedules') WHERE name='trigger_config')", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if tables == 2 && column {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    create_trigger_objects(&tx)?;
    tx.commit().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{create, get, ScheduleInput};
    use super::*;
    use crate::storage::Store;

    const NOW: i64 = 1_767_225_600_000; // 2026-01-01 00:00 UTC, a Thursday.

    fn store_at(path: &std::path::Path) -> Store {
        let store = Store::open(path).unwrap();
        store.db.execute_batch("INSERT INTO projects(id,name,path) VALUES('p1','One','/tmp/one');").unwrap();
        for id in ["a", "b"] {
            store
                .db
                .execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,draft) VALUES(?1,'p1',?1,'claude','default','ask','idle',0,0,0)", [id])
                .unwrap();
        }
        store
    }

    fn store() -> Store {
        store_at(std::path::Path::new(":memory:"))
    }

    fn event(kind: TriggerKind, action: TriggerAction) -> TriggerEvent {
        TriggerEvent { kind, action, label: None, merged: false }
    }

    fn triggered(store: &Store) -> TaskSchedule {
        create(
            store,
            &ScheduleInput {
                session_id: "a".into(),
                prompt: "Check the deploy".into(),
                kind: "once".into(),
                run_at: Some(NOW + 60_000),
                trigger_config: Some(TriggerConfig { on_issue_opened: true, ..Default::default() }),
                ..Default::default()
            },
            "user",
            None,
            NOW,
        )
        .unwrap()
    }

    #[test]
    fn trigger_mapping_matches_github_issue_and_pr_events() {
        let config = TriggerConfig {
            on_issue_opened: true,
            on_issue_labeled: vec!["bug".into()],
            on_pr_opened: true,
            on_pr_merged: true,
        };
        assert!(should_run(&config, &event(TriggerKind::Issue, TriggerAction::Opened)));
        assert!(!should_run(&config, &event(TriggerKind::Issue, TriggerAction::Closed)));
        assert!(!should_run(&config, &event(TriggerKind::PullRequest, TriggerAction::Labeled)));
        assert!(should_run(
            &config,
            &TriggerEvent { kind: TriggerKind::Issue, action: TriggerAction::Labeled, label: Some("bug".into()), merged: false }
        ));
        assert!(!should_run(
            &config,
            &TriggerEvent { kind: TriggerKind::Issue, action: TriggerAction::Labeled, label: Some("docs".into()), merged: false }
        ));
        assert!(!should_run(&config, &TriggerEvent { kind: TriggerKind::Issue, action: TriggerAction::Labeled, label: None, merged: false }));
        assert!(should_run(&config, &event(TriggerKind::PullRequest, TriggerAction::Opened)));
        assert!(should_run(&config, &event(TriggerKind::PullRequest, TriggerAction::Merged)));
        // GitHub delivers a merge as a closed pull request with the merge flag set.
        assert!(should_run(&config, &TriggerEvent { kind: TriggerKind::PullRequest, action: TriggerAction::Closed, label: None, merged: true }));
        assert!(!should_run(&config, &event(TriggerKind::PullRequest, TriggerAction::Closed)));
        // A schedule with no triggers never matches.
        assert!(!should_run(&TriggerConfig::default(), &event(TriggerKind::Issue, TriggerAction::Opened)));
    }

    #[test]
    fn trigger_config_normalization_trims_and_rejects_oversized() {
        let config = TriggerConfig { on_issue_labeled: vec![" bug ".into(), "bug".into()], ..Default::default() }.normalized().unwrap();
        assert_eq!(config.on_issue_labeled, ["bug"]);
        assert!(TriggerConfig { on_issue_labeled: vec!["   ".into()], ..Default::default() }.normalized().is_err());
        assert!(TriggerConfig { on_issue_labeled: vec!["x".repeat(129)], ..Default::default() }.normalized().is_err());
        assert!(TriggerConfig { on_issue_labeled: (0..33).map(|n| format!("l{n}")).collect(), ..Default::default() }.normalized().is_err());
    }

    #[test]
    fn webhook_claim_fires_once_then_dedups_retries_as_noop() {
        let store = store();
        let schedule = triggered(&store);
        assert!(schedule.trigger_config.as_ref().is_some_and(|config| config.on_issue_opened));
        let incoming = event(TriggerKind::Issue, TriggerAction::Opened);
        let WebhookDecision::Fire(fired) = claim_webhook_run(&store, &schedule.id, "evt-1", &incoming, NOW).unwrap() else {
            panic!("a matching event should fire");
        };
        assert_eq!(fired.run_count, 1);
        // A retried delivery is a success no-op: the schedule does not advance again.
        assert!(matches!(claim_webhook_run(&store, &schedule.id, "evt-1", &incoming, NOW).unwrap(), WebhookDecision::Duplicate));
        assert_eq!(get(&store, &schedule.id).unwrap().run_count, 1);
        let deliveries: i64 = store.db.query_row("SELECT COUNT(*) FROM schedule_webhook_deliveries WHERE schedule_id=?1", [&schedule.id], |row| row.get(0)).unwrap();
        assert_eq!(deliveries, 1);
        // A new event id fires again (dedup is per event, like Run now): run 2.
        let WebhookDecision::Fire(refired) = claim_webhook_run(&store, &schedule.id, "evt-2", &incoming, NOW).unwrap() else {
            panic!("a new event id should fire");
        };
        assert_eq!(refired.run_count, 2);
        // A schedule that used all its runs refuses new events.
        let capped = create(
            &store,
            &ScheduleInput {
                session_id: "b".into(),
                prompt: "Check the deploy".into(),
                kind: "once".into(),
                run_at: Some(NOW + 60_000),
                max_runs: Some(1),
                trigger_config: Some(TriggerConfig { on_issue_opened: true, ..Default::default() }),
                ..Default::default()
            },
            "user",
            None,
            NOW,
        )
        .unwrap();
        assert!(matches!(claim_webhook_run(&store, &capped.id, "evt-1", &incoming, NOW).unwrap(), WebhookDecision::Fire(_)));
        assert!(claim_webhook_run(&store, &capped.id, "evt-2", &incoming, NOW).is_err());
        // Unknown schedules and empty event ids are rejected, never recorded.
        assert!(claim_webhook_run(&store, "missing", "evt-3", &incoming, NOW).is_err());
        assert!(claim_webhook_run(&store, &schedule.id, "", &incoming, NOW).is_err());
    }

    #[test]
    fn webhook_claim_skips_events_a_schedule_does_not_watch() {
        let store = store();
        let schedule = create(
            &store,
            &ScheduleInput {
                session_id: "a".into(),
                prompt: "Check the deploy".into(),
                kind: "once".into(),
                run_at: Some(NOW + 60_000),
                ..Default::default()
            },
            "user",
            None,
            NOW,
        )
        .unwrap();
        assert!(schedule.trigger_config.is_none());
        let incoming = event(TriggerKind::Issue, TriggerAction::Opened);
        assert!(matches!(claim_webhook_run(&store, &schedule.id, "evt-1", &incoming, NOW).unwrap(), WebhookDecision::Skip(_)));
        // Skipped events advance nothing and record nothing.
        assert_eq!(get(&store, &schedule.id).unwrap().run_count, 0);
        let deliveries: i64 = store.db.query_row("SELECT COUNT(*) FROM schedule_webhook_deliveries", [], |row| row.get(0)).unwrap();
        assert_eq!(deliveries, 0);
    }

    #[test]
    fn workflow_kv_roundtrips_values_and_rejects_bad_keys() {
        let store = store();
        assert_eq!(kv_get(&store, "wf-1", "last").unwrap(), None);
        kv_set(&store, "wf-1", "last", &serde_json::json!({"by": "step-1", "n": 2}), NOW).unwrap();
        assert_eq!(kv_get(&store, "wf-1", "last").unwrap(), Some(serde_json::json!({"by": "step-1", "n": 2})));
        // Overwrites and is scoped by workflow.
        kv_set(&store, "wf-1", "last", &serde_json::json!(3), NOW).unwrap();
        assert_eq!(kv_get(&store, "wf-1", "last").unwrap(), Some(serde_json::json!(3)));
        assert_eq!(kv_get(&store, "wf-2", "last").unwrap(), None);
        kv_delete(&store, "wf-1", "last").unwrap();
        assert_eq!(kv_get(&store, "wf-1", "last").unwrap(), None);
        // Deleting a missing key is a no-op.
        kv_delete(&store, "wf-1", "last").unwrap();
        assert!(kv_set(&store, "", "k", &serde_json::json!(1), NOW).is_err());
        assert!(kv_set(&store, "wf-1", "", &serde_json::json!(1), NOW).is_err());
        assert!(kv_get(&store, "wf-1", "").is_err());
        assert!(kv_delete(&store, "", "k").is_err());
    }

    #[test]
    fn webhook_dedup_and_kv_survive_restart() {
        let path = std::env::temp_dir().join(format!("pandacode-triggers-{}.sqlite3", uuid::Uuid::new_v4().simple()));
        let schedule_id = {
            let store = store_at(&path);
            let schedule = triggered(&store);
            kv_set(&store, "wf-1", "last", &serde_json::json!({"by": "step-1"}), NOW).unwrap();
            let incoming = event(TriggerKind::Issue, TriggerAction::Opened);
            assert!(matches!(claim_webhook_run(&store, &schedule.id, "evt-9", &incoming, NOW).unwrap(), WebhookDecision::Fire(_)));
            schedule.id
        };
        let store = Store::open(&path).unwrap();
        let incoming = event(TriggerKind::Issue, TriggerAction::Opened);
        // The pre-restart delivery is still known: a retry is a no-op.
        assert!(matches!(claim_webhook_run(&store, &schedule_id, "evt-9", &incoming, NOW).unwrap(), WebhookDecision::Duplicate));
        assert_eq!(get(&store, &schedule_id).unwrap().run_count, 1);
        assert_eq!(kv_get(&store, "wf-1", "last").unwrap(), Some(serde_json::json!({"by": "step-1"})));
        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn databases_without_trigger_objects_gain_them_on_open() {
        let path = std::env::temp_dir().join(format!("pandacode-triggers-{}.sqlite3", uuid::Uuid::new_v4().simple()));
        let schedule_id = {
            let store = store_at(&path);
            let schedule = triggered(&store);
            store
                .db
                .execute_batch("DROP TABLE schedule_webhook_deliveries; DROP TABLE workflow_kv; ALTER TABLE task_schedules DROP COLUMN trigger_config;")
                .unwrap();
            schedule.id
        };
        let store = Store::open(&path).unwrap();
        kv_set(&store, "wf-1", "k", &serde_json::json!(true), NOW).unwrap();
        assert_eq!(kv_get(&store, "wf-1", "k").unwrap(), Some(serde_json::json!(true)));
        // The old schedule reads back with no triggers, so events skip cleanly.
        assert!(get(&store, &schedule_id).unwrap().trigger_config.is_none());
        let incoming = event(TriggerKind::Issue, TriggerAction::Opened);
        assert!(matches!(claim_webhook_run(&store, &schedule_id, "evt-1", &incoming, NOW).unwrap(), WebhookDecision::Skip(_)));
        drop(store);
        let _ = std::fs::remove_file(&path);
    }
}
