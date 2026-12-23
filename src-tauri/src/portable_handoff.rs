//! Portable thread handoff: export a task as a versioned JSON bundle (conversation,
//! schedules, checkpoints, origin and provider provenance) and import that bundle on
//! another machine or into another project.
//!
//! The bundle is data, not a live object: schedules recreate through
//! `crate::schedules::create`, messages keep their original timestamps through a plain
//! `INSERT` (the `Store::import_task` precedent), and checkpoints stay inert history in
//! `handoff_checkpoints` — nothing imported here ever executes on its own. A provider
//! that this machine does not know never fails the import: the task is created with a
//! known provider and the original is kept in provenance metadata only.

use crate::storage::{now, Store};
use crate::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};

/// The only bundle schema this build writes and reads.
pub const BUNDLE_SCHEMA_VERSION: u32 = 1;

/// A bundle larger than this is refused before parsing.
const MAX_BUNDLE_BYTES: usize = 32 * 1024 * 1024;

/// Additive home for imported checkpoints: inert history, never executed. Created with
/// `IF NOT EXISTS` on every export and import, so no schema version bump is needed.
const CHECKPOINTS_DDL: &str = "CREATE TABLE IF NOT EXISTS handoff_checkpoints(
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  id TEXT NOT NULL, created_at INTEGER NOT NULL,
  summary TEXT NOT NULL DEFAULT '', kind TEXT,
  PRIMARY KEY(session_id,id));
CREATE INDEX IF NOT EXISTS handoff_checkpoints_session ON handoff_checkpoints(session_id,created_at,id);";

/// Where the exported task lived.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffOrigin {
    pub project_path: String,
    pub project_name: String,
}

/// The task's own metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffTaskMeta {
    pub title: String,
    pub description: String,
    pub stage: String,
    pub mode: String,
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reasoning_effort: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The model that produced the conversation. Provenance only: a provider this machine
/// does not know never fails the import, it is just recorded here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffProvenance {
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reasoning_effort: Option<String>,
}

/// One transcript row, kept verbatim with its original timestamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffMessage {
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

/// A schedule definition, following the `task_schedules` schema. `id` is the original
/// schedule id, kept so `chain_from_id` links can be remapped to the recreated rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffSchedule {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub interval_minutes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub time_of_day: Option<String>,
    #[serde(default)]
    pub days: Vec<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub run_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub watch_session_id: Option<String>,
    #[serde(default)]
    pub only_on_success: bool,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub max_runs: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub workflow_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub chain_from_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub agent_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub agent_model: Option<String>,
    pub created_by: String,
    pub enabled: bool,
}

/// A checkpoint as inert history. `kind` is absent when the source row has none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffCheckpoint {
    pub id: String,
    pub created_at: i64,
    #[serde(default)]
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub kind: Option<String>,
}

/// The versioned bundle `export_task_json` writes and `import_bundle_json` reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffBundle {
    pub schema_version: u32,
    pub exported_at: i64,
    pub origin: HandoffOrigin,
    pub task: HandoffTaskMeta,
    pub provenance: HandoffProvenance,
    pub messages: Vec<HandoffMessage>,
    pub schedules: Vec<HandoffSchedule>,
    pub checkpoints: Vec<HandoffCheckpoint>,
}

/// How the import chose its project: the caller's explicit target, an exact local
/// project path match, or a detached import that keeps the origin in metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportResolution {
    Explicit,
    PathMatch,
    Detached,
}

/// A schedule the import could not recreate (for example an `after` schedule whose
/// watched thread was not imported): reported, never silently changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedSchedule {
    pub id: String,
    pub title: String,
    pub reason: String,
}

/// What an import did, including which of the three project resolutions it used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub session_id: String,
    pub project_id: String,
    pub resolution: ImportResolution,
    pub origin: HandoffOrigin,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub provider_fallback: Option<String>,
    pub message_count: usize,
    pub schedule_count: usize,
    pub checkpoint_count: usize,
    pub skipped_schedules: Vec<SkippedSchedule>,
}

