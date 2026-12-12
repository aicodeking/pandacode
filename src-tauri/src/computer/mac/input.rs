//! Synthetic input posted to one process (CGEventPostToPid): the real pointer stays where
//! the user left it and no app is brought forward. Points are screen points, top-left origin.
//! A posted pointer event reaches a background window only when it names that window
//! (fields 51, 91, 92), its poster (41, which Chromium checks) and the window-relative
//! location (SkyLight); otherwise AppKit asks the window server, which answers with whatever
//! window is under the real pointer.
//! Every event goes through `emit`, which keeps events `STEP` apart (no sleep after the last
//! one: the settle wait follows) and which a test can record instead of posting (`recording`).
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventType, CGMouseButton, CGScrollEventUnit};
use std::{
    cell::{Cell, RefCell},
    sync::OnceLock,
    thread::sleep,
    time::{Duration, Instant},
};

use super::capture::Listed;
use crate::computer::actions::{scroll_lines, utf16_chunks, Button};
use crate::computer::activity::Failure;

/// CGEventField values AppKit reads when it cannot ask the window server about an event.
const SOURCE_PID: u32 = 41;
const WINDOW_NUMBER: u32 = 51;
const WINDOW_UNDER_POINTER: u32 = 91;
const WINDOW_THAT_CAN_HANDLE: u32 = 92;

type SetWindowLocation = unsafe extern "C" fn(*const CGEvent, CGPoint);

/// SkyLight's `SLEventSetWindowLocation`, a private call looked up once; None if it is gone.
fn set_window_location() -> Option<SetWindowLocation> {
    static FOUND: OnceLock<Option<SetWindowLocation>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let path = c"/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";
        // SAFETY: a system framework path; the handle is kept for the life of the process.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the symbol has this C signature (void (CGEventRef, CGPoint)).
        let symbol = unsafe { libc::dlsym(handle, c"SLEventSetWindowLocation".as_ptr()) };
        (!symbol.is_null()).then(|| unsafe { std::mem::transmute::<*mut libc::c_void, SetWindowLocation>(symbol) })
    })
}

/// Makes a posted pointer event land in `window` at `at` as if the window server routed it.
fn address(event: &CGEvent, window: &Listed, at: CGPoint) {
    for field in [WINDOW_NUMBER, WINDOW_UNDER_POINTER, WINDOW_THAT_CAN_HANDLE] {
        CGEvent::set_integer_value_field(Some(event), CGEventField(field), i64::from(window.id));
    }
    CGEvent::set_integer_value_field(Some(event), CGEventField(SOURCE_PID), i64::from(std::process::id()));
    if let Some(set) = set_window_location() {
        let local = CGPoint { x: at.x - window.bounds[0], y: at.y - window.bounds[1] };
        // SAFETY: a live event and the documented argument types.
        unsafe { set(event, local) };
    }
}

/// The least time between two posted events.
const STEP: Duration = Duration::from_millis(8);
/// UTF-16 units per keyboard event; longer runs are sent in chunks.
const CHUNK: usize = 16;
/// Dragged events between two points of a drag.
const DRAG_STEPS: usize = 12;

/// One synthetic event: what `emit` posts, or a test records.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Mouse { kind: CGEventType, at: (f64, f64), button: Button, clicks: i64, flags: u64, window: Listed },
    Key { code: u16, down: bool, flags: u64 },
    /// A modifier key pressed or released (kCGEventFlagsChanged); `flags` are those down after it.
    Modifier { code: u16, flags: u64 },
    Scroll { at: (f64, f64), lines: (i32, i32), flags: u64, window: Listed },
    Text { units: Vec<u16>, down: bool },
}

