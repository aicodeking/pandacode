//! Projects, task metadata, worktrees, drafts and sidebar ordering.

use super::display;
use super::helpers::active_team_snapshot;
#[cfg(test)]
use super::sql::DISCARD_EMPTY_DRAFTS_SQL;
use super::sql::{
    IS_EMPTY_DRAFT_SQL, REORDER_SQL, SESSIONS_SQL, SESSION_SQL, SETTLE_ARCHIVED_SQL,
};
use super::{
    id, now, resolve_workspace_root, valid_permission_mode, PRIMARY_LINKS_REFUSAL, Project, Folder, RepoFolder, folder_labels,
    Result, Session, Store, MAX_MISSING_IDS, MAX_MISSING_ID_CHARS, SESSION_NOT_FOUND,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

pub(super) fn has_sidebar_ranking_columns(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT COUNT(*) = 4 FROM pragma_table_info('sessions', 'main')
         WHERE name COLLATE NOCASE IN ('id', 'draft', 'pinned', 'sidebar_order')",
        [],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// Once the sidebar has been arranged by hand, a New task published by its first prompt goes to
/// the top: every rank moves down one and it takes rank 0. Without this the next reorder would
/// rank it after every arranged task. Forks and imports stay unranked. A TEMP trigger lives on
/// this connection only, so it needs no schema change; it is added once ranks exist.
pub(super) fn rank_published_drafts(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TEMP TRIGGER IF NOT EXISTS rank_published_draft AFTER UPDATE OF draft ON main.sessions
        WHEN OLD.draft=1 AND NEW.draft=0 AND NEW.sidebar_order IS NULL AND NEW.pinned=0
          AND EXISTS(SELECT 1 FROM main.sessions WHERE sidebar_order IS NOT NULL)
        BEGIN
          UPDATE sessions SET sidebar_order=sidebar_order+1 WHERE sidebar_order IS NOT NULL;
          UPDATE sessions SET sidebar_order=0 WHERE id=NEW.id;
        END;").map_err(|e| e.to_string())
}

const PROJECT_LIST_SQL: &str = "SELECT id,name,path,display_name,rowid FROM projects ORDER BY name COLLATE NOCASE";

fn saved_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get(0)?,
        name: row.get(1)?,
        path: row.get(2)?,
        display_name: row.get(3)?,
        added_order: row.get(4)?,
    })
}