pub(crate) fn ensure_schema(store: &Store) -> Result<()> {
    store
        .db
        .execute_batch(CHECKPOINTS_DDL)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Export one task as a versioned bundle.
pub fn export_task(store: &Store, task_id: &str) -> Result<HandoffBundle> {
    ensure_schema(store)?;
    let task = store.session(task_id)?;
    let project = store.project(&task.project_id)?;
    let mut query = store
        .db
        .prepare_cached("SELECT role,content,created_at FROM messages WHERE session_id=?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = query
        .query_map([task_id], |row| {
            Ok(HandoffMessage {
                role: row.get(0)?,
                content: row.get(1)?,
                created_at: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|e| e.to_string())?);
    }
    let schedules = crate::schedules::list(store, Some(task_id))?
        .into_iter()
        .map(|schedule| HandoffSchedule {
            id: schedule.id,
            title: schedule.title,
            prompt: schedule.prompt,
            kind: schedule.kind,
            interval_minutes: schedule.interval_minutes,
            time_of_day: schedule.time_of_day,
            days: schedule.days,
            run_at: schedule.next_run_at,
            watch_session_id: schedule.watch_session_id,
            only_on_success: schedule.only_on_success,
            max_runs: schedule.max_runs,
            workflow_id: schedule.workflow_id,
            chain_from_id: schedule.chain_from_id,
            agent_provider: schedule.agent_provider,
            agent_model: schedule.agent_model,
            created_by: schedule.created_by,
            enabled: schedule.enabled,
        })
        .collect();
    // Checkpoints are history, not live objects: the task's turn-change summaries plus
    // any inert entries an earlier import kept, oldest first. `kind` stays absent when
    // the source row has none.
    let mut checkpoints_query = store
        .db
        .prepare_cached(
            "SELECT id,created_at,summary,CAST(NULL AS TEXT) FROM turn_changes WHERE session_id=?1
             UNION ALL
             SELECT id,created_at,summary,kind FROM handoff_checkpoints WHERE session_id=?1
             ORDER BY 2,1",
        )
        .map_err(|e| e.to_string())?;
    let checkpoint_rows = checkpoints_query
        .query_map([task_id], |row| {
            Ok(HandoffCheckpoint {
                id: row.get(0)?,
                created_at: row.get(1)?,
                summary: row.get(2)?,
                kind: row.get(3)?,
            })
        })
        .map_err(|e| e.to_string())?;
    let mut checkpoints = Vec::new();
    for row in checkpoint_rows {
        checkpoints.push(row.map_err(|e| e.to_string())?);
    }
    Ok(HandoffBundle {
        schema_version: BUNDLE_SCHEMA_VERSION,
        exported_at: now(),
        origin: HandoffOrigin { project_path: project.path, project_name: project.name },
        task: HandoffTaskMeta {
            title: task.title,
            description: task.task_description,
            stage: task.task_stage,
            mode: task.mode,
            provider: task.provider.clone(),
            model: task.model.clone(),
            reasoning_effort: task.reasoning_effort,
            created_at: task.created_at,
            updated_at: task.updated_at,
        },
        provenance: HandoffProvenance {
            provider: task.provider,
            model: task.model,
            reasoning_effort: store
                .session(task_id)?
                .reasoning_effort,
        },
        messages,
        schedules,
        checkpoints,
    })
}

/// Serialize an export; the single entry point for commands and the remote method.
pub fn export_task_json(store: &Store, task_id: &str) -> Result<String> {
    let bundle = export_task(store, task_id)?;
    serde_json::to_string(&bundle).map_err(|e| e.to_string())
}

fn known_provider(provider: &str) -> bool {
    crate::providers::PROVIDERS.iter().any(|(id, _)| *id == provider)
}

fn sanitize_created_by(created_by: &str) -> &str {
    match created_by {
        "agent" => "agent",
        _ => "user",
    }
}

/// Import a bundle: resolve the project (explicit target, exact local path match, or
/// detached), recreate the task, its messages, its schedules and its inert checkpoints.
pub fn import_bundle(store: &Store, bundle: &HandoffBundle, target_project_id: Option<&str>) -> Result<ImportResult> {
    if bundle.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(format!("Unsupported handoff bundle version {}.", bundle.schema_version));
    }
    ensure_schema(store)?;
    let (project_id, resolution) = match target_project_id {
        Some(id) => {
            let project = store.project(id)?;
            (project.id, ImportResolution::Explicit)
        }
        None => match store
            .projects()?
            .into_iter()
            .find(|project| project.path == bundle.origin.project_path)
        {
            Some(project) => (project.id, ImportResolution::PathMatch),
            None => {
                let project = store.add_canonical_project(std::path::Path::new(&bundle.origin.project_path))?;
                (project.id, ImportResolution::Detached)
            }
        },
    };
    let provider_fallback = if known_provider(&bundle.task.provider) {
        None
    } else {
        Some(bundle.task.provider.clone())
    };
    let provider = provider_fallback.as_deref().map_or(bundle.task.provider.as_str(), |_| "claude");
    let model = bundle.task.model.chars().take(200).collect::<String>();
    let model = if model.is_empty() { "default".to_owned() } else { model };
    let mode = if crate::storage::valid_permission_mode(&bundle.task.mode) {
        bundle.task.mode.clone()
    } else {
        crate::storage::DEFAULT_PERMISSION_MODE.to_owned()
    };
    let task = store.create_session(&project_id, provider, &model, &mode)?;
    let title: String = bundle.task.title.chars().filter(|c| !c.is_control()).take(200).collect();
    let title = if title.trim().is_empty() { "Imported task".to_owned() } else { title.trim().to_owned() };
    let description: String = bundle.task.description.chars().take(crate::MESSAGE_LIMIT).collect();
    let stage = match bundle.task.stage.as_str() {
        "pending" | "in_progress" | "review" | "completed" => bundle.task.stage.clone(),
        _ => "pending".to_owned(),
    };
    // An import path sets identity fields directly (the `Store::import_task` precedent):
    // the recreated task keeps its history, and nothing about it is running.
    store
        .db
        .execute(
            "UPDATE sessions SET title=?2,title_origin='manual',task_description=?3,task_stage=?4,
             reasoning_effort=?5,created_at=?6,updated_at=?7 WHERE id=?1",
            params![
                task.id,
                title,
                description,
                stage,
                bundle.task.reasoning_effort,
                bundle.task.created_at,
                bundle.task.updated_at.max(bundle.task.created_at)
            ],
        )
        .map_err(|e| e.to_string())?;
    {
        let mut insert = store
            .db
            .prepare_cached("INSERT INTO messages(session_id,role,content,created_at) VALUES (?1,?2,?3,?4)")
            .map_err(|e| e.to_string())?;
        for message in &bundle.messages {
            insert
                .execute(params![task.id, message.role, message.content, message.created_at])
                .map_err(|e| e.to_string())?;
        }
    }
    let imported_at = now();
    let mut schedule_ids: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut created: Vec<(String, Option<String>)> = Vec::new();
    let mut skipped: Vec<SkippedSchedule> = Vec::new();
    for schedule in &bundle.schedules {
        // A watched thread outside this bundle cannot be recreated: an `after` schedule
        // keeps its kind or is skipped, never silently converted.
        let watch = schedule.watch_session_id.as_deref().filter(|id| *id == task.id);
        if schedule.kind == "after" && watch.is_none() {
            skipped.push(SkippedSchedule {
                id: schedule.id.clone(),
                title: schedule.title.clone(),
                reason: "The thread this schedule watches was not imported.".to_owned(),
            });
            continue;
        }
        let input = crate::schedules::ScheduleInput {
            session_id: task.id.clone(),
            title: schedule.title.clone(),
            prompt: schedule.prompt.clone(),
            kind: schedule.kind.clone(),
            interval_minutes: schedule.interval_minutes,
            time_of_day: schedule.time_of_day.clone(),
            days: schedule.days.clone(),
            run_at: Some(schedule.run_at.unwrap_or(imported_at).max(imported_at)),
            watch_session_id: None,
            only_on_success: schedule.only_on_success,
            max_runs: schedule.max_runs,
            workflow_id: schedule.workflow_id.clone(),
            chain_from_id: None,
            agent_provider: schedule.agent_provider.clone(),
            agent_model: schedule.agent_model.clone(),
        };
        match crate::schedules::create(store, &input, sanitize_created_by(&schedule.created_by), None, imported_at) {
            Ok(row) => {
                if !schedule.enabled {
                    // Disabling keeps the recreated run time; a failure leaves the
                    // schedule enabled rather than failing the import.
                    let _ = crate::schedules::set_enabled(store, &row.id, false, imported_at);
                }
                schedule_ids.insert(schedule.id.clone(), row.id.clone());
                created.push((row.id, schedule.chain_from_id.clone()));
            }
            Err(error) => skipped.push(SkippedSchedule {
                id: schedule.id.clone(),
                title: schedule.title.clone(),
                reason: error,
            }),
        }
    }
    // Remap workflow chains between recreated rows; a chain past the bundle stays empty.
    for (new_id, chain_from) in created {
        if let Some(old_target) = chain_from.as_deref().and_then(|id| schedule_ids.get(id)) {
            let _ = store.db.execute(
                "UPDATE task_schedules SET chain_from_id=?2 WHERE id=?1",
                params![new_id, old_target],
            );
        }
    }
    {
        let mut insert = store
            .db
            .prepare_cached("INSERT OR IGNORE INTO handoff_checkpoints(session_id,id,created_at,summary,kind) VALUES (?1,?2,?3,?4,?5)")
            .map_err(|e| e.to_string())?;
        for checkpoint in &bundle.checkpoints {
            insert
                .execute(params![task.id, checkpoint.id, checkpoint.created_at, checkpoint.summary, checkpoint.kind])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(ImportResult {
        session_id: task.id,
        project_id,
        resolution,
        origin: bundle.origin.clone(),
        provider_fallback,
        message_count: bundle.messages.len(),
        schedule_count: schedule_ids.len(),
        checkpoint_count: bundle.checkpoints.len(),
        skipped_schedules: skipped,
    })
}

/// Parse and import a bundle; the single entry point for commands and the remote method.
pub fn import_bundle_json(store: &Store, bundle_json: &str, target_project_id: Option<&str>) -> Result<ImportResult> {
    if bundle_json.len() > MAX_BUNDLE_BYTES {
        return Err("This handoff bundle exceeds the 32 MiB import limit.".into());
    }
    let bundle: HandoffBundle = serde_json::from_str(bundle_json).map_err(|e| format!("This handoff bundle could not be read: {e}"))?;
    import_bundle(store, &bundle, target_project_id)
}

/// The desktop command behind `export_task_bundle`: one task's portable bundle as JSON.
#[tauri::command]
pub(super) async fn export_task_bundle(state: tauri::State<'_, crate::AppState>, session_id: String) -> Result<String> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    export_task_json(&store, &session_id)
}

/// The desktop command behind `import_task_bundle`: recreate a bundle's task.
#[tauri::command]
pub(super) async fn import_task_bundle(
    state: tauri::State<'_, crate::AppState>,
    bundle_json: String,
    target_project_id: Option<String>,
) -> Result<ImportResult> {
    let store = state.store.lock().map_err(|e| e.to_string())?;
    import_bundle_json(&store, &bundle_json, target_project_id.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn memory_store() -> Store {
        Store::open(Path::new(":memory:")).unwrap()
    }

    fn seeded_task(store: &Store) -> String {
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let task = store.create_session(&project.id, "claude", "sonnet", "auto").unwrap();
        store
            .db
            .execute(
                "UPDATE sessions SET title='Fix login',task_description='Repair the flow',task_stage='review' WHERE id=?1",
                [task.id.clone()],
            )
            .unwrap();
        store.insert_message(&task.id, "user", "Fix the login flow").unwrap();
        store.insert_message(&task.id, "assistant", "Done.").unwrap();
        let now = now();
        let input = crate::schedules::ScheduleInput {
            session_id: task.id.clone(),
            title: "Nag".into(),
            prompt: "Check status".into(),
            kind: "interval".into(),
            interval_minutes: Some(60),
            time_of_day: None,
            days: vec![],
            run_at: None,
            watch_session_id: None,
            only_on_success: false,
            max_runs: None,
            workflow_id: None,
            chain_from_id: None,
            agent_provider: None,
            agent_model: None,
        };
        crate::schedules::create(store, &input, "user", None, now).unwrap();
        store
            .db
            .execute(
                "INSERT INTO turn_changes(id,session_id,message_id,summary,created_at) VALUES (?1,?2,?3,?4,?5)",
                params!["change-1", task.id, 1, "{\"files\":[]}", now],
            )
            .unwrap();
        task.id
    }

    #[test]
    fn roundtrip_preserves_messages_schedules_and_checkpoints() {
        let source = memory_store();
        let task_id = seeded_task(&source);
        let json = export_task_json(&source, &task_id).unwrap();
        let bundle: HandoffBundle = serde_json::from_str(&json).unwrap();
        assert_eq!(bundle.schema_version, BUNDLE_SCHEMA_VERSION);
        assert_eq!(bundle.messages.len(), 2);
        assert_eq!(bundle.schedules.len(), 1);
        assert_eq!(bundle.checkpoints.len(), 1);
        assert_eq!(bundle.provenance.provider, "claude");

        let target = memory_store();
        let result = import_bundle(&target, &bundle, None).unwrap();
        assert_eq!(result.resolution, ImportResolution::Detached);
        assert_eq!(result.message_count, 2);
        assert_eq!(result.schedule_count, 1);
        assert_eq!(result.checkpoint_count, 1);
        assert!(result.skipped_schedules.is_empty());

        let task = target.session(&result.session_id).unwrap();
        assert_eq!(task.title, "Fix login");
        assert_eq!(task.task_description, "Repair the flow");
        assert_eq!(task.task_stage, "review");
        let messages = target.messages(&result.session_id, None).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, "user");
        assert_eq!(messages[0].content, "Fix the login flow");
        assert_eq!(messages[1].content, "Done.");
        let schedules = crate::schedules::list(&target, Some(&result.session_id)).unwrap();
        assert_eq!(schedules.len(), 1);
        assert_eq!(schedules[0].prompt, "Check status");
        let re_exported = export_task(&target, &result.session_id).unwrap();
        assert_eq!(re_exported.checkpoints.len(), 1);
        assert_eq!(re_exported.messages.len(), 2);
    }

    #[test]
    fn explicit_target_wins_over_path_match() {
        let store = memory_store();
        let task_id = seeded_task(&store);
        let bundle = export_task(&store, &task_id).unwrap();
        let other = store.add_canonical_project(Path::new("/tmp")).unwrap();
        let result = import_bundle(&store, &bundle, Some(&other.id)).unwrap();
        assert_eq!(result.resolution, ImportResolution::Explicit);
        assert_eq!(result.project_id, other.id);
    }

    #[test]
    fn exact_path_match_reuses_the_local_project() {
        let source = memory_store();
        let task_id = seeded_task(&source);
        let bundle = export_task(&source, &task_id).unwrap();
        let target = memory_store();
        let project = target.add_canonical_project(Path::new(&bundle.origin.project_path)).unwrap();
        let result = import_bundle(&target, &bundle, None).unwrap();
        assert_eq!(result.resolution, ImportResolution::PathMatch);
        assert_eq!(result.project_id, project.id);
    }

    #[test]
    fn provenance_survives_an_unknown_provider() {
        let source = memory_store();
        let task_id = seeded_task(&source);
        let mut bundle = export_task(&source, &task_id).unwrap();
        bundle.task.provider = "future-harness".into();
        bundle.provenance.provider = "future-harness".into();
        let target = memory_store();
        // A provider mismatch is never an error: the import falls back and records it.
        let result = import_bundle(&target, &bundle, None).unwrap();
        assert_eq!(result.provider_fallback.as_deref(), Some("future-harness"));
        let task = target.session(&result.session_id).unwrap();
        assert!(known_provider(&task.provider));
        let re_exported = export_task(&target, &result.session_id).unwrap();
        assert_eq!(re_exported.provenance.provider, task.provider);
        assert_eq!(bundle.provenance.provider, "future-harness");
    }

    #[test]
    fn rejects_bundles_beyond_the_supported_schema() {
        let store = memory_store();
        let task_id = seeded_task(&store);
        let mut bundle = export_task(&store, &task_id).unwrap();
        bundle.schema_version += 1;
        assert!(import_bundle(&store, &bundle, None).is_err());
    }
}
