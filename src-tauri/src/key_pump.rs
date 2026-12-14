//! Delivers a pending composer keystroke before the main thread sleeps.
//!
//! On macOS 26, while a WebKit frame is pending, AppKit's blocking event receive can hold an
//! already-queued keyDown until the next display refresh. In the default run-loop mode only, a
//! BeforeWaiting observer sends the head-of-queue event when it is a plain keyDown for the key
//! window and the native composer (editable, without marked text) is first responder. Only the
//! queue head is taken, so event order is kept. Command and Control chords stay on AppKit's own
//! `-[NSApplication run]` path, so menu key equivalents behave exactly as before.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// `NSEventTypeKeyDown`.
const KEY_DOWN: usize = 10;
/// `NSEventModifierFlagCommand`.
const COMMAND: usize = 1 << 20;
/// `NSEventModifierFlagControl`.
const CONTROL: usize = 1 << 18;

/// True while a native composer overlay is live; when false the observer returns at once.
static COMPOSER_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Set while a pump runs, so a nested run loop inside `sendEvent:` cannot re-enter it.
static BUSY: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_composer_active(active: bool) {
    COMPOSER_ACTIVE.store(active, Relaxed);
}

/// Holds `BUSY` and clears it on drop, including during unwinding.
struct ResetBusy;

impl ResetBusy {
    fn enter() -> Option<Self> {
        (!BUSY.swap(true, Relaxed)).then(|| Self)
    }
}

impl Drop for ResetBusy {
    fn drop(&mut self) {
        BUSY.store(false, Relaxed);
    }
}

fn has_command_or_control(modifier_flags: usize) -> bool {
    modifier_flags & (COMMAND | CONTROL) != 0
}

fn key_down_eligible(
    event_type: usize,
    event_window: isize,
    key_window: isize,
    modifier_flags: usize,
) -> bool {
    event_type == KEY_DOWN && event_window == key_window && !has_command_or_control(modifier_flags)
}

fn should_pump_key_down(
    app_active: bool,
    has_modal: bool,
    has_sheet: bool,
    is_editor: bool,
    is_editable: bool,
    has_marked_text: bool,
    event_eligible: bool,
) -> bool {
    app_active
        && !has_modal
        && !has_sheet
        && is_editor
        && is_editable
        && !has_marked_text
        && event_eligible
}

