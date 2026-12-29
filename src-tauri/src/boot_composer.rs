//! The main window's AppKit launch editor and its compare-and-swap handoff to WebKit.

use crate::app_updates::page_fallback::Unsent;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// Only the early NSWindow owns a launch draft. Commit transfers the keyboard,
/// but a nonempty draft still needs protection while the page loads its thread.
#[derive(Default)]
pub(crate) struct LaunchDraft(Mutex<DraftOwner>);

#[derive(Default)]
enum DraftOwner {
    #[default]
    None,
    Editor(usize),
    Detached(usize, String, Option<(u64, bool)>),
    Page(usize, String, u64, bool),
}

#[cfg(target_os = "macos")]
pub(crate) static LAUNCH_DRAFT: LaunchDraft = LaunchDraft(Mutex::new(DraftOwner::None));

impl LaunchDraft {
    pub(crate) fn install(&self, key: usize) {
        *self.0.lock().unwrap() = DraftOwner::Editor(key);
    }

    pub(crate) fn pending(&self) -> bool {
        !matches!(*self.0.lock().unwrap(), DraftOwner::None | DraftOwner::Page(_, _, _, false))
    }

    fn detach(&self, key: usize, token: &str) {
        let mut owner = self.0.lock().unwrap();
        if matches!(*owner, DraftOwner::Editor(k) if k == key) {
            *owner = DraftOwner::Detached(key, token.into(), None);
        }
    }

    pub(crate) fn commit(&self, key: usize, token: &str, order: u64, unsent: bool) {
        let mut owner = self.0.lock().unwrap();
        match &*owner {
            DraftOwner::Editor(k) if *k == key => {}
            DraftOwner::Detached(k, t, Some((last, value))) if *k == key && t == token && *last > order => {
                *owner = DraftOwner::Page(key, token.into(), *last, *value);
                return;
            }
            DraftOwner::Detached(k, t, _) if *k == key && t == token => {}
            _ => return,
        }
        *owner = DraftOwner::Page(key, token.into(), order, unsent);
    }

    pub(crate) fn report(&self, key: usize, token: &str, order: u64, unsent: bool) {
        let mut owner = self.0.lock().unwrap();
        match &mut *owner {
            DraftOwner::Detached(k, t, status) if *k == key && t == token => {
                if status.is_none_or(|(last, _)| order > last) {
                    *status = Some((order, unsent));
                }
            }
            DraftOwner::Page(k, t, last, value) if *k == key && t == token && order > *last => {
                *last = order;
                *value = unsent;
            }
            _ => {}
        }
    }

    pub(crate) fn acknowledge(&self, key: usize, token: &str) {
        let mut owner = self.0.lock().unwrap();
        if matches!(&*owner, DraftOwner::Page(k, t, ..) if *k == key && t == token) {
            *owner = DraftOwner::None;
        }
    }

    pub(crate) fn page_gone(&self) {
        let mut owner = self.0.lock().unwrap();
        match &mut *owner {
            DraftOwner::Page(..) => *owner = DraftOwner::None,
            DraftOwner::Detached(_, _, status) => *status = None,
            _ => {}
        }
    }

    pub(crate) fn unsent(&self, kept_text: impl FnOnce(usize) -> Option<String>) -> bool {
        self.unsent_text(kept_text).any()
    }

    /// Only the AppKit editor's text can be read. The page's field takes the keyboard with the
    /// handoff or the expiry, and reports no more than whether it holds text.
    pub(crate) fn unsent_text(&self, kept_text: impl FnOnce(usize) -> Option<String>) -> Unsent {
        let (key, detached) = match *self.0.lock().unwrap() {
            DraftOwner::None => return Unsent::Unreadable(false),
            DraftOwner::Page(_, _, _, unsent) | DraftOwner::Detached(_, _, Some((_, unsent))) => {
                return Unsent::Unreadable(unsent);
            }
            DraftOwner::Editor(key) => (key, false),
            DraftOwner::Detached(key, _, None) => (key, true),
        };
        // Do not hold the ownership lock while calling AppKit.
        // Only an empty editor we can read and lock can skip the update warning.
        let Some(text) = kept_text(key) else { return Unsent::Unreadable(false) };
        let blank = text.trim().is_empty();
        if detached {
            Unsent::Unreadable(!blank)
        } else if blank {
            Unsent::Nothing
        } else {
            Unsent::Text(text)
        }
    }

