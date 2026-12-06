//! PandaConnect methods for the `design` feature group: the Design canvas's artboards
//! (`.pandacode/design/*.html` in a project's or a task's checkout, `crate::design`) and their
//! comments. See `methods/mod.rs` and docs/remote-access.md, "Adding a method".
//!
//! The phone has no web view, so `design.preview` renders an artboard to a PNG on the computer
//! with Studio's offline Chrome renderer, with document scripts disabled. A
//! comment from the phone is a pin on the preview: it names `body` and a small box around the
//! tapped point in the artboard's CSS pixels, which the agent reads like any other comment.
use super::files::{
    allow_root, data_page, device_has_full, offset_param, target_param, text_page, Target,
};
use super::{Access, Ctx, Method, Reply, Run};
use crate::design::{self as canvas, Comment, Status};
use crate::Result;
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::Emitter;
use writes::{parse_comment, parse_resolve};
use listing::{listed, Listing};
use std::time::Instant;

/// Text bytes one `design.read` page carries before JSON escaping.
const READ_CHUNK: usize = 96 * 1024;
/// A parse-time bound. Pin writes also check the signed preview dimensions.
const MAX_COORD: f64 = 20_000.0;
/// Comments one `design.comments` reply carries at most before it is cut to fit.
const MAX_LISTED: usize = 500;
/// Read the stored route without doing any filesystem work under the Store lock.
fn stored_target(
    store: &std::sync::Mutex<crate::storage::Store>,
    target: &Target,
) -> Result<ReadTarget> {
    let store = store.lock().map_err(|error| error.to_string())?;
    Ok(stored_from(&store, target)?.1)
}

struct ReadTarget {
    checkout: canvas::StoredCheckout,
    archived: bool,
}

impl ReadTarget {
    /// `payload` for the resolved checkout, which a device below Full may read only when it
    /// is not the home folder or PandaCode's data (as `files.read`, see [`allow_root`]).
    fn reply(self, full: bool, payload: impl FnOnce(&Path) -> Result<Value>) -> Result<Value> {
        let mut reply = self.checkout.with_resolved(|root| {
            allow_root(root, full)?;
            payload(root)
        })?;
        reply["archived"] = json!(self.archived);
        Ok(reply)
    }
}

/// Admission comes before any Store lookup. Commit as soon as the in-process lock is held.
fn budgeted_reply(
    full: bool,
    device: &str,
    target: impl FnOnce() -> Result<ReadTarget>,
    payload: impl FnOnce(&Path) -> Result<Value>,
) -> Result<Value> {
    budgets::with_read_budget(&budgets::READ_BUDGET, device, Instant::now(), |attempt| {
        let target = target()?;
        let mut reply = target.checkout.with_design_read(
            |root| allow_root(root, full),
            || attempt.lock_taken(),
            payload,
        )?;
        reply["archived"] = json!(target.archived);
        Ok(reply)
    })
}

#[cfg(all(test, unix))]
fn resolve_from(
    store: &crate::storage::Store,
    target: &Target,
) -> Result<(String, std::path::PathBuf)> {
    let (project_id, target) = stored_from(store, target)?;
    Ok((project_id, target.checkout.resolve()?))
}

/// The target's project and stored checkout, from the database alone (no disk I/O).
fn stored_from(store: &crate::storage::Store, target: &Target) -> Result<(String, ReadTarget)> {
    let route = stored_route(store, target)?;
    let checkout = route.checkout(store, target)?;
    Ok((route.project_id, ReadTarget { checkout, archived: route.archived }))
}

struct StoredRoute {
    project_id: String,
    project_path: PathBuf,
    worktree: Option<PathBuf>,
    archived: bool,
    mode: Option<String>,
}

impl StoredRoute {
    fn path(&self) -> &Path {
        self.worktree.as_deref().unwrap_or(&self.project_path)
    }

    fn same_checkout(&self, other: &Self) -> bool {
        self.project_id == other.project_id
            && self.project_path == other.project_path
            && self.worktree == other.worktree
    }

