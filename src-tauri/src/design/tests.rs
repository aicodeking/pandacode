use super::*;
use crate::AppState;
use crate::checkout::{
    checkout_identity_and_token, checkout_key, checkout_token, in_checkout, open_checkout_dir,
    open_checkout_dir_if_present, register_test_worktree, validate_checkout_path,
    with_checkout_lock, with_checkout_read_lock, with_checkout_removal_lock,
    with_checkout_write_lock, with_expected_checkout_lock, with_two_checkout_locks,
    CHECKOUT_CHANGED, CHECKOUT_LOCKS, CheckoutKey, FileKey, StoredCheckout,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;
use super::artboards::{
    list, list_unlocked, list_with_overflow, preview_snapshot, read, read_snapshot,
    read_snapshot_matching, read_unlocked, resolve_board_name, resolve_board_name_in, write,
    write_ui, write_ui_checked, write_ui_checked_unlocked, ARTBOARDS_OVERFLOW,
};
use super::canvas::{
    canonical_board_name, canvas_read, canvas_save, canvas_save_checked, canvas_save_delta,
    canvas_save_delta_unlocked, check_canvas, delete, delete_unlocked, delete_with_writer,
    encode_canvas, parse_canvas, valid_group, BoardPlacement, BoardTheme, CANVAS_BACKUP,
    CanvasState, CanvasTransactionPlan, MAX_CANVAS_BACKUP, PlacementUpdates,
};
use super::checkout_recovery::{
    pinned_recovery_lock, register_checkout_recovery, with_recovered_design,
};
use super::comments::{
    add_comment_unlocked, canvas_revision, check, check_comments, comment_too_long,
    comments_revision, comments_snapshot, mutate_comment, mutate_comment_unlocked,
    normalize_comment_text, normalized_comment, resolve, save_comments, save_comments_checked,
    snapshot_revision, update_comments_checked_unlocked, update_comments_unlocked, Bbox,
    COMMENTS_BACKUP, COMMENTS_CORRUPT_REFUSAL, COMMENTS_OVERSIZED, COMMENTS_SKIPPED_REFUSAL,
    COMMENT_EXISTS, COMMENT_HIDDEN, Comment, CommentMutation, CommentOrigin, CommentReply,
    CommentsSnapshot, ConnectAccess, DeletedComment, ReplyAuthor, Status,
};
use super::extract::{
    extract_system_from_repo, extract_token, remove_extracted_color_cycles, repo_source,
    ExtractionState,
};
use super::file_io::{checked_read_metadata, read_stable_bytes};
use super::fs::{
    design_dir, fingerprint_with_metadata, js_revision, sweep_leftovers_at, DesignDir,
    STALE_LEFTOVER_AGE, WriteError,
};
use super::ipc::{
    changed_payload, commit_extracted_system, design_audit_unlocked,
    save_comments_response_unlocked, should_emit_repack_changed, should_emit_system_changed,
    studio_changed_payload, system_extract, system_extract_checked,
    system_extract_checked_with_repair, system_extract_repair_unlocked, verify_expected_checkout,
    with_desktop_mutation_checkout, CanvasSaveArgs, ChangeKind,
};
use super::patch::patch_html;
use super::placement::{
    canvas_repack, next_row_slot, placed_height, BOARD_HEADER, CanvasRepackResult, Extent,
    MeasuredHeights, PLACEMENT_GAP, UNDECLARED_HEIGHT,
};
use super::rename::{rename, rename_unlocked, rename_with_writer, RENAME_CHANGED};
use super::screenshot_budget::{screenshot_gate, SCREENSHOTS_WITHHELD};
use super::session_policy::DesignTools;
use super::system::{
    check_tokens, compile_tokens, map, safe_css_value, save_design_text, system_modified,
    system_read, system_save, system_save_checked, system_save_checked_with_repair,
    system_save_with_writer, token_key, DEFAULT_RULES, DesignSystemPayload, DesignTokens,
    MAX_SYSTEM, MAX_SYSTEM_SNAPSHOT, RULES_DAMAGED_REFUSAL, RULES_HIDDEN, SYSTEM_FILES,
    SYSTEM_UNVERIFIED_CONFLICT, TOKENS_DAMAGED_REFUSAL, TokenColors,
};
use super::tools::{
    agent_change_kind, agent_changed_payload, blind_overwrite_error, blind_system_write_error,
    catalog, catalog_for, foreign_board_error, listed, read_only_catalog, run_agent_tool,
    screenshot_width_arg, should_emit_agent_changed, task_root_from, tool, tool_for_session,
    tool_unlocked, validate, with_agent_write_checkout, ARTBOARD_PROVENANCE_NOTE,
    COMMENTS_PROVENANCE_NOTE, HIDDEN_HTML_WARNING, ORIGIN_UNKNOWN, REPLIES_UNVERIFIED,
    SYSTEM_PROVENANCE_NOTE,
    SYSTEM_WRITE_NEEDS_CONTENT, UNCONFIRMED_PHONE_PIN_NOTE, UNCONFIRMED_PHONE_REOPEN_NOTE,
    UNKNOWN_COMMENT_STATUS,
};
use super::board_write::{
    oversized_previous_board, write_with_placement, PLACEMENTS_FULL,
    PLACEMENTS_FULL_SAVED_UNPLACED,
};
use super::transaction::TransactionTarget;
#[cfg(any(unix, windows))]
use crate::checkout::{git_path_allowed, with_any_mount};
#[cfg(unix)]
use crate::checkout::{HARD_LINKED, NOT_REGULAR};
#[cfg(unix)]
use super::artboards::preview_snapshot_in;
#[cfg(unix)]
use super::canvas::canvas_snapshot_from;
#[cfg(unix)]
use super::checkout_recovery::lock_design_write;
#[cfg(unix)]
use super::comments::comments_snapshot_from;
#[cfg(unix)]
use super::extract::{extract_system_from_repo_in, repo_source_in};
#[cfg(unix)]
use super::file_io::read_bounded;
#[cfg(unix)]
use super::fs::{
    design_dir_for_write, has_design_folder, rename_noreplace, sweep_stale_leftovers,
    ARTBOARD_PUBLICATION_CONFLICT, MAX_RAW_DESIGN_DIR_ENTRIES,
};
use super::recovery_locks::checkout_lock_key;
#[cfg(unix)]
use super::recovery_locks::{prune_removed_checkout_lock, sweep_recovery_locks, LOCK_SWEEP_AGE};
#[cfg(unix)]
use super::system::{read_system_file, system_revision};
#[cfg(windows)]
use super::file_io::read_file_bytes;
use std::fs;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        cleanup_shared_recovery_state(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Removes recovery locks and journals in the process-wide test recovery folder for real
/// directories still living under `root`, before `root` is deleted and the OS can recycle
/// their inodes into another parallel test's checkout.
fn cleanup_shared_recovery_state(root: &Path) {
    if super::transaction::TEST_RECOVERY_DIR.with_borrow(Option::is_some) {
        return;
    }
    let Ok(recovery_dir) = super::transaction::default_recovery_dir() else {
        return;
    };
    if !recovery_dir.is_dir() {
        return;
    }
    let mut keys = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        if let Some(key) = checkout_lock_key(&dir) {
            keys.push(key);
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name == ".git" || name == ".pandacode" {
                    continue;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    stack.push(entry.path());
                }
            }
        }
    }
    if keys.is_empty() {
        return;
    }
    for key in &keys {
        let _ = fs::remove_file(recovery_dir.join(format!("{key}.lock")));
        let _ = fs::remove_file(recovery_dir.join(format!("{key}.json")));
    }
    if let Ok(entries) = fs::read_dir(&recovery_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.ends_with(".json")
                && keys.iter().any(|key| {
                    name.strip_prefix(key.as_str())
                        .is_some_and(|rest| rest.starts_with('-'))
                })
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn checkout() -> Temp {
    // Design recovery rides on checkout locks only through the registered hook, as at startup.
    register_checkout_recovery();
    let dir = std::env::temp_dir().join(format!(
        "pandacode-design-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    let canonical = dir.canonicalize().unwrap();
    #[cfg(unix)]
    if super::transaction::TEST_RECOVERY_DIR.with_borrow(Option::is_none) {
        if let Some(key) = checkout_lock_key(&canonical) {
            let _ = prune_removed_checkout_lock(&key);
        }
    }
    Temp(canonical)
}

/// `tool` for a write or patch by an agent that has read the board: passes the board's
/// current revision as `expected_modified` when it exists.
fn tool_current(root: &Path, name: &str, args: &Value) -> Result<Value> {
    tool_current_for(root, name, args, None)
}

/// [`tool_current`] for the thread `session_id`.
fn tool_current_for(
    root: &Path,
    name: &str,
    args: &Value,
    session_id: Option<&str>,
) -> Result<Value> {
    let mut args = args.clone();
    let board = json!({"name": args["name"]});
    if let Ok(found) = tool(root, "pandacode_design_inspect", &board) {
        args["expected_modified"] = found["modified"].clone();
    }
    tool_for_session(root, name, &args, session_id)
}

#[test]
fn checked_delete_preserves_a_board_rewritten_since_confirmation() {
    let t = checkout();
    let old = write(&t.0, "home", "<p>Before</p>").unwrap();
    let live = write(&t.0, "home", "<p>After</p>").unwrap();
    let remove =
        |modified| with_checkout_lock(&t.0, || delete_unlocked(&t.0, "home.html", Some(modified)));
    assert_eq!(
        remove(old.modified).unwrap_err(),
        "Artboard changed since confirmation opened. Reload before deleting."
    );
    assert_eq!(read(&t.0, "home").unwrap(), "<p>After</p>");
    assert_eq!(remove(live.modified).unwrap(), "home.html");
    assert!(!t.0.join(DIR).join("home.html").exists());
}

#[test]
fn cleanup_shared_recovery_state_removes_lock_and_journal_before_inode_release() {
    let t = checkout();
    write(&t.0, "home", "<p>Home</p>").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.begin_transaction(&[("system.md", "Planned rules")])
        .unwrap();
    let lock = dir.recovery_lock_path().unwrap();
    let journal = dir.recovery_path().unwrap();
    drop(dir);
    assert!(lock.exists());
    assert!(journal.exists());
    cleanup_shared_recovery_state(&t.0);
    assert!(!lock.exists());
    assert!(!journal.exists());
}

/// Points the recovery folder at `path` (and, on Unix, the shared fallback base at `temp`)
/// on this thread until dropped, restoring whatever override was active before.
struct RecoveryOverride {
    previous_dir: Option<PathBuf>,
    #[cfg(unix)]
    previous_temp: Option<PathBuf>,
}
impl RecoveryOverride {
    fn new(path: &Path, temp: Option<&Path>) -> Self {
        use super::transaction::TEST_RECOVERY_DIR;
        let previous_dir = TEST_RECOVERY_DIR.with_borrow_mut(|dir| dir.replace(path.to_owned()));
        #[cfg(unix)]
        let previous_temp = {
            use super::transaction::TEST_RECOVERY_TEMP_BASE;
            TEST_RECOVERY_TEMP_BASE
                .with_borrow_mut(|dir| std::mem::replace(dir, temp.map(Path::to_owned)))
        };
        #[cfg(not(unix))]
        let _ = temp;
        Self {
            previous_dir,
            #[cfg(unix)]
            previous_temp,
        }
    }

    fn dir(path: &Path) -> Self {
        Self::new(path, None)
    }
}
impl Drop for RecoveryOverride {
    fn drop(&mut self) {
        use super::transaction::TEST_RECOVERY_DIR;
        TEST_RECOVERY_DIR.with_borrow_mut(|dir| *dir = self.previous_dir.take());
        #[cfg(unix)]
        {
            use super::transaction::TEST_RECOVERY_TEMP_BASE;
            TEST_RECOVERY_TEMP_BASE.with_borrow_mut(|dir| *dir = self.previous_temp.take());
        }
    }
}

fn git_fixture_path(path: &Path) -> &Path {
    #[cfg(windows)]
    {
        dunce::simplified(path)
    }
    #[cfg(not(windows))]
    {
        path
    }
}

fn wait_for_checkout_waiter(key: &CheckoutKey) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if CHECKOUT_LOCKS
            .lock()
            .unwrap()
            .get(key)
            .is_some_and(|lock| lock.strong_count() >= 2)
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "operation did not wait for the checkout lock"
        );
        std::thread::yield_now();
    }
}

fn replace_preserving_mtime(path: &Path, from: &str, to: &str) {
    let bytes = fs::read_to_string(path).unwrap();
    let replacement = bytes.replacen(from, to, 1);
    assert_ne!(replacement, bytes);
    assert_eq!(replacement.len(), bytes.len());
    let original = fs::metadata(path).unwrap().modified().unwrap();
    fs::write(path, replacement).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(original)
        .unwrap();
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), original);
}