    pub(crate) fn release(&self, key: usize) {
        // Appearance teardown runs for other windows too.
        let mut owner = self.0.lock().unwrap();
        if matches!(*owner, DraftOwner::Editor(k) | DraftOwner::Detached(k, ..) | DraftOwner::Page(k, ..) if k == key) {
            *owner = DraftOwner::None;
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Preferences {
    zoom: f64,
    light: bool,
    sidebar_collapsed: bool,
    inspector_closed: bool,
    sidebar: Option<f64>,
    inspector: Option<f64>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            light: false,
            sidebar_collapsed: false,
            inspector_closed: false,
            sidebar: None,
            inspector: None,
        }
    }
}

impl Preferences {
    #[cfg(target_os = "macos")]
    fn normalized(mut self) -> Self {
        self.zoom = if (0.8..=1.6).contains(&self.zoom) {
            (self.zoom * 10.0).round() / 10.0
        } else {
            1.0
        };
        self.sidebar = self.sidebar.filter(|value| (190.0..=440.0).contains(value));
        self.inspector = self
            .inspector
            .filter(|value| (270.0..=10_000.0).contains(value));
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    card: Rect,
    editor: Rect,
}

impl Layout {
    /// The boot HTML's columns and box model, in CSS pixels until the final point conversion.
    fn new(width: f64, height: f64, preferences: Preferences) -> Self {
        let zoom = preferences.zoom;
        let viewport = width / zoom;
        let (mut left, mut right, padding, minimum) = if viewport >= 1450.0 {
            (250.0, 330.0, 30.0, 420.0)
        } else if viewport > 1100.0 {
            (235.0, 302.0, 30.0, 420.0)
        } else if viewport > 920.0 {
            (205.0, 270.0, 20.0, 365.0)
        } else if viewport > 650.0 {
            (195.0, 8.0, 20.0, 330.0)
        } else {
            (58.0, 0.0, 12.0, 330.0)
        };
        let inspector_column = !preferences.inspector_closed && viewport > 920.0;
        let bottom = if preferences.sidebar_collapsed || viewport <= 650.0 {
            0.0
        } else {
            8.0
        };
        if preferences.sidebar_collapsed {
            left = 0.0;
        } else if viewport > 650.0
            && (preferences.sidebar.is_some() || preferences.inspector.is_some())
        {
            let inspector_guess = if inspector_column {
                preferences.inspector.unwrap_or(right)
            } else {
                0.0
            };
            let room = (viewport - inspector_guess - minimum).floor();
            left = preferences
                .sidebar
                .unwrap_or(left)
                .clamp(190.0, room.clamp(190.0, 440.0))
                .round();
        }
        if preferences.inspector_closed || viewport <= 920.0 {
            right = if bottom == 0.0 { 0.0 } else { 8.0 };
        } else if let Some(saved) = preferences.inspector {
            let room = (viewport - left - minimum).floor();
            let low = room.clamp(1.0, 270.0);
            right = saved.clamp(low, room.clamp(low, 10_000.0)).round();
        }
        let available = (viewport - left - right - 2.0 * padding).max(0.0);
        let card_width = available.min(890.0);
        let card_x = left + padding + (available - card_width) / 2.0;
        let editor_height = (3.2_f64 * 16.0 + 22.0).max(60.0);
        let editor = Rect {
            x: (card_x + 8.0) * zoom,
            y: height - (bottom + 75.0 + editor_height) * zoom,
            width: (card_width - 188.0).max(0.0) * zoom,
            height: editor_height * zoom,
        };
        Self {
            card: Rect {
                x: card_x * zoom,
                y: editor.y - 8.0 * zoom,
                width: card_width * zoom,
                height: (editor_height + 66.0) * zoom,
            },
            editor,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Direction {
    #[default]
    None,
    Forward,
    Backward,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
struct Selection {
    start: usize,
    end: usize,
    direction: Direction,
}

#[derive(Clone, Copy, Debug, Default)]
struct Edit {
    #[cfg(target_os = "macos")]
    update_locked: bool,
    revision: u64,
    selection: Selection,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    send_queued: bool,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    new_task_queued: bool,
}

impl Edit {
    fn revise(&mut self) {
        self.revision += 1;
    }

    fn select(&mut self, start: usize, length: usize) {
        let end = start.saturating_add(length);
        let previous = self.selection;
        if (start, end) == (previous.start, previous.end) {
            return;
        }
        // Cocoa supplies the UTF-16 range in document order. Its fixed edge across
        // a drag or Shift-selection tells us which end is the moving caret.
        let anchor = if previous.direction == Direction::Backward {
            previous.end
        } else {
            previous.start
        };
        let direction = if length == 0 {
            Direction::None
        } else if end == anchor || (end == previous.end && start != previous.start) {
            Direction::Backward
        } else {
            Direction::Forward
        };
        self.selection = Selection {
            start,
            end,
            direction,
        };
        self.revise();
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    token: String,
    revision: u64,
    text: String,
    #[serde(flatten)]
    selection: Selection,
    focused: bool,
    send_queued: bool,
    new_task_queued: bool,
    composing: bool,
    detached: bool,
}

impl Snapshot {
    fn normalize_line_endings(&mut self) {
        if !self.text.contains('\r') {
            return;
        }
        // HTMLTextAreaElement folds CRLF into LF. Map the native UTF-16 offsets
        // through that collapse before the webview applies the range.
        let mut units = self.text.encode_utf16().peekable();
        let mut index = 0;
        let mut removed_start = 0;
        let mut removed_end = 0;
        while let Some(unit) = units.next() {
            if unit == 13 && units.peek() == Some(&10) {
                removed_start += usize::from(index < self.selection.start);
                removed_end += usize::from(index < self.selection.end);
            }
            index += 1;
        }
        self.selection.start -= removed_start;
        self.selection.end -= removed_end;
        self.text = self.text.replace("\r\n", "\n").replace('\r', "\n");
    }
}

#[derive(Debug, Serialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Commit {
    committed: bool,
    launch_new_task_at: Option<i64>,
    snapshot: Option<Snapshot>,
}

fn can_commit(
    token: &str,
    revision: u64,
    staged_token: &str,
    staged_revision: u64,
    composing: bool,
    update_locked: bool,
) -> bool {
    token == staged_token && revision == staged_revision && !composing && !update_locked
}

#[derive(Debug, PartialEq, Eq)]
enum Expiry<T> {
    Inactive,
    Retry,
    Detach(T),
}

fn expiry_action<T>(active: Option<T>, update_locked: bool, is_composing: impl FnOnce(&T) -> bool) -> Expiry<T> {
    match active {
        Some(active) if update_locked || is_composing(&active) => Expiry::Retry,
        Some(active) => Expiry::Detach(active),
        None => Expiry::Inactive,
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos::{attach, commit, destroy, install_and_show, keep_below, kept_text, lock_for_update, read};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::app_updates::page_fallback::EditorLock;
    use objc2::{
        define_class, msg_send,
        encode::{Encoding, RefEncode},
        rc::Retained,
        runtime::{AnyClass, NSObjectProtocol},
        sel, DefinedClass, MainThreadMarker, MainThreadOnly,
    };
    use objc2_app_kit::{
        NSAccessibility, NSApplication, NSAutoresizingMaskOptions, NSColor, NSEvent,
        NSEventModifierFlags, NSFont, NSSelectionAffinity, NSTextInputClient, NSTextView, NSView,
        NSViewLayerContentsRedrawPolicy, NSWindow, NSWindowOrderingMode,
    };
    use objc2_foundation::{ns_string, NSPoint, NSRange, NSRect, NSSize, NSString, NSUserDefaults};
    use objc2_web_kit::WKWebView;
    use std::{
        cell::{Cell, OnceCell, RefCell},
        time::Duration,
    };
    use tauri::{webview::PlatformWebview, AppHandle, Manager, Window};

    const WIDTH_SIZABLE: NSAutoresizingMaskOptions = NSAutoresizingMaskOptions::ViewWidthSizable;
    const SAFETY_TIMEOUT: Duration = Duration::from_secs(8);
    const COMPOSITION_RECHECK: Duration = Duration::from_millis(100);
    // Hardware key codes are layout independent, like DOM KeyboardEvent.code.
    const KEY_N: u16 = 45;
    const KEY_ESCAPE: u16 = 53;
    const KEY_RETURN: u16 = 36;
    const KEY_KEYPAD_ENTER: u16 = 76;

    define_class!(
        // SAFETY: The view lives on the AppKit main thread and all overrides use NSTextView's ABI.
        #[unsafe(super(NSTextView))]
        #[name = "PandaCodeBootTextView"]
        #[ivars = Cell<Edit>]
        struct Editor;

        impl Editor {
            #[unsafe(method(acceptsFirstMouse:))]
            fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool { true }

            #[unsafe(method(performKeyEquivalent:))]
            fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
                (!self.ivars().get().update_locked && self.handle_command(event)) || unsafe { msg_send![super(self), performKeyEquivalent: event] }
            }

            #[unsafe(method(keyDown:))]
            fn key_down(&self, event: &NSEvent) {
                // Escape normally makes a queued message editable again.
                if self.ivars().get().update_locked || self.handle_command(event) {
                    return;
                }
                let modifiers = event.modifierFlags().intersection(
                    NSEventModifierFlags::Shift | NSEventModifierFlags::Command |
                    NSEventModifierFlags::Control | NSEventModifierFlags::Option
                );
                if !self.hasMarkedText() {
                    match (event.keyCode(), modifiers) {
                        (KEY_RETURN | KEY_KEYPAD_ENTER, _) if modifiers == NSEventModifierFlags::Shift => {
                            if self.isEditable() {
                                // SAFETY: NSTextView implements the standard AppKit text action.
                                unsafe { let _: () = msg_send![self, insertNewline: None::<&objc2::runtime::AnyObject>]; }
                            }
                            return;
                        }
                        (KEY_RETURN | KEY_KEYPAD_ENTER, _) if modifiers.is_empty() => {
                            if !self.ivars().get().send_queued && !self.string().to_string().trim().is_empty() {
                                self.update(|edit| edit.send_queued = true);
                                self.setEditable(false);
                            }
                            return;
                        }
                        (KEY_ESCAPE, _) if modifiers.is_empty() && self.ivars().get().send_queued => {
                            self.update(|edit| edit.send_queued = false);
                            self.setEditable(true);
                            return;
                        }
                        _ => {}
                    }
                }
                // AppKit handles marked text, pointer and keyboard selection, and normal edits.
                let revision = self.ivars().get().revision;
                let was_marked = self.hasMarkedText();
                unsafe { let _: () = msg_send![super(self), keyDown: event]; }
                if !was_marked && !self.hasMarkedText() && self.ivars().get().revision > revision
                    && self.window().is_some_and(|window| window.isKeyWindow()
                        && window.firstResponder().is_some_and(|responder|
                            std::ptr::eq(Retained::as_ptr(&responder).cast::<Editor>(), self)))
                {
                    self.prepare_edit_presentation();
                }
            }

            #[unsafe(method(didChangeText))]
            fn did_change_text(&self) {
                self.update(|_| {});
                unsafe { msg_send![super(self), didChangeText] }
            }

            #[unsafe(method(setSelectedRange:affinity:stillSelecting:))]
            fn set_selected_range(&self, range: NSRange, affinity: NSSelectionAffinity, selecting: bool) {
                unsafe { msg_send![super(self), setSelectedRange: range, affinity: affinity, stillSelecting: selecting] }
                self.track_selection();
            }

            #[unsafe(method(becomeFirstResponder))]
            fn become_first_responder(&self) -> bool {
                self.update(|_| {});
                unsafe { msg_send![super(self), becomeFirstResponder] }
            }

            #[unsafe(method(resignFirstResponder))]
            fn resign_first_responder(&self) -> bool {
                self.update(|_| {});
                unsafe { msg_send![super(self), resignFirstResponder] }
            }
        }
    );

    impl Editor {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(Cell::default());
            // SAFETY: Standard NSTextView init on the main thread. Optional traits below
            // take NSInteger and are available only on the macOS versions that answer them.
            let editor: Retained<Self> = unsafe {
                let view: Retained<Self> = msg_send![super(this), initWithFrame: NSRect::ZERO];
                if view.respondsToSelector(sel!(setWritingToolsBehavior:)) {
                    let _: () = msg_send![&*view, setWritingToolsBehavior: -1_isize];
                    // NSWritingToolsBehaviorNone
                }
                // NSTextInputTraitTypeNo
                if view.respondsToSelector(sel!(setSpellCheckingType:)) {
                    let _: () = msg_send![&*view, setSpellCheckingType: 1_isize];
                }
                if view.respondsToSelector(sel!(setGrammarCheckingType:)) {
                    let _: () = msg_send![&*view, setGrammarCheckingType: 1_isize];
                }
                if view.respondsToSelector(sel!(setInlinePredictionType:)) {
                    let _: () = msg_send![&*view, setInlinePredictionType: 1_isize];
                }
                view
            };
            editor.setRichText(false);
            editor.setImportsGraphics(false);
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
            editor.setDrawsBackground(false);
            editor.setHorizontallyResizable(false);
            editor.setVerticallyResizable(true);
            editor.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
            editor.setAutoresizingMask(WIDTH_SIZABLE);
            // SAFETY: This is the text container owned by the newly initialized NSTextView.
            if let Some(container) = unsafe { editor.textContainer() } {
                container.setWidthTracksTextView(true);
                container.setLineFragmentPadding(0.0);
            }
            editor
        }

        // As in the live composer, resolve glyph and caret geometry and commit
        // this layer without waiting for the next potentially busy WebKit frame.
        fn prepare_edit_presentation(&self) {
            // SAFETY: Both objects belong to this main-thread NSTextView.
            if let (Some(layout), Some(container)) = unsafe { (self.layoutManager(), self.textContainer()) } {
                layout.ensureLayoutForTextContainer(&container);
            }
            self.updateInsertionPointStateAndRestartTimer(true);
            if let Some(layer) = self.layer() {
                // SAFETY: AppKit owns this CALayer. Both selectors take no arguments.
                unsafe {
                    let _: () = msg_send![&*layer, setNeedsDisplay];
                    let _: () = msg_send![&*layer, displayIfNeeded];
                }
            } else {
                self.setNeedsDisplay(true);
                self.displayIfNeeded();
            }
            if let Some(transaction) = AnyClass::get(c"CATransaction") {
                // SAFETY: +flush is a public, no-argument class method.
                unsafe { let _: () = msg_send![transaction, flush]; }
            }
            if crate::boot_trace_on() {
                static FIRST_DRAW: std::sync::Once = std::sync::Once::new();
                FIRST_DRAW.call_once(|| crate::boot_mark("first_key_draw"));
            }
        }

        fn handle_command(&self, event: &NSEvent) -> bool {
            let modifiers = event.modifierFlags();
            if !modifiers.contains(NSEventModifierFlags::Command)
                || modifiers
                    .intersects(NSEventModifierFlags::Option | NSEventModifierFlags::Control)
            {
                return false;
            }
            if event.keyCode() == KEY_N {
                crate::tray::launch_new_task();
                self.update(|edit| edit.new_task_queued = true);
                return true;
            }
            let Some(key) = event.charactersIgnoringModifiers() else {
                return false;
            };
            let shift = modifiers.contains(NSEventModifierFlags::Shift);
            // SAFETY: The standalone NSTextView supports these AppKit Edit actions.
            // They normally come from the menu, which is installed after first paint.
            unsafe {
                match key.to_string().to_ascii_lowercase().as_str() {
                    "a" if !shift => self.selectAll(None),
                    "c" if !shift => self.copy(None),
                    "x" if !shift => {
                        if self.isEditable() {
                            self.cut(None);
                        }
                    }
                    "v" if !shift => {
                        if self.isEditable() {
                            self.pasteAsPlainText(None);
                        }
                    }
                    "z" => {
                        if let Some(undo) = self.undoManager().filter(|_| self.isEditable()) {
                            if shift {
                                undo.redo();
                            } else {
                                undo.undo();
                            }
                        }
                    }
                    _ => return false,
                }
            }
            true
        }

        fn update(&self, change: impl FnOnce(&mut Edit)) {
            let mut edit = self.ivars().get();
            change(&mut edit);
            edit.revise();
            self.ivars().set(edit);
        }

        fn track_selection(&self) {
            let range = self.selectedRange();
            let mut edit = self.ivars().get();
            edit.select(range.location, range.length);
            self.ivars().set(edit);
        }

        fn style(&self, preferences: Preferences) {
            let zoom = preferences.zoom;
            let ink = if preferences.light {
                0x242423
            } else {
                0xe2e2e2
            };
            self.setFont(Some(&NSFont::systemFontOfSize(16.0 * zoom)));
            self.setTextColor(Some(&color(ink)));
            self.setInsertionPointColor(Some(&color(ink)));
            self.setTextContainerInset(NSSize::new(16.0 * zoom, 16.0 * zoom));
            // SAFETY: These are the public CGFloat style accessors from AppKit.
            unsafe {
                let paragraph: Retained<objc2::runtime::AnyObject> =
                    msg_send![objc2::class!(NSMutableParagraphStyle), new];
                let _: () = msg_send![&*paragraph, setMinimumLineHeight: 25.6 * zoom];
                let _: () = msg_send![&*paragraph, setMaximumLineHeight: 25.6 * zoom];
                let _: () = msg_send![self, setDefaultParagraphStyle: &*paragraph];
            }
        }
    }

    #[derive(Default)]
    struct Plate {
        editor: OnceCell<Retained<Editor>>,
        scroll: OnceCell<Retained<NSView>>,
        card: OnceCell<Retained<NSView>>,
        preferences: Cell<Preferences>,
        layout: Cell<Option<Layout>>,
    }

    define_class!(
        // SAFETY: The overlay is a main-thread-only AppKit view with standard NSView overrides.
        #[unsafe(super(NSView))]
        #[name = "PandaCodeBootComposer"]
        #[ivars = Plate]
        struct Overlay;

        impl Overlay {
            #[unsafe(method(isFlipped))]
            fn is_flipped(&self) -> bool { true }

            #[unsafe(method(wantsUpdateLayer))]
            fn wants_update_layer(&self) -> bool { true }

            #[unsafe(method(updateLayer))]
            fn update_layer(&self) {
                // Cover the unpainted web view with a solid layer, without drawing pixels
                // into a window-sized backing store.
                if let Some(layer) = self.layer() {
                    let paper = paper(self.ivars().preferences.get());
                    // SAFETY: CALayer retains the CGColor returned by this live NSColor.
                    unsafe { let _: () = msg_send![&*layer, setBackgroundColor: cg_color(&paper)]; }
                }
            }

            #[unsafe(method(resizeSubviewsWithOldSize:))]
            fn resize_subviews(&self, _old_size: NSSize) {
                self.layout_for(self.bounds().size, false);
            }

            #[unsafe(method(viewDidChangeBackingProperties))]
            fn backing_changed(&self) {
                unsafe { msg_send![super(self), viewDidChangeBackingProperties] }
                if let Some(editor) = self.ivars().editor.get() {
                    editor.update(|_| {});
                }
                self.layout_for(self.bounds().size, false);
            }
        }
    );

    impl Overlay {
        fn new(
            mtm: MainThreadMarker,
            frame: NSRect,
            size: NSSize,
            preferences: Preferences,
        ) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(Plate::default());
            // SAFETY: NSView's standard frame initializer, with initialized Rust ivars.
            let overlay: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
            overlay.ivars().preferences.set(preferences);
            overlay.setLayerContentsRedrawPolicy(NSViewLayerContentsRedrawPolicy::OnSetNeedsDisplay);
            overlay.setWantsLayer(true);
            overlay.updateLayer();
            let card = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
            // SAFETY: CALayer is available with AppKit. Assign it before enabling layer
            // hosting. This view has no AppKit children; the editor is its sibling.
            let layer: Retained<_> = unsafe { msg_send![objc2::class!(CALayer), new] };
            card.setLayer(Some(&layer));
            card.setWantsLayer(true);
            let editor = Editor::new(mtm);
            // SAFETY: NSScrollView inherits NSView. These public accessors keep the
            // standalone text view clipped while allowing its caret to scroll into view.
            let scroll: Retained<NSView> = unsafe {
                let allocated: objc2::rc::Allocated<NSView> =
                    msg_send![objc2::class!(NSScrollView), alloc];
                let scroll: Retained<NSView> = msg_send![allocated, initWithFrame: NSRect::ZERO];
                let _: () = msg_send![&*scroll, setDrawsBackground: false];
                let _: () = msg_send![&*scroll, setDocumentView: &*editor];
                scroll
            };
            overlay.addSubview(&card);
            overlay.addSubview(&scroll);
            overlay
                .setAutoresizingMask(WIDTH_SIZABLE | NSAutoresizingMaskOptions::ViewHeightSizable);
            editor.style(preferences);
            let _ = overlay.ivars().editor.set(editor);
            let _ = overlay.ivars().scroll.set(scroll);
            let _ = overlay.ivars().card.set(card);
            overlay.layout_for(size, false);
            overlay
        }

        fn editor(&self) -> &Editor {
            self.ivars().editor.get().expect("initialized boot editor")
        }

        fn layout_for(&self, size: NSSize, restyle: bool) {
            let Some(scroll) = self.ivars().scroll.get() else {
                return;
            };
            let layout = Layout::new(size.width, size.height, self.ivars().preferences.get());
            if self.ivars().layout.replace(Some(layout)) != Some(layout) {
                scroll.setFrame(rect(layout.editor));
                let editor = self.editor();
                // SAFETY: The stored NSView is the NSScrollView created in Overlay::new.
                let content: NSSize = unsafe { msg_send![&**scroll, contentSize] };
                editor.setMinSize(content);
                editor.setFrameSize(NSSize::new(
                    content.width,
                    editor.frame().size.height.max(layout.editor.height),
                ));
                editor.update(|_| {});
            } else if !restyle {
                return;
            }
            self.style_card(layout);
        }

        fn style_card(&self, layout: Layout) {
            let card = self.ivars().card.get().expect("initialized boot card");
            let Some(layer) = card.layer() else { return };
            let preferences = self.ivars().preferences.get();
            let (fill, border, ink) = if preferences.light {
                (0xf8f8f8, 0xe2e2e2, 0x242423)
            } else {
                (0x1d1d1d, 0x2b2b2b, 0xe2e2e2)
            };
            let zoom = preferences.zoom;
            // Convert from the overlay's flipped coordinates to the card layer's local
            // coordinates. The scroll view keeps its original frame in the overlay.
            let well_rect = Rect {
                x: layout.editor.x - layout.card.x,
                y: layout.card.height - (layout.editor.y - layout.card.y) - layout.editor.height,
                ..layout.editor
            };
            // A CALayer border sits inside its frame; include the old stroke's outer half.
            let outset = 4.0 * zoom;
            let focus_rect = Rect {
                x: well_rect.x - outset,
                y: well_rect.y - outset,
                width: well_rect.width + 2.0 * outset,
                height: well_rect.height + 2.0 * outset,
            };
            without_animation(|| {
                card.setFrame(rect(layout.card));
                layer.setBounds(card.bounds());
                layer.setCornerRadius(16.0 * zoom);
                layer.setBorderWidth(zoom);
                // SAFETY: We own this hosted layer tree and the new decoration layers.
                let (focus, well): (Retained<_>, Retained<_>) = unsafe {
                    let _: () = msg_send![&*layer, setBorderColor: cg_color(&color(border))];
                    let _: () = msg_send![&*layer, setBackgroundColor: cg_color(&color(fill))];
                    layer.setSublayers(None);
                    (
                        msg_send![objc2::class!(CALayer), new],
                        msg_send![objc2::class!(CALayer), new],
                    )
                };
                layer.addSublayer(&focus);
                focus.setFrame(rect(focus_rect));
                focus.setBorderWidth(2.0 * zoom);
                focus.addSublayer(&well);
                well.setFrame(NSRect::new(NSPoint::new(outset, outset), rect(well_rect).size));
                // SAFETY: The layer setters retain the colors before the NSColors go away.
                unsafe {
                    let _: () = msg_send![&*focus, setBorderColor: cg_color(&color(ink))];
                    let _: () = msg_send![&*well, setBackgroundColor: cg_color(&paper(preferences))];
                }
            });
        }

        fn apply_preferences(&self, preferences: Preferences, size: NSSize) {
            let changed = self.ivars().preferences.replace(preferences) != preferences;
            if changed {
                self.editor().style(preferences);
                self.editor().update(|_| {});
                without_animation(|| self.updateLayer());
            }
            self.layout_for(size, changed);
        }

        fn tear_down(&self) {
            self.removeFromSuperview();
            self.editor().setString(ns_string!(""));
            if let Some(scroll) = self.ivars().scroll.get() {
                // SAFETY: This NSView is the NSScrollView created in Overlay::new.
                unsafe { let _: () = msg_send![&**scroll, setDocumentView: None::<&NSView>]; }
                scroll.removeFromSuperview();
            }
            if let Some(card) = self.ivars().card.get() {
                card.removeFromSuperview();
                if let Some(layer) = card.layer() {
                    // SAFETY: These are only the decoration layers installed by style_card.
                    unsafe { layer.setSublayers(None) };
                }
                card.setLayer(None);
                card.setWantsLayer(false);
            }
            self.setLayer(None);
            self.setWantsLayer(false);
        }
    }

    fn rect(rect: Rect) -> NSRect {
        NSRect::new(
            NSPoint::new(rect.x, rect.y),
            NSSize::new(rect.width, rect.height),
        )
    }

    fn color(rgb: u32) -> Retained<NSColor> {
        let channel = |shift: u32| ((rgb >> shift) & 0xff) as f64 / 255.0;
        NSColor::colorWithSRGBRed_green_blue_alpha(channel(16), channel(8), channel(0), 1.0)
    }

    fn paper(preferences: Preferences) -> Retained<NSColor> {
        color(if preferences.light { 0xffffff } else { 0x151515 })
    }

    // The CGColor accessors are feature-gated in the bindings. Use their public
    // Objective-C selectors with the exact opaque CF pointer type.
    enum CGColor {}

    // SAFETY: The SDK encodes CGColorRef as a pointer to the opaque CGColor struct.
    unsafe impl RefEncode for CGColor {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGColor", &[]));
    }

    fn cg_color(color: &NSColor) -> *const CGColor {
        // SAFETY: These are sRGB NSColors, which support the public CGColor getter.
        // Callers use the borrowed result immediately in a retaining layer setter.
        unsafe { msg_send![color, CGColor] }
    }

    #[derive(Clone)]
    struct Active {
        token: String,
        overlay: Retained<Overlay>,
        window: Retained<NSWindow>,
        webview: Retained<WKWebView>,
    }

    impl Active {
        fn snapshot(&self) -> Snapshot {
            let editor = self.overlay.editor();
            editor.track_selection();
            let edit = editor.ivars().get();
            let focused = self.window.firstResponder().is_some_and(|responder| {
                Retained::as_ptr(&responder).cast::<()>() == (editor as *const Editor).cast::<()>()
            });
            let mut snapshot = Snapshot {
                token: self.token.clone(),
                revision: edit.revision,
                text: editor.string().to_string(),
                selection: edit.selection,
                focused,
                send_queued: edit.send_queued,
                new_task_queued: edit.new_task_queued,
                composing: editor.hasMarkedText(),
                detached: false,
            };
            snapshot.normalize_line_endings();
            snapshot
        }

        fn refresh(&self, preferences: Preferences) {
            // SAFETY: WKWebView is retained on this thread; page zoom is public macOS 11+ API.
            let zoom = unsafe {
                if self.webview.respondsToSelector(sel!(setPageZoom:)) {
                    if self.webview.pageZoom() != preferences.zoom {
                        self.webview.setPageZoom(preferences.zoom);
                    }
                    self.webview.pageZoom()
                } else {
                    1.0
                }
            };
            self.overlay.apply_preferences(
                Preferences {
                    zoom,
                    ..preferences
                },
                self.webview.bounds().size,
            );
        }

        fn remove(&self, force: bool) -> bool {
            without_animation(|| {
                if !self.window.makeFirstResponder(Some(&self.webview)) && !force {
                    self.window.makeFirstResponder(Some(self.overlay.editor()));
                    return false;
                }
                self.window.setInitialFirstResponder(Some(&self.webview));
                self.overlay.tear_down();
                true
            })
        }
    }

    #[derive(Clone)]
    enum Boot {
        Active(Active),
        Detached(Snapshot),
    }

    thread_local! {
        /// Only the early workspace window can own this slot. Once detached, only its draft
        /// remains for a late page to recover. The safety timeout waits for marked text to settle.
        static BOOT: RefCell<Option<(usize, Boot)>> = const { RefCell::new(None) };
    }

    fn get(key: usize) -> Option<Boot> {
        BOOT.with_borrow(|boot| {
            boot.as_ref()
                .filter(|(owner, _)| *owner == key)
                .map(|(_, boot)| boot.clone())
        })
    }

    fn forget(key: usize) {
        BOOT.with_borrow_mut(|boot| {
            if boot.as_ref().is_some_and(|(owner, _)| *owner == key) {
                *boot = None;
            }
        });
    }

    fn finish_removal(key: usize, active: Active) {
        forget(key);
        drop(active);
        crate::memory::release_after_boot();
    }

    pub(crate) fn destroy(key: usize) {
        if let Some(Boot::Active(active)) = get(key) {
            without_animation(|| {
                active.window.setInitialFirstResponder(None);
                active.window.makeFirstResponder(None);
                active.overlay.tear_down();
            });
            finish_removal(key, active);
        } else {
            forget(key);
        }
        LAUNCH_DRAFT.release(key);
    }

    fn without_animation<T>(work: impl FnOnce() -> T) -> T {
        let Some(transaction) = AnyClass::get(c"CATransaction") else {
            return work();
        };
        // SAFETY: These are CATransaction's public class methods and the transaction is
        // balanced on the AppKit main thread around the responder and hierarchy changes.
        unsafe {
            let _: () = msg_send![transaction, begin];
            let _: () = msg_send![transaction, setDisableActions: true];
            let result = work();
            let _: () = msg_send![transaction, commit];
            result
        }
    }

    fn saved_preferences() -> Preferences {
        NSUserDefaults::standardUserDefaults()
            .stringForKey(ns_string!("PandaCodeBootComposer"))
            .and_then(|json| serde_json::from_str::<Preferences>(&json.to_string()).ok())
            .unwrap_or_default()
            .normalized()
    }

    fn remember(preferences: Preferences) {
        let Ok(json) = serde_json::to_string(&preferences) else {
            return;
        };
        // SAFETY: This is a property-list NSString under PandaCode's application preference key.
        unsafe {
            NSUserDefaults::standardUserDefaults().setObject_forKey(
                Some(&NSString::from_str(&json)),
                ns_string!("PandaCodeBootComposer"),
            );
        }
    }

    /// Tao queues set_size and set_position even on the main thread. Fit the
    /// outer frame in AppKit points synchronously, before sizing the editor.
    fn fit_before_show(window: &NSWindow, mtm: MainThreadMarker) {
        let Some(screen) = window.screen().or_else(|| objc2_app_kit::NSScreen::mainScreen(mtm)) else { return };
        let work = screen.visibleFrame();
        let frame = window.frame();
        let width = frame.size.width.min(work.size.width);
        let height = frame.size.height.min(work.size.height);
        if width != frame.size.width || height != frame.size.height {
            let origin = NSPoint::new(
                work.origin.x + ((work.size.width - width) / 2.0).floor(),
                work.origin.y + ((work.size.height - height) / 2.0).floor(),
            );
            window.setFrame_display(NSRect::new(origin, NSSize::new(width, height)), false);
        }
    }

    pub(crate) fn install_and_show(window: &Window) -> tauri::Result<()> {
        let mtm = MainThreadMarker::new().ok_or(tauri::Error::InvalidWindowHandle)?;
        let app = window.app_handle();
        let native = window.ns_window()?;
        let key = native as usize;
        // A native-only window may be destroyed before appearance::setup
        // installs the webview's teardown handler.
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                LAUNCH_DRAFT.release(key);
            }
        });
        // SAFETY: Tauri owns this NSWindow throughout this main-thread call.
        let window = unsafe { native.cast::<NSWindow>().as_ref() }
            .ok_or(tauri::Error::InvalidWindowHandle)?;
        fit_before_show(window, mtm);
        let root = window.contentView().ok_or(tauri::Error::InvalidWindowHandle)?;
        let bounds = root.bounds();
        let overlay = Overlay::new(mtm, bounds, bounds.size, saved_preferences());
        root.addSubview(&overlay);
        window.setInitialFirstResponder(Some(overlay.editor()));
        if window.makeFirstResponder(Some(overlay.editor())) {
            LAUNCH_DRAFT.install(key);
            crate::boot_mark("boot_composer_ready");
        } else {
            window.setInitialFirstResponder(None);
            overlay.tear_down();
        }
        // The content view alone owns the overlay until attachment. No retained
        // window, timeout or editable copy of the draft can outlive a failed build.
        inset_titlebar(window, app);
        show(window, mtm);
        window.displayIfNeeded();
        Ok(())
    }

