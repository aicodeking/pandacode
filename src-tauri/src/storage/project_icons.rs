//! The icon a user chose for a project, kept in the additive `projects.custom_icon` column
//! (`schema_v38::PROJECT_COLUMNS`) in the form `project_icon::custom::Choice::encode` writes.
//! It is read only by the icon lookups (`project_icon`, `projects.icons`), never by the project
//! list, so an image copy never travels with every `list_projects`.
use std::collections::HashMap;

use rusqlite::{params, OptionalExtension};

use super::{Result, Store};
use crate::project_icon::custom::Choice;

impl Store {
    /// The project's chosen icon, or None for Automatic. A stored value that is unreadable or
    /// no longer valid also reads as Automatic, so the folder's own icon shows instead.
    pub fn project_icon_choice(&self, project_id: &str) -> Result<Option<Choice>> {
        let stored = self
            .db
            .prepare_cached("SELECT custom_icon FROM projects WHERE id=?1")
            .and_then(|mut statement| statement.query_row([project_id], |row| Ok(stored_text(row, 0))))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or("Project not found.")?;
        Ok(stored.as_deref().and_then(Choice::decode))
    }

    /// Every project's chosen icon, by project id; projects on Automatic are absent.
    pub fn project_icon_choices(&self) -> Result<HashMap<String, Choice>> {
        let mut statement = self
            .db
            .prepare_cached("SELECT id,custom_icon FROM projects WHERE custom_icon IS NOT NULL")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| Ok((row.get_ref(0)?.as_str().ok().map(str::to_owned), stored_text(row, 1))))
            .map_err(|e| e.to_string())?;
        let mut choices = HashMap::new();
        for row in rows {
            let (Some(id), Some(stored)) = row.map_err(|e| e.to_string())? else { continue };
            if let Some(choice) = Choice::decode(&stored) {
                choices.insert(id, choice);
            }
        }
        Ok(choices)
    }

    /// Sets the project's icon; None goes back to Automatic. The folder is never touched.
    pub fn set_project_icon(&self, project_id: &str, choice: Option<&Choice>) -> Result<()> {
        let changed = self
            .db
            .execute(
                "UPDATE projects SET custom_icon=?2 WHERE id=?1",
                params![project_id, choice.map(Choice::encode)],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Project not found.".into());
        }
        Ok(())
    }
}

/// The stored text in `column`, or None when it is NULL or not text.
fn stored_text(row: &rusqlite::Row<'_>, column: usize) -> Option<String> {
    row.get_ref(column).ok()?.as_str().ok().map(str::to_owned)
}
