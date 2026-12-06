//! Tauri commands for the Design Studio UI.
use crate::AppState;
use crate::checkout::{
    in_checkout, open_checkout_dir, with_checkout_write_lock,
    CHECKOUT_CHANGED, CheckoutDir, StoredCheckout,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use super::{artboard_name, audit, require_design_editable, Artboard, ArtboardSnapshot, MAX_ARTBOARD, Result};
use super::artboards::{
    list, read_snapshot, read_snapshot_matching, resolve_snapshot_name, write_ui_restoring_unlocked,
};
use super::canvas::{
    canvas_read, canvas_save_checked, canvas_save_delta_unlocked, delete_restorable_unlocked,
    CanvasSaveResult, DeletedBoard,
    CanvasState, PlacementUpdates,
};
use super::comments::{
    comments_snapshot, mutate_comment_unlocked, save_comments_checked, Comment, CommentMutation,
    CommentsSnapshot,
};
use super::design_doc::{
    check_design_doc_save_unlocked, read_design_doc_in, read_design_doc_unlocked,
    write_design_doc_with_baseline_unlocked, DesignDocSnapshot, DESIGN_DOC_CONFLICT,
    DESIGN_DOC_UNVERIFIED_CONFLICT,
};
use super::extract::extract_system_from_repo;
use super::fs::{design_dir_for_write, open_design_dir_read};
use super::read_lock::with_design_read_lock;
use super::placement::{canvas_repack_unlocked, CanvasRepackResult, MeasuredHeights};
use super::rename::rename_unlocked;
use super::system::{
    apply_design_doc, system_read, system_read_in, system_save_in, system_save_repair_unlocked,
    write_system_file, DesignSystemPayload, DesignTokens, SYSTEM_UNVERIFIED_CONFLICT,
};
use tauri::{Emitter, State};
#[cfg(test)]
use crate::checkout::with_checkout_lock;

// ---- IPC ----

#[cfg(test)]
pub(super) fn verify_expected_checkout(root: &Path, expected_checkout: Option<&str>) -> Result<()> {
    let checkout = open_checkout_dir(root)?;
    verify_expected_checkout_in(&checkout, expected_checkout)
}

pub(super) fn verify_expected_checkout_in(
    checkout: &CheckoutDir,
    expected_checkout: Option<&str>,
) -> Result<()> {
    let Some(expected) = expected_checkout else {
        return Ok(());
    };
    let conflict = || "Checkout changed since this view loaded. Refresh before editing.".to_owned();
    if ["unix:", "win:", "path:"]
        .iter()
        .any(|prefix| expected.starts_with(prefix))
    {
        return (expected == checkout.token())
            .then_some(())
            .ok_or_else(conflict);
    }
    // Older Studio clients send an absolute checkout path.
    let path = Path::new(expected);
    if !path.is_absolute() {
        return Err(conflict());
    }
    let expected = open_checkout_dir(path).map_err(|_| conflict())?;
    (expected.identity() == checkout.identity())
        .then_some(())
        .ok_or_else(conflict)
}

async fn desktop_mutation<T: Send + 'static>(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    expected_checkout: Option<String>,
    action: impl FnOnce(&Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    let checkout = {
        let store = state.store.lock().map_err(|error| error.to_string())?;
        if let Some(session_id) = session_id {
            require_design_editable(&store.session(session_id)?)?;
        }
        StoredCheckout::from_store(&store, project_id, session_id)?
    };
    let store = state.store.clone();
    let project_id = project_id.to_owned();
    let session_id = session_id.map(str::to_owned);
    crate::blocking(move || {
        checkout.with_resolved(|root| {
            with_desktop_mutation_checkout(
                &store,
                &project_id,
                session_id.as_deref(),
                root,
                expected_checkout.as_deref(),
                action,
            )
        })
    })
    .await
}

pub(super) fn with_desktop_mutation_checkout<T>(
    store: &Mutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
    root: &Path,
    expected_checkout: Option<&str>,
    action: impl FnOnce(&Path) -> Result<T>,
) -> Result<T> {
    with_checkout_write_lock(root, || {
        // Checkout lock → mode gate → Store. The gate covers only the route check: the
        // checkout lock, held to the end, reserves this checkout, so the fsync and any
        // other slow disk work never keep task starts or mode changes waiting.
        let conflict = || CHECKOUT_CHANGED.to_owned();
        let stored = {
            let store = crate::task_mode_gate::read_then_lock(store).map_err(|_| conflict())?;
            if let Some(session_id) = session_id {
                let session = store.session(session_id).map_err(|_| conflict())?;
                require_design_editable(&session)?;
            }
            StoredCheckout::from_store(&store, project_id, session_id).map_err(|_| conflict())?
        };
        let active = stored
            .resolve()
            .and_then(|active| open_checkout_dir(&active))
            .map_err(|_| conflict())?;
        in_checkout(root, |locked| {
            if active.identity() != locked.identity() || active.token() != locked.token() {
                return Err(conflict());
            }
            verify_expected_checkout_in(locked, expected_checkout).map_err(|_| conflict())?;
            action(root)
        })
    })
}

#[tauri::command]
pub async fn design_list(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
) -> Result<Vec<Artboard>> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    crate::blocking(move || checkout.with_resolved(list)).await
}
#[tauri::command]
pub async fn design_read(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    name: String,
    exact: Option<bool>,
) -> Result<ArtboardSnapshot> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    let exact = exact.unwrap_or(true);
    crate::blocking(move || {
        checkout.with_resolved(|root| {
            if exact {
                read_snapshot_matching(root, &name, true)
            } else {
                read_snapshot(root, &name)
            }
        })
    })
    .await
}
#[tauri::command]
pub async fn design_comments(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
) -> Result<CommentsSnapshot> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    crate::blocking(move || checkout.with_resolved(comments_snapshot)).await
}
// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_save_comments(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    comments: Vec<Comment>,
    mutation: Option<CommentMutation>,
    expected_modified: Option<u64>,
) -> Result<Value> {
    let saved = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| save_comments_response_unlocked(root, &comments, mutation, expected_modified),
    )
    .await?;
    emit_changed(&app, &project_id, &session_id, None, ChangeKind::Comments);
    Ok(saved)
}

pub(super) fn save_comments_response_unlocked(
    root: &Path,
    comments: &[Comment],
    mutation: Option<CommentMutation>,
    expected_modified: Option<u64>,
) -> Result<Value> {
    match mutation {
        Some(mutation) => serde_json::to_value(mutate_comment_unlocked(root, mutation)?)
            .map_err(|e| e.to_string()),
        None => {
            let warning = save_comments_checked(root, comments, expected_modified)?;
            Ok(json!({ "warning": warning }))
        }
    }
}

/// What a Studio save changed, named in its `design-changed` event as `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    Board,
    System,
    Comments,
    Canvas,
}

impl ChangeKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::System => "system",
            Self::Comments => "comments",
            Self::Canvas => "canvas",
        }
    }
}

/// Every successful desktop (Studio) save emits `design-changed`, so thread cards and other
/// views refresh. The payload carries `origin: "studio"` and the `kind` of change, so the
/// Studio can skip a refresh of its own save (it already holds the result) without
/// missing agent, Connect or plain-file changes, which carry no `origin`.
pub(super) fn emit_changed(
    app: &tauri::AppHandle,
    project_id: &str,
    session_id: &Option<String>,
    board: Option<&str>,
    kind: ChangeKind,
) {
    let _ = app.emit(
        "design-changed",
        studio_changed_payload(project_id, session_id.as_deref(), board, kind),
    );
}

/// The `design-changed` body of a desktop save: [`changed_payload`] plus `origin` and `kind`.
pub(super) fn studio_changed_payload(
    project_id: &str,
    session_id: Option<&str>,
    board: Option<&str>,
    kind: ChangeKind,
) -> Value {
    let mut payload = changed_payload(project_id, session_id, board);
    payload["origin"] = json!(STUDIO_ORIGIN);
    payload["kind"] = json!(kind.as_str());
    payload
}

/// Rename, Undo and Redo each publish one board change with both stored filenames.
pub(super) fn rename_changed_payload(
    project_id: &str,
    session_id: Option<&str>,
    old_name: &str,
    new_name: &str,
) -> Value {
    let mut payload = studio_changed_payload(project_id, session_id, Some(new_name), ChangeKind::Board);
    payload["oldName"] = json!(old_name);
    payload
}