    // Tao reapplies the inset on later draws and fullscreen exits, but
    // AppKit can reset it in finishLaunching before Tao's first draw.
    fn inset_titlebar(window: &NSWindow, app: &AppHandle) {
        use objc2_app_kit::NSWindowButton;
        let Some(position) = app.config().app.windows.iter().find(|w| w.label == "main")
            .and_then(|w| w.traffic_light_position.as_ref()) else { return };
        let (Some(close), Some(minimize)) = (
            window.standardWindowButton(NSWindowButton::CloseButton),
            window.standardWindowButton(NSWindowButton::MiniaturizeButton),
        ) else { return };
        // SAFETY: AppKit owns the standard button hierarchy on the main thread.
        let Some(bar) = (unsafe { close.superview().and_then(|parent| parent.superview()) }) else { return };
        let mut frame = bar.frame();
        frame.size.height = close.frame().size.height + position.y;
        frame.origin.y = window.frame().size.height - frame.size.height;
        bar.setFrame(frame);
        let spacing = minimize.frame().origin.x - close.frame().origin.x;
        let zoom = window.standardWindowButton(NSWindowButton::ZoomButton);
        for (index, button) in [Some(close), Some(minimize), zoom].into_iter().flatten().enumerate() {
            let mut origin = button.frame().origin;
            origin.x = position.x + spacing * index as f64;
            button.setFrameOrigin(origin);
        }
    }