    fn checkout(
        &self,
        store: &crate::storage::Store,
        target: &Target,
    ) -> Result<canvas::StoredCheckout> {
        let session = match target {
            Target::Task(id) => Some(id.as_str()),
            Target::Project(_) => None,
        };
        canvas::StoredCheckout::from_store(store, &self.project_id, session)
    }
}

/// Just the routing and edit policy fields, without loading task links under the Store lock.
fn stored_route(store: &crate::storage::Store, target: &Target) -> Result<StoredRoute> {
    let (project_id, worktree, archived, mode) = match target {
        Target::Task(session_id) => {
            let (project, worktree, archived, mode, mirror, cloud) = store.db
                .query_row(
                    "SELECT project_id,worktree_path,archived,mode,remote_device IS NOT NULL,cloud IS NOT NULL
                     FROM sessions WHERE id=?1",
                    [session_id],
                    |row| Ok((
                        row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?,
                        row.get(2)?, row.get(3)?, row.get::<_, bool>(4)?, row.get::<_, bool>(5)?,
                    )),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .ok_or("Conversation not found.")?;
            if mirror {
                return Err("That task runs on another computer.".into());
            }
            if crate::bots::project_ids(store)?.contains(&project) {
                return Err(super::super::host::BOT_WORKSPACE_REFUSED.into());
            }
            if cloud {
                return Err("This task runs on a cloud machine; its files are not on this computer.".into());
            }
            (project, worktree.map(PathBuf::from), archived, Some(mode))
        }
        Target::Project(project_id) => {
            if crate::bots::project_ids(store)?.contains(project_id) {
                return Err("That project belongs to a bot.".into());
            }
            (project_id.clone(), None, false, None)
        }
    };
    let project_path = store.project(&project_id)?.path.into();
    Ok(StoredRoute { project_id, project_path, worktree, archived, mode })
}

/// `name` as the desktop accepts it (`home` or `home.html`).
fn artboard_input<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| format!("Missing {key}."))
}

fn artboard_param(params: &Value, key: &str) -> Result<String> {
    let name = artboard_input(params, key)?;
    canvas::artboard_name(name)?;
    Ok(name.to_owned())
}

fn read_name(params: &Value) -> Result<String> {
    artboard_param(params, "name")
}

fn optional_artboard(params: &Value) -> Result<Option<String>> {
    match params.get("artboard").filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(_) => artboard_param(params, "artboard").map(Some),
    }
}

/// A finite coordinate within the artboard's bounds.
fn coord_param(params: &Value, key: &str) -> Result<f64> {
    params.get(key).and_then(Value::as_f64).filter(|n| n.is_finite() && (0.0..=MAX_COORD).contains(n)).ok_or_else(|| format!("Invalid {key}."))
}

/// A comment id the desktop wrote (`crypto.randomUUID()`) or the agent tools accept.
fn comment_id_param(params: &Value) -> Result<String> {
    let id = params.get("commentId").and_then(Value::as_str).ok_or("Missing commentId.")?;
    if (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(id.to_owned())
    } else {
        Err("Invalid commentId.".into())
    }
}

/// Tells the desktop's canvas to reload, as the agent tools do: `{projectId, sessionId}` for a
/// task (`{sessionId}` alone only if the task can no longer be found), `{projectId}` for a project.
async fn changed(ctx: &Ctx<'_>, target: &Target) {
    let project_id = match target {
        Target::Task(session_id) => {
            let store = ctx.state().store.clone();
            let session_id = session_id.clone();
            crate::blocking(move || {
                let store = store.lock().map_err(|e| e.to_string())?;
                Ok(store.launch_session_project(&session_id)?.map(|(project_id, _)| project_id))
            })
            .await
            .ok()
            .flatten()
        }
        Target::Project(_) => None,
    };
    let _ = ctx.app.emit(
        "design-changed",
        changed_payload(target, project_id.as_deref()),
    );
}