impl Store {
    /// Point one task's copy of a project folder at its own checkout; NULLs clear it.
    pub fn set_session_repo(&self, session_id: &str, folder_path: &Path, worktree_path: Option<&Path>, worktree_branch: Option<&str>) -> Result<()> {
        let folder = Self::canonical_folder(folder_path)?.to_string_lossy().to_string();
        let worktree = worktree_path
            .map(|path| {
                path.canonicalize()
                    .map(|p| p.to_string_lossy().to_string())
                    .map_err(|e| format!("Worktree folder is unavailable: {e}"))
            })
            .transpose()?;
        self.db
            .execute(
                "INSERT INTO session_repos(session_id,path,worktree_path,worktree_branch) VALUES(?1,?2,?3,?4) ON CONFLICT(session_id,path) DO UPDATE SET worktree_path=excluded.worktree_path,worktree_branch=excluded.worktree_branch",
                params![session_id, folder, worktree, worktree_branch],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    /// The task's working folders: the primary first (its own checkout when it has
    /// one), then the project's folders with any per-task checkouts applied. Folders
    /// a task recorded but the project has since dropped stay listed for that task.
    pub fn workspace_folders(&self, project_id: &str, session_id: &str) -> Result<Vec<RepoFolder>> {
        let project = self.project(project_id)?;
        let session = self.session(session_id)?;
        let folders = self.project_folders(project_id)?;
        let primary = folders
            .iter()
            .find(|f| f.is_primary)
            .map(|f| f.path.clone())
            .unwrap_or_else(|| project.path.clone());
        let mut stmt = self
            .db
            .prepare("SELECT path,worktree_path,worktree_branch FROM session_repos WHERE session_id=?1 ORDER BY path")
            .map_err(|e| e.to_string())?;
        let repos = stmt
            .query_map([session_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        // A task created after multi-folder pinning records its primary: the
        // session_repos row whose checkout is the task's own names the folder
        // that was primary when the task was created, so a later primary change
        // cannot relabel this task's checkout. Legacy tasks keep today's behavior.
        let pinned: Option<String> = session.worktree_path.as_ref().and_then(|worktree| {
            repos
                .iter()
                .find(|(_, row_worktree, _)| row_worktree.as_deref() == Some(worktree.as_str()))
                .map(|(path, _, _)| path.clone())
        });
        let primary = pinned.clone().unwrap_or(primary);
        // Under the pin every other folder is secondary, the current primary
        // included: the pinned row took the primary slot.
        let secondary = |f: &Folder| {
            Some(f.path.as_str()) != pinned.as_deref() && (pinned.is_some() || !f.is_primary)
        };
        // Labels always come from the folder paths: the primary, the folders, then
        // the dropped folders a task still holds a checkout for.
        let mut label_paths = vec![PathBuf::from(&primary)];
        for folder in folders.iter().filter(|f| secondary(f)) {
            label_paths.push(PathBuf::from(&folder.path));
        }
        let folder_set: std::collections::HashSet<&str> =
            folders.iter().map(|f| f.path.as_str()).collect();
        let orphans: Vec<_> = repos
            .iter()
            .filter_map(|(path, worktree, branch)| {
                worktree
                    .as_ref()
                    .map(|wt| (path.clone(), wt.clone(), branch.clone()))
            })
            .filter(|(path, _, _)| {
                !folder_set.contains(path.as_str()) && Some(path.as_str()) != pinned.as_deref()
            })
            .collect();
        for (path, _, _) in &orphans {
            label_paths.push(PathBuf::from(path));
        }
        let labels = folder_labels(&label_paths);
        let mut entries = Vec::new();
        // The task's own worktree takes the primary entry's place, under its label.
        let worktree = session.worktree_path.clone().map(PathBuf::from);
        let branch = if worktree.is_some() { session.worktree_branch.clone() } else { None };
        entries.push(RepoFolder {
            path: worktree.clone().unwrap_or_else(|| PathBuf::from(&primary)),
            label: labels[0].clone(),
            is_primary: true,
            worktree,
            branch,
        });
        let mut label_index = 1;
        for folder in folders.iter().filter(|f| secondary(f)) {
            let entry = match repos.iter().find(|(path, _wt, _)| *path == folder.path) {
                Some((_, Some(wt), branch)) => RepoFolder {
                    path: PathBuf::from(wt),
                    label: labels[label_index].clone(),
                    is_primary: false,
                    worktree: Some(PathBuf::from(wt)),
                    branch: branch.clone(),
                },
                _ => RepoFolder {
                    path: PathBuf::from(&folder.path),
                    label: labels[label_index].clone(),
                    is_primary: false,
                    worktree: None,
                    branch: None,
                },
            };
            entries.push(entry);
            label_index += 1;
        }
        for (_path, worktree, branch) in &orphans {
            entries.push(RepoFolder {
                path: PathBuf::from(worktree),
                label: labels[label_index].clone(),
                is_primary: false,
                worktree: Some(PathBuf::from(worktree)),
                branch: branch.clone(),
            });
            label_index += 1;
        }
        Ok(entries)
    }

    pub(super) fn migrate_legacy_worktrees(db: &Connection) -> Result<()> {
        // This versioned step runs before the later additive columns are added, so it reads only
        // the ids and paths it needs instead of a whole `Project`.
        let mut statement = db
            .prepare("SELECT id,path FROM projects")
            .map_err(|e| e.to_string())?;
        let projects: Vec<(String, String)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| e.to_string())?;
        let registered: Vec<_> = projects
            .iter()
            .map(|(_, path)| PathBuf::from(path))
            .collect();
        for (legacy_id, legacy_path) in &projects {
            let Some(parent) =
                crate::workspace::legacy_worktree_parent(Path::new(legacy_path), &registered)
            else {
                continue;
            };
            let Some((project_id, _)) = projects
                .iter()
                .find(|(_, path)| Path::new(path) == parent)
            else {
                continue;
            };
            let moved = db.execute("UPDATE sessions SET project_id=?2,worktree_path=COALESCE(worktree_path,?3) WHERE project_id=?1",
                params![legacy_id,project_id,legacy_path]).map_err(|e| e.to_string())?;
            if moved == 0 {
                // An old worktree may have been created before its first task.
                let choice = db.query_row("SELECT provider,model FROM sessions WHERE project_id=?1 ORDER BY updated_at DESC LIMIT 1",
                    [project_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                    .optional().map_err(|e| e.to_string())?.unwrap_or_else(|| ("claude".into(), "default".into()));
                db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,worktree_path)
                    VALUES (?1,?2,'New conversation',?3,?4,'ask','idle',?5,?5,?6)",
                    params![id(),project_id,choice.0,choice.1,now(),legacy_path]).map_err(|e| e.to_string())?;
            }
            db.execute("DELETE FROM projects WHERE id=?1", [legacy_id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Complete registry for callers that select a checkout. Use `listed_projects` for display.
    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.db.prepare_cached(PROJECT_LIST_SQL).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], saved_project).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }

    pub(crate) fn listed_projects(&self) -> Result<Vec<super::ListedProject>> {
        let mut stmt = self.db.prepare_cached(PROJECT_LIST_SQL).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], display::project).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }

    /// An authoritative registry for startup draft pruning. Decode every identity strictly.
    pub(crate) fn project_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self.db.prepare_cached("SELECT id FROM projects").map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], |row| row.get(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }

    pub fn add_project(&self, path: &Path) -> Result<Project> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        let path_str = path.to_string_lossy().to_string();
        // A folder already on another project's folder list cannot become its own project.
        let claimed: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_folders f JOIN projects p ON p.id=f.project_id WHERE f.path=?1 AND p.path<>?1)",
                [&path_str],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if claimed {
            return Err("Folder already belongs to another project.".into());
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path_str.clone());
        self.db
            .execute(
                "INSERT OR IGNORE INTO projects(id,name,path) VALUES (?1,?2,?3)",
                params![id(), name, path_str],
            )
            .map_err(|e| e.to_string())?;
        let project = self
            .db
            .query_row(
                "SELECT id,name,path,display_name,rowid FROM projects WHERE path=?1",
                // Borrowed: the primary folder row below reads `path_str` again.
                [&path_str],
                saved_project,
            )
            .map_err(|e| e.to_string())?;
        // Every project starts as its own single primary folder.
        self.db
            .execute(
                "INSERT OR IGNORE INTO project_folders(project_id,path,position,is_primary) VALUES(?1,?2,0,1)",
                params![project.id, path_str],
            )
            .map_err(|e| e.to_string())?;
        Ok(project)
    }
    pub fn project(&self, project_id: &str) -> Result<Project> {
        self.db
            .prepare_cached("SELECT id,name,path,display_name,rowid FROM projects WHERE id=?1")
            .and_then(|mut statement| {
                statement.query_row([project_id], saved_project)
            })
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Project not found.".into())
    }
    /// Sets a project's in-app display name (trimmed, validated); an empty value clears it.
    /// The folder `name` and `path` are never touched.
    pub fn set_project_display_name(&self, project_id: &str, name: &str) -> Result<Project> {
        let display_name = super::normalize_project_display_name(name)?;
        self.in_transaction_immediate(|| {
            let changed = self.db.execute(
                "UPDATE projects SET display_name=?2 WHERE id=?1",
                params![project_id, display_name],
            ).map_err(|e| e.to_string())?;
            if changed == 0 {
                return Err("Project not found.".into());
            }
            self.project(project_id)
        })
    }
    /// Point a project at its folder's new location after the folder was renamed or
    /// moved outside PandaCode. Chats, tasks and history keep their ids.
    #[cfg(test)]
    pub fn relink_project(&self, project_id: &str, path: &Path) -> Result<Project> {
        let project = self.project(project_id)?;
        if !path.is_absolute() {
            return Err("Choose an absolute folder path.".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        // Chat folders are PandaCode-managed: never relink one, nor point a project into the chats root.
        let chats = crate::chats::root();
        let chats = chats.canonicalize().unwrap_or(chats);
        if crate::chats::is_chat_folder(Path::new(&project.path)) || path.starts_with(&chats) {
            return Err("Chat folders cannot be relinked.".into());
        }
        let path_str = path.to_string_lossy().to_string();
        if path_str == project.path {
            return Ok(project);
        }
        let taken: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projects WHERE path=?1 AND id<>?2)",
                params![path_str, project_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if taken {
            return Err("Another project already uses this folder.".into());
        }
        // The project's name follows its folder's, as it did when the folder was added.
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| project.name.clone());
        self.db
            .execute(
                "UPDATE projects SET name=?2,path=?3 WHERE id=?1",
                params![project_id, name, path_str],
            )
            .map_err(|e| e.to_string())?;
        self.project(project_id)
    }
    /// Worktree checkouts of a project's local tasks (they live beside the project folder,
    /// so a rename of the project leaves them in place but breaks their Git links).
    pub fn project_worktrees(&self, project_id: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT DISTINCT worktree_path FROM sessions WHERE project_id=?1 AND worktree_path IS NOT NULL AND remote_device IS NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([project_id], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
    }
    pub(crate) fn check_project_teams_for_removal(&self, project_id: &str) -> Result<()> {
        let sql = "SELECT t.content, CASE WHEN json_valid(t.content,2) THEN CASE WHEN json_type(t.content,'$.status')='text' THEN json_extract(t.content,'$.status') END END,
                          json_valid(t.content,2) AND pandacode_valid_utf8(t.content,1)
                     FROM architect_teams t JOIN sessions s ON s.id=t.session_id WHERE s.project_id=?1";
        let mut stmt = self.db.prepare_cached(sql).map_err(|e| e.to_string())?;
        let rows = stmt.query_map([project_id], |row| Ok((active_team_snapshot(row, 0)?, row.get::<_, bool>(2)?))).map_err(|e| e.to_string())?;
        for row in rows {
            match row.map_err(|e| e.to_string())? {
                (_, false) => return Err("Cannot remove this project: a saved architect team snapshot is malformed JSON.".into()),
                (Some(false), true) => {}
                (Some(true), true) => return Err("Stop this project's architect teams first.".into()),
                (None, true) => return Err("Cannot remove this project: a saved architect team has an unreadable status.".into()),
            }
        }
        Ok(())
    }

    pub fn remove_project(&self, project_id: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM projects WHERE id=?1", [project_id])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    /// Canonicalize a folder argument the way add_project does: existing directories only.
    fn canonical_folder(path: &Path) -> Result<PathBuf> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Cannot open folder: {e}"))?;
        if !path.is_dir() {
            return Err("Choose a folder.".into());
        }
        Ok(path)
    }
    /// The project's folders in order; exactly one is primary and projects.path follows it.
    pub fn project_folders(&self, project_id: &str) -> Result<Vec<Folder>> {
        self.project(project_id)?;
        let mut stmt = self
            .db
            .prepare_cached("SELECT path,position,is_primary FROM project_folders WHERE project_id=?1 ORDER BY position")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok(Folder {
                    path: r.get(0)?,
                    position: r.get(1)?,
                    is_primary: r.get(2)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
    /// Add a folder: canonical, not already claimed by any project, appended by position.
    pub fn add_project_folder(&self, project_id: &str, path: &Path) -> Result<Folder> {
        self.project(project_id)?;
        let path_str = Self::canonical_folder(path)?.to_string_lossy().to_string();
        // A folder joins at most one project, a primary path included.
        let taken: bool = self
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_folders WHERE path=?1)",
                [&path_str],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if taken {
            return Err("Folder already belongs to a project.".into());
        }
        let position: i64 = self
            .db
            .query_row(
                "SELECT COALESCE(MAX(position)+1,0) FROM project_folders WHERE project_id=?1",
                [project_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "INSERT INTO project_folders(project_id,path,position,is_primary) VALUES(?1,?2,?3,0)",
                params![project_id, path_str, position],
            )
            .map_err(|e| e.to_string())?;
        Ok(Folder {
            path: path_str,
            position,
            is_primary: false,
        })
    }
    /// Whether any task of the project still holds a GitHub link in `task_links`: those
    /// links belong to whichever folder is primary, so the primary must stay put until
    /// they are settled. Another repository's link names its own repository.
    fn project_has_unqualified_links(&self, project_id: &str) -> Result<bool> {
        let count: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM task_links l JOIN sessions s ON s.id=l.session_id WHERE s.project_id=?1 AND l.kind IN ('pull','issue')",
            [project_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
        Ok(count > 0)
    }
    /// Remove a folder; the last one stays, and removing the primary promotes the
    /// next folder by position, with projects.path following it in one transaction.
    pub fn remove_project_folder(&self, project_id: &str, path: &Path) -> Result<()> {
        let path_str = Self::canonical_folder(path)?.to_string_lossy().to_string();
        let folders = self.project_folders(project_id)?;
        if folders.len() <= 1 {
            return Err("A project keeps at least one folder.".into());
        }
        let removed = folders
            .iter()
            .find(|f| f.path == path_str)
            .ok_or_else(|| "Folder not found.".to_string())?;
        let was_primary = removed.is_primary;
        if was_primary && self.project_has_unqualified_links(project_id)? {
            return Err(PRIMARY_LINKS_REFUSAL.into());
        }
        let next = folders
            .iter()
            .filter(|f| f.path != path_str)
            .min_by_key(|f| f.position);
        let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        transaction
            .execute(
                "DELETE FROM project_folders WHERE project_id=?1 AND path=?2",
                params![project_id, path_str],
            )
            .map_err(|e| e.to_string())?;
        if was_primary {
            let next = next.expect("checked above that a folder remains");
            transaction
                .execute(
                    "UPDATE project_folders SET is_primary=1 WHERE project_id=?1 AND path=?2",
                    params![project_id, next.path],
                )
                .map_err(|e| e.to_string())?;
            transaction
                .execute(
                    "UPDATE projects SET path=?2 WHERE id=?1",
                    params![project_id, next.path],
                )
                .map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        Ok(())
    }
    /// Make one of the project's own folders primary; projects.path follows it.
    pub fn set_primary_folder(&self, project_id: &str, path: &Path) -> Result<()> {
        let path_str = Self::canonical_folder(path)?.to_string_lossy().to_string();
        let folders = self.project_folders(project_id)?;
        let folder = folders
            .iter()
            .find(|f| f.path == path_str)
            .ok_or_else(|| "Folder not found.".to_string())?;
        if !folder.is_primary {
            if self.project_has_unqualified_links(project_id)? {
                return Err(PRIMARY_LINKS_REFUSAL.into());
            }
            let transaction = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
            transaction
                .execute(
                    "UPDATE project_folders SET is_primary=0 WHERE project_id=?1 AND is_primary=1",
                    [project_id],
                )
                .map_err(|e| e.to_string())?;
            transaction
                .execute(
                    "UPDATE project_folders SET is_primary=1 WHERE project_id=?1 AND path=?2",
                    params![project_id, path_str],
                )
                .map_err(|e| e.to_string())?;
            transaction
                .execute(
                    "UPDATE projects SET path=?2 WHERE id=?1",
                    params![project_id, path_str],
                )
                .map_err(|e| e.to_string())?;
            transaction.commit().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
    pub fn sessions(&self) -> Result<Vec<Session>> {
        // Lists only need a card preview. Full details remain in SQLite and are
        // fetched for the selected task or directly for an agent's Start prompt.
        let mut stmt = self.db.prepare_cached(SESSIONS_SQL).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], display::session)
            .map_err(|e| e.to_string())?;
        let mut sessions = rows.collect::<rusqlite::Result<Vec<_>>>().map_err(|e| e.to_string())?;
        self.attach_links(&mut sessions)?;
        Ok(sessions)
    }
    /// Operational callers must never use a display fallback to route work or change saved state.
    pub fn session(&self, sid: &str) -> Result<Session> {
        let task = self.display_session(sid)?;
        if task.unreadable_fields.is_empty() { Ok(task) } else {
            Err(format!("Task has unreadable saved fields: {}.", task.unreadable_fields.join(", ")))
        }
    }

    pub(crate) fn display_session(&self, sid: &str) -> Result<Session> {
        let mut session = self
            .db
            .prepare_cached(SESSION_SQL)
            .and_then(|mut statement| statement.query_row([sid], display::session))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| String::from(SESSION_NOT_FOUND))?;
        self.attach_links(std::slice::from_mut(&mut session))?;
        Ok(session)
    }

    /// Reads a few columns of one task through the statement cache, without the full row and
    /// its links that `session` loads. A missing task is `SESSION_NOT_FOUND`, as in `session`.
    pub(super) fn session_columns<T>(
        &self,
        sql: &str,
        sid: &str,
        map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        self.db
            .prepare_cached(sql)
            .and_then(|mut statement| statement.query_row([sid], map))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| String::from(SESSION_NOT_FOUND))
    }

    /// `Ok` when the task has a row; the same error as `session` otherwise.
    pub(crate) fn require_session(&self, sid: &str) -> Result<()> {
        let exists: bool = self
            .db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1)")
            .and_then(|mut statement| statement.query_row([sid], |r| r.get(0)))
            .map_err(|e| e.to_string())?;
        if exists { Ok(()) } else { Err(SESSION_NOT_FOUND.into()) }
    }

    /// The task's current harness.
    pub(super) fn session_provider(&self, sid: &str) -> Result<String> {
        self.session_columns("SELECT provider FROM sessions WHERE id=?1", sid, |r| r.get(0))
    }

    /// Decide from the saved route before settling a task or its children. A cloud run
    /// stays active until its machine reports completion, even while the local agent is absent.
    pub(crate) fn local_recovery_status(&self, sid: &str) -> Result<Option<String>> {
        let sql = "SELECT s.status,s.remote_device,s.cloud,t.session_id IS NOT NULL,t.content,
                     CASE WHEN json_valid(t.content,2) THEN CASE WHEN json_type(t.content,'$.status')='text' THEN json_extract(t.content,'$.status') END END
                    FROM sessions s LEFT JOIN architect_teams t ON t.session_id=s.id WHERE s.id=?1";
        self.session_columns(sql, sid, |row| {
            let status: String = row.get(0)?;
            let remote = row.get::<_, Option<String>>(1)?.is_some();
            let raw = row.get_ref(2)?;
            let cloud_active = if raw == rusqlite::types::ValueRef::Null {
                false
            } else {
                let state: crate::cloud_agents::State = serde_json::from_slice(raw.as_bytes()?)
                    .map_err(|err| rusqlite::Error::FromSqlConversionFailure(2, raw.data_type(), Box::new(err)))?;
                state.active()
            };
            // A missing team is safe. A present team with unreadable status fails the read.
            let team_active = if row.get::<_, bool>(3)? {
                let kind = row.get_ref(4)?.data_type();
                active_team_snapshot(row, 4)?.ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(4, kind, "Unreadable saved team status".into()))?
            } else { false };
            let external = cloud_active || team_active
                || (remote && matches!(status.as_str(), "running" | "waiting"));
            Ok((!external).then_some(status))
        })
    }

    pub(crate) fn task_checkout(&self, sid: &str) -> Result<PathBuf> {
        let project_id: String = self.session_columns("SELECT project_id FROM sessions WHERE id=?1", sid, |r| r.get(0))?;
        self.workspace_root(&project_id, Some(sid))
    }

    /// The project's folder and, for a task, its worktree folder (not yet resolved on disk; see
    /// `resolve_workspace_root`). Errors as `project` and `session` do, in that order, then
    /// when the task belongs to another project or runs on another computer.
    pub(crate) fn workspace_paths(
        &self,
        project_id: &str,
        session_id: Option<&str>,
    ) -> Result<(PathBuf, Option<PathBuf>)> {
        let path: String = self
            .db
            .prepare_cached("SELECT path FROM projects WHERE id=?1")
            .and_then(|mut statement| statement.query_row([project_id], |r| r.get(0)))
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| String::from("Project not found."))?;
        let Some(sid) = session_id else {
            return Ok((PathBuf::from(path), None));
        };
        let (task_project, worktree, remote_device): (String, Option<String>, Option<String>) = self.session_columns(
            "SELECT project_id,worktree_path,remote_device FROM sessions WHERE id=?1",
            sid,
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if task_project != project_id {
            return Err("This task does not belong to the selected project.".into());
        }
        // A mirror's checkout is on the other computer, never this disk.
        if let Some(device) = remote_device {
            return Err(format!("This task runs on {}.", crate::remote::device_label(&device)));
        }
        Ok((PathBuf::from(path), worktree.map(PathBuf::from)))
    }

    /// Hides a task opened from New task until its first prompt is saved.
    pub fn mark_draft(&self, sid: &str) -> Result<Session> {
        self.db.prepare_cached("UPDATE sessions SET draft=1 WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=?1)").and_then(|mut statement| statement.execute([sid])).map_err(|e| e.to_string())?;
        self.session(sid)
    }

    /// Whether a task is still an unsent draft with no saved history.
    pub fn is_empty_draft(&self, sid: &str) -> Result<bool> {
        self.db.prepare_cached(IS_EMPTY_DRAFT_SQL).and_then(|mut statement| statement.query_row([sid], |r| r.get(0))).map_err(|e| e.to_string())
    }

    /// The ids among `ids` with no session row at all (drafts, archived tasks and architect
    /// workers all have one), in the order given. One query: the ids go in as one JSON
    /// parameter. Err when there are more than `MAX_MISSING_IDS` or one is too long.
    pub fn missing_sessions(&self, ids: &[String]) -> Result<Vec<String>> {
        if ids.len() > MAX_MISSING_IDS {
            return Err(format!("At most {MAX_MISSING_IDS} task ids can be checked at once."));
        }
        if ids.iter().any(|id| id.chars().count() > MAX_MISSING_ID_CHARS) {
            return Err(format!("A task id is longer than {MAX_MISSING_ID_CHARS} characters."));
        }
        let json = serde_json::to_string(ids).map_err(|e| e.to_string())?;
        let mut stmt = self
            .db
            // An ID with matching bytes but the wrong storage class fails the strict read below.
            .prepare_cached("SELECT COALESCE(s.id,j.value) FROM json_each(?1) j LEFT JOIN sessions s ON s.id IN (j.value,CAST(j.value AS BLOB))
                             WHERE s.rowid IS NULL OR typeof(s.id)<>'text' ORDER BY j.key")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([json], |r| r.get(0)).map_err(|e| e.to_string())?;
        rows.collect::<rusqlite::Result<Vec<String>>>().map_err(|e| e.to_string())
    }

    /// Removes drafts left from an earlier launch; none can be open yet.
    #[cfg(test)]
    pub fn discard_empty_drafts(&self) -> Result<usize> {
        self.db.prepare_cached(DISCARD_EMPTY_DRAFTS_SQL).and_then(|mut statement| statement.execute([])).map_err(|e| e.to_string())
    }

    pub fn pin_session(&self, sid: &str, pinned: bool) -> Result<Session> {
        let changed = self.db.execute(
            "UPDATE sessions SET pinned=?2 WHERE id=?1 AND id NOT IN (SELECT session_id FROM architect_workers)",
            params![sid, pinned],
        ).map_err(|e| e.to_string())?;
        if changed == 0 { return Err("Conversation not found or is a team worker.".into()); }
        self.session(sid)
    }

    pub fn reorder_sessions(&self, session_ids: &[String]) -> Result<Vec<Session>> {
        if session_ids.is_empty() || session_ids.len() > 500 {
            return Err("Reorder between 1 and 500 conversations at a time.".into());
        }
        let selected: std::collections::HashSet<&str> = session_ids.iter().map(String::as_str).collect();
        if selected.len() != session_ids.len() {
            return Err("A conversation may appear only once in the order.".into());
        }
        let transaction = rusqlite::Transaction::new_unchecked(&self.db, rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        if !self.trackers_usable && !has_sidebar_ranking_columns(&transaction)? {
            return Err("This database schema does not support sidebar ordering.".into());
        }
        // Work from the entire order, not the currently displayed project/search
        // result or the 500-row listing window, so hidden tasks keep their slots.
        let current = {
            let mut query = transaction.prepare_cached(REORDER_SQL).map_err(|e| e.to_string())?;
            let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, Option<i64>>(2)?))).map_err(|e| e.to_string())?;
            rows.collect::<std::result::Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        let included = current.iter().filter(|(id, _, _)| selected.contains(id.as_str())).collect::<Vec<_>>();
        if included.len() != selected.len() {
            return Err("A conversation no longer exists or is a team worker.".into());
        }
        if included.iter().any(|(_, pinned, _)| *pinned != included[0].1) {
            return Err("Reorder pinned and unpinned conversations separately.".into());
        }
        // Each slot keeps its place in the whole order; the selected tasks trade slots.
        let mut next = session_ids.iter();
        let ordered: Vec<&str> = current
            .iter()
            .map(|(id, _, _)| if selected.contains(id.as_str()) { next.next().expect("validated selection count").as_str() } else { id.as_str() })
            .collect();
        let saved: std::collections::HashMap<&str, Option<i64>> = current.iter().map(|(id, _, order)| (id.as_str(), *order)).collect();
        {
            // Only ranks that change are written; the rest already hold their slot.
            let mut update = transaction.prepare_cached("UPDATE sessions SET sidebar_order=?2 WHERE id=?1").map_err(|e| e.to_string())?;
            for (rank, id) in ordered.iter().enumerate() {
                let rank = rank as i64;
                if saved.get(id).copied().flatten() != Some(rank) {
                    update.execute(params![id, rank]).map_err(|e| e.to_string())?;
                }
            }
        }
        rank_published_drafts(&transaction)?;
        transaction.commit().map_err(|e| e.to_string())?;
        self.sessions()
    }
    /// Give an unstarted task its own checkout, keeping the draft and settings.
    #[cfg(test)]
    pub fn attach_worktree(&self, sid: &str, path: &Path, branch: &str) -> Result<Session> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Worktree folder is unavailable: {e}"))?;
        self.attach_canonical_worktree(sid, &path, branch)
    }
    /// Whether a task can still be converted in place.
    pub fn worktree_attachable(&self, sid: &str) -> Result<bool> {
        let (has_worktree, has_resume, status, empty): (bool, bool, String, bool) = self.session_columns(
            "SELECT worktree_path IS NOT NULL,resume_id IS NOT NULL,status,NOT EXISTS(SELECT 1 FROM messages WHERE session_id=?1) FROM sessions WHERE id=?1",
            sid,
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        Ok(!has_worktree && !has_resume && !["running", "waiting"].contains(&status.as_str()) && empty)
    }
    pub fn create_session(
        &self,
        project_id: &str,
        provider: &str,
        model: &str,
        mode: &str,
    ) -> Result<Session> {
        self.project(project_id)?;
        if !crate::providers::PROVIDERS.iter().any(|(id, _)| *id == provider)
        {
            return Err("Unknown provider.".into());
        }
        if !valid_permission_mode(mode) {
            return Err("Unknown permission mode.".into());
        }
        if model.len() > 200 {
            return Err("Model name is too long.".into());
        }
        super::protect_cloud_provider_updates(&self.db)?;
        let sid = id();
        let t = now();
        self.db.execute("INSERT INTO sessions(id,project_id,title,provider,model,mode,status,created_at,updated_at,title_origin) VALUES (?1,?2,'New conversation',?3,?4,?5,'idle',?6,?6,'auto')",params![sid,project_id,provider,model,mode,t]).map_err(|e|e.to_string())?;
        self.session(&sid)
    }

    pub fn create_board_task(
        &self,
        project_id: &str,
        provider: &str,
        model: &str,
        mode: &str,
        title: &str,
        description: &str,
    ) -> Result<Session> {
        Self::validate_task_details(title, description)?;
        // Validation happens before inserting, and rollback prevents orphaned
        // empty tasks if writing the description fails.
        let task = self.in_transaction(|| {
            let task = self.create_session(project_id, provider, model, mode)?;
            self.db
                .execute(
                    "UPDATE sessions SET title=?2,title_origin='manual',task_description=?3 WHERE id=?1",
                    params![task.id, title.trim(), description.trim()],
                )
                .map_err(|e| e.to_string())?;
            Ok(task)
        })?;
        self.session(&task.id)
    }

    fn validate_task_details(title: &str, description: &str) -> Result<()> {
        if title.trim().is_empty() || title.len() > 200 {
            return Err("Title must be 1–200 characters.".into());
        }
        if description.len() > crate::MESSAGE_LIMIT {
            return Err("Task details must be under 16 MiB.".into());
        }
        Ok(())
    }

    pub fn update_task_details(
        &self,
        sid: &str,
        title: &str,
        description: &str,
    ) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        Self::validate_task_details(title, description)?;
        self.session(sid)?;
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET title=?2,title_origin='manual',task_description=?3,updated_at=?4
             WHERE id=?1 AND status NOT IN ('running','waiting') AND archived=0",
                params![sid, title.trim(), description.trim(), now()],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Restore this task and stop its agent before editing its details.".into());
        }
        self.session(sid)
    }

    pub fn set_task_stage(&self, sid: &str, stage: &str) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        let current = self.session(sid)?;
        // Work in progress comes from starting a task. The one way back by hand is undoing the
        // completion of a run that stopped or failed, which never left work in progress.
        let undoing = current.task_stage == "completed" && matches!(current.status.as_str(), "error" | "interrupted");
        if stage == "in_progress" && !undoing {
            return Err("Start the task to move it to work in progress.".into());
        }
        if !matches!(stage, "pending" | "review" | "completed" | "in_progress") {
            return Err("Unknown task stage.".into());
        }
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET task_stage=?2,
               completed_at=CASE WHEN ?2='completed' THEN COALESCE(completed_at,?3) ELSE NULL END,
               updated_at=?3 WHERE id=?1 AND status NOT IN ('running','waiting') AND archived=0",
                params![sid, stage, now()],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Restore this task and stop its agent before changing its stage.".into());
        }
        self.session(sid)
    }

    /// Archiving is retired: archived tasks become ordinary completed ones.
    pub fn settle_archived(&self) -> Result<usize> {
        // `sessions_archived` holds only archived rows, so this reads nothing once they are settled.
        self.db
            .prepare_cached(SETTLE_ARCHIVED_SQL)
            .and_then(|mut statement| statement.execute([]))
            .map_err(|e| e.to_string())
    }
    /// Resolve the selected task's checkout without silently falling back to the main folder.
    pub fn workspace_root(&self, project_id: &str, session_id: Option<&str>) -> Result<PathBuf> {
        let (project_path, worktree) = self.workspace_paths(project_id, session_id)?;
        resolve_workspace_root(project_path, worktree)
    }

    #[cfg(test)]
    pub fn create_worktree_session_on(&self, source: &Session, path: &Path, branch: Option<&str>) -> Result<Session> {
        let path = path
            .canonicalize()
            .map_err(|e| format!("Worktree folder is unavailable: {e}"))?;
        if !path.is_dir() {
            return Err("Worktree folder is unavailable.".into());
        }
        self.create_canonical_worktree_session(source, &path, branch)
    }

    pub(crate) fn check_provider_target(&self, sid: &str, provider: &str) -> Result<()> {
        if provider == "local" && self.db.query_row(
            "SELECT cloud IS NOT NULL FROM sessions WHERE id=?1",
            [sid],
            |row| row.get::<_, bool>(0),
        ).optional().map_err(|error| error.to_string())?.unwrap_or(false) {
            return Err(super::LOCAL_ON_CLOUD_ERROR.into());
        }
        Ok(())
    }

    /// Clears a thread's usage-limit state. A schedule that switches the thread to another
    /// harness clears it too: the old harness's limit says nothing about the new one, and the
    /// queue refuses to drain while a limit is set.
    pub fn clear_usage_limit(&self, sid: &str) -> Result<()> {
        self.db
            .execute("UPDATE sessions SET limited_at=NULL,limited_until=NULL,resume_at_reset=0 WHERE id=?1", [sid])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn configure(
        &self,
        sid: &str,
        provider: &str,
        model: &str,
        project_id: Option<&str>,
    ) -> Result<Session> {
        crate::pandaos::enforce_install_provider_lock(provider, || self.is_pandaos_install_locked(sid))?;
        crate::architect::check_manual(self, sid)?;
        if !crate::providers::PROVIDERS.iter().any(|(id, _)| *id == provider) {
            return Err("Unknown provider.".into());
        }
        if model.len() > 200 {
            return Err("Model name is too long.".into());
        }
        if let Some(project_id) = project_id {
            self.project(project_id)?;
        }
        let current = self.session(sid)?;
        if project_id.is_some_and(|project_id| project_id != current.project_id) {
            crate::terminal::refuse_live_harness(sid)?;
        }
        self.check_provider_target(sid, provider)?;
        // Queue the handoff and replace the native context atomically. Keep the
        // project fixed once a conversation exists, but let another harness continue it.
        let switching = current.provider != provider;
        let needs_handoff = switching && (current.resume_id.is_some() || self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE session_id=?1 AND role IN ('user','assistant','coordination'))", [sid], |r| r.get::<_, bool>(0)
        ).map_err(|e| e.to_string())?);
        // New-task creation can already have a transaction. Without history,
        // configuration is still one atomic UPDATE, even if team defaults chose another harness.
        let transaction = needs_handoff.then(|| self.db.unchecked_transaction()).transpose().map_err(|e| e.to_string())?;
        if needs_handoff { crate::context_recovery::queue(self, sid)?; }
        let changed = self
            .db
            .execute(
                "UPDATE sessions SET provider=?2,model=?3,project_id=COALESCE(?5,project_id),
               resume_id=CASE WHEN provider<>?2 THEN NULL ELSE resume_id END,
               goal_state=CASE WHEN provider<>?2 THEN NULL ELSE goal_state END,
               codex_settings=CASE WHEN provider<>?2 THEN NULL ELSE codex_settings END,
               reasoning_effort=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE reasoning_effort END,
               context_used_tokens=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE context_used_tokens END,
               context_window=CASE WHEN provider<>?2 OR model<>?3 THEN NULL ELSE context_window END,
               updated_at=?4
             WHERE id=?1 AND status NOT IN ('running','waiting')
               AND (worktree_path IS NULL OR project_id=COALESCE(?5,project_id))
               AND (project_id=COALESCE(?5,project_id) OR (resume_id IS NULL AND NOT EXISTS
               (SELECT 1 FROM messages WHERE session_id=?1)))",
                params![sid, provider, model, now(), project_id],
            )
            .map_err(|e| e.to_string())?;
        let session = self.session(sid)?;
        if changed == 0 {
            if ["running", "waiting"].contains(&session.status.as_str()) {
                return Err(
                    "Stop the agent before changing its project, provider, or model.".into(),
                );
            }
            if session.worktree_path.is_some()
                && project_id.is_some_and(|id| id != session.project_id)
            {
                return Err("A worktree task stays in its original project. Create a new task to use another project.".into());
            }
            if project_id.is_some_and(|id| id != session.project_id) {
                return Err("Create a new task to use a different project after a conversation has started.".into());
            }
            return Err(
                "Create a new task to use a different provider after a conversation has started."
                    .into(),
            );
        }
        if needs_handoff {
            let notice = serde_json::json!({
                "fromProvider": current.provider, "toProvider": provider,
                "summary": "Switched harness. The next message includes up to 200 recent conversation entries (64 KiB). Files and project stay in place. Older text may be shortened; private reasoning, native tool state, and image contents are not transferred. Reattach images if needed."
            });
            self.message(sid, "handoff", &notice.to_string())?;
        }
        if let Some(transaction) = transaction { transaction.commit().map_err(|e| e.to_string())?; }
        Ok(session)
    }
    pub fn set_reasoning_effort(&self, sid: &str, effort: Option<&str>) -> Result<Session> {
        crate::architect::check_manual(self, sid)?;
        let session = self.session(sid)?;
        let effort = effort.map(str::trim).filter(|effort| !effort.is_empty());
        crate::providers::validate_reasoning_effort(&session.provider, effort)?;
        let changed = self.db.execute(
            "UPDATE sessions SET reasoning_effort=?2,updated_at=?3 WHERE id=?1 AND status NOT IN ('running','waiting')",
            params![sid, effort, now()],
        ).map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err("Stop the agent before changing its reasoning effort.".into());
        }
        self.session(sid)
    }

    pub fn update(
        &self,
        sid: &str,
        title: Option<String>,
        archived: Option<bool>,
        model: Option<String>,
        mode: Option<String>,
    ) -> Result<()> {
        crate::pandaos::enforce_install_mode_lock(mode.as_deref(), || self.is_pandaos_install_locked(sid))?;
        crate::architect::check_manual(self, sid)?;
        let (status, current_mode): (String, String) = self.session_columns(
            "SELECT status, mode FROM sessions WHERE id=?1",
            sid,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if title
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 200)
        {
            return Err("Title must be 1–200 characters.".into());
        }
        if model.as_ref().is_some_and(|s| s.len() > 200) {
            return Err("Model name is too long.".into());
        }
        if mode.as_ref().is_some_and(|s| !valid_permission_mode(s)) {
            return Err("Unknown permission mode.".into());
        }
        if (model.is_some() || mode.is_some())
            && matches!(status.as_str(), "running" | "waiting")
        {
            return Err("Stop the agent before changing its model or approval behavior.".into());
        }
        // Mode changes take the task-mode gate before locking Store, the same
        // gate that serializes harness launch and exit.
        if mode.as_deref().is_some_and(|mode| mode != current_mode) {
            crate::terminal::refuse_live_harness(sid)?;
        }
        let changed = self.db.execute("UPDATE sessions SET title=COALESCE(?2,title),title_origin=CASE WHEN ?2 IS NOT NULL THEN 'manual' ELSE title_origin END,archived=COALESCE(?3,archived),model=COALESCE(?4,model),mode=COALESCE(?5,mode),
            completed_at=CASE WHEN archived=1 AND ?3=0 AND task_stage='completed' THEN ?6 ELSE completed_at END,
            reasoning_effort=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE reasoning_effort END,
            context_used_tokens=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE context_used_tokens END,
            context_window=CASE WHEN model<>COALESCE(?4,model) THEN NULL ELSE context_window END,
            updated_at=?6 WHERE id=?1 AND ((?4 IS NULL AND ?5 IS NULL) OR status NOT IN ('running','waiting'))",params![sid,title,archived,model,mode,now()]).map_err(|e|e.to_string())?;
        if changed == 0 {
            return Err("Stop the agent before changing its model or approval behavior.".into());
        }
        Ok(())
    }
}