/// The `origin` of `design-changed` events from the desktop Studio's own saves.
pub(super) const STUDIO_ORIGIN: &str = "studio";

/// The `design-changed` event body; `board` names the artboard a change touched.
pub(super) fn changed_payload(
    project_id: &str,
    session_id: Option<&str>,
    board: Option<&str>,
) -> Value {
    let mut payload = json!({"projectId": project_id, "sessionId": session_id});
    if let Some(board) = board {
        payload["board"] = json!(board);
    }
    payload
}
// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_write(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    name: String,
    html: String,
    expected_modified: Option<u64>,
    create_only: Option<bool>,
    place: Option<bool>,
    place_near: Option<String>,
    restore_token: Option<String>,
) -> Result<Artboard> {
    let thread = session_id.clone();
    let saved = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| {
            write_ui_restoring_unlocked(
                root,
                &name,
                &html,
                expected_modified,
                create_only,
                place,
                place_near.as_deref(),
                thread.as_deref(),
                restore_token.as_deref(),
            )
        },
    )
    .await?;
    emit_changed(
        &app,
        &project_id,
        &session_id,
        Some(&saved.name),
        ChangeKind::Board,
    );
    Ok(saved)
}
/// Deletes a board with its placements and pins. Returns what an undo needs
/// ([`DeletedBoard`]): `{ restoreToken, comments: [{ ...comment, index, restoreToken }] }`.
/// Undo passes `restoreToken` to `design_write` (owner and placement come back) and then
/// restores each comment in ascending `index` order. Callers may ignore the result.
#[tauri::command]
pub async fn design_delete(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    name: String,
    expected_modified: Option<u64>,
) -> Result<DeletedBoard> {
    let deleted = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| delete_restorable_unlocked(root, &name, expected_modified),
    )
    .await?;
    // The event uses the exact stored filename that was deleted.
    emit_changed(
        &app,
        &project_id,
        &session_id,
        Some(&deleted.name),
        ChangeKind::Board,
    );
    Ok(deleted)
}
/// Renames an artboard atomically: the file, its canvas placement and the `artboard` of
/// every comment on it. `expected_modified` is the board revision the Studio showed. The
/// `design-changed` event names the new and previous stored filenames.
// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_rename(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    name: String,
    new_name: String,
    expected_modified: u64,
) -> Result<Artboard> {
    let (saved, old_name) = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| {
            let name = artboard_name(&name)?;
            let saved = rename_unlocked(root, &name, &new_name, expected_modified)?;
            Ok((saved, name))
        },
    )
    .await?;
    let _ = app.emit(
        "design-changed",
        rename_changed_payload(&project_id, session_id.as_deref(), &old_name, &saved.name),
    );
    Ok(saved)
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesignDocPayload {
    pub checkout_id: Option<String>,
    pub has_design_doc: bool,
    pub design_doc: Option<String>,
    pub design_doc_modified: u64,
    pub design_doc_valid: bool,
    pub design_doc_unverified: bool,
    pub design_doc_warning: Option<String>,
}

impl DesignDocPayload {
    fn from_snapshot(checkout: &CheckoutDir, doc: DesignDocSnapshot) -> Self {
        Self {
            checkout_id: Some(checkout.token()),
            has_design_doc: doc.exists,
            design_doc: (doc.exists && !doc.unverified).then_some(doc.content),
            design_doc_modified: doc.modified,
            design_doc_valid: doc.valid,
            design_doc_unverified: doc.unverified,
            design_doc_warning: doc.warning,
        }
    }

    fn require_verified(&self) -> Result<()> {
        if self.design_doc_unverified {
            return Err(DESIGN_DOC_UNVERIFIED_CONFLICT.into());
        }
        self.has_design_doc
            .then_some(())
            .ok_or_else(|| "DESIGN.md does not exist.".into())
    }
}

async fn checkout_design_doc(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
) -> Result<DesignDocPayload> {
    let checkout = state.design_checkout(project_id, session_id)?;
    crate::blocking(move || {
        checkout.with_resolved(|root| {
            with_design_read_lock(root, || {
                in_checkout(root, |checkout| {
                    let doc = read_design_doc_in(checkout)?;
                    Ok(DesignDocPayload::from_snapshot(checkout, doc))
                })
            })
        })
    })
    .await
}

#[tauri::command]
pub(crate) async fn design_doc_read(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
) -> Result<DesignDocPayload> {
    checkout_design_doc(&state, &project_id, session_id.as_deref()).await
}

pub(super) fn design_doc_save_unlocked(
    root: &Path,
    content: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
) -> Result<DesignDocPayload> {
    in_checkout(root, |checkout| {
        let baseline = check_design_doc_save_unlocked(
            root,
            content,
            expected_modified,
            true,
            repair_unverified,
        )?;
        let doc = write_design_doc_with_baseline_unlocked(root, content, baseline)?;
        Ok(DesignDocPayload::from_snapshot(checkout, doc))
    })
}