thread_local! {
    /// Set by `recording`: events are kept here instead of posted.
    static RECORDED: RefCell<Option<Vec<Event>>> = const { RefCell::new(None) };
    /// When the last event was posted, for `STEP`.
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Runs `f` with every event this thread posts recorded instead (the test poster).
#[cfg(test)]
pub fn recording<T>(f: impl FnOnce() -> T) -> (T, Vec<Event>) {
    struct Stop;
    impl Drop for Stop {
        fn drop(&mut self) {
            RECORDED.set(None);
        }
    }
    RECORDED.set(Some(Vec::new()));
    let stop = Stop;
    let result = f();
    let events = RECORDED.take().unwrap_or_default();
    drop(stop);
    (result, events)
}

/// Whether this thread posted (or recorded) an event since `start`: a batch that did not
/// ran Accessibility actions only.
pub fn posted_since(start: Instant) -> bool {
    LAST.get().is_some_and(|last| last >= start)
}

/// Posts (or records) one event, at least `STEP` after the one before; a text key-up goes
/// right after its key-down.
fn emit(pid: i32, event: Event) -> Result<(), String> {
    if !matches!(event, Event::Text { down: false, .. }) {
        if let Some(wait) = LAST.get().and_then(|last| STEP.checked_sub(last.elapsed())) {
            sleep(wait);
        }
    }
    let recorded = RECORDED.with_borrow_mut(|recorded| recorded.as_mut().map(|list| list.push(event.clone())).is_some());
    if !recorded {
        let built = build(&event).ok_or("Could not create an input event.")?;
        CGEvent::post_to_pid(pid, Some(&built));
    }
    LAST.set(Some(Instant::now()));
    Ok(())
}

/// New events take their modifier flags from the user's keyboard; every posted event sets
/// them outright, so a key the user holds (Command, Shift…) never joins the agent's input.
fn exact_flags(event: &CGEvent, flags: u64) {
    CGEvent::set_flags(Some(event), CGEventFlags(flags));
}

fn build(event: &Event) -> Option<CFRetained<CGEvent>> {
    let built = match event {
        Event::Mouse { kind, at, button, clicks, flags, window } => {
            let at = CGPoint { x: at.0, y: at.1 };
            let event = CGEvent::new_mouse_event(None, *kind, at, kinds(*button).2)?;
            exact_flags(&event, *flags);
            CGEvent::set_integer_value_field(Some(&event), CGEventField::MouseEventClickState, *clicks);
            address(&event, window, at);
            event
        }
        Event::Key { code, down, flags } => {
            let event = CGEvent::new_keyboard_event(None, *code, *down)?;
            exact_flags(&event, *flags);
            event
        }
        Event::Modifier { code, flags } => {
            let event = CGEvent::new_keyboard_event(None, *code, true)?;
            CGEvent::set_type(Some(&event), CGEventType::FlagsChanged);
            exact_flags(&event, *flags);
            event
        }
        Event::Scroll { at, lines, flags, window } => {
            let event = CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Line, 2, lines.1, lines.0, 0)?;
            let at = CGPoint { x: at.0, y: at.1 };
            exact_flags(&event, *flags);
            CGEvent::set_location(Some(&event), at);
            address(&event, window, at);
            event
        }
        Event::Text { units, down } => {
            let event = CGEvent::new_keyboard_event(None, 0, *down)?;
            exact_flags(&event, 0);
            // SAFETY: the pointer and length describe `units`, which outlives the call.
            unsafe { CGEvent::keyboard_set_unicode_string(Some(&event), units.len() as _, units.as_ptr()) };
            event
        }
    };
    Some(built)
}

/// A button's down, up and dragged event types, and its CGMouseButton.
fn kinds(button: Button) -> (CGEventType, CGEventType, CGMouseButton, CGEventType) {
    match button {
        Button::Left => (CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGMouseButton::Left, CGEventType::LeftMouseDragged),
        Button::Right => (CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGMouseButton::Right, CGEventType::RightMouseDragged),
        Button::Middle => (CGEventType::OtherMouseDown, CGEventType::OtherMouseUp, CGMouseButton::Center, CGEventType::OtherMouseDragged),
        // Buttons 3 and 4: the side buttons apps read as back and forward.
        Button::Back => (CGEventType::OtherMouseDown, CGEventType::OtherMouseUp, CGMouseButton(3), CGEventType::OtherMouseDragged),
        Button::Forward => (CGEventType::OtherMouseDown, CGEventType::OtherMouseUp, CGMouseButton(4), CGEventType::OtherMouseDragged),
    }
}