/// The `design-changed` payload; `task_project` is the task's project when it was found.
/// Connect only adds or resolves comments, so every event names `kind: "comments"` (the
/// Studio skips board-card reloads for it) and, like agent events, carries no `origin`.
fn changed_payload(target: &Target, task_project: Option<&str>) -> Value {
    let kind = canvas::ChangeKind::Comments.as_str();
    match (target, task_project) {
        (Target::Task(session_id), Some(project_id)) => {
            json!({"projectId": project_id, "sessionId": session_id, "kind": kind})
        }
        (Target::Task(session_id), None) => json!({"sessionId": session_id, "kind": kind}),
        (Target::Project(project_id), _) => json!({"projectId": project_id, "kind": kind}),
    }
}

/// The open comments per artboard.
fn open_counts(comments: &[Comment]) -> Value {
    let mut counts = serde_json::Map::new();
    for comment in comments.iter().filter(|c| c.status == Status::Open) {
        let count = counts.get(&comment.artboard).and_then(Value::as_u64).unwrap_or(0) + 1;
        counts.insert(comment.artboard.clone(), json!(count));
    }
    Value::Object(counts)
}

// ---- design.list ----

#[derive(Debug)]
struct List {
    target: Target,
}

impl Run for List {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let state = ctx.state().store.clone();
            let full = device_has_full(&ctx);
            let device = ctx.from.to_owned();
            crate::blocking(move || {
                budgeted_reply(full, &device, || stored_target(&state, &self.target), list_payload)
            }).await
        })
    }
}

/// The `design.list` reply for `root`: up to 100 artboards, open comment counts and, past
/// 100 boards, `truncated` with the fixed overflow warning.
fn list_payload(root: &Path) -> Result<Value> {
    let (artboards, truncated, comments) = canvas::list_with_overflow_and_comments(root)?;
    let open = open_counts(&comments);
    let artboards: Vec<Value> = artboards
        .into_iter()
        .map(|b| {
            let mut board = json!({"name": b.name, "size": b.size, "modified": b.modified});
            if let Some(edited_at) = b.edited_at {
                board["editedAt"] = json!(edited_at);
            }
            if let Some(error) = b.error {
                board["error"] = json!(error);
            }
            board
        })
        .collect();
    let mut listed = json!({"artboards": artboards, "open": open, "preview": preview::AVAILABLE});
    if truncated {
        listed["truncated"] = json!(true);
        listed["warning"] = json!(canvas::ARTBOARDS_OVERFLOW);
    }
    Ok(listed)
}

fn parse_list(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(List { target: target_param(params)? }))
}

// ---- design.read ----

/// What a later `design.read` page says when the board changed after the first page.
const READ_CHANGED: &str =
    "Artboard changed during download. Reload it to read the latest version.";
/// Longest `revision` a caller may echo back.
const MAX_READ_REVISION: usize = 128;

#[derive(Debug)]
struct Read {
    target: Target,
    name: String,
    offset: usize,
    /// The `revision` of the first page; a later page from another revision is refused.
    revision: Option<String>,
}

impl Run for Read {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let state = ctx.state().store.clone();
            let Read { target, name, offset, revision: expected } = *self;
            let full = device_has_full(&ctx);
            let device = ctx.from.to_owned();
            crate::blocking(move || {
                budgeted_reply(full, &device, || stored_target(&state, &target), |root| {
                    let snapshot = canvas::read_paged_snapshot(root, &name)?;
                    read_page(&snapshot, offset, expected.as_deref())
                })
            })
            .await
        })
    }
}