#[allow(clippy::too_many_arguments)] // Tauri binds each IPC argument separately.
#[tauri::command]
pub(crate) async fn design_doc_save(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    design_doc: String,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: Option<bool>,
    expected_checkout: Option<String>,
) -> Result<DesignDocPayload> {
    let saved = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| {
            design_doc_save_unlocked(
                root,
                &design_doc,
                expected_design_doc_modified,
                repair_design_doc_unverified.unwrap_or(false),
            )
        },
    )
    .await?;
    emit_changed(&app, &project_id, &session_id, None, ChangeKind::System);
    Ok(saved)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesignDocStampFormat {
    Json,
    Newline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedDesignDocStamp {
    checkout_id: String,
    modified: u64,
    format: DesignDocStampFormat,
}

fn parse_design_doc_stamp(raw: &str) -> Result<ParsedDesignDocStamp> {
    if raw.trim_start().starts_with('{') {
        let value: Value = serde_json::from_str(raw).map_err(|_| DESIGN_DOC_CONFLICT)?;
        let obj = value.as_object().ok_or(DESIGN_DOC_CONFLICT)?;
        let checkout_id = obj
            .get("checkoutId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(DESIGN_DOC_CONFLICT)?;
        let modified = obj
            .get("modified")
            .and_then(Value::as_u64)
            .ok_or(DESIGN_DOC_CONFLICT)?;
        return Ok(ParsedDesignDocStamp {
            checkout_id: checkout_id.to_owned(),
            modified,
            format: DesignDocStampFormat::Json,
        });
    }
    let (checkout_id, revision) = raw.split_once('\n').ok_or(DESIGN_DOC_CONFLICT)?;
    if checkout_id.is_empty() {
        return Err(DESIGN_DOC_CONFLICT.into());
    }
    let modified = revision.parse::<u64>().map_err(|_| DESIGN_DOC_CONFLICT)?;
    if modified == 0 || modified.to_string() != revision {
        return Err(DESIGN_DOC_CONFLICT.into());
    }
    Ok(ParsedDesignDocStamp {
        checkout_id: checkout_id.to_owned(),
        modified,
        format: DesignDocStampFormat::Newline,
    })
}

fn format_design_doc_stamp(
    checkout_id: &str,
    modified: u64,
    format: DesignDocStampFormat,
) -> Result<String> {
    match format {
        DesignDocStampFormat::Json => {
            serde_json::to_string(&json!({ "checkoutId": checkout_id, "modified": modified }))
                .map_err(|error| error.to_string())
        }
        DesignDocStampFormat::Newline => Ok(format!("{checkout_id}\n{modified}")),
    }
}

fn write_design_doc_unlocked_with_stamp(
    root: &Path,
    content: &str,
    expected: &str,
    stamp: Option<&str>,
) -> Result<String> {
    crate::checkout::with_local_only(|| {
        in_checkout(root, |checkout| {
            crate::checkout::require_local_mount_in(checkout)?;
            if let Some(raw_stamp) = stamp {
                let parsed = parse_design_doc_stamp(raw_stamp)?;
                if checkout.token() != parsed.checkout_id {
                    return Err(CHECKOUT_CHANGED.into());
                }
                let saved = design_doc_save_unlocked(root, content, Some(parsed.modified), false)?;
                let checkout_id = saved.checkout_id.as_deref().ok_or(CHECKOUT_CHANGED)?;
                return format_design_doc_stamp(
                    checkout_id,
                    saved.design_doc_modified,
                    parsed.format,
                );
            }
            let current = read_design_doc_in(checkout)?;
            if current.unverified {
                return Err(DESIGN_DOC_UNVERIFIED_CONFLICT.into());
            }
            if !current.exists {
                return Err("DESIGN.md does not exist.".into());
            }
            if current.content != expected {
                return Err(DESIGN_DOC_CONFLICT.into());
            }
            let saved = design_doc_save_unlocked(root, content, Some(current.modified), false)?;
            let checkout_id = saved.checkout_id.as_deref().ok_or(CHECKOUT_CHANGED)?;
            format_design_doc_stamp(
                checkout_id,
                saved.design_doc_modified,
                DesignDocStampFormat::Newline,
            )
        })
    })
}

const DESIGN_DOC_OPEN_CHANGED: &str =
    "DESIGN.md changed while opening it. Reopen the file to load its latest version.";
const FILE_OPEN_CHANGED: &str =
    "File changed while opening it. Reopen the file to load its latest version.";

pub(crate) fn read_workspace_file_in(
    root: &Path,
    path: &str,
    stamp: Option<&str>,
) -> Result<String> {
    let run = || {
        with_design_read_lock(root, || {
            in_checkout(root, |checkout| {
                if crate::resolve_workspace_design_doc_in(checkout, path)? {
                    crate::checkout::with_local_only(|| {
                        crate::checkout::require_local_mount_in(checkout)?;
                        let snapshot = read_design_doc_in(checkout)?;
                        if let Some(raw_stamp) = stamp {
                            let parsed = parse_design_doc_stamp(raw_stamp)
                                .map_err(|_| DESIGN_DOC_OPEN_CHANGED.to_owned())?;
                            if snapshot.unverified
                                || !snapshot.exists
                                || checkout.token() != parsed.checkout_id
                                || snapshot.modified != parsed.modified
                            {
                                return Err(DESIGN_DOC_OPEN_CHANGED.into());
                            }
                            return Ok(snapshot.content);
                        }
                        let doc = DesignDocPayload::from_snapshot(checkout, snapshot);
                        doc.require_verified()?;
                        doc.design_doc
                            .ok_or_else(|| "DESIGN.md does not exist.".into())
                    })
                } else if let Some(expected_stamp) = stamp {
                    let before = crate::workspace::file_stamp(checkout.canonical_path(), path)?;
                    if before != expected_stamp {
                        return Err(FILE_OPEN_CHANGED.into());
                    }
                    let content =
                        crate::workspace::read_file(checkout.canonical_path(), path.to_owned())?;
                    let after = crate::workspace::file_stamp(checkout.canonical_path(), path)?;
                    if after != expected_stamp {
                        return Err(FILE_OPEN_CHANGED.into());
                    }
                    Ok(content)
                } else {
                    crate::workspace::read_file(checkout.canonical_path(), path.to_owned())
                }
            })
        })
    };
    if crate::may_be_workspace_design_doc_path(path) {
        run()
    } else {
        crate::checkout::with_any_mount(run)
    }
}

pub(crate) fn workspace_file_stamp_in(root: &Path, path: &str) -> Result<String> {
    let run = || {
        with_design_read_lock(root, || {
            in_checkout(root, |checkout| {
                if crate::resolve_workspace_design_doc_in(checkout, path)? {
                    crate::checkout::with_local_only(|| {
                        crate::checkout::require_local_mount_in(checkout)?;
                        let doc =
                            DesignDocPayload::from_snapshot(checkout, read_design_doc_in(checkout)?);
                        doc.require_verified()?;
                        let checkout_id = doc.checkout_id.ok_or(CHECKOUT_CHANGED)?;
                        Ok(format!("{checkout_id}\n{}", doc.design_doc_modified))
                    })
                } else {
                    crate::workspace::file_stamp(checkout.canonical_path(), path)
                }
            })
        })
    };
    if crate::may_be_workspace_design_doc_path(path) {
        run()
    } else {
        crate::checkout::with_any_mount(run)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkspaceDesignChange {
    pub(super) kind: ChangeKind,
    pub(super) board: Option<String>,
}

fn normalized_relative_segments(path: &str) -> Option<Vec<String>> {
    use std::path::Component;
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let mut segments = Vec::new();
    for part in Path::new(&normalized).components() {
        match part {
            Component::Normal(name) => {
                let name = name.to_str()?;
                #[cfg(windows)]
                let name = name.trim_end_matches([' ', '.']);
                if name.is_empty() {
                    return None;
                }
                segments.push(name.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!segments.is_empty()).then_some(segments)
}

fn classify_design_dir_path(path: &str) -> Option<WorkspaceDesignChange> {
    let segments = normalized_relative_segments(path)?;
    if segments.len() < 2
        || !segments[0].eq_ignore_ascii_case(".pandacode")
        || !segments[1].eq_ignore_ascii_case("design")
    {
        return None;
    }
    if segments.len() == 2 {
        return Some(WorkspaceDesignChange {
            kind: ChangeKind::Board,
            board: None,
        });
    }
    let file = segments[2].as_str();
    let (kind, board) = if segments.len() == 3
        && (file.eq_ignore_ascii_case("tokens.json") || file.eq_ignore_ascii_case("system.md"))
    {
        (ChangeKind::System, None)
    } else if segments.len() == 3 && file.eq_ignore_ascii_case("comments.json") {
        (ChangeKind::Comments, None)
    } else if segments.len() == 3 && file.eq_ignore_ascii_case("canvas.json") {
        (ChangeKind::Canvas, None)
    } else if segments.len() == 3 && file.to_ascii_lowercase().ends_with(".html") {
        (ChangeKind::Board, Some(file.to_owned()))
    } else {
        (ChangeKind::Board, None)
    };
    Some(WorkspaceDesignChange { kind, board })
}

fn fallback_design_change_for_segments(segments: &[String]) -> WorkspaceDesignChange {
    if segments.len() == 3 {
        let file = segments[2].as_str();
        if file.eq_ignore_ascii_case("tokens.json") || file.eq_ignore_ascii_case("system.md") {
            return WorkspaceDesignChange {
                kind: ChangeKind::System,
                board: None,
            };
        }
        if file.eq_ignore_ascii_case("comments.json") {
            return WorkspaceDesignChange {
                kind: ChangeKind::Comments,
                board: None,
            };
        }
        if file.eq_ignore_ascii_case("canvas.json") {
            return WorkspaceDesignChange {
                kind: ChangeKind::Canvas,
                board: None,
            };
        }
        if file.to_ascii_lowercase().ends_with(".html") {
            return WorkspaceDesignChange {
                kind: ChangeKind::Board,
                board: Some(file.to_owned()),
            };
        }
    }
    WorkspaceDesignChange {
        kind: ChangeKind::Board,
        board: None,
    }
}

pub(super) fn workspace_design_changed_payload(
    project_id: &str,
    session_id: Option<&str>,
    change: &WorkspaceDesignChange,
) -> Value {
    let mut payload = changed_payload(project_id, session_id, change.board.as_deref());
    payload["kind"] = json!(change.kind.as_str());
    payload
}

fn verify_design_write_checkout(
    store: &Mutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
    locked: &CheckoutDir,
) -> Result<()> {
    crate::checkout::with_local_only(|| {
        crate::checkout::require_local_mount_in(locked)?;
        let conflict = || CHECKOUT_CHANGED.to_owned();
        let stored = {
            let store = crate::task_mode_gate::read_then_lock(store).map_err(|_| conflict())?;
            if let Some(session_id) = session_id {
                let session = store.session(session_id).map_err(|_| conflict())?;
                require_design_editable(&session)?;
            }
            StoredCheckout::from_store(&store, project_id, session_id).map_err(|_| conflict())?
        };
        let active = stored
            .resolve()
            .and_then(|active| open_checkout_dir(&active))
            .map_err(|_| conflict())?;
        if active.identity() != locked.identity() || active.token() != locked.token() {
            return Err(conflict());
        }
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_workspace_file_reporting_in(
    store: &Mutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
    root: &Path,
    path: &str,
    content: &str,
    expected: &str,
    stamp: Option<&str>,
) -> Result<(Option<String>, Option<WorkspaceDesignChange>)> {
    let lexical_design_change = classify_design_dir_path(path);
    let lexical_design =
        crate::may_be_workspace_design_doc_path(path) || lexical_design_change.is_some();
    if lexical_design {
        if let Some(session_id) = session_id {
            let store = store.lock().map_err(|error| error.to_string())?;
            require_design_editable(&store.session(session_id)?)?;
        }
    }
    let run = || {
        with_checkout_write_lock(root, || {
            in_checkout(root, |locked| {
                if crate::resolve_workspace_design_doc_in(locked, path)? {
                    crate::checkout::with_local_only(|| {
                        crate::checkout::require_local_mount_in(locked)?;
                        verify_design_write_checkout(store, project_id, session_id, locked)?;
                        let new_stamp = write_design_doc_unlocked_with_stamp(
                            root, content, expected, stamp,
                        )?;
                        Ok((
                            Some(new_stamp),
                            Some(WorkspaceDesignChange {
                                kind: ChangeKind::System,
                                board: None,
                            }),
                        ))
                    })
                } else {
                    let segments = normalized_relative_segments(path);
                    let normalized = segments.as_ref().map(|segs| segs.join("/"));
                    let check_path = normalized.as_deref().unwrap_or(path);
                    let design_change = lexical_design_change.clone().or_else(|| {
                        super::discard_guard::names_design_entry(locked, Path::new(check_path))
                            .then(|| {
                                segments
                                    .as_deref()
                                    .map(fallback_design_change_for_segments)
                                    .unwrap_or(WorkspaceDesignChange {
                                        kind: ChangeKind::Board,
                                        board: None,
                                    })
                            })
                    });
                    if design_change.is_some() {
                        crate::checkout::with_local_only(|| {
                            crate::checkout::require_local_mount_in(locked)?;
                            verify_design_write_checkout(store, project_id, session_id, locked)?;
                            crate::workspace::write_file(
                                locked.canonical_path(),
                                path,
                                content,
                                expected,
                            )
                        })?;
                    } else {
                        crate::workspace::write_file(
                            locked.canonical_path(),
                            path,
                            content,
                            expected,
                        )?;
                    }
                    Ok((None, design_change))
                }
            })
        })
    };
    if lexical_design {
        run()
    } else {
        crate::checkout::with_any_mount(run)
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_workspace_file_in(
    store: &Mutex<crate::storage::Store>,
    project_id: &str,
    session_id: Option<&str>,
    root: &Path,
    path: &str,
    content: &str,
    expected: &str,
    stamp: Option<&str>,
) -> Result<Option<String>> {
    write_workspace_file_reporting_in(
        store,
        project_id,
        session_id,
        root,
        path,
        content,
        expected,
        stamp,
    )
    .map(|(stamp, _)| stamp)
}

pub(crate) async fn read_design_doc_file(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    path: String,
    stamp: Option<String>,
) -> Result<String> {
    let checkout = state.design_checkout(project_id, session_id)?;
    crate::blocking(move || {
        checkout.with_resolved(|root| read_workspace_file_in(root, &path, stamp.as_deref()))
    })
    .await
}

pub(crate) async fn design_doc_file_stamp(
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    path: String,
) -> Result<String> {
    let checkout = state.design_checkout(project_id, session_id)?;
    crate::blocking(move || checkout.with_resolved(|root| workspace_file_stamp_in(root, &path)))
        .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn write_design_doc_file(
    app: &tauri::AppHandle,
    state: &AppState,
    project_id: &str,
    session_id: Option<&str>,
    path: String,
    content: String,
    expected: String,
    stamp: Option<String>,
) -> Result<Option<String>> {
    let lexical_design =
        crate::may_be_workspace_design_doc_path(&path) || classify_design_dir_path(&path).is_some();
    if lexical_design {
        if let Some(session_id) = session_id {
            let store = state.store.lock().map_err(|error| error.to_string())?;
            require_design_editable(&store.session(session_id)?)?;
        }
    }
    let checkout = state.design_checkout(project_id, session_id)?;
    let store = state.store.clone();
    let project_id_owned = project_id.to_owned();
    let session_id_owned = session_id.map(str::to_owned);
    let (saved, design_change) = crate::blocking(move || {
        checkout.with_resolved(|root| {
            write_workspace_file_reporting_in(
                &store,
                &project_id_owned,
                session_id_owned.as_deref(),
                root,
                &path,
                &content,
                &expected,
                stamp.as_deref(),
            )
        })
    })
    .await?;
    if let Some(change) = design_change {
        let _ = app.emit(
            "design-changed",
            workspace_design_changed_payload(project_id, session_id, &change),
        );
    }
    Ok(saved)
}

#[tauri::command]
pub async fn design_system_read(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
) -> Result<DesignSystemPayload> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    crate::blocking(move || checkout.with_resolved(system_read)).await
}
#[allow(clippy::too_many_arguments)]
fn design_system_save_reporting_inner(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    design_doc: Option<&str>,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: bool,
    after_system_commit: impl FnOnce(),
) -> (Result<DesignSystemPayload>, bool) {
    let mut system_committed = false;
    let result = (|| {
        let replacement = design_doc
            .map(|doc| {
                check_design_doc_save_unlocked(
                    root, doc, expected_design_doc_modified, true, repair_design_doc_unverified,
                )
                .map(|baseline| (doc, baseline))
            })
            .transpose()?;
        let mut saved = system_save_repair_unlocked(
            root,
            tokens,
            rules,
            expected_modified,
            repair_unverified,
            &mut system_committed,
        )?;
        // A later read or publication failure still needs to refresh the committed system.
        after_system_commit();
        let doc = match replacement {
            Some((doc, baseline)) => write_design_doc_with_baseline_unlocked(root, doc, baseline)?,
            None => read_design_doc_unlocked(root)?,
        };
        apply_design_doc(&mut saved, doc);
        Ok(saved)
    })();
    (result, system_committed)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn design_system_save_reporting_unlocked(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    design_doc: Option<&str>,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: bool,
) -> (Result<DesignSystemPayload>, bool) {
    design_system_save_reporting_inner(
        root,
        tokens,
        rules,
        expected_modified,
        repair_unverified,
        design_doc,
        expected_design_doc_modified,
        repair_design_doc_unverified,
        || {},
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn design_system_save_reporting_with_hook(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    design_doc: Option<&str>,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: bool,
    after_system_commit: impl FnOnce(),
) -> (Result<DesignSystemPayload>, bool) {
    design_system_save_reporting_inner(
        root,
        tokens,
        rules,
        expected_modified,
        repair_unverified,
        design_doc,
        expected_design_doc_modified,
        repair_design_doc_unverified,
        after_system_commit,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn design_system_save_unlocked(
    root: &Path,
    tokens: DesignTokens,
    rules: &str,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    design_doc: Option<&str>,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: bool,
) -> Result<DesignSystemPayload> {
    design_system_save_reporting_unlocked(
        root,
        tokens,
        rules,
        expected_modified,
        repair_unverified,
        design_doc,
        expected_design_doc_modified,
        repair_design_doc_unverified,
    )
    .0
}

// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_system_save(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    tokens: DesignTokens,
    rules: String,
    expected_modified: Option<u64>,
    repair_unverified: Option<bool>,
    design_doc: Option<String>,
    expected_design_doc_modified: Option<u64>,
    repair_design_doc_unverified: Option<bool>,
) -> Result<DesignSystemPayload> {
    let (result, system_committed) = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| {
            Ok(design_system_save_reporting_unlocked(
                root,
                tokens,
                &rules,
                expected_modified,
                repair_unverified.unwrap_or(false),
                design_doc.as_deref(),
                expected_design_doc_modified,
                repair_design_doc_unverified.unwrap_or(false),
            ))
        },
    )
    .await?;
    if result.is_ok() || system_committed {
        emit_changed(&app, &project_id, &session_id, None, ChangeKind::System);
    }
    result
}
#[cfg(test)]
pub(super) fn system_extract(root: &Path, overwrite: bool) -> Result<DesignSystemPayload> {
    system_extract_checked(root, overwrite, None)
}
#[cfg(test)]
pub(super) fn system_extract_checked(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
) -> Result<DesignSystemPayload> {
    system_extract_checked_with_repair(root, overwrite, expected_modified, false)
}
#[cfg(test)]
pub(super) fn system_extract_checked_with_repair(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
    repair_unverified: bool,
) -> Result<DesignSystemPayload> {
    with_checkout_lock(root, || {
        system_extract_repair_unlocked(root, overwrite, expected_modified, repair_unverified)
    })
}
pub(super) fn system_extract_unlocked(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
) -> Result<DesignSystemPayload> {
    system_extract_repair_unlocked(root, overwrite, expected_modified, false)
}
pub(super) fn system_extract_repair_unlocked(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
    repair_unverified: bool,
) -> Result<DesignSystemPayload> {
    let extracted = extract_system_from_repo(root)?;
    commit_extracted_system_with_repair(
        root,
        overwrite,
        expected_modified,
        repair_unverified,
        extracted,
    )
}

#[cfg(test)]
pub(super) fn commit_extracted_system(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
    extracted: DesignSystemPayload,
) -> Result<DesignSystemPayload> {
    commit_extracted_system_with_repair(root, overwrite, expected_modified, false, extracted)
}

pub(super) fn commit_extracted_system_with_repair(
    root: &Path,
    overwrite: bool,
    expected_modified: Option<u64>,
    repair_unverified: bool,
    mut extracted: DesignSystemPayload,
) -> Result<DesignSystemPayload> {
    let dir = design_dir_for_write(root, true)?.ok_or("Design folder is unavailable.")?;
    let current = system_read_in(Some(&dir))?;
    if overwrite || !current.has_system {
        const CONFLICT: &str =
            "Design system conflict: it changed since this edit began. Reload before replacing.";
        if repair_unverified {
            if !current.unverified || expected_modified.is_some_and(|expected| expected != 0) {
                return Err(CONFLICT.into());
            }
        } else {
            if current.unverified {
                return Err(SYSTEM_UNVERIFIED_CONFLICT.into());
            }
            if let Some(expected) = expected_modified {
                if current.modified != expected {
                    return Err(CONFLICT.into());
                }
            }
        }
        let mut saved = system_save_in(
            root,
            &dir,
            extracted.tokens,
            &extracted.rules,
            write_system_file,
        )?;
        saved.sources = extracted.sources;
        saved.warning = extracted.warning;
        saved.saved = Some(true);
        Ok(saved)
    } else {
        extracted.has_system = true;
        extracted.modified = current.modified;
        extracted.unverified = current.unverified;
        extracted.saved = Some(false);
        apply_design_doc(&mut extracted, read_design_doc_unlocked(root)?);
        Ok(extracted)
    }
}
pub(super) fn should_emit_system_changed(saved: Option<bool>) -> bool {
    saved != Some(false)
}

// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_system_extract(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    overwrite: Option<bool>,
    expected_modified: Option<u64>,
    repair_unverified: Option<bool>,
) -> Result<DesignSystemPayload> {
    let saved = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| {
            system_extract_repair_unlocked(
                root,
                overwrite.unwrap_or(true),
                expected_modified,
                repair_unverified.unwrap_or(false),
            )
        },
    )
    .await?;
    if should_emit_system_changed(saved.saved) {
        emit_changed(&app, &project_id, &session_id, None, ChangeKind::System);
    }
    Ok(saved)
}
#[tauri::command]
pub async fn design_canvas_read(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
) -> Result<CanvasState> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    crate::blocking(move || checkout.with_resolved(canvas_read)).await
}
// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_canvas_save(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    canvas: Option<CanvasState>,
    updates: Option<PlacementUpdates>,
    expected_modified: Option<u64>,
) -> Result<CanvasSaveResult> {
    let save = CanvasSaveArgs {
        canvas,
        updates,
        expected_modified,
    };
    let saved = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| save.run(root),
    )
    .await?;
    // A no-op delta (nothing moved, or no design folder) changes nothing to reload.
    if saved.changed {
        emit_changed(&app, &project_id, &session_id, None, ChangeKind::Canvas);
    }
    Ok(saved)
}

/// The canvas arguments of [`design_canvas_save`], deserialized one by one as Tauri does.
/// `updates` makes it a delta save; without it the full `canvas` is required.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CanvasSaveArgs {
    pub(super) canvas: Option<CanvasState>,
    pub(super) updates: Option<PlacementUpdates>,
    pub(super) expected_modified: Option<u64>,
}

impl CanvasSaveArgs {
    pub(super) fn run(self, root: &Path) -> Result<CanvasSaveResult> {
        match (self.updates, self.canvas) {
            (Some(updates), _) => {
                canvas_save_delta_unlocked(root, &updates, self.expected_modified)
            }
            // A full save is an explicit recovery; its warning names any canvas backup.
            (None, Some(canvas)) => canvas_save_checked(root, &canvas, self.expected_modified),
            (None, None) => Err("Send canvas for a full save, or updates for a delta.".into()),
        }
    }
}
/// Re-flows the automatically placed (`auto`) boards with the content heights the Studio
/// measured. `expected_modified` is the canvas revision the Studio read; it is required.
// Tauri commands take each IPC argument as a parameter.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn design_canvas_repack(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    expected_checkout: Option<String>,
    measured_heights: MeasuredHeights,
    expected_modified: Option<u64>,
) -> Result<CanvasRepackResult> {
    let repacked = desktop_mutation(
        &state,
        &project_id,
        session_id.as_deref(),
        expected_checkout,
        move |root| canvas_repack_unlocked(root, &measured_heights, expected_modified),
    )
    .await?;
    // A repack that moved nothing wrote nothing.
    if should_emit_repack_changed(&repacked) {
        emit_changed(&app, &project_id, &session_id, None, ChangeKind::Canvas);
    }
    Ok(repacked)
}

pub(super) fn should_emit_repack_changed(repacked: &CanvasRepackResult) -> bool {
    !repacked.moved.is_empty()
}
#[tauri::command]
pub async fn design_audit(
    state: State<'_, AppState>,
    project_id: String,
    session_id: Option<String>,
    name: String,
    exact: Option<bool>,
) -> Result<audit::DesignAudit> {
    let checkout = state.design_checkout(&project_id, session_id.as_deref())?;
    crate::blocking(move || {
        checkout.with_resolved(|root| {
            with_design_read_lock(root, || design_audit_unlocked(root, &name, exact))
        })
    })
    .await
}

/// Audits a board by its stored spelling; defaults to exact filename matching (like
/// [`design_read`]) so a deleted board never silently returns a case-sibling's audit,
/// while `exact = Some(false)` allows case-insensitive lookup.
pub(super) fn design_audit_unlocked(
    root: &Path,
    name: &str,
    exact: Option<bool>,
) -> Result<audit::DesignAudit> {
    let dir = open_design_dir_read(root)?.ok_or("There are no artboards yet.")?;
    let name = resolve_snapshot_name(&dir, name, exact.unwrap_or(true))?;
    let html = dir
        .read_bounded(&name, MAX_ARTBOARD)?
        .ok_or_else(|| format!("No artboard named {name}."))?;
    Ok(audit::audit(
        &name,
        &html,
        &system_read_in(Some(&dir))?.tokens,
    ))
}

#[cfg(test)]
mod workspace_design_doc_stamp_tests {
    use super::*;
    use crate::storage::Store;

    #[test]
    fn write_workspace_file_stamp_round_trips_json_newline_and_none_fallback() {
        let root = std::env::temp_dir().join(format!("pandacode-design-stamp-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        std::fs::write(root.join("DESIGN.md"), "# Design v1\n").unwrap();
        std::fs::write(root.join("notes.txt"), "hello\n").unwrap();

        let store = Mutex::new(Store::open(Path::new(":memory:")).unwrap());
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let active_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "ask").unwrap().id;
        let archived_sid = store.lock().unwrap().create_session(&project.id, "claude", "default", "ask").unwrap().id;
        store.lock().unwrap().db.execute("UPDATE sessions SET archived=1 WHERE id=?1", [&archived_sid]).unwrap();

        // 1. Newline stamp round-trip via exact DESIGN.md and .\DESIGN.md.
        let initial_stamp = workspace_file_stamp_in(&root, "DESIGN.md").unwrap();
        let (checkout_id, rev1) = initial_stamp.split_once('\n').unwrap();
        assert!(!checkout_id.is_empty());
        assert!(rev1.parse::<u64>().unwrap() > 0);
        let stamp_v2 = write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            r".\DESIGN.md",
            "# Design v2\n",
            "ignored-when-stamp-present",
            Some(&initial_stamp),
        )
        .unwrap()
        .expect("DESIGN.md write must return updated stamp");
        assert!(stamp_v2.contains('\n') && !stamp_v2.starts_with('{'), "{stamp_v2}");
        assert_ne!(stamp_v2, initial_stamp);
        assert_eq!(read_workspace_file_in(&root, "DESIGN.md", None).unwrap(), "# Design v2\n");
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", Some(&stamp_v2)).unwrap(),
            "# Design v2\n"
        );
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", Some(&initial_stamp)).unwrap_err(),
            DESIGN_DOC_OPEN_CHANGED
        );

        // Stale newline stamp is rejected.
        assert!(write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "DESIGN.md",
            "# Design stale\n",
            "# Design v2\n",
            Some(&initial_stamp),
        )
        .is_err());

        // 2. JSON stamp round-trip returns updated JSON stamp.
        let (cid2, rev2_str) = stamp_v2.split_once('\n').unwrap();
        let json_stamp_v2 = serde_json::to_string(&json!({
            "checkoutId": cid2,
            "modified": rev2_str.parse::<u64>().unwrap()
        }))
        .unwrap();
        let json_stamp_v3 = write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "DESIGN.md",
            "# Design v3\n",
            "",
            Some(&json_stamp_v2),
        )
        .unwrap()
        .expect("JSON stamp write must return updated JSON stamp");
        let parsed_v3: Value = serde_json::from_str(&json_stamp_v3).unwrap();
        assert_eq!(parsed_v3["checkoutId"].as_str(), Some(cid2));
        assert_ne!(parsed_v3["modified"].as_u64(), Some(rev2_str.parse::<u64>().unwrap()));
        assert_eq!(read_workspace_file_in(&root, "DESIGN.md", None).unwrap(), "# Design v3\n");
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", Some(&json_stamp_v3)).unwrap(),
            "# Design v3\n"
        );
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", Some(&json_stamp_v2)).unwrap_err(),
            DESIGN_DOC_OPEN_CHANGED
        );

        // Mismatched checkoutId and malformed stamps are rejected.
        let wrong_checkout = serde_json::to_string(&json!({
            "checkoutId": "unix:0:0:deadbeef",
            "modified": parsed_v3["modified"]
        }))
        .unwrap();
        assert_eq!(
            write_workspace_file_in(
                &store,
                &project.id,
                Some(&active_sid),
                &root,
                "DESIGN.md",
                "# Wrong checkout\n",
                "",
                Some(&wrong_checkout),
            )
            .unwrap_err(),
            CHECKOUT_CHANGED
        );
        for bad_stamp in ["garbage", "{not json", r#"{"checkoutId":"","modified":1}"#, "unix:1:2\n0", "unix:1:2\n01"] {
            assert!(
                write_workspace_file_in(
                    &store,
                    &project.id,
                    Some(&active_sid),
                    &root,
                    "DESIGN.md",
                    "# Bad stamp\n",
                    "# Design v3\n",
                    Some(bad_stamp),
                )
                .is_err(),
                "{bad_stamp}"
            );
        }

        // 3. stamp = None falls back to expected content check and returns updated newline stamp.
        assert!(write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "DESIGN.md",
            "# Design v4\n",
            "# Wrong expected content\n",
            None,
        )
        .is_err());
        let stamp_v4 = write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "DESIGN.md",
            "# Design v4\n",
            "# Design v3\n",
            None,
        )
        .unwrap()
        .expect("None stamp fallback must return updated stamp");
        assert!(stamp_v4.contains('\n'));
        assert_eq!(read_workspace_file_in(&root, "DESIGN.md", None).unwrap(), "# Design v4\n");

        // 4. Case-variant routing (on case-insensitive volumes) preserves stamp round-trip.
        let case_routes = in_checkout(&root, |locked| {
            crate::resolve_workspace_design_doc_in(locked, "design.md")
        })
        .unwrap();
        if case_routes {
            let stamp_v5 = write_workspace_file_in(
                &store,
                &project.id,
                Some(&active_sid),
                &root,
                "design.md",
                "# Design v5\n",
                "",
                Some(&stamp_v4),
            )
            .unwrap()
            .expect("case-variant DESIGN.md write must preserve stamp");
            assert_ne!(stamp_v5, stamp_v4);
            assert_eq!(read_workspace_file_in(&root, "Design.md", None).unwrap(), "# Design v5\n");
        }

        // 5. Archived thread cannot write DESIGN.md.
        assert!(write_workspace_file_in(
            &store,
            &project.id,
            Some(&archived_sid),
            &root,
            "DESIGN.md",
            "# Archived write\n",
            &read_workspace_file_in(&root, "DESIGN.md", None).unwrap(),
            None,
        )
        .is_err());

        // 6. Non-DESIGN.md file writes via explorer and returns Ok(None).
        let notes_stamp_before = workspace_file_stamp_in(&root, "notes.txt").unwrap();
        assert_eq!(
            read_workspace_file_in(&root, "notes.txt", Some(&notes_stamp_before)).unwrap(),
            "hello\n"
        );
        let non_design = write_workspace_file_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "notes.txt",
            "updated\n",
            "hello\n",
            None,
        )
        .unwrap();
        assert_eq!(non_design, None);
        assert_eq!(std::fs::read_to_string(root.join("notes.txt")).unwrap(), "updated\n");
        assert_eq!(
            read_workspace_file_in(&root, "notes.txt", Some(&notes_stamp_before)).unwrap_err(),
            FILE_OPEN_CHANGED
        );
        let notes_stamp_after = workspace_file_stamp_in(&root, "notes.txt").unwrap();
        assert_eq!(
            read_workspace_file_in(&root, "notes.txt", Some(&notes_stamp_after)).unwrap(),
            "updated\n"
        );

        #[cfg(unix)]
        {
            std::fs::create_dir_all(root.join("sub")).unwrap();
            std::os::unix::fs::symlink("DESIGN.md", root.join("alias.md")).unwrap();
            std::os::unix::fs::symlink("../DESIGN.md", root.join("sub/design.md")).unwrap();
            std::os::unix::fs::symlink(".", root.join("dir-link")).unwrap();
            for link in ["alias.md", "sub/design.md", "dir-link/DESIGN.md"] {
                assert!(read_workspace_file_in(&root, link, None).unwrap_err().contains("symbolic link"), "read {link}");
                assert!(workspace_file_stamp_in(&root, link).unwrap_err().contains("symbolic link"), "stamp {link}");
                assert!(
                    write_workspace_file_in(&store, &project.id, Some(&active_sid), &root, link, "# pwned\n", "", None)
                        .unwrap_err()
                        .contains("symbolic link"),
                    "write {link}"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn read_workspace_file_in_enforces_design_doc_and_regular_file_stamps() {
        let root = std::env::temp_dir().join(format!("pandacode-read-stamp-{}", crate::storage::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        std::fs::write(root.join("DESIGN.md"), "# Spec v1\n").unwrap();
        std::fs::write(root.join("notes.txt"), "note v1\n").unwrap();

        let newline_stamp = workspace_file_stamp_in(&root, "DESIGN.md").unwrap();
        let (checkout_id, rev_str) = newline_stamp.split_once('\n').unwrap();
        let rev: u64 = rev_str.parse().unwrap();
        let json_stamp = serde_json::to_string(&json!({
            "checkoutId": checkout_id,
            "modified": rev
        }))
        .unwrap();

        // Matching newline and JSON stamps succeed.
        assert_eq!(read_workspace_file_in(&root, "DESIGN.md", Some(&newline_stamp)).unwrap(), "# Spec v1\n");
        assert_eq!(read_workspace_file_in(&root, "DESIGN.md", Some(&json_stamp)).unwrap(), "# Spec v1\n");

        // Mismatched checkoutId, mismatched revision, and malformed stamps fail.
        let wrong_checkout = serde_json::to_string(&json!({
            "checkoutId": "unix:0:0:deadbeef",
            "modified": rev
        }))
        .unwrap();
        let wrong_revision = serde_json::to_string(&json!({
            "checkoutId": checkout_id,
            "modified": rev + 1
        }))
        .unwrap();
        let wrong_newline_checkout = format!("unix:0:0:deadbeef\n{rev}");
        let wrong_newline_rev = format!("{checkout_id}\n{}", rev + 1);
        for bad in [
            wrong_checkout.as_str(),
            wrong_revision.as_str(),
            wrong_newline_checkout.as_str(),
            wrong_newline_rev.as_str(),
            "garbage",
            "{not json",
            r#"{"checkoutId":"","modified":1}"#,
            "unix:1:2\n0",
            "unix:1:2\n01",
        ] {
            assert_eq!(
                read_workspace_file_in(&root, "DESIGN.md", Some(bad)).unwrap_err(),
                DESIGN_DOC_OPEN_CHANGED,
                "expected failure for stamp: {bad}"
            );
        }

        // Absent DESIGN.md with a stamp fails with DESIGN_DOC_OPEN_CHANGED.
        std::fs::remove_file(root.join("DESIGN.md")).unwrap();
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", Some(&newline_stamp)).unwrap_err(),
            DESIGN_DOC_OPEN_CHANGED
        );

        // Non-DESIGN.md file matches current stamp and rejects stale/mismatched stamps.
        let note_stamp = workspace_file_stamp_in(&root, "notes.txt").unwrap();
        assert_eq!(read_workspace_file_in(&root, "notes.txt", Some(&note_stamp)).unwrap(), "note v1\n");
        assert_eq!(
            read_workspace_file_in(&root, "notes.txt", Some("0:0")).unwrap_err(),
            FILE_OPEN_CHANGED
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_workspace_file_enforces_design_editable_locking_and_change_payloads() {
        let root = std::env::temp_dir().join(format!(
            "pandacode-design-dir-guard-{}",
            crate::storage::id()
        ));
        let other_root = std::env::temp_dir().join(format!(
            "pandacode-design-dir-other-{}",
            crate::storage::id()
        ));
        std::fs::create_dir_all(root.join(".pandacode/design")).unwrap();
        std::fs::create_dir_all(&other_root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let other_root = std::fs::canonicalize(&other_root).unwrap();

        std::fs::write(root.join(".pandacode/design/tokens.json"), r#"{"v":1}"#).unwrap();
        std::fs::write(root.join(".pandacode/design/home.html"), "<main>v1</main>").unwrap();
        std::fs::write(root.join(".pandacode/design/comments.json"), "[]").unwrap();
        std::fs::write(root.join(".pandacode/design/canvas.json"), r#"{"boards":{}}"#).unwrap();
        std::fs::write(root.join("notes.txt"), "plain v1\n").unwrap();

        let store = Mutex::new(Store::open(Path::new(":memory:")).unwrap());
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let other_project = store.lock().unwrap().add_project(&other_root).unwrap();
        let active_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        let archived_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        let completed_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        {
            let guard = store.lock().unwrap();
            guard
                .db
                .execute("UPDATE sessions SET archived=1 WHERE id=?1", [&archived_sid])
                .unwrap();
            guard
                .db
                .execute(
                    "UPDATE sessions SET task_stage='completed' WHERE id=?1",
                    [&completed_sid],
                )
                .unwrap();
        }

        // Archived and completed tasks must be refused for .pandacode/design/* (incl. case variants)
        // before disk I/O, leaving files untouched.
        for (sid, expected_err) in [
            (&archived_sid, "archived"),
            (&completed_sid, "completed"),
        ] {
            for (path, current) in [
                (".pandacode/design/tokens.json", r#"{"v":1}"#),
                (".pandacode/design/home.html", "<main>v1</main>"),
                (".pandacode/design/comments.json", "[]"),
                (".pandacode/design/canvas.json", r#"{"boards":{}}"#),
                (".PANDACODE/DESIGN/tokens.json", r#"{"v":1}"#),
                (r".\.pandacode\design\home.html", "<main>v1</main>"),
            ] {
                let err = write_workspace_file_in(
                    &store,
                    &project.id,
                    Some(sid),
                    &root,
                    path,
                    "blocked",
                    current,
                    None,
                )
                .unwrap_err();
                assert!(
                    err.contains(expected_err),
                    "expected {expected_err} refusal for {path}, got: {err}"
                );
            }
        }
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/tokens.json")).unwrap(),
            r#"{"v":1}"#
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/home.html")).unwrap(),
            "<main>v1</main>"
        );

        // Live checkout mismatch must be refused for .pandacode/design/* under the checkout lock.
        let mismatch = write_workspace_file_in(
            &store,
            &other_project.id,
            None,
            &root,
            ".pandacode/design/tokens.json",
            r#"{"v":999}"#,
            r#"{"v":1}"#,
            None,
        )
        .unwrap_err();
        assert_eq!(mismatch, CHECKOUT_CHANGED);
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/tokens.json")).unwrap(),
            r#"{"v":1}"#
        );

        // Active task succeeds and reports exact design-changed metadata (without Studio origin).
        let (stamp, change) = write_workspace_file_reporting_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/tokens.json",
            r#"{"v":2}"#,
            r#"{"v":1}"#,
            None,
        )
        .unwrap();
        assert_eq!(stamp, None);
        let change = change.expect("tokens.json must report a design change");
        assert_eq!(
            change,
            WorkspaceDesignChange {
                kind: ChangeKind::System,
                board: None,
            }
        );
        assert_eq!(
            workspace_design_changed_payload(&project.id, Some(&active_sid), &change),
            json!({
                "projectId": project.id,
                "sessionId": active_sid,
                "kind": "system",
            })
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/tokens.json")).unwrap(),
            r#"{"v":2}"#
        );

        let (stamp, change) = write_workspace_file_reporting_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/home.html",
            "<main>v2</main>",
            "<main>v1</main>",
            None,
        )
        .unwrap();
        assert_eq!(stamp, None);
        let change = change.expect("home.html must report a design change");
        assert_eq!(
            change,
            WorkspaceDesignChange {
                kind: ChangeKind::Board,
                board: Some("home.html".into()),
            }
        );
        assert_eq!(
            workspace_design_changed_payload(&project.id, Some(&active_sid), &change),
            json!({
                "projectId": project.id,
                "sessionId": active_sid,
                "board": "home.html",
                "kind": "board",
            })
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".pandacode/design/home.html")).unwrap(),
            "<main>v2</main>"
        );

        let (_, comments_change) = write_workspace_file_reporting_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/comments.json",
            "[{}]",
            "[]",
            None,
        )
        .unwrap();
        assert_eq!(
            comments_change,
            Some(WorkspaceDesignChange {
                kind: ChangeKind::Comments,
                board: None,
            })
        );

        let (_, canvas_change) = write_workspace_file_reporting_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            ".pandacode/design/canvas.json",
            r#"{"boards":{"home.html":{}}}"#,
            r#"{"boards":{}}"#,
            None,
        )
        .unwrap();
        assert_eq!(
            canvas_change,
            Some(WorkspaceDesignChange {
                kind: ChangeKind::Canvas,
                board: None,
            })
        );

        // Non-design file reports no design change.
        let (stamp, non_design_change) = write_workspace_file_reporting_in(
            &store,
            &project.id,
            Some(&active_sid),
            &root,
            "notes.txt",
            "plain v2\n",
            "plain v1\n",
            None,
        )
        .unwrap();
        assert_eq!(stamp, None);
        assert_eq!(non_design_change, None);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other_root);
    }

    #[test]
    fn design_system_save_refuses_blind_overwrite_of_existing_design_doc() {
        use super::super::design_doc::blind_design_doc_write_error;

        let root = std::env::temp_dir().join(format!(
            "pandacode-design-system-save-cas-{}",
            crate::storage::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();

        // 1. Creating a brand-new DESIGN.md with expected_design_doc_modified: None succeeds.
        let created = with_checkout_lock(&root, || {
            design_system_save_unlocked(
                &root,
                DesignTokens::default(),
                "Initial rules",
                None,
                false,
                Some("# Philosophy\n\nInitial spec.\n"),
                None,
                false,
            )
        })
        .unwrap();
        assert!(created.has_design_doc);
        assert!(created.design_doc_modified > 0);
        let rev = created.design_doc_modified;

        // 2. Overwriting an existing DESIGN.md while omitting expected_design_doc_modified fails
        //    before committing either DESIGN.md or tokens/rules.
        let (blind_err, committed) = with_checkout_lock(&root, || {
            Ok(design_system_save_reporting_unlocked(
                &root,
                DesignTokens::default(),
                "Blind overwrite rules",
                Some(created.modified),
                false,
                Some("# Philosophy\n\nBlind overwrite.\n"),
                None,
                false,
            ))
        })
        .unwrap();
        assert_eq!(blind_err.unwrap_err(), blind_design_doc_write_error(rev));
        assert!(!committed);
        assert_eq!(system_read(&root).unwrap().rules, "Initial rules");
        assert_eq!(
            std::fs::read_to_string(root.join("DESIGN.md")).unwrap(),
            "# Philosophy\n\nInitial spec.\n"
        );

        // 3. Supplying the current revision succeeds and advances the revision.
        let updated = with_checkout_lock(&root, || {
            design_system_save_unlocked(
                &root,
                DesignTokens::default(),
                "Updated rules",
                Some(created.modified),
                false,
                Some("# Philosophy\n\nUpdated spec.\n"),
                Some(rev),
                false,
            )
        })
        .unwrap();
        assert_eq!(updated.rules, "Updated rules");
        assert_ne!(updated.design_doc_modified, rev);
        assert_eq!(
            std::fs::read_to_string(root.join("DESIGN.md")).unwrap(),
            "# Philosophy\n\nUpdated spec.\n"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn aliased_design_paths_enforce_local_mount_policy_even_inside_with_any_mount() {
        // Repo without `.pandacode/design` so `with_design_read_lock` reaches the aliased
        // DESIGN.md routing path directly under `with_any_mount`.
        let root = std::env::temp_dir().join(format!(
            "pandacode-design-ipc-local-mount-{}",
            crate::storage::id()
        ));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        std::fs::write(root.join("DESIGN.md"), "# Design\n").unwrap();
        std::fs::write(root.join("notes.txt"), "plain v1\n").unwrap();
        std::fs::hard_link(root.join("DESIGN.md"), root.join("DESIGN~1.MD")).unwrap();
        std::fs::hard_link(root.join("DESIGN.md"), root.join("sub/alias.md")).unwrap();

        // Separate repo with `.pandacode/design` to test aliased `.pandacode/design/*` writes.
        #[cfg(unix)]
        let design_dir_root = {
            let dir = std::env::temp_dir().join(format!(
                "pandacode-design-ipc-dir-local-mount-{}",
                crate::storage::id()
            ));
            std::fs::create_dir_all(dir.join(".pandacode/design")).unwrap();
            let dir = std::fs::canonicalize(&dir).unwrap();
            std::fs::write(dir.join(".pandacode/design/home.html"), "<main>v1</main>").unwrap();
            std::os::unix::fs::symlink(".pandacode", dir.join("PANDAC~1")).unwrap();
            dir
        };

        let store = Mutex::new(crate::storage::Store::open(Path::new(":memory:")).unwrap());
        let project = store.lock().unwrap().add_project(&root).unwrap();
        let active_sid = store
            .lock()
            .unwrap()
            .create_session(&project.id, "claude", "default", "ask")
            .unwrap()
            .id;
        #[cfg(unix)]
        let (dir_project, dir_sid) = {
            let dir_project = store.lock().unwrap().add_project(&design_dir_root).unwrap();
            let dir_sid = store
                .lock()
                .unwrap()
                .create_session(&dir_project.id, "claude", "default", "ask")
                .unwrap()
                .id;
            (dir_project, dir_sid)
        };

        crate::tool_images::with_simulated_remote_mounts(|| {
            crate::checkout::with_any_mount(|| {
                // Direct Design doc helpers inside with_any_mount enforce local mount.
                let pinned = open_checkout_dir(&root).unwrap();
                assert_eq!(
                    read_design_doc_in(&pinned).unwrap_err(),
                    "Checkout is unavailable."
                );
                assert_eq!(
                    read_design_doc_unlocked(&root).unwrap_err(),
                    "Checkout is unavailable."
                );
                assert_eq!(
                    check_design_doc_save_unlocked(&root, "# Updated\n", None, false, false)
                        .err()
                        .as_deref(),
                    Some("Checkout is unavailable.")
                );
                assert_eq!(
                    write_design_doc_unlocked_with_stamp(&root, "# Updated\n", "# Design\n", None)
                        .unwrap_err(),
                    "Checkout is unavailable."
                );
                assert_eq!(
                    verify_design_write_checkout(&store, &project.id, Some(&active_sid), &pinned)
                        .unwrap_err(),
                    "Checkout is unavailable."
                );

                // Aliased DESIGN.md paths (root hard link & subdirectory hard link) restore
                // MountPolicy::Local and reject remote mounts across read, stamp, and write.
                for alias in ["DESIGN~1.MD", "sub/alias.md"] {
                    assert_eq!(
                        read_workspace_file_in(&root, alias, None).unwrap_err(),
                        "Checkout is unavailable.",
                        "read {alias}"
                    );
                    assert_eq!(
                        workspace_file_stamp_in(&root, alias).unwrap_err(),
                        "Checkout is unavailable.",
                        "stamp {alias}"
                    );
                    assert_eq!(
                        write_workspace_file_in(
                            &store,
                            &project.id,
                            Some(&active_sid),
                            &root,
                            alias,
                            "# Updated\n",
                            "# Design\n",
                            None,
                        )
                        .unwrap_err(),
                        "Checkout is unavailable.",
                        "write {alias}"
                    );
                }

                // Aliased `.pandacode/design/*` write also restores MountPolicy::Local.
                #[cfg(unix)]
                assert_eq!(
                    write_workspace_file_in(
                        &store,
                        &dir_project.id,
                        Some(&dir_sid),
                        &design_dir_root,
                        "PANDAC~1/design/home.html",
                        "<main>v2</main>",
                        "<main>v1</main>",
                        None,
                    )
                    .unwrap_err(),
                    "Checkout is unavailable."
                );

                // Non-design workspace file still works on a remote mount.
                assert_eq!(
                    read_workspace_file_in(&root, "notes.txt", None).unwrap(),
                    "plain v1\n"
                );
                assert!(workspace_file_stamp_in(&root, "notes.txt").is_ok());
                write_workspace_file_in(
                    &store,
                    &project.id,
                    Some(&active_sid),
                    &root,
                    "notes.txt",
                    "plain v2\n",
                    "plain v1\n",
                    None,
                )
                .unwrap();
            });
        });

        assert_eq!(
            std::fs::read_to_string(root.join("notes.txt")).unwrap(),
            "plain v2\n"
        );
        let _ = std::fs::remove_dir_all(&root);
        #[cfg(unix)]
        let _ = std::fs::remove_dir_all(&design_dir_root);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn subdirectory_hard_link_to_design_doc_routes_through_design_doc_reader_not_raw_workspace_read() {
        let root = std::env::temp_dir().join(format!(
            "pandacode-design-sub-hardlink-ipc-{}",
            crate::storage::id()
        ));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        // Include a disallowed zero-width invisible character so a raw workspace::read_file
        // bypass would return the raw hidden character instead of routing through read_design_doc_in.
        std::fs::write(root.join("DESIGN.md"), "# Design\u{200B} Secret\n").unwrap();
        std::fs::hard_link(root.join("DESIGN.md"), root.join("sub/alias.md")).unwrap();

        // Routing through read_design_doc_in enforces Design's hard-link/unverified protections
        // instead of returning raw unstripped bytes via workspace::read_file.
        let read_err = read_workspace_file_in(&root, "sub/alias.md", None).unwrap_err();
        assert_eq!(read_err, crate::checkout::HARD_LINKED);
        let stamp_err = workspace_file_stamp_in(&root, "sub/alias.md").unwrap_err();
        assert_eq!(stamp_err, crate::checkout::HARD_LINKED);

        // Removing the hard link restores normal DESIGN.md reading with invisible-char stripping.
        std::fs::remove_file(root.join("sub/alias.md")).unwrap();
        assert_eq!(
            read_workspace_file_in(&root, "DESIGN.md", None).unwrap(),
            "# Design Secret\n"
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../DESIGN.md", root.join("sub/link.md")).unwrap();
            assert!(
                read_workspace_file_in(&root, "sub/link.md", None)
                    .unwrap_err()
                    .contains("symbolic link")
            );
            assert!(
                workspace_file_stamp_in(&root, "sub/link.md")
                    .unwrap_err()
                    .contains("symbolic link")
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