#[cfg(target_os = "macos")]
pub(crate) use macos::install;

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2::{
        rc::autoreleasepool,
        runtime::{AnyClass, NSObjectProtocol},
        MainThreadMarker,
    };
    use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSTextInputClient, NSTextView};
    use objc2_foundation::ns_string;
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type ObserverCallout = unsafe extern "C" fn(CFTypeRef, usize, *mut c_void);

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: CFTypeRef;
        fn CFRunLoopGetMain() -> CFTypeRef;
        fn CFRunLoopObserverCreate(
            allocator: CFTypeRef,
            activities: usize,
            repeats: u8,
            order: isize,
            callout: ObserverCallout,
            context: *mut c_void,
        ) -> CFTypeRef;
        fn CFRunLoopAddObserver(run_loop: CFTypeRef, observer: CFTypeRef, mode: CFTypeRef);
        fn CFRelease(value: CFTypeRef);
    }

    /// `kCFRunLoopBeforeWaiting`.
    const BEFORE_WAITING: usize = 1 << 5;

    unsafe extern "C" fn before_waiting(_: CFTypeRef, _: usize, _: *mut c_void) {
        // Idle gate: no Objective-C, no autorelease pool, unless a composer is live.
        if !COMPOSER_ACTIVE.load(Relaxed) {
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(_busy) = ResetBusy::enter() else { return };
        // A panic must not unwind into CoreFoundation; the guard still clears BUSY. An
        // Objective-C exception raised inside `sendEvent:` is not caught by `catch_unwind` and
        // aborts across this `extern "C"` callout, as it would in AppKit's own main loop.
        let _ = std::panic::catch_unwind(|| autoreleasepool(|_| pump(mtm)));
    }

    fn pump(mtm: MainThreadMarker) {
        let Some(editor_class) = AnyClass::get(c"PandaCodeLiveTextView") else { return };
        let app = NSApplication::sharedApplication(mtm);
        let Some(window) = app.keyWindow() else { return };
        let Some(responder) = window.firstResponder() else { return };
        let is_editor = responder.isKindOfClass(editor_class);
        let text_view = is_editor.then(|| responder.downcast::<NSTextView>().ok()).flatten();
        let app_active = app.isActive();
        let has_modal = app.modalWindow().is_some();
        let has_sheet = window.attachedSheet().is_some();
        let is_editable = text_view.as_ref().is_some_and(|view| view.isEditable());
        let has_marked_text = text_view.as_ref().is_some_and(|view| view.hasMarkedText());
        // Cheap guards first, with the head assumed eligible: never peek the queue otherwise.
        let responder_ready = |event_eligible| {
            should_pump_key_down(
                app_active,
                has_modal,
                has_sheet,
                text_view.is_some(),
                is_editable,
                has_marked_text,
                event_eligible,
            )
        };
        if !responder_ready(true) {
            return;
        }
        let key_window = window.windowNumber();
        let event_ready = |event: &NSEvent| {
            responder_ready(key_down_eligible(
                event.r#type().0,
                event.windowNumber(),
                key_window,
                event.modifierFlags().bits(),
            ))
        };
        let mode = ns_string!("kCFRunLoopDefaultMode");
        let Some(head) =
            app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, None, mode, false)
        else {
            return;
        };
        if !event_ready(&head) {
            return;
        }
        if let Some(event) =
            app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, None, mode, true)
        {
            // Recheck the dequeued event in case a new event jumped the queue. AppKit may
            // wrap the same queued WindowServer event in distinct NSEvent instances.
            if !event_ready(&event) {
                app.postEvent_atStart(&event, true);
                return;
            }
            app.sendEvent(&event);
        }
    }

    pub(crate) fn install() {
        // SAFETY: Called once on the main thread during setup. The callout matches
        // CFRunLoopObserverCallBack, needs no context, and the run loop retains the observer
        // after CFRunLoopAddObserver, so releasing our create reference is balanced.
        unsafe {
            let observer = CFRunLoopObserverCreate(
                std::ptr::null(),
                BEFORE_WAITING,
                1,
                0,
                before_waiting,
                std::ptr::null_mut(),
            );
            if observer.is_null() {
                eprintln!("PandaCode key pump: CFRunLoopObserverCreate failed");
                return;
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), observer, kCFRunLoopDefaultMode);
            CFRelease(observer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every guard holds: ordinary typing on the composer.
    const OK: [bool; 7] = [true, false, false, true, true, false, true];

    fn pump_with(change: impl FnOnce(&mut [bool; 7])) -> bool {
        let mut f = OK;
        change(&mut f);
        should_pump_key_down(f[0], f[1], f[2], f[3], f[4], f[5], f[6])
    }

    #[test]
    fn pumps_plain_key_down_on_the_composer() {
        assert!(pump_with(|_| {}));
    }

    #[test]
    fn every_guard_blocks_the_pump() {
        assert!(!pump_with(|f| f[0] = false), "app inactive");
        assert!(!pump_with(|f| f[1] = true), "modal window");
        assert!(!pump_with(|f| f[2] = true), "attached sheet");
        assert!(!pump_with(|f| f[3] = false), "first responder is not the composer");
        assert!(!pump_with(|f| f[4] = false), "composer not editable");
        assert!(!pump_with(|f| f[5] = true), "IME marked text");
        assert!(!pump_with(|f| f[6] = false), "ineligible event");
    }

    #[test]
    fn command_and_control_chords_stay_on_appkit() {
        const SHIFT: usize = 1 << 17;
        const OPTION: usize = 1 << 19;
        const CAPS_LOCK: usize = 1 << 16;
        const FUNCTION: usize = 1 << 23;
        const NUMERIC_PAD: usize = 1 << 21;
        assert!(has_command_or_control(COMMAND));
        assert!(has_command_or_control(CONTROL));
        assert!(has_command_or_control(COMMAND | SHIFT));
        assert!(has_command_or_control(CONTROL | OPTION));
        // Plain, Shift, Option, Caps Lock and arrow/forward-delete (Fn, numeric pad) typing.
        for flags in [0, SHIFT, OPTION, SHIFT | OPTION, CAPS_LOCK, FUNCTION | NUMERIC_PAD] {
            assert!(!has_command_or_control(flags), "{flags:#x}");
            assert!(key_down_eligible(KEY_DOWN, 1, 1, flags));
        }
    }

    #[test]
    fn sends_eligible_dequeued_key_down() {
        assert!(key_down_eligible(KEY_DOWN, 1, 1, 0));
    }

    #[test]
    fn requeues_ineligible_dequeued_events() {
        const KEY_UP: usize = 11;
        assert!(!key_down_eligible(KEY_UP, 1, 1, 0), "keyUp");
        assert!(!key_down_eligible(KEY_DOWN, 2, 1, 0), "other window");
        assert!(!key_down_eligible(KEY_DOWN, 1, 1, COMMAND), "Command");
        assert!(!key_down_eligible(KEY_DOWN, 1, 1, CONTROL), "Control");
    }

    #[test]
    fn busy_guard_blocks_reentry_and_resets_on_drop_and_unwind() {
        let busy = ResetBusy::enter().expect("idle");
        for _ in 0..3 {
            assert!(ResetBusy::enter().is_none(), "re-entry while busy");
            assert!(BUSY.load(Relaxed), "a rejected entry must leave BUSY set");
        }
        drop(busy);
        assert!(!BUSY.load(Relaxed));
        let unwound = std::panic::catch_unwind(|| {
            let _busy = ResetBusy::enter().expect("idle");
            assert!(BUSY.load(Relaxed));
            panic!("pump failed");
        });
        assert!(unwound.is_err());
        assert!(!BUSY.load(Relaxed), "unwind cleared BUSY");
        assert!(ResetBusy::enter().is_some());
    }

    #[test]
    fn composer_active_gate_follows_the_setter() {
        set_composer_active(true);
        assert!(COMPOSER_ACTIVE.load(Relaxed));
        set_composer_active(false);
        assert!(!COMPOSER_ACTIVE.load(Relaxed));
    }
}