fn comment(id: &str) -> Comment {
    Comment {
        id: id.into(),
        artboard: "home.html".into(),
        selector: "body > main > h1".into(),
        bbox: Bbox {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 40.0,
        },
        text: "Bigger title".into(),
        status: Status::Open,
        created_at: 1,
        note: None,
        note_trusted: None,
        replies: Vec::new(),
        // A Studio save records new comments as the desktop's.
        origin: Some(CommentOrigin::Desktop),
        connect_access: None,
        status_connect_access: None,
        replies_trusted: true,
    }
}

fn round9_delete_fixture() -> Temp {
    let t = checkout();
    write(&t.0, "hero.html", "<h1>Hero</h1>").unwrap();
    write(&t.0, "home.html", "").unwrap();
    let dir = design_dir(&t.0, false).unwrap().unwrap();
    dir.write_atomic("canvas.json", br#"{"boards":{"hero.html":{"x":1,"y":2}}}"#)
        .unwrap();
    let mut hero = comment("hero-comment");
    hero.artboard = "hero.html".into();
    save_comments(&t.0, &[hero, comment("other-comment")]).unwrap();
    t
}
fn round9_delete_bytes(t: &Temp) -> Vec<Vec<u8>> {
    ["hero.html", "canvas.json", "comments.json"]
        .iter()
        .map(|n| fs::read(t.0.join(DIR).join(n)).unwrap())
        .collect()
}
/// Bytes the harness sees: `tools/list` sends name, description and schema.
fn wire(tools: &[Value]) -> usize {
    tools.iter().map(|t| serde_json::to_string(&json!({"name":t["name"],"description":t["description"],"inputSchema":t["inputSchema"]})).unwrap().len() + 1).sum::<usize>() + 1
}
#[cfg(unix)]
fn design_root(state: &AppState, project_id: &str, session_id: Option<&str>) -> Result<PathBuf> {
    state.design_checkout(project_id, session_id)?.resolve()
}

/// Writes `home.html` owned by `thread-a`, then replaces `canvas.json` with `corrupt`.
fn owned_board_under_corrupt_canvas(root: &Path, corrupt: &[u8]) -> u64 {
    let saved = tool_for_session(
        root,
        "pandacode_design_write",
        &json!({"name":"home","html":"<p id=\"t\">Owner</p>"}),
        Some("thread-a"),
    )
    .unwrap();
    assert_eq!(
        canvas_read(root).unwrap().boards["home.html"]
            .session_id
            .as_deref(),
        Some("thread-a")
    );
    fs::write(root.join(DIR).join("canvas.json"), corrupt).unwrap();
    saved["saved"]["modified"].as_u64().unwrap()
}

fn canvas_revision_of_file(root: &Path) -> u64 {
    let dir = design_dir(root, false).unwrap();
    snapshot_revision(dir.as_ref(), "canvas.json", MAX_SYSTEM).unwrap()
}

// ---- Tolerant recovery, unified invisible filter and fixed warnings ----

/// A stored comment whose `field` holds `value`, as raw JSON (bypassing validation).
fn raw_comment(id: &str, artboard: &str, field: &str, value: &str) -> Value {
    let mut raw = serde_json::to_value(Comment {
        artboard: artboard.into(),
        ..comment(id)
    })
    .unwrap();
    raw[field] = json!(value);
    raw
}

/// Asserts a warning is a short fixed host message without `forbidden` text.
fn assert_clean_warning(warning: &str, forbidden: &[&str]) {
    assert!(warning.len() <= MAX_WARNING, "{warning}");
    assert!(!has_disallowed_invisible(warning, false), "{warning:?}");
    for text in forbidden {
        assert!(!warning.contains(text), "{warning} echoes {text}");
    }
}

fn pending_delete(dir: &DesignDir, updates: &[(&str, String)]) -> Result<()> {
    let revision = dir.stat_file("hero.html")?.unwrap().key.unwrap();
    dir.begin_delete_transaction("hero.html", revision, updates)?;
    Ok(())
}

type RecoveryPublicationHook = Box<dyn FnOnce(&str)>;

thread_local! {
    #[cfg(unix)]
    static BEFORE_ARTBOARD_PUBLICATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static AFTER_RECOVERY_CLASSIFICATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    static BEFORE_RECOVERY_PUBLICATION: std::cell::RefCell<Option<RecoveryPublicationHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(unix)]
pub(super) fn before_artboard_publication() {
    if let Some(edit) = BEFORE_ARTBOARD_PUBLICATION.with_borrow_mut(Option::take) {
        edit();
    }
}

thread_local! {
    static AFTER_TOOL_PUBLICATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs once, right after `pandacode_design_write` or `_patch` publishes its board.
pub(super) fn after_tool_publication() {
    if let Some(edit) = AFTER_TOOL_PUBLICATION.with_borrow_mut(Option::take) {
        edit();
    }
}

/// Arms [`after_tool_publication`] for the next agent write or patch on this thread.
#[cfg(unix)]
pub(super) fn set_after_tool_publication(edit: impl FnOnce() + 'static) {
    AFTER_TOOL_PUBLICATION.with_borrow_mut(|hook| *hook = Some(Box::new(edit)));
}

thread_local! {
    static AFTER_TOOL_EXISTENCE_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs once, right after `pandacode_design_write` checks whether its board already exists.
pub(super) fn after_tool_existence_check() {
    if let Some(edit) = AFTER_TOOL_EXISTENCE_CHECK.with_borrow_mut(Option::take) {
        edit();
    }
}

/// Arms [`after_tool_existence_check`] for the next agent write on this thread.
pub(super) fn set_after_tool_existence_check(edit: impl FnOnce() + 'static) {
    AFTER_TOOL_EXISTENCE_CHECK.with_borrow_mut(|hook| *hook = Some(Box::new(edit)));
}

pub(super) fn after_recovery_classification() {
    if let Some(edit) = AFTER_RECOVERY_CLASSIFICATION.with_borrow_mut(Option::take) {
        edit();
    }
}

pub(super) fn before_recovery_publication(displaced: &str) {
    if let Some(edit) = BEFORE_RECOVERY_PUBLICATION.with_borrow_mut(Option::take) {
        edit(displaced);
    }
}

// ---- Hidden text in tokens and rules, exact comment artboards, over-100 boards ----

/// A checkout with `files` boards (`b000.html` …) of which the first `placed` have a
/// canvas placement.
fn round_fix_boards(files: usize, placed: usize) -> Temp {
    let t = checkout();
    let design = t.0.join(DIR);
    fs::create_dir_all(&design).unwrap();
    let mut boards = serde_json::Map::new();
    for i in 0..files {
        let name = format!("b{i:03}.html");
        fs::write(design.join(&name), "<p/>").unwrap();
        if i < placed {
            boards.insert(name, json!({"x": i as f64 * 1400.0, "y": 0}));
        }
    }
    fs::write(
        design.join("canvas.json"),
        json!({ "boards": boards }).to_string(),
    )
    .unwrap();
    t
}

fn case_renamed_owned_artboard() -> Temp {
    let t = checkout();
    tool_for_session(
        &t.0,
        "pandacode_design_write",
        &json!({"name":"home", "html":"<p>Home</p>", "group":"Screens"}),
        Some("owner"),
    )
    .unwrap();
    let dir = t.0.join(DIR);
    // Use an intermediate name so the rename also changes the stored spelling on macOS.
    fs::rename(dir.join("home.html"), dir.join("temporary.html")).unwrap();
    fs::rename(dir.join("temporary.html"), dir.join("Home.html")).unwrap();
    t
}

fn assert_case_renamed_owner(root: &Path) {
    let canvas = canvas_read(root).unwrap();
    assert_eq!(canvas.boards.len(), 1);
    assert_eq!(
        canvas.boards["Home.html"].session_id.as_deref(),
        Some("owner")
    );
    assert_eq!(canvas.boards["Home.html"].width, Some(390.0));
    assert_eq!(canvas.boards["Home.html"].group.as_deref(), Some("Screens"));
}

type AtomicWriteHook = Box<dyn Fn(&str, bool) -> Result<()>>;
thread_local! {
    static ATOMIC_WRITE_HOOK: std::cell::RefCell<Option<AtomicWriteHook>> =
        const { std::cell::RefCell::new(None) };
}

thread_local! {
    static CRASH_AFTER_DESIGN_RENAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn after_live_design_rename(name: &str) {
    if name == "home.html" && CRASH_AFTER_DESIGN_RENAME.with(|active| active.replace(false)) {
        panic!("Simulated exit after the live artboard rename");
    }
}

pub(super) fn atomic_write_hook(name: &str, published: bool) -> Result<()> {
    ATOMIC_WRITE_HOOK.with_borrow(|hook| match hook {
        Some(hook) => hook(name, published),
        None => Ok(()),
    })
}

#[cfg(unix)]
fn with_atomic_write_hook<T>(hook: AtomicWriteHook, run: impl FnOnce() -> T) -> T {
    struct ResetHook;
    impl Drop for ResetHook {
        fn drop(&mut self) {
            ATOMIC_WRITE_HOOK.with_borrow_mut(|hook| *hook = None);
        }
    }
    ATOMIC_WRITE_HOOK.with_borrow_mut(|active| assert!(active.replace(hook).is_none()));
    let _reset = ResetHook;
    run()
}

thread_local! {
    static AFTER_ARTBOARD_REVISION_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

pub(super) fn after_artboard_revision_check() {
    if let Some(hook) = AFTER_ARTBOARD_REVISION_CHECK.with_borrow_mut(Option::take) {
        hook();
    }
}

fn placed_at(root: &Path, board: &str) -> (f64, f64) {
    let placement = &canvas_read(root).unwrap().boards[board];
    (placement.x, placement.y)
}

mod auto_placement;
mod bambooed;
mod canvas;
mod checkout_gate;
mod comments;
mod comment_restore;
mod design_doc;
mod discard_guard;
mod events;
mod ownership;
mod recovery;
mod rename;
mod shared_list;
mod system;
mod checkout_locking;
mod revisions_io;
mod studio_rounds;
mod names_and_tools;
mod board_routing;
mod board_restore;
mod delete_recovery;
mod hidden_text_sweeps;
mod recovery_worktrees;