fn mouse(pid: i32, window: &Listed, kind: CGEventType, at: (f64, f64), button: Button, clicks: i64, flags: u64) -> Result<(), String> {
    emit(pid, Event::Mouse { kind, at, button, clicks, flags, window: *window })
}

/// A pointer move to (x, y) in `window`, for hover menus and tooltips.
pub fn hover(pid: i32, window: &Listed, x: f64, y: f64, flags: u64) -> Result<(), String> {
    mouse(pid, window, CGEventType::MouseMoved, (x, y), Button::Left, 0, flags)
}

/// `flags`: modifiers held for the press (CGEventFlags bits), 0 for a plain click.
pub fn click(pid: i32, window: &Listed, x: f64, y: f64, button: Button, count: u8, flags: u64) -> Result<(), String> {
    let (down, up, ..) = kinds(button);
    hover(pid, window, x, y, flags)?;
    for click in 1..=i64::from(count.max(1)) {
        mouse(pid, window, down, (x, y), button, click, flags)?;
        mouse(pid, window, up, (x, y), button, click, flags)?;
    }
    Ok(())
}

/// A button pressed at (x, y) in `window` and left down (`mouse_down`, the start of a drag).
pub fn press(pid: i32, window: &Listed, x: f64, y: f64, button: Button, flags: u64) -> Result<(), String> {
    hover(pid, window, x, y, flags)?;
    mouse(pid, window, kinds(button).0, (x, y), button, 1, flags)
}

/// The held `button` moved from `from` to `to` in steps (dragged events, all addressed to
/// `window`, where the press was).
pub fn drag_to(pid: i32, window: &Listed, from: (f64, f64), to: (f64, f64), button: Button, flags: u64) -> Result<(), String> {
    let dragged = kinds(button).3;
    for step in 1..=DRAG_STEPS {
        let t = step as f64 / DRAG_STEPS as f64;
        mouse(pid, window, dragged, (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t), button, 1, flags)?;
    }
    Ok(())
}

/// Releases a button held at `from` in `window` at `to`, dragging there first when it moved.
pub fn release(pid: i32, window: &Listed, from: (f64, f64), to: (f64, f64), button: Button, flags: u64) -> Result<(), String> {
    if from != to {
        drag_to(pid, window, from, to, button, flags)?;
    }
    mouse(pid, window, kinds(button).1, to, button, 1, flags)
}

/// A drag along `path` (at least one point) with `button`: press, move, release.
pub fn drag(pid: i32, window: &Listed, path: &[(f64, f64)], button: Button, flags: u64) -> Result<(), String> {
    let (&start, rest) = path.split_first().ok_or("A drag needs a point.")?;
    press(pid, window, start.0, start.1, button, flags)?;
    let mut at = start;
    let moved = rest.iter().try_for_each(|&next| {
        drag_to(pid, window, at, next, button, flags)?;
        at = next;
        Ok::<_, String>(())
    });
    // The button never stays down, whatever failed in between.
    let released = mouse(pid, window, kinds(button).1, at, button, 1, flags);
    moved.and(released)
}

/// dx/dy in lines; positive dy scrolls content down (towards the end).
pub fn scroll(pid: i32, window: &Listed, x: f64, y: f64, dx: f64, dy: f64, flags: u64) -> Result<(), String> {
    emit(pid, Event::Scroll { at: (x, y), lines: (-scroll_lines(dx), -scroll_lines(dy)), flags, window: *window })
}

/// A modifier key (`code`) pressed or released, `flags` being the modifiers down after it.
pub fn modifier(pid: i32, code: u16, flags: u64) -> Result<(), String> {
    emit(pid, Event::Modifier { code, flags })
}

thread_local! {
    /// Set by `key_down_only`: `key` posts its key-down only and leaves the key in `HELD`.
    static DOWN_ONLY: Cell<bool> = const { Cell::new(false) };
    static HELD: Cell<Option<(u64, u16)>> = const { Cell::new(None) };
}

