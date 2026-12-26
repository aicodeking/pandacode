//! Decode each display column independently. SQL NULL is an ordinary optional field.
//! A value that fails decoding is named in the wire row's `unreadableFields`.

use super::{ContextUsage, Project, Session};
use rusqlite::types::{FromSql, ValueRef};
use rusqlite::{Result, Row};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub(super) struct Fields(pub(super) Vec<&'static str>);

impl Fields {
    pub(super) fn optional<T: FromSql>(
        &mut self,
        row: &Row<'_>,
        col: usize,
        name: &'static str,
    ) -> Result<Option<T>> {
        let raw = row.get_ref(col)?;
        if raw == ValueRef::Null {
            return Ok(None);
        }
        let value = T::column_result(raw).ok();
        if value.is_none() {
            self.0.push(name);
        }
        Ok(value)
    }

    fn required<T: FromSql>(
        &mut self,
        row: &Row<'_>,
        col: usize,
        name: &'static str,
        fallback: T,
    ) -> Result<T> {
        match T::column_result(row.get_ref(col)?) {
            Ok(value) => Ok(value),
            Err(_) => {
                self.0.push(name);
                Ok(fallback)
            }
        }
    }

    fn text(
        &mut self,
        row: &Row<'_>,
        col: usize,
        name: &'static str,
        fallback: &str,
    ) -> Result<String> {
        let raw = row.get_ref(col)?;
        match raw.as_str() {
            Ok(text) => Ok(text.to_owned()),
            Err(_) => {
                self.0.push(name);
                Ok(fallback.to_owned())
            }
        }
    }

    fn boolean(&mut self, row: &Row<'_>, col: usize, name: &'static str) -> Result<bool> {
        match row.get_ref(col)? {
            ValueRef::Integer(0) => Ok(false),
            ValueRef::Integer(1) => Ok(true),
            _ => {
                self.0.push(name);
                Ok(false)
            }
        }
    }

    fn json<T>(
        &mut self,
        row: &Row<'_>,
        col: usize,
        name: &'static str,
        parse: impl FnOnce(&str) -> Option<T>,
    ) -> Result<Option<T>> {
        let raw = row.get_ref(col)?;
        if raw == ValueRef::Null {
            return Ok(None);
        }
        let value = raw
            .as_bytes()
            .ok()
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(parse);
        if value.is_none() {
            self.0.push(name);
        }
        Ok(value)
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ProjectList {
    Details(Vec<ListedProject>),
    Ids(Vec<String>),
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListedProject {
    #[serde(flatten)]
    pub(crate) project: Project,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) unreadable_fields: Vec<&'static str>,
}

pub(super) fn project(row: &Row<'_>) -> Result<ListedProject> {
    let mut fields = Fields::default();
    let project = Project {
        id: display_id(row, &mut fields)?,
        name: fields.text(row, 1, "name", "Unavailable")?,
        path: fields.text(row, 2, "path", "Unavailable")?,
        display_name: fields.optional(row, 3, "display_name")?,
        additional_folders: fields
            .json(
                row,
                4,
                "additionalFolders",
                crate::workspace_folders::parse_additional_folders_json,
            )?
            .unwrap_or_default(),
        added_order: row.get(5)?,
    };
    Ok(ListedProject {
        project,
        unreadable_fields: fields.0,
    })
}

fn display_id(row: &Row<'_>, fields: &mut Fields) -> Result<String> {
    let raw = row.get_ref(0)?;
    if let Ok(id) = raw.as_str() {
        return Ok(id.to_owned());
    }
    fields.0.push("id");
    // Preserve the stored identity for inspection without interpreting arbitrary bytes as text.
    Ok(match raw {
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => format!("Unreadable ID ({bytes:02X?})"),
        _ => format!("Unreadable ID ({raw:?})"),
    })
}

pub(super) fn session(row: &Row<'_>) -> Result<Session> {
    let mut fields = Fields::default();
    let mode = match row.get_ref(5)?.as_str() {
        Ok(mode) if super::valid_permission_mode(mode) => mode,
        _ => {
            fields.0.push("mode");
            "unavailable"
        }
    };
    let used_tokens = fields
        .optional::<u32>(row, 14, "contextUsedTokens")?
        .map(u64::from);
    let context_window = fields
        .optional::<u32>(row, 15, "contextWindow")?
        .map(u64::from);
    let context_usage = used_tokens.and_then(|used_tokens| {
        if fields.0.contains(&"contextWindow") {
            return None;
        }
        let usage = ContextUsage {
            used_tokens,
            context_window,
        };
        if usage.is_valid() {
            Some(usage)
        } else {
            fields.0.push("contextUsage");
            None
        }
    });
    let remote_device = fields
        .optional::<String>(row, 29, "remoteDevice")?
        .map(|id| RemoteDevice {
            name: crate::remote::device_label(&id),
            id,
        });
    // A present but unknown device must also remain visibly nonlocal to older list consumers.
    let remote_device = remote_device.or_else(|| {
        fields.0.contains(&"remoteDevice").then(|| RemoteDevice {
            id: String::new(),
            name: "Unreadable device".into(),
        })
    });
    Ok(Session {
        id: display_id(row, &mut fields)?,
        project_id: fields.text(row, 1, "projectId", "")?,
        title: fields.text(row, 2, "title", "Unavailable")?,
        provider: fields.text(row, 3, "provider", "unavailable")?,
        model: fields.text(row, 4, "model", "Unavailable")?,
        mode: mode.to_owned(),
        status: fields.text(row, 6, "status", "unavailable")?,
        created_at: fields.required(row, 7, "createdAt", 0)?,
        updated_at: fields.required(row, 8, "updatedAt", 0)?,
        archived: fields.boolean(row, 9, "archived")?,
        pinned: fields.boolean(row, 23, "pinned")?,
        sidebar_order: fields.optional(row, 24, "sidebarOrder")?,
        draft: fields.boolean(row, 25, "draft")?,
        limited_at: fields.optional(row, 26, "limitedAt")?,
        limited_until: fields.optional(row, 27, "limitedUntil")?,
        resume_at_reset: fields.boolean(row, 28, "resumeAtReset")?,
        resume_id: fields.optional(row, 10, "resumeId")?,
        last_response_at: fields.optional(row, 11, "lastResponseAt")?,
        last_prompt_at: fields.optional(row, 22, "lastPromptAt")?,
        worktree_path: fields.optional(row, 12, "worktreePath")?,
        reasoning_effort: fields.optional(row, 13, "reasoningEffort")?,
        context_usage,
        task_stage: fields.text(row, 16, "taskStage", "unavailable")?,
        task_description: fields.text(row, 17, "taskDescription", "")?,
        completed_at: fields.optional(row, 18, "completedAt")?,
        goal_state: fields.json(row, 19, "goalState", |s| {
            crate::goal_state::GoalState::parse(Some(s))
        })?,
        codex_settings: fields.json(row, 20, "codexSettings", |s| serde_json::from_str(s).ok())?,
        worktree_branch: fields.optional(row, 21, "worktreeBranch")?,
        remote_device,
        cloud: fields.json(row, 30, "cloud", crate::cloud_agents::view)?,
        issue: None,
        pull_request: None,
        unreadable_fields: fields.0,
    })
}
