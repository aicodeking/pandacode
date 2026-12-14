//! Reading the version 38 objects from `sqlite_master`: which tracker tables and triggers are
//! canonical, which indexes exist, and what is legacy.

use super::goal_index::active_goal_index_matches;
use super::{
    BASE_INDEXES, UPDATE_TRIGGER_ORDER, V38_BOT_INDEXES, V38_SCHEMA_INDEXES, V38_TRACKER_INDEXES,
    V38_TRACKER_TABLES, V38_TRACKER_TRIGGERS,
};
use super::super::Result;
use rusqlite::Connection;
use std::collections::HashMap;

/// SQLite strips IF NOT EXISTS from the CREATE TRIGGER header and omits the final semicolon.
fn tracker_trigger_definitions() -> &'static HashMap<&'static str, &'static str> {
    static DEFINITIONS: std::sync::OnceLock<HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        [running_tools_objects!(), running_subagents_objects!(), architect_team_meta_objects!()]
            .into_iter()
            .flat_map(|sql| sql.split("\nCREATE TRIGGER IF NOT EXISTS ").skip(1))
            .map(|definition| {
                let definition = definition.trim().trim_end_matches(';');
                let name = definition.split_ascii_whitespace().next().expect("tracker trigger name");
                (name, definition)
            })
            .collect()
    })
}

fn tracker_trigger_matches(name: &str, sql: &str) -> bool {
    let Some(&expected) = tracker_trigger_definitions().get(name) else { return false };
    let Some(actual) = sql.trim().trim_end_matches(';').strip_prefix("CREATE TRIGGER ") else { return false };
    if actual == expected {
        return true;
    }
    // Ignore formatting whitespace outside string literals, preserving the literal values.
    let mut actual = actual.split('\'');
    let mut expected = expected.split('\'');
    while let (Some(actual_sql), Some(expected_sql)) = (actual.next(), expected.next()) {
        if !actual_sql.split_ascii_whitespace().eq(expected_sql.split_ascii_whitespace()) {
            return false;
        }
        match (actual.next(), expected.next()) {
            (None, None) => return true,
            (Some(actual_literal), Some(expected_literal)) if actual_literal == expected_literal => {}
            _ => return false,
        }
    }
    false
}

fn v38_objects_sql() -> &'static str {
    static SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SQL.get_or_init(|| {
        let list = |names: &[&str]| names.iter().map(|name| format!("'{name}'")).collect::<Vec<_>>().join(",");
        let indexes: Vec<&str> = V38_TRACKER_INDEXES.into_iter().chain(V38_SCHEMA_INDEXES).chain(V38_BOT_INDEXES).collect();
        let triggers = ["messages", "subagents", "architect_teams"]
            .into_iter()
            .zip(V38_TRACKER_TRIGGERS.as_chunks::<3>().0)
            .map(|(parent, names)| format!("(tbl_name COLLATE NOCASE = '{parent}' AND name COLLATE NOCASE IN ({}))", list(names)))
            .collect::<Vec<_>>()
            .join(" OR ");
        format!(
            "SELECT type,name,CASE WHEN type='trigger' OR name COLLATE NOCASE='sessions_active_goal' THEN sql END,type='index' AND name COLLATE NOCASE IN ({}) FROM sqlite_master WHERE (type='table' AND name COLLATE NOCASE IN ({})) OR (type='trigger' AND ({triggers})) OR (type='index' AND name COLLATE NOCASE IN ({}))
                OR (type='index' AND name COLLATE NOCASE IN ('architect_teams_status','turn_changes_retained',{}))
                OR (type='table' AND name COLLATE NOCASE IN ('architect_team_status','projects'))
                OR (type='trigger' AND name COLLATE NOCASE IN ('architect_team_status_insert','architect_team_status_update','architect_team_status_delete'))
                ORDER BY rowid",
            list(&V38_BOT_INDEXES),
            list(&V38_TRACKER_TABLES),
            list(&indexes),
            list(&BASE_INDEXES),
        )
    })
}

/// What one `sqlite_master` read found of the version 38 objects.
#[derive(Clone, Copy, Debug)]
pub(super) struct V38Objects {
    /// Healthy objects: tracker tables, canonical triggers in order, and indexes.
    pub(super) found: i64,
    /// Tracker tables and canonical, correctly ordered tracker triggers.
    pub(super) trackers: i64,
    pub(super) bot_indexes: i64,
    /// Objects from the 0.3.133–0.3.154 team status tracker or superseded indexes.
    pub(super) legacy: bool,
    pub(super) missing_base: bool,
    /// `sessions_active_goal` exists with another predicate (0.3.156–0.3.170's), which
    /// `PAUSE_GOALS_SQL` no longer matches: the repair rebuilds it.
    pub(super) stale_goal_index: bool,
}

/// Counts matching objects and detects legacy objects in one sqlite_master read.
pub(super) fn v38_objects_present(db: &Connection) -> Result<V38Objects> {
    let count = || -> rusqlite::Result<_> {
        let mut statement = db.prepare(v38_objects_sql())?;
        let mut rows = statement.query([])?;
        let mut objects = V38Objects { found: 0, trackers: 0, bot_indexes: 0, legacy: false, missing_base: false, stale_goal_index: false };
        let mut base_indexes = 0;
        let mut projects_present = false;
        let mut first_created = [false; UPDATE_TRIGGER_ORDER.len()];
        while let Some(row) = rows.next()? {
            let kind = row.get_ref(0)?.as_str()?;
            let name = row.get_ref(1)?.as_str()?;
            if name.eq_ignore_ascii_case("turn_changes_retained")
                || name.eq_ignore_ascii_case("architect_teams_status")
                || name.get(.."architect_team_status".len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case("architect_team_status"))
            {
                objects.legacy = true;
                continue;
            }
            if kind == "index" && BASE_INDEXES.iter().any(|index| name.eq_ignore_ascii_case(index)) {
                base_indexes += 1;
                continue;
            }
            // The projects table has no named base index whose absence would trigger repair.
            if kind == "table" && name.eq_ignore_ascii_case("projects") {
                projects_present = true;
                continue;
            }
            match kind {
                "trigger" => {
                    let sql = row.get_ref(2)?.as_str_or_null()?;
                    if !sql.is_some_and(|sql| tracker_trigger_matches(name, sql)) {
                        continue;
                    }
                    // SQLite fires later-created triggers first. A reversed pair needs repair
                    // even when both definitions match.
                    if UPDATE_TRIGGER_ORDER.iter().zip(&mut first_created).any(|((first, second), seen)| {
                        *seen |= name.eq_ignore_ascii_case(first);
                        name.eq_ignore_ascii_case(second) && !*seen
                    }) {
                        continue;
                    }
                    objects.trackers += 1;
                }
                "table" => objects.trackers += 1,
                _ if name.eq_ignore_ascii_case("sessions_active_goal") && !active_goal_index_matches(row.get_ref(2)?.as_str_or_null()?) => {
                    objects.stale_goal_index = true;
                    continue;
                }
                _ => objects.bot_indexes += i64::from(row.get::<_, bool>(3)?),
            }
            objects.found += 1;
        }
        objects.missing_base = !projects_present || base_indexes < BASE_INDEXES.len();
        Ok(objects)
    };
    count().map_err(|e| e.to_string())
}