/// A key for one checkout's exact board text, so pages from different writes never join.
fn read_revision(snapshot: &canvas::ArtboardSnapshot) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for part in [
        snapshot.checkout_id.as_deref().unwrap_or_default(),
        &snapshot.name,
        &snapshot.html,
    ] {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// One page of `snapshot`, carrying its `revision`; refused when `expected` names another.
fn read_page(
    snapshot: &canvas::ArtboardSnapshot,
    offset: usize,
    expected: Option<&str>,
) -> Result<Value> {
    let revision = read_revision(snapshot);
    if expected.is_some_and(|expected| expected != revision) {
        return Err(READ_CHANGED.into());
    }
    let mut page = text_page(&snapshot.html, offset, READ_CHUNK)?;
    page["revision"] = json!(revision);
    Ok(page)
}

fn parse_read(params: &Value) -> Result<Box<dyn Run>> {
    let revision = match params.get("revision").filter(|value| !value.is_null()) {
        None => None,
        Some(value) => Some(
            value
                .as_str()
                .filter(|revision| !revision.is_empty() && revision.len() <= MAX_READ_REVISION)
                .ok_or("Invalid read revision.")?
                .to_owned(),
        ),
    };
    Ok(Box::new(Read {
        target: target_param(params)?,
        name: read_name(params)?,
        offset: offset_param(params)?,
        revision,
    }))
}

// ---- design.preview ----

#[derive(Debug)]
struct Preview {
    target: Target,
    name: String,
    offset: usize,
    key: Option<String>,
    options: preview::Options,
}

impl Run for Preview {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let state = ctx.state().store.clone();
            let (target, name, offset, key, options) =
                (self.target, self.name, self.offset, self.key, self.options);
            let full = device_has_full(&ctx);
            let device = ctx.from.to_owned();
            crate::blocking(move || {
                let request = preview::Page { target: &target, name: &name, offset };
                let admission = preview::admit_read(request, key.as_deref(), &device)?;
                stored_target(&state, &target)?.reply(full, |root| {
                    let image = preview::render_admitted(
                        root, &name, key.as_deref(), options, &device, admission,
                    )?;
                    let page = preview_page(&image, offset)?;
                    // Hold the render in the shared cache until this device's last page.
                    let next_offset = (page["done"] == false)
                        .then_some(offset + super::files::DATA_CHUNK);
                    preview::track_download(request, &device, &image.key, next_offset)?;
                    Ok(page)
                })
            })
            .await
        })
    }
}

fn preview_page(image: &preview::Image, offset: usize) -> Result<Value> {
    let mut page = data_page("image/png", &image.data, offset)?;
    page["scale"] = json!(preview::SCALE);
    page["key"] = json!(image.key);
    if offset == 0 {
        page["checkoutId"] = json!(image.checkout_id);
        page["modified"] = json!(image.modified);
        page["renderRevision"] = json!(image.render_revision);
        // The rendered pixel size, so the phone can reserve the aspect ratio before the image loads.
        if let Some((width, height)) = png_size(&image.data) {
            page["width"] = json!(width);
            page["height"] = json!(height);
        }
        // What a tap lands on, in the same CSS pixels as `width` and `height`.
        if !image.elements.is_empty() {
            page["elements"] = json!([]);
            page["elementsTruncated"] = json!(true);
            // Connect's plain JSON budget leaves room for the RPC envelope, sealing and
            // outer base64. Count the PNG chunk and escaped UTF-8 metadata together.
            let mut remaining = super::PAGE_BUDGET.saturating_sub(page.to_string().len());
            let mut elements = Vec::new();
            for element in image.elements.iter() {
                let element = json!(element);
                let bytes = element.to_string().len() + usize::from(!elements.is_empty());
                if bytes > remaining {
                    break;
                }
                remaining -= bytes;
                elements.push(element);
            }
            if elements.len() == image.elements.len() {
                page.as_object_mut().unwrap().remove("elementsTruncated");
            }
            page["elements"] = Value::Array(elements);
        }
    }
    Ok(page)
}

/// Width and height from a base64 PNG's IHDR chunk, or `None` when it is not a PNG.
fn png_size(data: &str) -> Option<(u32, u32)> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    // 24 header bytes are the first 32 base64 characters.
    let head = STANDARD.decode(data.get(..32)?).ok()?;
    if head.get(..8)? != b"\x89PNG\r\n\x1a\n" || head.get(12..16)? != b"IHDR" {
        return None;
    }
    let read = |at: usize| Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?));
    let (width, height) = (read(16)?, read(20)?);
    (width > 0 && height > 0).then_some((width, height))
}