    /// Wry appends its child on top. Reorder only that new child, never the
    /// first responder, so the original text system and marked range stay live.
    pub(crate) fn attach(platform: PlatformWebview, handle: AppHandle, token: String) {
        let key = platform.ns_window() as usize;
        // SAFETY: Tauri supplies both live objects on the main thread.
        let (Some(window), Some(webview)) = (unsafe {
            (Retained::retain(platform.ns_window().cast::<NSWindow>()),
             Retained::retain(platform.inner().cast::<WKWebView>()))
        }) else { return };
        let Some(root) = window.contentView() else { return };
        inset_titlebar(&window, &handle);
        let overlay = root.subviews().iter().find_map(|view| view.downcast::<Overlay>().ok());
        let Some(overlay) = overlay else {
            LAUNCH_DRAFT.release(key);
            window.setInitialFirstResponder(Some(&webview));
            window.makeFirstResponder(Some(&webview));
            return;
        };
        without_animation(|| {
            // SAFETY: Wry's view hierarchy is live on the AppKit main thread.
            // Only reorder siblings, leaving Wry's parent and sizing intact.
            if unsafe { webview.superview() }.is_some_and(|parent| std::ptr::eq(&*parent, &*root)) {
                root.addSubview_positioned_relativeTo(
                    &webview,
                    NSWindowOrderingMode::Below,
                    Some(&overlay),
                );
            }
        });
        let active = Active { token: token.clone(), overlay, window, webview };
        if !active.overlay.editor().hasMarkedText() {
            active.refresh(saved_preferences());
        }
        BOOT.with_borrow_mut(|boot| *boot = Some((key, Boot::Active(active))));
        schedule_expiry(handle, key, token, SAFETY_TIMEOUT);
    }