/// Runs `send`, which calls `key` once after all of its checks (`Run::key`), with `key`
/// posting only the key-down. Returns what `send` returned and the key left down, which the
/// caller must release with `key_up`.
pub fn key_down_only<T>(send: impl FnOnce() -> T) -> (T, Option<(u64, u16)>) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DOWN_ONLY.set(false);
        }
    }
    DOWN_ONLY.set(true);
    let _reset = Reset;
    let result = send();
    (result, HELD.take())
}

pub fn key(pid: i32, flags: u64, code: u16) -> Result<(), String> {
    emit(pid, Event::Key { code, down: true, flags })?;
    if DOWN_ONLY.get() {
        HELD.set(Some((flags, code)));
        return Ok(());
    }
    emit(pid, Event::Key { code, down: false, flags })
}

/// Releases a key `key_down_only` left down.
pub fn key_up(pid: i32, (flags, code): (u64, u16)) -> Result<(), String> {
    emit(pid, Event::Key { code, down: false, flags })
}

/// Text as Unicode keyboard events to the app's focused element. `check` runs before each
/// chunk; its error (a stop, a protected app in front) ends the typing there.
pub fn type_text(pid: i32, text: &str, check: &dyn Fn() -> Result<(), Failure>) -> Result<(), Failure> {
    for units in utf16_chunks(text, CHUNK) {
        check()?;
        emit(pid, Event::Text { units: units.clone(), down: true })?;
        emit(pid, Event::Text { units, down: false })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Listed = Listed { id: 7, bounds: [0.0, 0.0, 100.0, 100.0], layer: 0 };

    #[test]
    fn down_only_mode_ends_with_its_call() {
        let (inside, held) = key_down_only(|| DOWN_ONLY.get());
        assert!(inside && held.is_none() && !DOWN_ONLY.get());
        let unwound = std::panic::catch_unwind(|| key_down_only(|| panic!("checks panicked")));
        assert!(unwound.is_err() && !DOWN_ONLY.get(), "a panic does not leave later keys down-only");
        HELD.set(Some((COMMAND_BIT, 0)));
        assert_eq!(key_down_only(|| ()).1, Some((COMMAND_BIT, 0)), "the held key is handed over once");
        assert_eq!(HELD.get(), None);
    }
    const COMMAND_BIT: u64 = 1 << 20;

    #[test]
    fn a_drag_is_press_moves_release_with_its_button_and_flags() {
        let (result, events) = recording(|| drag(1, &WINDOW, &[(1.0, 1.0), (13.0, 1.0), (13.0, 25.0)], Button::Right, COMMAND_BIT));
        assert!(result.is_ok());
        let kinds: Vec<_> = events.iter().map(|e| match e { Event::Mouse { kind, flags, .. } if *flags == COMMAND_BIT => *kind, other => panic!("{other:?}") }).collect();
        assert_eq!(kinds.len(), 2 + 2 * DRAG_STEPS + 1);
        assert_eq!(&kinds[..2], [CGEventType::MouseMoved, CGEventType::RightMouseDown]);
        assert!(kinds[2..2 + 2 * DRAG_STEPS].iter().all(|k| *k == CGEventType::RightMouseDragged));
        assert_eq!(kinds.last(), Some(&CGEventType::RightMouseUp));
        assert!(matches!(events[2 + DRAG_STEPS - 1], Event::Mouse { at: (13.0, 1.0), .. }), "each segment ends on its point");
        assert!(matches!(events.last(), Some(Event::Mouse { at: (13.0, 25.0), .. })));
    }

    #[test]
    fn a_key_is_down_then_up_with_its_flags() {
        let (_, events) = recording(|| key(1, COMMAND_BIT, 0));
        assert_eq!(events, [Event::Key { code: 0, down: true, flags: COMMAND_BIT }, Event::Key { code: 0, down: false, flags: COMMAND_BIT }]);
    }
}