fn parse_preview(params: &Value) -> Result<Box<dyn Run>> {
    let key = params
        .get("key")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or("Invalid preview key.")
        })
        .transpose()?;
    Ok(Box::new(Preview {
        target: target_param(params)?,
        name: read_name(params)?,
        offset: offset_param(params)?,
        key,
        options: serde::Deserialize::deserialize(params)
            .map_err(|error| format!("Invalid preview settings: {error}"))?,
    }))
}

// ---- design.comments ----

const COMMENTS_CHANGED: &str = "Comments changed during download. Refresh comments.";

/// Mixes the checkout token into a JavaScript-safe revision. The same operation recovers
/// the file revision for writes, whose `expectedCheckout` is validated independently.
fn checkout_comments_revision(checkout: &str, modified: u64) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(checkout.as_bytes());
    let mask = u64::from_le_bytes(digest[..8].try_into().unwrap()) & ((1 << 53) - 1);
    modified ^ mask
}

#[derive(Debug)]
struct Comments {
    target: Target,
    artboard: Option<String>,
    page: Listing,
}

impl Run for Comments {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let state = ctx.state().store.clone();
            let Comments { target, artboard, page } = *self;
            let full = device_has_full(&ctx);
            let device = ctx.from.to_owned();
            crate::blocking(move || {
                budgeted_reply(full, &device, || stored_target(&state, &target),
                    |root| comments_on(root, artboard.as_deref(), &page))
            })
            .await
        })
    }
}

/// The listed comments on `artboard` (or all) in `root`. When `.html` is omitted, the board
/// resolves to its stored spelling (`Home` lists the pins on `home.html`), as `design.read`
/// opens it; when `.html` is explicit, the stored spelling must match exactly. A damaged
/// `comments.json` lists what survives (or nothing) with the desktop's fixed `warning`, rather
/// than failing.
fn comments_on(root: &Path, artboard: Option<&str>, page: &Listing) -> Result<Value> {
    canvas::with_checkout_read_lock(root, || {
        let checkout = canvas::checkout_token(root)?;
        let mut snapshot = canvas::comments_snapshot_unlocked(root)?;
        let modified = checkout_comments_revision(&checkout, snapshot.modified);
        page.check_revision(modified)?;
        let artboard = artboard
            .map(|name| {
                canvas::resolve_board_name_matching_in(root, name, name.trim().ends_with(".html"))
            })
            .transpose()?;
        canvas::recheck_live_checkout(root, &checkout)?;
        let (corrupt, warning) = (snapshot.corrupt, snapshot.warning.take());
        let mut reply = listed(snapshot.into_indexed_comments(), artboard.as_deref(), page)?;
        reply["checkout"] = json!(checkout);
        reply["commentsModified"] = json!(modified);
        reply["corrupt"] = json!(corrupt);
        if let Some(warning) = warning {
            reply["warning"] = json!(warning);
        }
        Ok(reply)
    })
}

fn parse_comments(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Comments {
        target: target_param(params)?, artboard: optional_artboard(params)?,
        page: Listing::parse(params)?,
    }))
}

pub(crate) const METHODS: &[Method] = &[
    Method { name: "design.list", access: Access::View, read_only: true, parse: parse_list },
    Method { name: "design.read", access: Access::View, read_only: true, parse: parse_read },
    Method { name: "design.preview", access: Access::View, read_only: true, parse: parse_preview },
    Method { name: "design.comments", access: Access::View, read_only: true, parse: parse_comments },
    Method { name: "design.comment", access: Access::Control, read_only: false, parse: parse_comment },
    Method { name: "design.resolve", access: Access::Control, read_only: false, parse: parse_resolve },
    Method { name: "design.reply", access: Access::Control, read_only: false, parse: reply::parse_reply },
];

pub(super) use authorize::authorize_design_discard;

mod authorize;
mod budgets;
mod device_budget;
mod listing;
mod preview;
mod reply;
mod writes;

#[cfg(test)]
mod tests;