    fn show(window: &NSWindow, mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        if app.respondsToSelector(sel!(activate)) {
            app.activate();
        } else {
            #[allow(deprecated)]
            app.activateIgnoringOtherApps(true);
        }
        window.makeKeyAndOrderFront(None);
    }

    /// Material changes may replace the webview's parent. Insert its new backing
    /// below the overlay sibling, so it cannot take the launch editor's clicks.
    pub(crate) fn keep_below(key: usize, root: &NSView, view: &NSView) {
        if let Some(Boot::Active(active)) = get(key).filter(|boot| {
            matches!(boot, Boot::Active(active) if active.overlay.isDescendantOf(root))
        }) {
            root.addSubview_positioned_relativeTo(
                view,
                NSWindowOrderingMode::Below,
                Some(&active.overlay),
            );
        } else {
            root.addSubview(view);
        }
    }

    fn schedule_expiry(handle: AppHandle, key: usize, token: String, delay: Duration) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(delay).await;
            let app = handle.clone();
            let _ = handle.run_on_main_thread(move || expire(app, key, token));
        });
    }

    fn expire(handle: AppHandle, key: usize, token: String) {
        let active = match get(key) {
            Some(Boot::Active(active)) if active.token == token => Some(active),
            _ => None,
        };
        let update_locked = active.as_ref().is_some_and(|active| active.overlay.editor().ivars().get().update_locked);
        let active = match expiry_action(active, update_locked, |active| active.overlay.editor().hasMarkedText()) {
            Expiry::Inactive => return,
            Expiry::Retry => {
                schedule_expiry(handle, key, token, COMPOSITION_RECHECK);
                return;
            }
            Expiry::Detach(active) => active,
        };
        let mut snapshot = active.snapshot();
        snapshot.detached = true;
        LAUNCH_DRAFT.detach(key, &snapshot.token);
        active.remove(true);
        finish_removal(key, active);
        BOOT.with_borrow_mut(|boot| *boot = Some((key, Boot::Detached(snapshot))));
    }

    #[test]
    fn detached_draft_warns_without_consulting_the_overlay() {
        let draft = LaunchDraft::default();
        draft.install(7);
        let snapshot = Snapshot {
            token: "launch".into(),
            revision: 1,
            text: "typed".into(),
            selection: Selection::default(),
            focused: true,
            send_queued: false,
            new_task_queued: false,
            composing: false,
            detached: true,
        };
        BOOT.with_borrow_mut(|boot| *boot = Some((7, Boot::Detached(snapshot))));
        assert!(draft.unsent(|key| kept_text(key, || panic!("overlay already removed"))));
        assert!(matches!(get(7), Some(Boot::Detached(_))));
        forget(7);
    }

    pub(crate) fn kept_text(key: usize, window: impl FnOnce() -> Option<Window>) -> Option<String> {
        if let Some(Boot::Detached(snapshot)) = get(key) {
            return Some(snapshot.text);
        }
        Some(launch_overlay(key, window()?)?.editor().string().to_string())
    }

    fn launch_overlay(key: usize, window: Window) -> Option<Retained<Overlay>> {
        let _mtm = MainThreadMarker::new()?;
        let native = window.ns_window().ok()?;
        if native as usize != key {
            return None;
        }
        // The overlay is in the content view both before and after attachment.
        // SAFETY: The main window is live for this main-thread exit request.
        let root = unsafe { native.cast::<NSWindow>().as_ref() }?.contentView()?;
        root.subviews().iter().find_map(|view| view.downcast::<Overlay>().ok())
    }

    /// Main thread only. A handoff can remove the overlay while the job runs.
    /// Look it up again on failure so we never take focus back from the page.
    pub(crate) fn lock_for_update(app: AppHandle, warned: &Unsent) -> Option<EditorLock> {
        let mut live = Some(None);
        let now = LAUNCH_DRAFT.unsent_text(|key| {
            if let Some(Boot::Detached(snapshot)) = get(key) {
                return Some(snapshot.text);
            }
            live = None;
            let overlay = launch_overlay(key, app.get_window("main")?)?;
            let editor = overlay.editor();
            if editor.hasMarkedText() {
                return None;
            }
            let text = editor.string().to_string();
            live = Some(Some((key, overlay)));
            Some(text)
        });
        let live = live?;
        EditorLock::acquire(now, warned, || {
            let Some((key, overlay)) = live else { return EditorLock::default() };
            let editor = overlay.editor();
            let editable = editor.isEditable();
            let selection = editor.selectedRange();
            let focused = editor.window().and_then(|window| window.firstResponder())
                .is_some_and(|view| std::ptr::eq(Retained::as_ptr(&view).cast::<Editor>(), editor));
            let guard = EditorLock::new(move || {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let Some(overlay) = handle.get_window("main").and_then(|window| launch_overlay(key, window)) else { return };
                    let editor = overlay.editor();
                    if !editor.ivars().get().update_locked {
                        return;
                    }
                    editor.update(|edit| edit.update_locked = false);
                    editor.setEditable(editable);
                    if focused {
                        if let Some(window) = editor.window() {
                            window.makeFirstResponder(Some(editor));
                        }
                    }
                    editor.setSelectedRange(selection);
                });
            });
            editor.update(|edit| edit.update_locked = true);
            editor.setEditable(false);
            guard
        })
    }

    pub(crate) fn read(
        platform: PlatformWebview,
        preferences: Option<Preferences>,
    ) -> Option<Snapshot> {
        let mut saved = saved_preferences();
        if let Some(preferences) = preferences.map(Preferences::normalized) {
            if preferences != saved {
                remember(preferences);
                saved = preferences;
            }
        }
        match get(platform.ns_window() as usize)? {
            Boot::Active(active) => {
                if !active.overlay.editor().hasMarkedText() {
                    active.refresh(saved);
                }
                Some(active.snapshot())
            }
            Boot::Detached(snapshot) => Some(snapshot),
        }
    }

    pub(crate) fn commit(platform: PlatformWebview, token: &str, revision: u64, order: u64, unsent: bool) -> Commit {
        let key = platform.ns_window() as usize;
        let rejected = |snapshot| Commit {
            committed: false,
            launch_new_task_at: None,
            snapshot: Some(snapshot),
        };
        match get(key) {
            Some(Boot::Active(active)) => {
                if !active.overlay.editor().hasMarkedText() {
                    active.refresh(saved_preferences());
                }
                let snapshot = active.snapshot();
                if !can_commit(
                    &snapshot.token,
                    snapshot.revision,
                    token,
                    revision,
                    snapshot.composing,
                    active.overlay.editor().ivars().get().update_locked,
                ) {
                    return rejected(snapshot);
                }
                if !active.remove(false) {
                    return rejected(active.snapshot());
                }
                finish_removal(key, active);
            }
            Some(Boot::Detached(snapshot)) => {
                if !can_commit(&snapshot.token, snapshot.revision, token, revision, false, false) {
                    return rejected(snapshot);
                }
                forget(key);
            }
            None => return Commit { committed: true, snapshot: None, launch_new_task_at: None },
        };
        // Expiry only parks a snapshot. Both the live and detached paths
        // reach this point only after the page accepted the latest revision.
        LAUNCH_DRAFT.commit(key, token, order, unsent);
        crate::boot_mark("handoff_done");
        Commit {
            committed: true,
            launch_new_task_at: crate::tray::take_launch_new_task(),
            snapshot: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_launch_edits_before_commit_override_only_the_matching_detached_snapshot() {
        let draft = LaunchDraft::default();
        draft.install(7);
        draft.detach(7, "current");
        draft.report(7, "current", 1, true);
        assert!(draft.unsent(|_| None));
        draft.report(7, "current", 2, false);
        assert!(!draft.unsent(|_| Some("old".into())));
        draft.page_gone();
        assert!(draft.unsent(|_| Some("old".into())));
    }

    #[test]
    fn launch_ownership_selects_the_update_and_quit_warnings() {
        use crate::app_updates::page_fallback::offer;
        let draft = LaunchDraft::default();
        let check = |kept: Option<&str>, expected: Unsent, quit: bool| {
            let now = draft.unsent_text(|_| kept.map(str::to_owned));
            assert_eq!(now, expected);
            assert_eq!(now.any(), quit);
            let question = offer("2", &now);
            assert_eq!(question.contains("unsent text will be lost"), matches!(expected, Unsent::Text(_)));
            assert_eq!(question.contains("type until PandaCode restarts"), matches!(expected, Unsent::Unreadable(_)));
        };
        check(Some("old"), Unsent::Unreadable(false), false);
        draft.install(7);
        check(Some("typed"), Unsent::Text("typed".into()), true);
        check(Some(" \n"), Unsent::Nothing, false);
        check(None, Unsent::Unreadable(false), false);
        draft.detach(7, "current");
        check(Some("typed"), Unsent::Unreadable(true), true);
        check(Some(""), Unsent::Unreadable(false), false);
        draft.report(7, "current", 1, true);
        check(Some(""), Unsent::Unreadable(true), true);
        draft.report(7, "current", 2, false);
        check(Some("typed"), Unsent::Unreadable(false), false);
        draft.commit(7, "current", 3, false);
        check(Some("typed"), Unsent::Unreadable(false), false);
        draft.report(7, "current", 4, true);
        check(Some(""), Unsent::Unreadable(true), true);
    }

    #[test]
    fn empty_handoff_tracks_html_edits_until_receipt() {
        let draft = LaunchDraft::default();
        draft.install(7);
        draft.commit(7, "current", 0, false);
        draft.report(7, "stale", 1, true);
        assert!(!draft.pending());
        draft.report(7, "current", 1, true);
        assert!(draft.pending() && draft.unsent(|_| None));
        draft.report(7, "current", 3, false);
        draft.report(7, "current", 2, true);
        assert!(!draft.pending() && !draft.unsent(|_| None));
        draft.report(7, "current", 4, true);
        draft.acknowledge(7, "current");
        draft.report(7, "current", 5, true);
        assert!(!draft.pending());
    }

    #[test]
    fn quit_protects_the_editor_until_handoff_and_the_page_until_receipt_or_loss() {
        let draft = LaunchDraft::default();
        let no_editor = |_| panic!("only the editor reads AppKit");
        assert!(!draft.unsent(no_editor));
        draft.install(7);
        draft.page_gone();
        assert!(draft.unsent(|key| {
            assert_eq!(key, 7);
            Some("typed".into())
        }));
        assert!(!draft.unsent(|_| Some(" \t\n".into())));
        draft.commit(7, "first", 0, true);
        draft.acknowledge(7, "stale");
        assert!(draft.unsent(no_editor));
        draft.acknowledge(7, "first");
        assert!(!draft.unsent(no_editor));
        draft.install(7);
        draft.commit(7, "second", 0, true);
        draft.page_gone();
        assert!(!draft.unsent(no_editor));
        draft.install(7);
        draft.commit(7, "third", 0, false);
        assert!(!draft.unsent(no_editor));
    }

    #[test]
    fn boot_editor_matches_the_html_at_both_wide_breakpoints() {
        let preferences = Preferences::default();
        for ((width, height), (x, y, editor_width)) in [
            ((1440.0, 870.0), (273.0, 713.8, 655.0)),
            ((1600.0, 1000.0), (323.0, 843.8, 702.0)),
        ] {
            let editor = Layout::new(width, height, preferences).editor;
            assert_eq!(editor.x, x);
            assert!((editor.y - y).abs() < 1e-8);
            assert_eq!(editor.width, editor_width);
            assert_eq!(editor.height, 73.2);
        }
    }

    #[test]
    fn boot_editor_uses_css_pixels_for_breakpoints_and_respects_saved_columns() {
        let editor = Layout::new(
            1560.0,
            1000.0,
            Preferences {
                zoom: 1.2,
                sidebar: Some(300.0),
                inspector: Some(320.0),
                ..Preferences::default()
            },
        )
        .editor;
        assert!((editor.x - 405.6).abs() < 1e-8);
        assert!((editor.width - 518.4).abs() < 1e-8);
        let editor = Layout::new(
            576.0,
            600.0,
            Preferences {
                zoom: 0.9,
                sidebar_collapsed: true,
                inspector_closed: true,
                ..Preferences::default()
            },
        )
        .editor;
        assert_eq!(editor.x, 18.0);
        assert!((editor.y - 466.62).abs() < 1e-8);
        assert!((editor.width - 385.2).abs() < 1e-8);
    }

    #[test]
    fn boot_handoff_rejects_stale_revisions_tokens_and_active_composition() {
        let mut edit = Edit::default();
        let before = edit.revision;
        edit.select(3, 0);
        edit.select(1, 2);
        assert_eq!(edit.selection.direction, Direction::Backward);
        assert!(!can_commit(
            "window",
            edit.revision,
            "window",
            before,
            false,
            false
        ));
        assert!(!can_commit(
            "window",
            edit.revision,
            "other",
            edit.revision,
            false,
            false
        ));
        assert!(!can_commit(
            "window",
            edit.revision,
            "window",
            edit.revision,
            true,
            false
        ));
        assert!(can_commit(
            "window",
            edit.revision,
            "window",
            edit.revision,
            false,
            false
        ));
    }

    #[test]
    fn update_lock_delays_commit_and_expiry_until_unlock() {
        let commit = |locked| can_commit("window", 1, "window", 1, false, locked);
        let expire = |locked| expiry_action(Some("window"), locked, |_| false);
        assert!(!commit(true));
        assert_eq!(expire(true), Expiry::Retry);
        assert!(commit(false));
        assert_eq!(expire(false), Expiry::Detach("window"));
    }

    #[test]
    fn boot_expiry_retries_until_marked_text_settles() {
        let marked = std::cell::Cell::new(true);
        let attempt = || expiry_action(Some(&marked), false, |marked| marked.get());
        assert_eq!(attempt(), Expiry::Retry);
        assert_eq!(attempt(), Expiry::Retry);

        marked.set(false);
        assert_eq!(attempt(), Expiry::Detach(&marked));
        assert_eq!(
            expiry_action(None::<bool>, false, |_| unreachable!()),
            Expiry::Inactive
        );
    }

    #[test]
    fn boot_snapshot_serializes_utf16_selection_and_queued_intents() {
        let mut snapshot = Snapshot {
            token: "window".into(),
            revision: 7,
            text: "a\r\n🦋b".into(),
            selection: Selection {
                start: 3,
                end: 5,
                direction: Direction::Backward,
            },
            focused: true,
            send_queued: true,
            new_task_queued: true,
            composing: false,
            detached: false,
        };
        snapshot.normalize_line_endings();
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            serde_json::json!({
                "token": "window", "revision": 7, "text": "a\n🦋b",
                "start": 2, "end": 4, "direction": "backward", "focused": true,
                "sendQueued": true, "newTaskQueued": true, "composing": false, "detached": false
            })
        );
    }
}
