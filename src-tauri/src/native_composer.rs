//! The live composer's compact AppKit editor and its WebKit handoff.

use serde::{Deserialize, Serialize};
#[cfg(any(target_os = "macos", test))]
use std::cell::RefCell;

#[cfg(any(target_os = "macos", test))]
fn finish_pending_change<T>(
    pending: &RefCell<Option<T>>,
    invalidate: impl FnOnce(T),
    emit: impl FnOnce(),
) {
    if let Some(timer) = pending.take() {
        invalidate(timer);
        emit();
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[cfg(any(target_os = "macos", test))]
impl SyncRect {
    fn in_content_view(self, zoom: f64, height: f64, flipped: bool) -> Option<Self> {
        if !zoom.is_finite() || zoom <= 0.0 || self.width < 4.0 || self.height < 4.0 {
            return None;
        }
        let frame = Self {
            x: self.x * zoom,
            y: if flipped {
                self.y * zoom
            } else {
                height - (self.y + self.height) * zoom
            },
            width: self.width * zoom,
            height: self.height * zoom,
        };
        ([frame.x, frame.y, frame.width, frame.height]
            .into_iter()
            .all(f64::is_finite)
            && frame.width >= 4.0
            && frame.height >= 4.0)
            .then_some(frame)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncStyle {
    pub bg: [f64; 4],
    pub fg: [f64; 4],
    pub muted: [f64; 4],
    pub caret: [f64; 4],
    pub font_size: f64,
    pub line_height: f64,
    pub pad_top: f64,
    pub pad_right: f64,
    pub pad_bottom: f64,
    pub pad_left: f64,
    pub light: bool,
}

#[cfg(any(target_os = "macos", test))]
impl SyncStyle {
    fn same_colours(&self, other: &Self) -> bool {
        (self.bg, self.fg, self.muted, self.caret, self.light)
            == (other.bg, other.fg, other.muted, other.caret, other.light)
    }
}

/// The longest colour fade the page may ask for (it sends `FLAT_FADE_MS`, 200 ms).
#[cfg(any(target_os = "macos", test))]
const MAX_FADE_MS: f64 = 1_000.0;

/// The page's `fadeMs` in seconds: missing, negative or non-finite is no fade, and it is capped at `MAX_FADE_MS`.
#[cfg(any(target_os = "macos", test))]
fn fade_seconds(fade_ms: Option<f64>) -> f64 {
    fade_ms
        .filter(|ms| ms.is_finite())
        .map_or(0.0, |ms| ms.clamp(0.0, MAX_FADE_MS))
        / 1_000.0
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncState {
    pub active: bool,
    pub rect: Option<SyncRect>,
    pub zoom: Option<f64>,
    pub text: Option<String>,
    pub selection_start: Option<usize>,
    pub selection_end: Option<usize>,
    pub base_rev: Option<u64>,
    pub activation_id: Option<String>,
    #[serde(default)]
    pub force_text: bool,
    pub expected_rev: Option<u64>,
    pub submitted_text: Option<String>,
    #[serde(default)]
    pub reset_undo: bool,
    pub undo: Option<UndoDirection>,
    pub placeholder: Option<String>,
    pub accessibility_help: Option<String>,
    pub editable: Option<bool>,
    pub popup_open: Option<bool>,
    pub style: Option<SyncStyle>,
    /// How long new `style` colours fade in, in ms, so AppKit fades with the page's flat-look fade.
    pub fade_ms: Option<f64>,
    /// Tags a page merge; echoed back as `mergeId` once its text is applied.
    pub merge_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TabDirection {
    Forward,
    Backward,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UndoDirection {
    Undo,
    Redo,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncResult {
    pub rev: u64,
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict: Option<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot: Option<Change>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    composing: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HideResult {
    pub text: String,
    pub selection_start: usize,
    pub selection_end: usize,
    pub rev: u64,
    /// An identical replacement and a caret move can have the same text and selection.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub native_edit: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tab_forwarded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    #[serde(flatten)]
    snapshot: HideResult,
    composing: bool,
}

#[cfg(any(target_os = "macos", test))]
impl HideResult {
    fn strip_submitted_prefix(&mut self, submitted: &str) {
        if self.text.starts_with(submitted) {
            self.text.drain(..submitted.len());
            let units = submitted.encode_utf16().count();
            self.selection_start = self.selection_start.saturating_sub(units);
            self.selection_end = self.selection_end.saturating_sub(units);
        }
    }

    fn normalize_line_endings(&mut self) {
        if !self.text.contains('\r') {
            return;
        }
        // AppKit reports UTF-16 ranges. A CR removed from a CRLF pair shifts
        // each endpoint after it by one code unit, even after surrogate pairs.
        let mut units = self.text.encode_utf16().enumerate().peekable();
        let mut removed_start = 0;
        let mut removed_end = 0;
        while let Some((index, unit)) = units.next() {
            if unit == 13 && units.peek().is_some_and(|&(_, next)| next == 10) {
                removed_start += usize::from(index < self.selection_start);
                removed_end += usize::from(index < self.selection_end);
            }
        }
        self.selection_start -= removed_start;
        self.selection_end -= removed_end;
        self.text = self.text.replace("\r\n", "\n").replace('\r', "\n");
    }
}

#[cfg(any(target_os = "macos", test))]
fn should_apply_text(base_rev: Option<u64>, rev: u64, force_text: bool, composing: bool) -> bool {
    !composing && (force_text || base_rev == Some(rev))
}

/// The merge the editor text last accepted: a tagged text sync claims its ID, an untagged one
/// clears it, and anything not applied (refused, IME, geometry only) keeps the current one.
#[cfg(any(target_os = "macos", test))]
fn applied_merge_id(current: Option<u64>, applied: bool, state: &SyncState) -> Option<u64> {
    if applied && state.text.is_some() {
        state.merge_id
    } else {
        current
    }
}

#[cfg(any(target_os = "macos", test))]
fn reconcile_submitted_clear(
    state: &mut SyncState,
    rev: u64,
    composing: bool,
    snapshot: impl FnOnce() -> HideResult,
) -> bool {
    if !state.force_text
        || state.text.is_none()
        || composing
        || state.expected_rev.is_none_or(|expected| rev <= expected)
    {
        return false;
    }
    let mut current = snapshot();
    if let Some(submitted) = &state.submitted_text {
        current.strip_submitted_prefix(submitted);
    }
    state.text = Some(current.text);
    state.selection_start = Some(current.selection_start);
    state.selection_end = Some(current.selection_end);
    true
}

#[cfg(any(target_os = "macos", test))]
fn can_release_overlay(empty: bool, can_undo: bool, can_redo: bool) -> bool {
    empty && !can_undo && !can_redo
}

#[cfg(any(target_os = "macos", test))]
fn should_prepare_key_edit(
    was_marked: bool,
    is_marked: bool,
    active: bool,
    syncing: bool,
    prev_rev: u64,
    next_rev: u64,
) -> bool {
    !was_marked && !is_marked && active && !syncing && next_rev > prev_rev
}

#[cfg(any(target_os = "macos", test))]
fn line_metrics(leading: f64, natural: f64, pad_top: f64, pad_bottom: f64) -> (f64, f64, f64) {
    let extra = (leading - natural).max(0.0);
    let half_leading = extra / 2.0;
    (pad_top + half_leading, pad_bottom + half_leading, extra)
}

#[cfg(any(target_os = "macos", test))]
fn should_draw_placeholder(text_len: usize, marked: bool, placeholder_len: usize) -> bool {
    text_len == 0 && !marked && placeholder_len > 0
}

#[cfg(any(target_os = "macos", test))]
fn placeholder_needs_display(
    was_drawn: bool,
    text_len: usize,
    marked: bool,
    placeholder_len: usize,
) -> bool {
    was_drawn != should_draw_placeholder(text_len, marked, placeholder_len)
}

/// Where `paste_prompt` sends a paste.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum PasteRoute {
    PlainText,
    ClipboardImage,
    FilePaths(Vec<String>),
}

/// Whether clipboard text should paste instead of a clipboard image beside it. Excel, Numbers,
/// Pages and Word put a TIFF/PNG preview beside copied text, and the text is what the user
/// wants; but a browser's "Copy Image" adds just the image URL, so a lone `http(s)://` or
/// `data:image/` token loses to the image.
#[cfg(any(target_os = "macos", test))]
fn clipboard_text_beats_image(text: Option<&str>) -> bool {
    let trimmed = text.unwrap_or("").trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.get(..11).unwrap_or(trimmed).to_ascii_lowercase();
    let lone_url = !trimmed.chars().any(char::is_whitespace)
        && ["http://", "https://", "data:image/"].iter().any(|p| lower.starts_with(p));
    !lone_url
}

/// Routes a paste. Copying any file in Finder puts file URLs and a TIFF icon (and the filename
/// as text) on the pasteboard, so a copy holding any raster image attaches every copied file
/// (documents too) and never the icon; a copy with no raster image pastes as text.
#[cfg(any(target_os = "macos", test))]
fn paste_route(
    has_image: bool,
    has_file_url: bool,
    file_url_paths: &[std::path::PathBuf],
    text: Option<&str>,
) -> PasteRoute {
    if has_file_url {
        if file_url_paths.iter().any(|path| crate::prompt_attachments::is_clipboard_image_path(path)) {
            PasteRoute::FilePaths(file_url_paths.iter().map(|path| path.to_string_lossy().into_owned()).collect())
        } else {
            PasteRoute::PlainText
        }
    } else if has_image && !clipboard_text_beats_image(text) {
        PasteRoute::ClipboardImage
    } else {
        PasteRoute::PlainText
    }
}

#[tauri::command]
pub(crate) async fn native_composer_sync(
    window: tauri::WebviewWindow,
    state: SyncState,
) -> Result<SyncResult, String> {
    #[cfg(target_os = "macos")]
    {
        if window.label() != "main" {
            return Ok(SyncResult::default());
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        let owner = window.clone();
        window
            .with_webview(move |platform| macos::sync(platform, owner, state, send))
            .map_err(|error| error.to_string())?;
        receive.await.map_err(|error| error.to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, state);
        Ok(SyncResult::default())
    }
}

#[tauri::command]
pub(crate) async fn native_composer_hide(
    window: tauri::WebviewWindow,
    release: Option<bool>,
    activation_id: Option<String>,
    forward_tab: Option<TabDirection>,
) -> Result<HideResult, String> {
    #[cfg(target_os = "macos")]
    {
        if window.label() != "main" {
            return Ok(HideResult::default());
        }
        let (send, receive) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |platform| {
                let _ = send.send(macos::hide(
                    platform.ns_window() as usize,
                    release.unwrap_or(false),
                    activation_id,
                    forward_tab,
                ));
            })
            .map_err(|error| error.to_string())?;
        receive.await.map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, release, activation_id, forward_tab);
        Ok(HideResult::default())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{destroy, keep_below, reclaim_idle, window_blurred};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool, NSObjectProtocol},
        sel, DefinedClass, MainThreadMarker, MainThreadOnly, Message,
    };
    use objc2_app_kit::{
        NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
        NSAppearanceNameDarkAqua, NSColor, NSEvent, NSEventMask, NSEventModifierFlags, NSFont,
        NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName,
        NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString,
        NSPasteboardTypeTIFF, NSTextInputClient, NSTextView, NSView, NSViewLayerContentsRedrawPolicy,
        NSWindowOrderingMode,
    };
    use objc2_foundation::{
        ns_string, NSArray, NSDictionary, NSMutableAttributedString, NSPoint, NSRange, NSRect,
        NSRunLoop, NSRunLoopCommonModes, NSSize, NSString, NSTimer,
    };
    use objc2_web_kit::WKWebView;
    use std::{
        cell::{Cell, RefCell},
        collections::{HashMap, VecDeque},
        ptr::NonNull,
        rc::Rc,
        time::{Duration, Instant},
    };
    use tauri::{webview::PlatformWebview, Emitter, EventTarget, WebviewWindow};

    // Give AppKit time to present the edit before waking the webview.
    const CHANGE_COALESCE_SECS: f64 = 0.045;

    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Action {
        action: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        steer: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        paths: Option<Vec<String>>,
        rev: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        merge_id: Option<u64>,
    }

    impl Action {
        fn submit(steer: bool, flush: impl FnOnce(), snapshot: impl FnOnce() -> HideResult) -> Self {
            flush();
            let snapshot = snapshot();
            Self {
                action: "submit",
                text: Some(snapshot.text),
                key: None,
                steer: Some(steer),
                paths: None,
                rev: snapshot.rev,
                merge_id: snapshot.merge_id,
            }
        }
    }

    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Blur {
        #[serde(flatten)]
        snapshot: HideResult,
        reason: &'static str,
        /// The explicit takeover this editor last made, so the page can drop a stale blur.
        #[serde(skip_serializing_if = "Option::is_none")]
        activation_id: Option<String>,
    }

    #[test]
    fn native_composer_blur_echoes_only_a_known_activation() {
        let blur = |activation_id: Option<&str>| Blur {
            snapshot: HideResult {
                text: "hello world".into(),
                selection_start: 11,
                selection_end: 11,
                rev: 5,
                native_edit: false,
                tab_forwarded: false,
                merge_id: None,
            },
            reason: "resign",
            activation_id: activation_id.map(String::from),
        };
        let base = serde_json::json!({
            "text": "hello world", "selectionStart": 11, "selectionEnd": 11, "rev": 5, "reason": "resign"
        });
        assert_eq!(serde_json::to_value(blur(None)).unwrap(), base);
        let mut tagged = base;
        tagged["activationId"] = "activation-2".into();
        assert_eq!(serde_json::to_value(blur(Some("activation-2"))).unwrap(), tagged);
    }

    #[test]
    fn native_composer_action_omits_absent_text_and_key() {
        let action = Action {
            action: "new-task",
            text: None,
            key: None,
            steer: None,
            paths: None,
            rev: 1,
            merge_id: None,
        };
        assert_eq!(
            serde_json::to_value(action).unwrap(),
            serde_json::json!({"action": "new-task", "rev": 1})
        );
    }

    // Coalescing can skip revisions. Keep the origin of the current revision
    // through every snapshot, including a final hide or a refused page write.
    struct EditorRevision {
        value: Cell<u64>,
        native_edit: Cell<bool>,
    }

    impl EditorRevision {
        fn new(rev: u64) -> Self {
            Self { value: Cell::new(rev), native_edit: Cell::new(false) }
        }

        fn get(&self) -> u64 {
            self.value.get()
        }

        fn advance(&self, native_edit: bool) {
            self.value.set(self.get() + 1);
            self.native_edit.set(native_edit);
        }

        fn snapshot(&self, text: String, length: usize, range: NSRange, merge_id: Option<u64>) -> HideResult {
            let mut snapshot = HideResult {
                text,
                selection_start: range.location.min(length),
                selection_end: range.location.saturating_add(range.length).min(length),
                rev: self.get(),
                native_edit: self.native_edit.get(),
                tab_forwarded: false,
                merge_id,
            };
            snapshot.normalize_line_endings();
            snapshot
        }

        fn navigate<T>(
            &self,
            previous: NSRange,
            current: NSRange,
            pending: &RefCell<Option<T>>,
            invalidate: impl FnOnce(T),
            mut emit: impl FnMut(NSRange),
        ) {
            if previous == current {
                return;
            }
            // AppKit already moved the selection. Only the new revision owns that range.
            finish_pending_change(pending, invalidate, || emit(previous));
            self.advance(false);
            emit(current);
        }

        fn synced(&self, applied: bool, state: &SyncState) {
            // Reactivation and same-text page writes can reuse the revision.
            let selection = state.selection_start.is_some() && state.selection_end.is_some();
            if state.activation_id.is_some() || (applied && (state.text.is_some() || selection)) {
                self.native_edit.set(false);
            }
        }
    }

    #[test]
    fn identical_replacement_and_navigation_have_distinct_snapshots() {
        let change = |rev: &EditorRevision| Change {
            snapshot: HideResult {
                text: "abcd".into(),
                selection_start: 2,
                selection_end: 2,
                rev: rev.get(),
                native_edit: rev.native_edit.get(),
                ..HideResult::default()
            },
            composing: false,
        };
        let mut expected = serde_json::json!({
            "text": "abcd", "selectionStart": 2, "selectionEnd": 2, "rev": 2, "composing": false
        });
        let caret = EditorRevision::new(1);
        caret.advance(false);
        assert_eq!(serde_json::to_value(change(&caret)).unwrap(), expected);

        let edit = EditorRevision::new(1);
        edit.advance(true);
        expected["nativeEdit"] = true.into();
        assert_eq!(serde_json::to_value(change(&edit)).unwrap(), expected);
        assert_eq!(serde_json::to_value(change(&edit).snapshot).unwrap()["nativeEdit"], true);
    }

    #[test]
    fn coalesced_edit_origin_expires_on_navigation_page_write_or_reactivation() {
        let state = |value| serde_json::from_value::<SyncState>(value).unwrap();
        let geometry = state(serde_json::json!({"active": true}));
        let page = state(serde_json::json!({"active": true, "text": "abcd"}));
        let selection = state(serde_json::json!({"active": true, "selectionStart": 2, "selectionEnd": 2}));
        let activation = state(serde_json::json!({"active": true, "activationId": "new"}));
        let rev = EditorRevision::new(5);
        assert!(!rev.native_edit.get());
        rev.advance(true);
        rev.advance(true);
        rev.synced(true, &geometry);
        rev.synced(false, &page);
        assert_eq!(rev.get(), 7);
        assert!(rev.native_edit.get());
        rev.advance(false);
        assert!(!rev.native_edit.get());
        for (applied, sync) in [(true, &page), (true, &selection), (false, &activation)] {
            rev.advance(true);
            let before = rev.get();
            rev.synced(applied, sync);
            assert_eq!(rev.get(), before);
            assert!(!rev.native_edit.get());
        }
    }

    #[cfg(test)]
    fn navigation_changes(pending: bool, current: NSRange) -> Vec<serde_json::Value> {
        let rev = EditorRevision::new(1);
        rev.advance(true);
        let timer = RefCell::new(pending.then_some(()));
        let invalidated = Cell::new(false);
        let mut events = Vec::new();
        rev.navigate(
            NSRange::new(2, 0),
            current,
            &timer,
            |()| invalidated.set(true),
            |range| {
                assert_eq!(invalidated.get(), pending);
                events.push(serde_json::to_value(Change {
                    snapshot: rev.snapshot("abcd".into(), 4, range, Some(9)),
                    composing: false,
                }).unwrap());
            },
        );
        assert_eq!(timer.borrow().is_some(), pending && events.is_empty());
        events
    }

    #[test]
    fn left_flushes_identical_replacement_at_its_original_caret() {
        assert_eq!(navigation_changes(true, NSRange::new(1, 0)), vec![
            serde_json::json!({"text":"abcd","selectionStart":2,"selectionEnd":2,
                "rev":2,"nativeEdit":true,"mergeId":9,"composing":false}),
            serde_json::json!({"text":"abcd","selectionStart":1,"selectionEnd":1,
                "rev":3,"mergeId":9,"composing":false}),
        ]);
    }

    #[test]
    fn navigation_after_timer_fired_only_emits_the_new_selection() {
        assert_eq!(navigation_changes(false, NSRange::new(1, 1)), vec![
            serde_json::json!({"text":"abcd","selectionStart":1,"selectionEnd":2,
                "rev":3,"mergeId":9,"composing":false}),
        ]);
    }

    #[test]
    fn unchanged_selection_leaves_edit_batched() {
        assert!(navigation_changes(true, NSRange::new(2, 0)).is_empty());
    }

    struct EditorState {
        owner: WebviewWindow,
        webview: Retained<WKWebView>,
        rev: EditorRevision,
        active: Cell<bool>,
        syncing: Cell<bool>,
        composing: Cell<bool>,
        change_timer: RefCell<Option<Retained<NSTimer>>>,
        tab_events: RefCell<VecDeque<(TabDirection, Retained<NSEvent>)>>,
        popup_open: Cell<bool>,
        placeholder: RefCell<Retained<NSString>>,
        placeholder_attributes: RefCell<Option<Retained<NSDictionary<NSString, AnyObject>>>>,
        placeholder_drawn: Cell<bool>,
        caret_height: Cell<Option<f64>>,
        padding: Cell<Padding>,
        merge_id: Cell<Option<u64>>,
        activation_id: RefCell<Option<String>>,
    }

    #[derive(Clone, Copy, Default)]
    struct Padding {
        right: f64,
        bottom: f64,
    }

    define_class!(
        // SAFETY: AppKit owns this view on the main thread. Overrides use the NSTextView ABI.
        #[unsafe(super(NSTextView))]
        #[name = "PandaCodeLiveTextView"]
        #[ivars = EditorState]
        struct Editor;

        impl Editor {
            #[unsafe(method(drawRect:))]
            fn draw_rect(&self, dirty: NSRect) {
                // SAFETY: This is the superclass drawing method for AppKit's current context.
                unsafe { msg_send![super(self), drawRect: dirty] }
                let text_len = self.string().length();
                let text = self.ivars().placeholder.borrow();
                if !should_draw_placeholder(
                    text_len,
                    text_len == 0 && self.hasMarkedText(),
                    text.length(),
                ) {
                    self.ivars().placeholder_drawn.set(false);
                    return;
                }
                let attributes = self.ivars().placeholder_attributes.borrow();
                self.ivars().placeholder_drawn.set(attributes.is_some());
                let Some(attributes) = &*attributes else { return };
                let origin = self.textContainerOrigin();
                let size = self.bounds().size;
                let padding = self.ivars().padding.get();
                let rect = NSRect::new(origin, NSSize::new(
                    (size.width - origin.x - padding.right).max(0.0),
                    (size.height - origin.y - padding.bottom).max(0.0),
                ));
                // SAFETY: The dictionary contains AppKit drawing attributes of the correct types.
                unsafe {
                    let _: () = msg_send![&**text, drawInRect: rect, withAttributes: &**attributes];
                }
            }

            #[unsafe(method(drawInsertionPointInRect:color:turnedOn:))]
            fn draw_insertion_point(&self, mut rect: NSRect, color: &NSColor, on: bool) {
                // AppKit passes a half-pixel-aligned rect that can cover two columns.
                // Keep its blink and erase paths and exclude interline spacing.
                rect.origin.x = (rect.origin.x + (rect.size.width - 1.0) / 2.0).round();
                rect.size.width = 1.0;
                if let Some(height) = self.ivars().caret_height.get() {
                    rect.size.height = rect.size.height.min(height);
                }
                // SAFETY: AppKit calls this override with the editor's drawing context.
                unsafe { msg_send![super(self), drawInsertionPointInRect: rect, color: color, turnedOn: on] }
            }

            #[unsafe(method(didChangeText))]
            fn did_change_text(&self) {
                // SAFETY: Preserve AppKit's edit notifications and undo bookkeeping.
                unsafe { msg_send![super(self), didChangeText] }
                let state = self.ivars();
                if !state.syncing.get() && state.active.get() {
                    state.rev.advance(true);
                    let composing = self.hasMarkedText();
                    let changed = state.composing.replace(composing) != composing;
                    if composing || changed {
                        self.cancel_pending_change();
                        self.emit_change();
                    } else {
                        self.schedule_change();
                    }
                    self.setNeedsDisplay(true);
                } else {
                    self.invalidate_placeholder_if_changed();
                }
            }

            #[unsafe(method(pandaFlushChange:))]
            fn flush_change_timer(&self, _timer: &NSTimer) {
                self.flush_pending_change();
            }

            #[unsafe(method(unmarkText))]
            fn unmark_text(&self) {
                let was_marked = self.hasMarkedText();
                let previous_rev = self.ivars().rev.get();
                // SAFETY: NSTextView adopts NSTextInputClient and owns its marked range.
                unsafe { msg_send![super(self), unmarkText] }
                if was_marked {
                    self.invalidate_placeholder_if_changed();
                    if self.ivars().rev.get() == previous_rev {
                        self.change_now();
                    }
                }
            }

            #[unsafe(method(mouseDown:))]
            fn mouse_down(&self, event: &NSEvent) {
                let selection = self.selectedRange();
                let rev = self.ivars().rev.get();
                // SAFETY: AppKit handles click, drag, and multiple-click selection.
                unsafe { msg_send![super(self), mouseDown: event] }
                self.selection_changed(selection, rev);
            }

            #[unsafe(method(performKeyEquivalent:))]
            fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
                if !self.ivars().active.get() || !self.is_first_responder() || self.hasMarkedText() {
                    // SAFETY: AppKit retains ownership of key equivalents during IME composition.
                    return unsafe { msg_send![super(self), performKeyEquivalent: event] };
                }
                let key_code = event.keyCode();
                let flags = modifiers(event);
                if let ComposerKey::Submit(true) = composer_key_action(key_code, flags, false) {
                    self.submit(true);
                    return Bool::YES;
                }
                let selection = self.selectedRange();
                let rev = self.ivars().rev.get();
                // SAFETY: The superclass handles system equivalents before we ask WebKit.
                let handled = self.command(event) || unsafe { msg_send![super(self), performKeyEquivalent: event] };
                self.selection_changed(selection, rev);
                handled || (should_forward_key_equivalent_to_webview(key_code, flags)
                    && self.ivars().webview.performKeyEquivalent(event))
            }

            #[unsafe(method(keyDown:))]
            fn key_down(&self, event: &NSEvent) {
                let selection = self.selectedRange();
                let state = self.ivars();
                let rev = state.rev.get();
                let was_marked = self.hasMarkedText();
                if was_marked {
                    // SAFETY: All keys, including Return and Escape, belong to the active input method.
                    unsafe { let _: () = msg_send![super(self), keyDown: event]; }
                } else if !self.command(event) {
                    match composer_key_action(event.keyCode(), modifiers(event), state.popup_open.get()) {
                        ComposerKey::Action(action, key) => {
                            if let Some(direction) = tab_direction(event.keyCode(), modifiers(event)) {
                                state.tab_events.borrow_mut().push_back((direction, event.retain()));
                            }
                            self.action(action, key);
                        }
                        ComposerKey::Submit(steer) => self.submit(steer),
                        ComposerKey::Newline => {
                            if self.isEditable() {
                                // SAFETY: NSTextView implements the standard newline edit action.
                                unsafe { let _: () = msg_send![self, insertNewline: None::<&AnyObject>]; }
                            }
                        }
                        ComposerKey::Webview => {
                            // Key equivalents handled by native menus never reach keyDown.
                            state.webview.keyDown(event);
                        }
                        ComposerKey::Edit => {
                            // SAFETY: The superclass owns ordinary editing and input methods.
                            unsafe { let _: () = msg_send![super(self), keyDown: event]; }
                            if should_prepare_key_edit(
                                was_marked,
                                self.hasMarkedText(),
                                state.active.get(),
                                state.syncing.get(),
                                rev,
                                state.rev.get(),
                            ) {
                                self.prepare_edit_presentation();
                            }
                        }
                    }
                }
                self.selection_changed(selection, rev);
            }

            #[unsafe(method(paste:))]
            fn paste(&self, sender: Option<&AnyObject>) {
                if self.hasMarkedText() {
                    self.flush_pending_change();
                    // SAFETY: Preserve the input method's handling of the standard Paste action.
                    unsafe { msg_send![super(self), paste: sender] }
                } else {
                    self.paste_prompt();
                }
            }

            #[unsafe(method(resignFirstResponder))]
            fn resign_first_responder(&self) -> bool {
                self.flush_pending_change();
                // SAFETY: Let AppKit end input and stop cursor blinking before hiding the editor.
                let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
                if resigned && self.ivars().active.replace(false) {
                    self.ivars().tab_events.borrow_mut().clear();
                    // SAFETY: The editor is the document view of the overlay's NSScrollView.
                    let scroll: Option<Retained<NSView>> = unsafe { msg_send![self, enclosingScrollView] };
                    if let Some(scroll) = scroll {
                        scroll.setHidden(true);
                    }
                    self.blur("resign");
                }
                refresh_composer_active();
                resigned
            }
        }
    );

    impl Editor {
        fn new(
            mtm: MainThreadMarker,
            owner: WebviewWindow,
            webview: Retained<WKWebView>,
            rev: u64,
        ) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(EditorState {
                owner,
                webview,
                rev: EditorRevision::new(rev),
                active: Cell::new(false),
                syncing: Cell::new(false),
                composing: Cell::new(false),
                change_timer: RefCell::new(None),
                tab_events: RefCell::new(VecDeque::new()),
                popup_open: Cell::new(false),
                placeholder: RefCell::new(NSString::from_str("")),
                placeholder_attributes: RefCell::new(None),
                placeholder_drawn: Cell::new(false),
                caret_height: Cell::new(None),
                padding: Cell::default(),
                merge_id: Cell::new(None),
                activation_id: RefCell::new(None),
            });
            // SAFETY: The Rust ivars are initialized before AppKit's frame initializer.
            // Optional input traits take NSInteger and are runtime-gated.
            let editor: Retained<Self> = unsafe {
                let editor: Retained<Self> = msg_send![super(this), initWithFrame: NSRect::ZERO];
                if editor.respondsToSelector(sel!(setWritingToolsBehavior:)) {
                    // NSWritingToolsBehaviorNone.
                    let _: () = msg_send![&*editor, setWritingToolsBehavior: -1_isize];
                }
                if editor.respondsToSelector(sel!(setInlinePredictionType:)) {
                    // NSTextInputTraitTypeNo.
                    let _: () = msg_send![&*editor, setInlinePredictionType: 1_isize];
                }
                editor
            };
            editor.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
            editor.setWantsLayer(true);
            editor.setDrawsBackground(true);
            editor.setRichText(false);
            editor.setImportsGraphics(false);
            // Let Finder file/image drags over #prompt reach WKWebView's drop zone.
            editor.unregisterDraggedTypes();
            editor.setAllowsUndo(true);
            editor.setContinuousSpellCheckingEnabled(false);
            editor.setGrammarCheckingEnabled(false);
            editor.setAutomaticSpellingCorrectionEnabled(false);
            editor.setAutomaticTextReplacementEnabled(false);
            editor.setAutomaticQuoteSubstitutionEnabled(false);
            editor.setAutomaticDashSubstitutionEnabled(false);
            editor.setAutomaticLinkDetectionEnabled(false);
            editor.setAutomaticDataDetectionEnabled(false);
            editor.setAccessibilityLabel(Some(ns_string!("Message your agent")));
            editor.setHorizontallyResizable(false);
            editor.setVerticallyResizable(true);
            editor.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
            // SAFETY: The new editor owns its text container and updates its width in layout().
            if let Some(container) = unsafe { editor.textContainer() } {
                container.setWidthTracksTextView(false);
                container.setLineFragmentPadding(0.0);
            }
            // SAFETY: The new editor owns its text system on the main thread.
            if let Some(layout) = unsafe { editor.layoutManager() } {
                layout.setBackgroundLayoutEnabled(false);
                layout.setAllowsNonContiguousLayout(false);
            }
            editor
        }

        fn prepare_edit_presentation(&self) {
            // Resolve glyph and caret geometry before AppKit's pending redraw.
            // SAFETY: Both objects belong to this main-thread editor's text system.
            if let (Some(layout), Some(container)) =
                unsafe { (self.layoutManager(), self.textContainer()) }
            {
                layout.ensureLayoutForTextContainer(&container);
            }
            self.updateInsertionPointStateAndRestartTimer(true);
            // Draw and commit the edit now: while a frame is pending, AppKit would otherwise
            // defer both to the next display refresh.
            // SAFETY: `layer` is an NSView property read on the main thread; it may be nil.
            let layer: Option<Retained<AnyObject>> = unsafe { msg_send![self, layer] };
            let Some(layer) = layer else {
                self.setNeedsDisplay(true);
                return;
            };
            // SAFETY: This is the view's AppKit-managed CALayer, used on the main thread;
            // setNeedsDisplay and displayIfNeeded are CALayer methods with no arguments.
            unsafe {
                let _: () = msg_send![&*layer, setNeedsDisplay];
                let _: () = msg_send![&*layer, displayIfNeeded];
            }
            if let Some(transaction) = AnyClass::get(c"CATransaction") {
                // SAFETY: +[CATransaction flush] takes no arguments and runs on the main thread.
                unsafe {
                    let _: () = msg_send![transaction, flush];
                }
            }
        }

        fn is_first_responder(&self) -> bool {
            self.window()
                .and_then(|window| window.firstResponder())
                .is_some_and(|responder| {
                    Retained::as_ptr(&responder).cast::<()>()
                        == std::ptr::from_ref(self).cast::<()>()
                })
        }

        fn snapshot(&self) -> HideResult {
            self.snapshot_at(self.selectedRange())
        }

        fn snapshot_at(&self, range: NSRange) -> HideResult {
            let text = self.string();
            self.ivars().rev.snapshot(text.to_string(), text.length(), range, self.ivars().merge_id.get())
        }

        fn emit(&self, name: &str, payload: impl Serialize + Clone) {
            let owner = &self.ivars().owner;
            let _ = owner.emit_to(EventTarget::webview_window(owner.label()), name, payload);
        }

        fn change_now(&self) {
            if self.ivars().syncing.get() || !self.ivars().active.get() {
                return;
            }
            self.flush_pending_change();
            self.ivars().rev.advance(false);
            self.emit_change();
        }

        fn emit_change(&self) {
            self.emit_change_at(self.selectedRange());
        }

        fn emit_change_at(&self, range: NSRange) {
            let composing = self.hasMarkedText();
            self.ivars().composing.set(composing);
            self.emit(
                "native-composer-change",
                Change {
                    snapshot: self.snapshot_at(range),
                    composing,
                },
            );
        }

        fn schedule_change(&self) {
            let pending = &self.ivars().change_timer;
            if pending.borrow().is_some() {
                return;
            }
            // SAFETY: The selector takes the timer argument. This editor and run loop are main-thread owned.
            unsafe {
                let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                    CHANGE_COALESCE_SECS, self, sel!(pandaFlushChange:), None, false,
                );
                NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
                pending.replace(Some(timer));
            }
        }

        fn cancel_pending_change(&self) {
            finish_pending_change(&self.ivars().change_timer, |timer| timer.invalidate(), || {});
        }

        fn flush_pending_change(&self) {
            finish_pending_change(
                &self.ivars().change_timer,
                |timer| timer.invalidate(),
                || self.emit_change(),
            );
        }

        fn selection_changed(&self, previous: NSRange, rev: u64) {
            // A text edit moves the caret too. Its deferred snapshot already includes the selection.
            let state = self.ivars();
            if state.rev.get() == rev && !state.syncing.get() && state.active.get() {
                state.rev.navigate(
                    previous,
                    self.selectedRange(),
                    &state.change_timer,
                    |timer| timer.invalidate(),
                    |range| self.emit_change_at(range),
                );
            }
        }

        fn blur(&self, reason: &'static str) {
            self.flush_pending_change();
            self.emit(
                "native-composer-blur",
                Blur {
                    snapshot: self.snapshot(),
                    reason,
                    activation_id: self.ivars().activation_id.borrow().clone(),
                },
            );
        }

        fn action(&self, action: &'static str, key: Option<&'static str>) {
            self.action_with_paths(action, key, None);
        }

        fn action_with_paths(&self, action: &'static str, key: Option<&'static str>, paths: Option<Vec<String>>) {
            self.flush_pending_change();
            self.emit(
                "native-composer-action",
                Action {
                    action,
                    text: None,
                    key,
                    steer: None,
                    paths,
                    rev: self.ivars().rev.get(),
                    merge_id: None,
                },
            );
        }

        fn submit(&self, steer: bool) {
            self.emit(
                "native-composer-action",
                Action::submit(steer, || self.flush_pending_change(), || self.snapshot()),
            );
        }

        fn paste_prompt(&self) {
            if !self.isEditable() {
                return;
            }
            self.flush_pending_change();
            // SAFETY: These constants and selectors are the AppKit pasteboard API.
            unsafe {
                let pasteboard = NSPasteboard::generalPasteboard();
                let image_types = NSArray::from_slice(&[NSPasteboardTypeTIFF, NSPasteboardTypePNG]);
                let has_image = pasteboard.availableTypeFromArray(&image_types).is_some();
                let file_url_types = NSArray::from_slice(&[NSPasteboardTypeFileURL]);
                let has_file_url = pasteboard.availableTypeFromArray(&file_url_types).is_some();
                let file_url_paths = if has_file_url {
                    crate::prompt_attachments::clipboard_file_url_paths(&pasteboard)
                } else {
                    Vec::new()
                };
                // Only read the string when it can change the decision.
                let text = (!has_file_url && has_image)
                    .then(|| pasteboard.stringForType(NSPasteboardTypeString))
                    .flatten()
                    .map(|text| text.to_string());
                match paste_route(has_image, has_file_url, &file_url_paths, text.as_deref()) {
                    PasteRoute::FilePaths(paths) => self.action_with_paths("paste", None, Some(paths)),
                    PasteRoute::ClipboardImage => self.action("paste", None),
                    PasteRoute::PlainText => self.pasteAsPlainText(None),
                }
            }
        }

        fn command(&self, event: &NSEvent) -> bool {
            let flags = modifiers(event);
            let command = NSEventModifierFlags::Command;
            let shifted = command | NSEventModifierFlags::Shift;
            if flags != command && flags != shifted {
                return false;
            }
            // Use N's hardware code, like the launch composer.
            if event.keyCode() == 45 && flags == command {
                // Invalidate the timer while its snapshot still belongs to the old draft.
                self.flush_pending_change();
                self.ivars().syncing.set(true);
                self.replace_text(ns_string!(""));
                let start = NSRange::new(0, 0);
                self.setSelectedRange(start);
                self.scrollRangeToVisible(start);
                self.ivars().syncing.set(false);
                self.action("new-task", None);
                return true;
            }
            let Some(key) = event.charactersIgnoringModifiers() else {
                return false;
            };
            // SAFETY: These are standard NSTextView edit actions on the main thread.
            unsafe {
                match (
                    key.to_string().to_ascii_lowercase().as_str(),
                    flags == shifted,
                ) {
                    ("a", false) => self.selectAll(None),
                    ("c", false) => self.copy(None),
                    ("x", false) => {
                        if self.isEditable() {
                            self.cut(None);
                        }
                    }
                    ("v", false) => self.paste_prompt(),
                    ("z", shift) => {
                        self.undo(if shift { UndoDirection::Redo } else { UndoDirection::Undo });
                    }
                    _ => return false,
                }
            }
            true
        }

        fn undo(&self, direction: UndoDirection) -> bool {
            let Some(manager) = self
                .undoManager()
                .filter(|_| self.isEditable() && !self.hasMarkedText())
            else {
                return false;
            };
            match direction {
                UndoDirection::Undo if manager.canUndo() => manager.undo(),
                UndoDirection::Redo if manager.canRedo() => manager.redo(),
                _ => return false,
            }
            true
        }

        fn sync_text(&self, state: &SyncState) -> bool {
            if !should_apply_text(
                state.base_rev,
                self.ivars().rev.get(),
                state.force_text,
                self.hasMarkedText(),
            ) {
                return false;
            }
            let text = self.string();
            if let Some(incoming) = &state.text {
                let incoming = NSString::from_str(incoming);
                if !text.isEqualToString(&incoming) {
                    self.replace_text(&incoming);
                }
            }
            if let (Some(start), Some(end)) = (state.selection_start, state.selection_end) {
                let length = self.string().length();
                let start = start.min(length);
                let selection = NSRange::new(start, end.clamp(start, length) - start);
                if self.selectedRange() != selection {
                    self.setSelectedRange(selection);
                    self.scrollRangeToVisible(selection);
                }
            }
            true
        }

        fn replace_text(&self, text: &NSString) {
            self.setString(text);
            self.reset_undo();
            self.ivars().rev.advance(false);
            self.ivars().placeholder_drawn.set(false);
            self.setNeedsDisplay(true);
        }

        fn reset_undo(&self) {
            if let Some(undo) = self.undoManager() {
                // SAFETY: Clear this editor's old ranges without affecting other responders.
                unsafe { undo.removeAllActionsWithTarget(self) };
            }
        }

        fn set_accessibility_help(&self, help: &str) {
            let help = (!help.is_empty()).then(|| NSString::from_str(help));
            if self.accessibilityHelp().as_deref() != help.as_deref() {
                self.setAccessibilityHelp(help.as_deref());
            }
        }

        fn invalidate_placeholder_if_changed(&self) {
            let state = self.ivars();
            let text_len = self.string().length();
            if placeholder_needs_display(
                state.placeholder_drawn.get(),
                text_len,
                text_len == 0 && self.hasMarkedText(),
                state.placeholder.borrow().length(),
            ) {
                self.setNeedsDisplay(true);
            }
        }

        fn style(&self, style: SyncStyle, zoom: f64) {
            let font = NSFont::systemFontOfSize((style.font_size * zoom).max(1.0));
            let ink = color(style.fg);
            let muted = color(style.muted);
            let leading = (style.line_height * zoom).max(1.0);
            // SAFETY: The editor owns its layout manager and styling runs on the main thread.
            let natural = unsafe { self.layoutManager() }
                .map(|layout| layout.defaultLineHeightForFont(&font))
                .unwrap_or_else(|| (font.ascender() - font.descender() + font.leading()).max(1.0));
            let (top, bottom, spacing) = line_metrics(
                leading,
                natural,
                style.pad_top.max(0.0) * zoom,
                style.pad_bottom.max(0.0) * zoom,
            );
            self.ivars().caret_height.set(Some(natural));
            self.setBackgroundColor(&color(style.bg));
            self.setFont(Some(&font));
            self.setTextColor(Some(&ink));
            self.setInsertionPointColor(Some(&color(style.caret)));
            self.setTextContainerInset(NSSize::new(style.pad_left.max(0.0) * zoom, top));
            self.ivars().padding.set(Padding {
                right: style.pad_right.max(0.0) * zoom,
                bottom,
            });
            // SAFETY: These are AppKit's paragraphs and drawing attributes. Text storage
            // is edited only on the main thread, over a range in the current NSString.
            unsafe {
                let paragraph: Retained<AnyObject> =
                    msg_send![objc2::class!(NSMutableParagraphStyle), new];
                let _: () = msg_send![&*paragraph, setLineSpacing: spacing];
                let _: () = msg_send![self, setDefaultParagraphStyle: &*paragraph];
                let keys = [
                    NSFontAttributeName,
                    NSForegroundColorAttributeName,
                    NSParagraphStyleAttributeName,
                ];
                let length = self.string().length();
                if length > 0 {
                    let storage: Option<Retained<NSMutableAttributedString>> =
                        msg_send![self, textStorage];
                    if let Some(storage) = storage {
                        let _: () = msg_send![&*storage, addAttribute: NSParagraphStyleAttributeName,
                            value: &*paragraph, range: NSRange::new(0, length)];
                    }
                }
                self.setTypingAttributes(&NSDictionary::<NSString, AnyObject>::from_slices(
                    &keys,
                    &[font.as_ref(), ink.as_ref(), &paragraph],
                ));
                self.ivars()
                    .placeholder_attributes
                    .replace(Some(NSDictionary::from_slices(
                        &keys,
                        &[font.as_ref(), muted.as_ref(), &paragraph],
                    )));
            }
            self.setNeedsDisplay(true);
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum ComposerKey {
        Action(&'static str, Option<&'static str>),
        Submit(bool),
        Newline,
        Webview,
        Edit,
    }

    fn tab_direction(key_code: u16, flags: NSEventModifierFlags) -> Option<TabDirection> {
        match (key_code, flags) {
            (48, flags) if flags.is_empty() => Some(TabDirection::Forward),
            (48, NSEventModifierFlags::Shift) => Some(TabDirection::Backward),
            _ => None,
        }
    }

    fn take_tab_event<T>(events: &mut VecDeque<(TabDirection, T)>, direction: TabDirection) -> Option<T> {
        if events.front().is_some_and(|(queued, _)| *queued == direction) {
            events.pop_front().map(|(_, event)| event)
        } else {
            None
        }
    }

    fn should_forward_key_equivalent_to_webview(
        key_code: u16,
        flags: NSEventModifierFlags,
    ) -> bool {
        flags.contains(NSEventModifierFlags::Command)
            && composer_key_action(key_code, flags, false) != ComposerKey::Edit
    }

    fn composer_key_action(key_code: u16, flags: NSEventModifierFlags, popup: bool) -> ComposerKey {
        use ComposerKey::{Action, Edit, Newline, Submit, Webview};
        use NSEventModifierFlags as Flags;

        match (key_code, flags) {
            (48, flags) if flags.is_empty() => Action("key", Some("Tab")),
            (48, Flags::Shift) => Action("key", Some("ShiftTab")),
            (48, Flags::Control) => Action("key", Some("CtrlTab")),
            (48, flags) if flags == Flags::Control | Flags::Shift => {
                Action("key", Some("CtrlShiftTab"))
            }
            (36 | 76, Flags::Shift) => Newline,
            (36 | 76, flags) if flags.intersects(Flags::Command | Flags::Control)
                && !flags.contains(Flags::Shift) => Submit(true),
            // Standard macOS NSTextView navigation, selection, and line-deletion chords.
            (123..=126, flags)
                if flags == Flags::Command || flags == (Flags::Command | Flags::Shift) =>
            {
                Edit
            }
            (51 | 117, Flags::Command) => Edit,
            (_, flags) if flags.contains(Flags::Command) => Webview,
            (_, flags) if !flags.is_empty() => Edit,
            (36 | 76, _) if popup => Action("key", Some("Enter")),
            (36 | 76, _) => Submit(false),
            (53, _) => Action("escape", None),
            (126, _) if popup => Action("key", Some("ArrowUp")),
            (125, _) if popup => Action("key", Some("ArrowDown")),
            _ => Edit,
        }
    }

    #[cfg(test)]
    #[test]
    fn composer_key_routing_preserves_editing_and_routes_tab() {
        use ComposerKey::{Action, Edit, Newline, Submit, Webview};
        use NSEventModifierFlags as Flags;

        for popup in [false, true] {
            for (flags, key) in [
                (Flags::empty(), "Tab"),
                (Flags::Shift, "ShiftTab"),
                (Flags::Control, "CtrlTab"),
                (Flags::Control | Flags::Shift, "CtrlShiftTab"),
            ] {
                assert_eq!(composer_key_action(48, flags, popup), Action("key", Some(key)));
            }
            for key_code in [36, 76] {
                assert_eq!(composer_key_action(key_code, Flags::Shift, popup), Newline);
                for flags in [Flags::Control, Flags::Command, Flags::Command | Flags::Control] {
                    assert_eq!(composer_key_action(key_code, flags, popup), Submit(true));
                }
                assert_eq!(
                    composer_key_action(key_code, Flags::empty(), popup),
                    if popup { Action("key", Some("Enter")) } else { Submit(false) }
                );
                assert_eq!(composer_key_action(key_code, Flags::Command | Flags::Shift, popup), Webview);
            }
            assert_eq!(composer_key_action(0, Flags::empty(), popup), Edit);
            assert_eq!(composer_key_action(0, Flags::Command, popup), Webview);
            assert_eq!(composer_key_action(48, Flags::Command, popup), Webview);
        }
    }

    #[cfg(test)]
    #[test]
    fn command_arrow_and_delete_chords_stay_in_native_editor_and_do_not_forward_to_webview() {
        use ComposerKey::{Action, Edit, Submit, Webview};
        use NSEventModifierFlags as Flags;

        // All 10 standard macOS NSTextView Command editing chords must route to Edit
        // and must NOT be forwarded by performKeyEquivalent: to WKWebView.
        let native_chords = [
            (123, Flags::Command),
            (124, Flags::Command),
            (125, Flags::Command),
            (126, Flags::Command),
            (123, Flags::Command | Flags::Shift),
            (124, Flags::Command | Flags::Shift),
            (125, Flags::Command | Flags::Shift),
            (126, Flags::Command | Flags::Shift),
            (51, Flags::Command),
            (117, Flags::Command),
        ];
        for (key_code, flags) in native_chords {
            for popup in [false, true] {
                assert_eq!(
                    composer_key_action(key_code, flags, popup),
                    Edit,
                    "key_code={key_code} flags={flags:?} popup={popup}"
                );
            }
            assert!(
                !should_forward_key_equivalent_to_webview(key_code, flags),
                "performKeyEquivalent must not forward key_code={key_code} flags={flags:?}"
            );
        }

        // App-level Command shortcuts and extra-modifier chords still route to Webview.
        for (key_code, flags) in [
            (40, Flags::Command),                                  // Cmd+K
            (123, Flags::Command | Flags::Option),                 // Cmd+Option+Left
            (124, Flags::Command | Flags::Option),                 // Cmd+Option+Right
            (123, Flags::Command | Flags::Control),                // Cmd+Ctrl+Left
            (123, Flags::Command | Flags::Shift | Flags::Option),  // Cmd+Shift+Option+Left
            (51, Flags::Command | Flags::Shift),                   // Cmd+Shift+Backspace
            (117, Flags::Command | Flags::Shift),                  // Cmd+Shift+ForwardDelete
            (51, Flags::Command | Flags::Option),                  // Cmd+Option+Backspace
        ] {
            for popup in [false, true] {
                assert_eq!(
                    composer_key_action(key_code, flags, popup),
                    Webview,
                    "key_code={key_code} flags={flags:?} popup={popup}"
                );
            }
            assert!(
                should_forward_key_equivalent_to_webview(key_code, flags),
                "performKeyEquivalent should forward key_code={key_code} flags={flags:?}"
            );
        }

        // Cmd+Enter still submits (handled before webview forwarding), and Ctrl+Tab is an Action.
        assert_eq!(composer_key_action(36, Flags::Command, false), Submit(true));
        assert_eq!(composer_key_action(48, Flags::Control, false), Action("key", Some("CtrlTab")));
        assert!(!should_forward_key_equivalent_to_webview(48, Flags::Control));
    }

    #[test]
    fn only_plain_tab_and_shift_tab_are_forwarded_to_webkit() {
        use NSEventModifierFlags as Flags;
        assert_eq!(tab_direction(48, Flags::empty()), Some(TabDirection::Forward));
        assert_eq!(tab_direction(48, Flags::Shift), Some(TabDirection::Backward));
        assert_eq!(tab_direction(48, Flags::Control), None);
        assert_eq!(tab_direction(48, Flags::Shift | Flags::Control), None);
        assert_eq!(tab_direction(48, Flags::Option), None);
        assert_eq!(tab_direction(36, Flags::empty()), None);
    }

    #[test]
    fn queued_tab_events_follow_the_original_key_order() {
        use TabDirection::{Backward, Forward};

        let mut events = VecDeque::from([
            (Forward, "first Tab"),
            (Backward, "Shift+Tab"),
            (Forward, "second Tab"),
        ]);
        assert_eq!(take_tab_event(&mut events, Backward), None);
        assert_eq!(take_tab_event(&mut events, Forward), Some("first Tab"));
        assert_eq!(take_tab_event(&mut events, Backward), Some("Shift+Tab"));
        assert_eq!(take_tab_event(&mut events, Forward), Some("second Tab"));
        assert!(events.is_empty());
    }

    #[test]
    fn modified_return_flushes_batched_edit_before_sending_the_exact_snapshot() {
        let pending = RefCell::new(Some(()));
        let order = RefCell::new(vec![]);
        let action = Action::submit(
            true,
            || finish_pending_change(&pending, |()| order.borrow_mut().push("cancel"), || {
                order.borrow_mut().push("change");
            }),
            || {
                order.borrow_mut().push("snapshot");
                HideResult { text: "fresh draft".into(), rev: 2, ..HideResult::default() }
            },
        );
        assert!(pending.borrow().is_none());
        assert_eq!(*order.borrow(), ["cancel", "change", "snapshot"]);
        assert_eq!(serde_json::to_value(action).unwrap(), serde_json::json!({
            "action": "submit", "text": "fresh draft", "steer": true, "rev": 2
        }));
        let merged = Action::submit(false, || {}, || HideResult {
            text: "go go!! file.txt".into(),
            rev: 4,
            merge_id: Some(7),
            ..HideResult::default()
        });
        assert_eq!(serde_json::to_value(merged).unwrap(), serde_json::json!({
            "action": "submit", "text": "go go!! file.txt", "steer": false, "rev": 4, "mergeId": 7
        }));
    }

    fn modifiers(event: &NSEvent) -> NSEventModifierFlags {
        event.modifierFlags().intersection(
            NSEventModifierFlags::Shift
                | NSEventModifierFlags::Command
                | NSEventModifierFlags::Control
                | NSEventModifierFlags::Option,
        )
    }

    fn color([r, g, b, a]: [f64; 4]) -> Retained<NSColor> {
        let unit = |value: f64| value.clamp(0.0, 1.0);
        NSColor::colorWithSRGBRed_green_blue_alpha(
            unit(r / 255.0),
            unit(g / 255.0),
            unit(b / 255.0),
            unit(a),
        )
    }

    struct Overlay {
        editor: Retained<Editor>,
        // NSScrollView's typed bindings are disabled in this build.
        scroll: Retained<NSView>,
        style: Cell<Option<(SyncStyle, f64)>>,
    }

    impl Overlay {
        fn new(
            mtm: MainThreadMarker,
            root: &NSView,
            owner: WebviewWindow,
            webview: Retained<WKWebView>,
            rev: u64,
        ) -> Self {
            let editor = Editor::new(mtm, owner, webview.clone(), rev);
            // SAFETY: NSScrollView inherits NSView. The document view and configuration
            // use the public NSScrollView selectors on this retained instance.
            let scroll: Retained<NSView> = unsafe {
                let allocated: objc2::rc::Allocated<NSView> =
                    msg_send![objc2::class!(NSScrollView), alloc];
                let scroll: Retained<NSView> = msg_send![allocated, initWithFrame: NSRect::ZERO];
                let _: () = msg_send![&*scroll, setHasVerticalScroller: false];
                let _: () = msg_send![&*scroll, setHasHorizontalScroller: false];
                let _: () = msg_send![&*scroll, setDrawsBackground: true];
                let _: () = msg_send![&*scroll, setDocumentView: &*editor];
                scroll
            };
            scroll.unregisterDraggedTypes();
            scroll.setHidden(true);
            // Under translucency, WKWebView is nested in the window's material.
            // Position relative to its ancestor that is a direct child of contentView.
            let mut above: Retained<NSView> = Retained::into_super(webview);
            let mut sibling = None;
            // SAFETY: Tauri supplies a live hierarchy and all parents are retained on the main thread.
            while let Some(parent) = unsafe { above.superview() } {
                if std::ptr::eq(&*parent, root) {
                    sibling = Some(above);
                    break;
                }
                above = parent;
            }
            root.addSubview_positioned_relativeTo(
                &scroll,
                NSWindowOrderingMode::Above,
                sibling.as_deref(),
            );
            Self {
                editor,
                scroll,
                style: Cell::new(None),
            }
        }

        fn apply_style(&self, style: SyncStyle, zoom: f64, fade: f64) {
            let previous = self.style.replace(Some((style, zoom)));
            if previous == Some((style, zoom)) {
                return;
            }
            if fade > 0.0
                && !self.scroll.isHidden()
                && previous.is_some_and(|(old, _)| !old.same_colours(&style))
            {
                self.cross_fade(fade);
            }
            let appearance = unsafe {
                if style.light {
                    NSAppearanceNameAqua
                } else {
                    NSAppearanceNameDarkAqua
                }
            };
            self.scroll
                .setAppearance(NSAppearance::appearanceNamed(appearance).as_deref());
            // SAFETY: This NSView is the NSScrollView created in new().
            unsafe {
                let _: () = msg_send![&*self.scroll, setBackgroundColor: &*color(style.bg)];
            }
            self.editor.style(style, zoom);
        }

        /// Cross-fades the overlay's next rendering (fill, ink, placeholder, caret) over `seconds`, in step with the
        /// page's flat-look fade. Without a layer the colours switch at once.
        fn cross_fade(&self, seconds: f64) {
            let Some(transition) = AnyClass::get(c"CATransition") else {
                return;
            };
            // SAFETY: `layer` is an NSView property read on the main thread; it may be nil.
            let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*self.scroll, layer] };
            let Some(layer) = layer else {
                return;
            };
            // SAFETY: +[CATransition animation] returns an autoreleased CATransition. Its type and duration setters and
            // -[CALayer addAnimation:forKey:] (which copies it) run on the main thread on the scroll view's own layer.
            unsafe {
                let fade: Retained<AnyObject> = msg_send![transition, animation];
                let _: () = msg_send![&*fade, setType: ns_string!("fade")]; // kCATransitionFade
                let _: () = msg_send![&*fade, setDuration: seconds];
                let _: () = msg_send![&*layer, addAnimation: &*fade, forKey: ns_string!("pandacode.colour-fade")];
            }
        }

        fn layout(&self, frame: NSRect) {
            if self.scroll.frame() != frame {
                self.scroll.setFrame(frame);
            }
            // SAFETY: This NSView is the NSScrollView created in new().
            let size: NSSize = unsafe { msg_send![&*self.scroll, contentSize] };
            let editor = &self.editor;
            if editor.minSize() != size {
                editor.setMinSize(size);
            }
            let current = editor.frame().size;
            let next = NSSize::new(size.width, current.height.max(size.height));
            if current != next {
                editor.setFrameSize(next);
            }
            // SAFETY: The editor owns the container; horizontal padding may be asymmetric.
            if let Some(container) = unsafe { editor.textContainer() } {
                let width = (size.width
                    - editor.textContainerInset().width
                    - editor.ivars().padding.get().right)
                    .max(1.0);
                if container.containerSize().width != width {
                    container.setContainerSize(NSSize::new(width, f64::MAX));
                }
            }
        }

        fn park(&self) -> bool {
            let editor = &self.editor;
            editor.flush_pending_change();
            let was_active = editor.ivars().active.replace(false);
            if editor.is_first_responder() {
                if let Some(window) = editor.window() {
                    window.makeFirstResponder(Some(&editor.ivars().webview));
                }
            }
            self.scroll.setHidden(true);
            was_active
        }

        fn can_release(&self) -> bool {
            let empty = self.editor.string().length() == 0 && !self.editor.hasMarkedText();
            if !empty {
                return false;
            }
            let (can_undo, can_redo) = self.editor
                .undoManager()
                .map_or((false, false), |undo| (undo.canUndo(), undo.canRedo()));
            can_release_overlay(empty, can_undo, can_redo)
        }

        fn detach(&self) {
            self.editor.cancel_pending_change();
            self.editor.reset_undo();
            self.scroll.removeFromSuperview();
        }
    }

    thread_local! {
        static OVERLAYS: RefCell<HashMap<usize, Rc<Overlay>>> = RefCell::new(HashMap::new());
        static REVS: RefCell<HashMap<usize, u64>> = RefCell::new(HashMap::new());
        static PENDING_ACTIVATIONS: RefCell<HashMap<usize, Rc<()>>> = RefCell::new(HashMap::new());
        static CANCELLED_ACTIVATIONS: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
        static WEB_KEY_MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
        static LAST_WEB_KEY_DOWN: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    fn install_web_key_monitor(mtm: MainThreadMarker) -> bool {
        WEB_KEY_MONITOR.with(|monitor| {
            if monitor.borrow().is_some() {
                return true;
            }
            let handler = block2::RcBlock::new(move |event: NonNull<NSEvent>| {
                // SAFETY: AppKit supplies a live event for the duration of the local monitor callback.
                let key_down = unsafe { event.as_ref() };
                if !key_down.modifierFlags().intersects(
                    NSEventModifierFlags::Command | NSEventModifierFlags::Control,
                ) {
                    if let Some(window) = key_down.window(mtm) {
                        let key = Retained::as_ptr(&window) as usize;
                        let native_owns_input = overlay(key).is_some_and(|overlay| {
                            overlay.editor.ivars().active.get() && overlay.editor.is_first_responder()
                        });
                        if !native_owns_input {
                            LAST_WEB_KEY_DOWN.set(Some(Instant::now()));
                        }
                    }
                }
                event.as_ptr()
            });
            // SAFETY: Registration runs on the main thread, and the callback returns the live event.
            let token = unsafe {
                NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
            };
            monitor.replace(token);
            // The monitor could not observe key downs before this call.
            false
        })
    }

    fn cancel_activation(key: usize) {
        PENDING_ACTIVATIONS.with_borrow_mut(|pending| pending.remove(&key));
    }

    fn activation_cancelled(key: usize, id: &str) -> bool {
        CANCELLED_ACTIVATIONS
            .with_borrow(|cancelled| cancelled.get(&key).is_some_and(|last| last == id))
    }

    fn take_activation(key: usize, token: &Rc<()>) -> bool {
        PENDING_ACTIVATIONS.with_borrow_mut(|pending| {
            let matches = pending.get(&key).is_some_and(|latest| Rc::ptr_eq(latest, token));
            if matches {
                pending.remove(&key);
            }
            matches
        })
    }

    fn current_revision(key: usize) -> u64 {
        overlay(key).map_or_else(|| saved_revision(key), |overlay| overlay.editor.ivars().rev.get())
    }

    /// Lets the key pump run only while some overlay is live; called after every change to
    /// `active`. A nested call during an OVERLAYS mutation skips; that caller refreshes after.
    fn refresh_composer_active() {
        let active = OVERLAYS.with(|overlays| {
            overlays.try_borrow().ok().map(|overlays| {
                overlays.values().any(|overlay| overlay.editor.ivars().active.get())
            })
        });
        if let Some(active) = active {
            crate::key_pump::set_composer_active(active);
        }
    }

    fn overlay(key: usize) -> Option<Rc<Overlay>> {
        OVERLAYS.with_borrow(|overlays| overlays.get(&key).cloned())
    }

    pub(super) fn saved_revision(key: usize) -> u64 {
        REVS.with_borrow(|revs| revs.get(&key).copied().unwrap_or(0))
    }

    pub(super) fn save_revision(key: usize, rev: u64) {
        REVS.with_borrow_mut(|revs| revs.insert(key, rev));
    }

    fn release_empty_overlay(key: usize) {
        let removed = OVERLAYS.with_borrow_mut(|overlays| overlays.remove(&key));
        if let Some(overlay) = removed {
            save_revision(key, overlay.editor.ivars().rev.get());
            overlay.detach();
        }
    }

    pub(crate) fn reclaim_idle() {
        let keys: Vec<_> = OVERLAYS.with_borrow(|overlays| {
            overlays.iter()
                .filter(|(_, overlay)| !overlay.editor.ivars().active.get() && overlay.can_release())
                .map(|(&key, _)| key)
                .collect()
        });
        for key in keys {
            release_empty_overlay(key);
        }
        refresh_composer_active();
    }

    pub(crate) fn hide(
        key: usize,
        release: bool,
        activation_id: Option<String>,
        forward_tab: Option<TabDirection>,
    ) -> HideResult {
        cancel_activation(key);
        if let Some(id) = activation_id {
            // The two async commands may reach the main thread in reverse order.
            CANCELLED_ACTIVATIONS.with_borrow_mut(|cancelled| cancelled.insert(key, id));
        }
        let Some(overlay) = overlay(key) else {
            return HideResult { rev: saved_revision(key), ..HideResult::default() };
        };
        overlay.park();
        let editor = &overlay.editor;
        let mut snapshot = editor.snapshot();
        let events = &editor.ivars().tab_events;
        if let Some(direction) = forward_tab.filter(|_| !editor.is_first_responder()
            && editor.window().is_some_and(|window| window.isKeyWindow())) {
            // Further events in this handoff can arrive after the overlay is parked.
            let event = take_tab_event(&mut events.borrow_mut(), direction);
            if let Some(event) = event {
                // The original event gives WebKit the platform tab order and keyboard focus modality.
                editor.ivars().webview.keyDown(&event);
                snapshot.tab_forwarded = true;
            }
        } else {
            events.borrow_mut().clear();
        }
        if release && overlay.can_release() {
            release_empty_overlay(key);
        }
        refresh_composer_active();
        snapshot
    }

    fn inactive(key: usize) -> SyncResult {
        let rev = if let Some(overlay) = overlay(key) {
            overlay.editor.ivars().tab_events.borrow_mut().clear();
            overlay.park();
            overlay.editor.ivars().rev.get()
        } else {
            saved_revision(key)
        };
        refresh_composer_active();
        SyncResult { rev, ..SyncResult::default() }
    }

    /// Only an explicit takeover (`activationId`) may give the editor focus. Any other update
    /// reaches an editor AppKit still owns, or arrives late after it resigned (window blur,
    /// focus moved): that one must not unhide, write or refocus the parked editor.
    fn may_update_editor(explicit_activation: bool, editor_active: bool, editor_first_responder: bool) -> bool {
        explicit_activation || (editor_active && editor_first_responder)
    }

    /// Parks the editor for a refused update. A late update gets AppKit's last text, revision
    /// and accepted merge, so a reply that beats the blur event still carries the final keys.
    /// A refused fresh takeover gets only the revision: an old overlay's text is not news.
    fn refuse(key: usize, late_update: bool) -> SyncResult {
        let result = inactive(key);
        let snapshot = overlay(key).filter(|_| late_update).map(|overlay| Change {
            snapshot: overlay.editor.snapshot(),
            composing: overlay.editor.hasMarkedText(),
        });
        SyncResult { snapshot, ..result }
    }

    pub(crate) fn window_blurred(key: usize) {
        cancel_activation(key);
        if let Some(overlay) = overlay(key) {
            overlay.editor.ivars().tab_events.borrow_mut().clear();
            if overlay.park() {
                overlay.editor.blur("window");
            }
        }
        refresh_composer_active();
    }

    pub(crate) fn destroy(key: usize) {
        cancel_activation(key);
        CANCELLED_ACTIVATIONS.with_borrow_mut(|cancelled| cancelled.remove(&key));
        REVS.with_borrow_mut(|revs| revs.remove(&key));
        let removed = OVERLAYS.with_borrow_mut(|overlays| overlays.remove(&key));
        if let Some(overlay) = removed {
            overlay.editor.ivars().active.set(false);
            overlay.detach();
            refresh_composer_active();
        }
    }

    pub(crate) fn keep_below(key: usize, root: &NSView, view: &NSView) {
        if let Some(overlay) = overlay(key) {
            // SAFETY: The overlay's parent and appearance root are live on the main thread.
            if unsafe { overlay.scroll.superview() }
                .is_some_and(|parent| std::ptr::eq(&*parent, root))
            {
                root.addSubview_positioned_relativeTo(
                    view,
                    NSWindowOrderingMode::Below,
                    Some(&overlay.scroll),
                );
                return;
            }
        }
        crate::boot_composer::keep_below(key, root, view);
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum MarkedTextDecision {
        SyncMarked,
        SyncActivate,
        AsyncQuery,
    }

    fn marked_text_decision(
        editor_is_first_responder: bool,
        sync_has_marked_text: bool,
        supports_async_marked_text: bool,
        monitor_ready: bool,
        recent_web_key_down: bool,
        state_has_text: bool,
    ) -> MarkedTextDecision {
        if editor_is_first_responder {
            MarkedTextDecision::SyncActivate
        } else if sync_has_marked_text {
            MarkedTextDecision::SyncMarked
        } else if supports_async_marked_text && (!monitor_ready || recent_web_key_down || state_has_text) {
            MarkedTextDecision::AsyncQuery
        } else {
            MarkedTextDecision::SyncActivate
        }
    }

    fn recent_web_key_down(last: Option<Instant>, now: Instant) -> bool {
        last.and_then(|last| now.checked_duration_since(last))
            .is_some_and(|age| age <= Duration::from_millis(500))
    }

    pub(crate) fn sync(
        platform: PlatformWebview,
        owner: WebviewWindow,
        state: SyncState,
        send: tokio::sync::oneshot::Sender<Result<SyncResult, String>>,
    ) {
        let key = platform.ns_window() as usize;
        if state
            .activation_id
            .as_deref()
            .is_some_and(|id| activation_cancelled(key, id))
        {
            let _ = send.send(Ok(SyncResult {
                rev: current_revision(key),
                ..SyncResult::default()
            }));
            return;
        }
        let monitor_ready = MainThreadMarker::new().is_some_and(install_web_key_monitor);
        cancel_activation(key);
        if !state.active {
            let _ = send.send(Ok(inactive(key)));
            return;
        }
        let explicit_activation = state.activation_id.is_some();
        let (editor_active, editor_first_responder) = overlay(key).map_or((false, false), |overlay| {
            (overlay.editor.ivars().active.get(), overlay.editor.is_first_responder())
        });
        if !may_update_editor(explicit_activation, editor_active, editor_first_responder) {
            let _ = send.send(Ok(refuse(key, true)));
            return;
        }
        // SAFETY: Tauri supplies a live WKWebView in this main-thread callback.
        let Some(webview) = (unsafe { Retained::retain(platform.inner().cast::<WKWebView>()) }) else {
            let _ = send.send(Err("Webview is unavailable.".into()));
            return;
        };
        let sync_has_marked_text = !editor_first_responder
            && webview.respondsToSelector(sel!(hasMarkedText))
            // SAFETY: This is NSTextInputClient's no-argument BOOL getter, checked above.
            && unsafe { msg_send![&*webview, hasMarkedText] };
        let supports_async_marked_text = !editor_first_responder
            && !sync_has_marked_text
            && webview.respondsToSelector(sel!(hasMarkedTextWithCompletionHandler:));
        let recent_web_key_down = supports_async_marked_text
            && monitor_ready
            && recent_web_key_down(LAST_WEB_KEY_DOWN.get(), Instant::now());
        let state_has_text = state.text.as_deref().is_some_and(|text| !text.is_empty());
        match marked_text_decision(
            editor_first_responder,
            sync_has_marked_text,
            supports_async_marked_text,
            monitor_ready,
            recent_web_key_down,
            state_has_text,
        ) {
            MarkedTextDecision::SyncMarked => {
                let _ = send.send(Ok(SyncResult {
                    rev: current_revision(key),
                    composing: true,
                    ..SyncResult::default()
                }));
                return;
            }
            MarkedTextDecision::SyncActivate => {
                let _ = send.send(sync_active(&webview, owner, state));
                return;
            }
            MarkedTextDecision::AsyncQuery => {}
        }

        // WebKit can start composing after the DOM sent the activation IPC. Ask its
        // async text input client before taking first responder away from the page.
        let token = Rc::new(());
        PENDING_ACTIVATIONS.with_borrow_mut(|pending| pending.insert(key, token.clone()));
        let request = RefCell::new(Some((send, owner, state)));
        let view = webview.clone();
        let completion = block2::RcBlock::new(move |composing: Bool| {
            if let Some((send, owner, state)) = request.take() {
                let current = take_activation(key, &token);
                let result = finish_activation(
                    current && view.window().is_some_and(|window| Retained::as_ptr(&window) as usize == key),
                    composing.as_bool(),
                    || current_revision(key),
                    || sync_active(&view, owner, state),
                );
                let _ = send.send(result);
            }
        });
        // SAFETY: Checked the selector above. WebKit copies the block and calls it on the main thread.
        unsafe { let _: () = msg_send![&*webview, hasMarkedTextWithCompletionHandler: &*completion]; }
    }

    fn finish_activation(
        current: bool,
        web_composing: bool,
        revision: impl FnOnce() -> u64,
        activate: impl FnOnce() -> Result<SyncResult, String>,
    ) -> Result<SyncResult, String> {
        if !current || web_composing {
            return Ok(SyncResult {
                rev: revision(),
                composing: current && web_composing,
                ..SyncResult::default()
            });
        }
        activate()
    }

    #[test]
    fn marked_text_decision_preserves_ime_during_takeover() {
        use MarkedTextDecision::{AsyncQuery, SyncActivate, SyncMarked};

        assert_eq!(marked_text_decision(true, true, true, true, true, true), SyncActivate);
        assert_eq!(marked_text_decision(false, true, true, true, true, true), SyncMarked);
        assert_eq!(marked_text_decision(false, true, false, true, false, false), SyncMarked);
        assert_eq!(marked_text_decision(false, false, false, true, true, true), SyncActivate);
        assert_eq!(marked_text_decision(false, false, true, true, false, true), AsyncQuery);
        assert_eq!(marked_text_decision(false, false, true, true, false, false), SyncActivate);
    }

    #[test]
    fn a_monitor_installed_during_this_sync_cannot_rule_out_earlier_web_keys() {
        let monitor_ready = false;
        assert_eq!(
            marked_text_decision(false, false, true, monitor_ready, false, false),
            MarkedTextDecision::AsyncQuery,
        );
    }

    #[test]
    fn recent_web_keys_require_an_async_query_for_empty_prompts() {
        use MarkedTextDecision::{AsyncQuery, SyncActivate};

        let now = Instant::now();
        for (age_ms, expected) in [(0, AsyncQuery), (499, AsyncQuery), (500, AsyncQuery), (501, SyncActivate)] {
            let last_key = now - Duration::from_millis(age_ms);
            assert_eq!(
                marked_text_decision(false, false, true, true, recent_web_key_down(Some(last_key), now), false),
                expected,
                "key age {age_ms} ms",
            );
        }
        assert!(!recent_web_key_down(None, now));
        assert!(!recent_web_key_down(Some(now + Duration::from_millis(1)), now));
    }

    #[test]
    fn webkit_marked_text_defers_native_focus_without_advancing_the_revision() {
        let result = finish_activation(true, true, || 3, || panic!("WebKit still owns first responder")).unwrap();
        assert_eq!(serde_json::to_value(result).unwrap(), serde_json::json!({
            "rev": 3, "active": false, "composing": true
        }));
        let result = finish_activation(true, false, || 3, || {
            Ok(SyncResult { rev: 4, active: true, ..SyncResult::default() })
        }).unwrap();
        assert!(result.active);
        assert_eq!(result.rev, 4);
    }

    #[test]
    fn stale_webkit_reply_does_not_reactivate_the_composer() {
        let result = finish_activation(false, false, || 3, || panic!("activation is stale")).unwrap();
        assert_eq!(result.rev, 3);
        assert!(!result.active);
        assert!(!result.composing);
    }

    #[test]
    fn hide_invalidates_a_pending_webkit_callback() {
        let key = 1;
        let token = Rc::new(());
        PENDING_ACTIVATIONS.with_borrow_mut(|pending| pending.insert(key, token.clone()));
        save_revision(key, 3);
        let hidden = hide(key, false, Some("activation-1".into()), None);
        assert_eq!(hidden.rev, 3);
        let result = finish_activation(
            take_activation(key, &token),
            false,
            || current_revision(key),
            || panic!("hide already cancelled this activation"),
        )
        .unwrap();
        assert!(!result.active);
        assert_eq!(result.rev, 3);
    }

    #[test]
    fn only_an_explicit_takeover_or_the_live_editor_accepts_an_update() {
        // (explicit activationId, editor active, editor first responder) -> may update
        for (explicit, active, first_responder, expected) in [
            (true, false, false, true),   // initial takeover
            (true, true, true, true),     // takeover reply to a live editor
            (true, true, false, true),    // explicit reactivation after a resign
            (false, true, true, true),    // layout or text sync while AppKit types
            (false, false, false, false), // held layout sync after blur resigned the editor
            (false, true, false, false),  // resigned before resignFirstResponder cleared `active`
            (false, false, true, false),  // parked, then refocused by someone else
        ] {
            assert_eq!(
                may_update_editor(explicit, active, first_responder),
                expected,
                "explicit {explicit}, active {active}, first responder {first_responder}",
            );
        }
    }

    #[test]
    fn a_late_update_without_an_overlay_reports_only_the_saved_revision() {
        let key = 3;
        save_revision(key, 5);
        for late in [true, false] {
            let result = refuse(key, late);
            assert_eq!(result.rev, 5);
            assert!(!result.active);
            assert!(result.snapshot.is_none() && result.conflict.is_none() && !result.composing);
        }
        destroy(key);
    }

    #[test]
    fn hide_rejects_a_matching_activation_even_if_it_arrives_first() {
        let key = 1;
        hide(key, false, Some("activation-1".into()), None);
        assert!(activation_cancelled(key, "activation-1"));
        assert!(!activation_cancelled(key, "activation-2"));
        assert!(!activation_cancelled(2, "activation-1"));
    }

    fn sync_active(
        webview: &Retained<WKWebView>,
        owner: WebviewWindow,
        mut state: SyncState,
    ) -> Result<SyncResult, String> {
        let mtm =
            MainThreadMarker::new().ok_or("AppKit composer must update on the main thread.")?;
        let window = webview.window().ok_or("Window is unavailable.")?;
        let key = Retained::as_ptr(&window) as usize;
        let root = window.contentView().ok_or("Window has no content view.")?;
        let bounds = root.bounds();
        let zoom = state.zoom.unwrap_or(1.0);
        let rect = state
            .rect
            .and_then(|rect| rect.in_content_view(zoom, bounds.size.height, root.isFlipped()));
        let Some(rect) = rect.filter(|_| window.isKeyWindow()) else {
            return Ok(refuse(key, state.activation_id.is_none()));
        };
        let overlay = if let Some(existing) = overlay(key) {
            existing
        } else {
            let overlay = Rc::new(Overlay::new(mtm, &root, owner, webview.clone(), saved_revision(key)));
            OVERLAYS.with_borrow_mut(|overlays| overlays.insert(key, overlay.clone()));
            overlay
        };
        let editor = &overlay.editor;
        if !editor.is_first_responder() {
            editor.ivars().tab_events.borrow_mut().clear();
        }
        editor.flush_pending_change();
        editor.ivars().syncing.set(true);
        if let Some(style) = state
            .style
            .or_else(|| overlay.style.get().map(|(style, _)| style))
        {
            overlay.apply_style(style, zoom, fade_seconds(state.fade_ms));
        }
        overlay.layout(NSRect::new(
            NSPoint::new(bounds.origin.x + rect.x, bounds.origin.y + rect.y),
            NSSize::new(rect.width, rect.height),
        ));
        if let Some(editable) = state.editable {
            if editor.isEditable() != editable {
                editor.setEditable(editable);
            }
        }
        if let Some(open) = state.popup_open {
            editor.ivars().popup_open.set(open);
        }
        if let Some(placeholder) = &state.placeholder {
            let placeholder = NSString::from_str(placeholder);
            if !editor
                .ivars()
                .placeholder
                .borrow()
                .isEqualToString(&placeholder)
            {
                editor.ivars().placeholder.replace(placeholder);
                editor.setNeedsDisplay(true);
            }
        }
        if let Some(help) = &state.accessibility_help {
            editor.set_accessibility_help(help);
        }
        let before = editor.ivars().rev.get();
        let reconciled =
            reconcile_submitted_clear(&mut state, before, editor.hasMarkedText(), || editor.snapshot());
        let applied = editor.sync_text(&state);
        editor.ivars().rev.synced(applied, &state);
        let merge_id = &editor.ivars().merge_id;
        merge_id.set(applied_merge_id(merge_id.get(), applied, &state));
        if state.reset_undo && !editor.hasMarkedText() {
            editor.reset_undo();
        }
        if reconciled && editor.ivars().rev.get() == before {
            // Changes emitted before reconciliation still describe the submitted draft.
            editor.reset_undo();
            editor.ivars().rev.advance(false);
        }
        editor.ivars().syncing.set(false);
        let conflict = (state.text.is_some() && !applied).then(|| Change {
            snapshot: editor.snapshot(),
            composing: editor.hasMarkedText(),
        });

        overlay.scroll.setHidden(false);
        let active = editor.is_first_responder()
            || (window.makeFirstResponder(Some(&**editor)) && editor.is_first_responder());
        editor.ivars().active.set(active);
        if let Some(id) = state.activation_id.as_ref().filter(|_| active) {
            editor.ivars().activation_id.replace(Some(id.clone()));
        }
        if !active {
            overlay.scroll.setHidden(true);
        }
        let undone = active && applied && state.undo.is_some_and(|direction| editor.undo(direction));
        let snapshot = (reconciled || undone).then(|| {
            editor.cancel_pending_change();
            Change {
                snapshot: editor.snapshot(),
                composing: editor.hasMarkedText(),
            }
        });
        refresh_composer_active();
        Ok(SyncResult {
            rev: editor.ivars().rev.get(),
            active,
            conflict,
            snapshot,
            composing: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn parked_overlay_revision_is_available_until_window_destruction() {
        let key = usize::MAX;
        assert_eq!(macos::saved_revision(key), 0);
        macos::save_revision(key, 7);
        assert_eq!(macos::saved_revision(key), 7);
        macos::save_revision(key, 8);
        assert_eq!(macos::hide(key, true, None, None).rev, 8);
        macos::destroy(key);
        assert_eq!(macos::saved_revision(key), 0);
    }

    #[test]
    fn pending_change_can_be_flushed_once_or_cancelled() {
        use std::cell::{Cell, RefCell};

        let pending = RefCell::new(Some(1));
        let invalidations = Cell::new(0);
        let emissions = Cell::new(0);
        let invalidate = |_| invalidations.set(invalidations.get() + 1);
        let emit = || emissions.set(emissions.get() + 1);
        finish_pending_change(&pending, invalidate, emit);
        finish_pending_change(&pending, invalidate, emit);
        assert_eq!((invalidations.get(), emissions.get()), (1, 1));
        pending.replace(Some(2));
        finish_pending_change(&pending, invalidate, || {});
        finish_pending_change(&pending, invalidate, emit);
        assert_eq!((invalidations.get(), emissions.get()), (2, 1));
    }

    #[test]
    fn colour_fade_duration_is_clamped_and_defaults_to_none() {
        assert_eq!(fade_seconds(None), 0.0);
        assert_eq!(fade_seconds(Some(200.0)), 0.2);
        assert_eq!(fade_seconds(Some(0.0)), 0.0);
        assert_eq!(fade_seconds(Some(-5.0)), 0.0);
        assert_eq!(fade_seconds(Some(60_000.0)), 1.0);
        assert_eq!(fade_seconds(Some(f64::NAN)), 0.0);
        assert_eq!(fade_seconds(Some(f64::INFINITY)), 0.0);
        let state: SyncState = serde_json::from_str(r#"{"active":true,"fadeMs":200}"#).unwrap();
        assert_eq!(fade_seconds(state.fade_ms), 0.2);
        let state: SyncState = serde_json::from_str(r#"{"active":true}"#).unwrap();
        assert_eq!(fade_seconds(state.fade_ms), 0.0);
    }

    #[test]
    fn only_a_colour_change_fades() {
        let style = SyncStyle {
            bg: [255.0, 255.0, 255.0, 1.0],
            fg: [0.0, 0.0, 0.0, 1.0],
            muted: [128.0, 128.0, 128.0, 1.0],
            caret: [0.0, 0.0, 0.0, 1.0],
            font_size: 14.0,
            line_height: 20.0,
            pad_top: 1.0,
            pad_right: 2.0,
            pad_bottom: 3.0,
            pad_left: 4.0,
            light: true,
        };
        let resized = SyncStyle {
            font_size: 16.0,
            pad_left: 8.0,
            ..style
        };
        let dark = SyncStyle {
            bg: [0.0, 0.0, 0.0, 1.0],
            ..style
        };
        let light_ink = SyncStyle {
            fg: [255.0, 255.0, 255.0, 1.0],
            ..style
        };
        assert!(style.same_colours(&resized));
        assert!(!style.same_colours(&dark));
        assert!(!style.same_colours(&light_ink));
    }

    #[test]
    fn line_metrics_center_extra_leading_and_keep_natural_height() {
        let (top, bottom, spacing) = line_metrics(25.6, 18.0, 16.0, 5.0);
        assert!((top - 19.8).abs() < 1e-9);
        assert!((bottom - 8.8).abs() < 1e-9);
        assert_eq!(18.0 + spacing, 25.6);
        assert_eq!(line_metrics(16.0, 18.0, 16.0, 5.0), (16.0, 5.0, 0.0));
    }

    #[test]
    fn placeholder_invalidation_only_tracks_visibility_transitions() {
        assert!(placeholder_needs_display(true, 1, false, 10));
        assert!(placeholder_needs_display(true, 0, true, 10));
        assert!(placeholder_needs_display(false, 0, false, 10));
        assert!(!placeholder_needs_display(false, 1, false, 10));
        assert!(!placeholder_needs_display(false, 0, true, 10));
        assert!(!placeholder_needs_display(false, 0, false, 0));
        assert!(!placeholder_needs_display(true, 0, false, 10));
    }

    #[test]
    fn scales_viewport_rect_in_either_coordinate_system() {
        let rect = SyncRect {
            x: 10.0,
            y: 20.0,
            width: 240.0,
            height: 50.0,
        };
        let flipped = rect.in_content_view(1.5, 600.0, true).unwrap();
        assert_eq!(
            (flipped.x, flipped.y, flipped.width, flipped.height),
            (15.0, 30.0, 360.0, 75.0)
        );
        let unflipped = rect.in_content_view(1.5, 600.0, false).unwrap();
        assert_eq!(unflipped.y, 495.0);
    }

    #[test]
    fn rejects_degenerate_and_nonfinite_geometry() {
        let rect = SyncRect {
            x: 0.0,
            y: 0.0,
            width: 3.0,
            height: 50.0,
        };
        assert!(rect.in_content_view(2.0, 600.0, false).is_none());
        let rect = SyncRect {
            width: 50.0,
            height: 0.0,
            ..rect
        };
        assert!(rect.in_content_view(1.0, 600.0, true).is_none());
        let rect = SyncRect {
            height: 4.0,
            ..rect
        };
        assert!(rect.in_content_view(f64::NAN, 600.0, true).is_none());
        assert!(rect.in_content_view(0.0, 600.0, true).is_none());
        assert!(SyncRect {
            x: f64::NAN,
            ..rect
        }
        .in_content_view(1.0, 600.0, true)
        .is_none());
    }

    #[test]
    fn revision_guard_protects_native_input_and_marked_text() {
        assert!(!should_apply_text(Some(4), 5, false, false));
        assert!(!should_apply_text(None, 5, false, false));
        assert!(should_apply_text(Some(5), 5, false, false));
        assert!(!should_apply_text(Some(5), 5, false, true));
        assert!(should_apply_text(None, 5, true, false));
    }

    #[test]
    fn forced_text_cannot_replace_an_active_marked_range() {
        assert!(!should_apply_text(Some(5), 5, true, true));
        assert!(!should_apply_text(None, 5, true, true));
    }

    #[test]
    fn a_stale_submitted_clear_keeps_newer_text_and_rebases_utf16_selection() {
        let mut state: SyncState = serde_json::from_value(serde_json::json!({
            "active": true, "text": "", "forceText": true,
            "expectedRev": 4, "submittedText": "😀 sent"
        }))
        .unwrap();
        let edited = || HideResult {
            text: "😀 sentnew".into(),
            selection_start: 8,
            selection_end: 10,
            rev: 5,
            ..HideResult::default()
        };
        assert!(!reconcile_submitted_clear(&mut state, 4, false, || panic!("current revision")));
        assert!(!reconcile_submitted_clear(&mut state, 5, true, || panic!("marked text")));
        assert_eq!(state.text.as_deref(), Some(""));
        assert!(reconcile_submitted_clear(&mut state, 5, false, edited));
        assert_eq!(state.text.as_deref(), Some("new"));
        assert_eq!((state.selection_start, state.selection_end), (Some(1), Some(3)));

        assert!(reconcile_submitted_clear(
            &mut state,
            6,
            false,
            || HideResult {
                text: "replacement".into(),
                selection_start: 11,
                selection_end: 11,
                rev: 6,
                ..HideResult::default()
            }
        ));
        assert_eq!(state.text.as_deref(), Some("replacement"));
        assert_eq!(state.selection_end, Some(11));
    }

    #[test]
    fn merge_id_is_claimed_only_by_an_applied_text_sync() {
        let state = |value| serde_json::from_value::<SyncState>(value).unwrap();
        let tagged =
            state(serde_json::json!({"active": true, "text": "go go!! file.txt", "mergeId": 3}));
        let untagged =
            state(serde_json::json!({"active": true, "text": "plain", "forceText": true}));
        let geometry = state(serde_json::json!({"active": true, "mergeId": 4}));
        assert_eq!(tagged.merge_id, Some(3));
        assert_eq!(untagged.merge_id, None);

        assert_eq!(applied_merge_id(Some(1), true, &tagged), Some(3));
        // Refused by AppKit (stale base or IME): the earlier acknowledgement stands.
        assert_eq!(applied_merge_id(Some(1), false, &tagged), Some(1));
        assert_eq!(applied_merge_id(None, false, &tagged), None);
        assert_eq!(applied_merge_id(Some(3), true, &untagged), None);
        assert_eq!(applied_merge_id(Some(3), false, &untagged), Some(3));
        assert_eq!(applied_merge_id(Some(3), true, &geometry), Some(3));

        let snapshot = |merge_id| HideResult {
            text: "a".into(),
            rev: 2,
            merge_id,
            ..HideResult::default()
        };
        assert_eq!(
            serde_json::to_value(snapshot(None)).unwrap(),
            serde_json::json!({"text": "a", "selectionStart": 0, "selectionEnd": 0, "rev": 2})
        );
        assert_eq!(serde_json::to_value(snapshot(Some(3))).unwrap()["mergeId"], 3);
        let change = Change {
            snapshot: snapshot(Some(3)),
            composing: false,
        };
        assert_eq!(serde_json::to_value(change).unwrap()["mergeId"], 3);
    }

    #[test]
    fn empty_overlay_release_keeps_undo_and_redo_actions() {
        assert!(can_release_overlay(true, false, false));
        assert!(!can_release_overlay(true, true, false));
        assert!(!can_release_overlay(true, false, true));
        assert!(!can_release_overlay(false, false, false));
    }

    #[test]
    fn sync_accepts_exact_accessibility_help_and_an_explicit_clear() {
        let help = "Enter to queue. Command Enter to steer. Shift Enter for a new line.";
        for (provided, expected) in [
            (serde_json::json!(help), Some(help)),
            (serde_json::json!(""), Some("")),
            (serde_json::Value::Null, None),
        ] {
            let state: SyncState = serde_json::from_value(serde_json::json!({
                "active": true, "accessibilityHelp": provided
            }))
            .unwrap();
            assert_eq!(state.accessibility_help.as_deref(), expected);
        }
    }

    #[test]
    fn prepares_only_active_non_ime_key_edits_with_an_advanced_revision() {
        assert!(should_prepare_key_edit(false, false, true, false, 4, 5));
        assert!(!should_prepare_key_edit(true, false, true, false, 4, 5));
        assert!(!should_prepare_key_edit(false, true, true, false, 4, 5));
        assert!(!should_prepare_key_edit(false, false, false, false, 4, 5));
        assert!(!should_prepare_key_edit(false, false, true, true, 4, 5));
        assert!(!should_prepare_key_edit(false, false, true, false, 4, 4));
        assert!(!should_prepare_key_edit(false, false, true, false, 5, 4));
    }

    #[test]
    fn folds_crlf_and_maps_utf16_offsets_even_after_astral_characters() {
        let mut snapshot = HideResult {
            text: "😀\r\nA\rB\r\nC".into(),
            selection_start: 4,
            selection_end: 9,
            rev: 3,
            ..HideResult::default()
        };
        snapshot.normalize_line_endings();
        assert_eq!(snapshot.text, "😀\nA\nB\nC");
        assert_eq!((snapshot.selection_start, snapshot.selection_end), (3, 7));
        assert_eq!(snapshot.rev, 3);
    }

    #[test]
    fn pasteboard_routing_distinguishes_images_finder_files_and_plain_text() {
        use std::path::PathBuf;
        let paths = |items: &[&str]| items.iter().map(PathBuf::from).collect::<Vec<_>>();
        let image = |text| paste_route(true, false, &[], text);

        assert_eq!(image(None), PasteRoute::ClipboardImage);
        assert_eq!(image(Some("  ")), PasteRoute::ClipboardImage);
        // Browser "Copy Image" adds its URL: the image wins.
        assert_eq!(image(Some("https://example.com/photo.png")), PasteRoute::ClipboardImage);
        assert_eq!(image(Some(" HTTP://x.io/a.jpg\n")), PasteRoute::ClipboardImage);
        assert_eq!(image(Some("data:image/png;base64,AAAA")), PasteRoute::ClipboardImage);
        // Spreadsheet cells, sentences and several URLs paste as text.
        assert_eq!(image(Some("A1\tB1\nA2\tB2")), PasteRoute::PlainText);
        assert_eq!(image(Some("See https://example.com/photo.png")), PasteRoute::PlainText);
        assert_eq!(image(Some("https://a.io https://b.io")), PasteRoute::PlainText);
        assert_eq!(image(Some("ftp://example.com/x.png")), PasteRoute::PlainText);
        // No image: a bare URL is plain text.
        assert_eq!(paste_route(false, false, &[], Some("https://example.com/photo.png")), PasteRoute::PlainText);
        assert_eq!(paste_route(false, false, &[], None), PasteRoute::PlainText);

        // Finder copies with a raster image attach every file and never the TIFF icon.
        let two = paths(&["/u/a.png", "/u/b.JPG"]);
        assert_eq!(paste_route(true, true, &two, None), PasteRoute::FilePaths(vec!["/u/a.png".into(), "/u/b.JPG".into()]));
        let mixed = paths(&["/u/README.md", "/u/shot1.png", "/u/shot2.heic"]);
        assert_eq!(
            paste_route(true, true, &mixed, Some("README.md")),
            PasteRoute::FilePaths(vec!["/u/README.md".into(), "/u/shot1.png".into(), "/u/shot2.heic".into()])
        );
        assert_eq!(paste_route(true, true, &paths(&["/u/README.md", "/u/spec.pdf"]), None), PasteRoute::PlainText);
        let docs = paths(&["/u/README.md", "/u/spec.pdf", "/u/diagram.svg"]);
        assert_eq!(paste_route(true, true, &docs, None), PasteRoute::PlainText);
        assert_eq!(paste_route(true, true, &[], None), PasteRoute::PlainText);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pasteboard_routing_shares_clipboard_file_url_paths_with_prompt_attachments() {
        use objc2::{msg_send, rc::Retained};
        use objc2_app_kit::{
            NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString,
            NSPasteboardTypeTIFF,
        };
        use objc2_foundation::{NSArray, NSData, NSString, NSURL};

        let board = NSPasteboard::pasteboardWithUniqueName();
        // SAFETY: Private pasteboard written and read with documented AppKit APIs.
        unsafe {
            let file_url_types = NSArray::from_slice(&[NSPasteboardTypeFileURL]);
            let image_types = NSArray::from_slice(&[NSPasteboardTypeTIFF, NSPasteboardTypePNG]);
            let route_board = || {
                let has_image = board.availableTypeFromArray(&image_types).is_some();
                let has_file_url = board.availableTypeFromArray(&file_url_types).is_some();
                let files = crate::prompt_attachments::clipboard_file_url_paths(&board);
                let text = board.stringForType(NSPasteboardTypeString).map(|t| t.to_string());
                paste_route(has_image, has_file_url, &files, text.as_deref())
            };
            let write_urls = |items: &[&str]| {
                board.clearContents();
                let urls: Vec<Retained<NSURL>> =
                    items.iter().map(|p| NSURL::fileURLWithPath(&NSString::from_str(p))).collect();
                let array = NSArray::from_retained_slice(&urls);
                let written: bool = msg_send![&*board, writeObjects: &*array];
                assert!(written);
            };

            write_urls(&["/tmp/p1.png", "/tmp/p2.png"]);
            assert_eq!(route_board(), PasteRoute::FilePaths(vec!["/tmp/p1.png".into(), "/tmp/p2.png".into()]));
            write_urls(&["/tmp/README.md", "/tmp/shot1.png", "/tmp/shot2.png"]);
            assert_eq!(
                route_board(),
                PasteRoute::FilePaths(vec!["/tmp/README.md".into(), "/tmp/shot1.png".into(), "/tmp/shot2.png".into()])
            );
            write_urls(&["/tmp/README.md", "/tmp/spec.pdf"]);
            assert_eq!(route_board(), PasteRoute::PlainText);

            let tiff = NSData::with_bytes(b"II*\0");
            for (text, expected) in [
                (Some("https://example.com/photo.png"), PasteRoute::ClipboardImage),
                (Some("A1\tB1\nA2\tB2"), PasteRoute::PlainText),
                (Some("See https://example.com/photo.png"), PasteRoute::PlainText),
                (Some(""), PasteRoute::ClipboardImage),
                (None, PasteRoute::ClipboardImage),
            ] {
                board.clearContents();
                assert!(board.setData_forType(Some(&tiff), NSPasteboardTypeTIFF));
                if let Some(text) = text {
                    assert!(board.setString_forType(&NSString::from_str(text), NSPasteboardTypeString));
                }
                assert_eq!(route_board(), expected, "text {text:?}");
            }
            board.clearContents();
            assert!(board.setString_forType(&NSString::from_str("https://example.com/photo.png"), NSPasteboardTypeString));
            assert_eq!(route_board(), PasteRoute::PlainText);

            let _: () = msg_send![&*board, releaseGlobally];
        }
    }
}
