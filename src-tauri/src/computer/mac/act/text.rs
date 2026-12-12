//! Text for an `act` batch: typing, keys, paste and text selection, each checked against
//! password fields first.
use std::{
    sync::{Mutex, TryLockError},
    thread::sleep,
    time::Duration,
};

use super::{concealed, menu::menu_shortcuts, Run};
use crate::computer::actions::{enters_text, inserts_whole, next_piece, pastes, secure_key_allowed, secure_key_refusal, secure_refusal, shortcut_refused, typing_refused, utf16_range_of, COMMAND, CONTROL, OPTION};
use crate::computer::activity::Failure;
use crate::computer::mac::ax::{EditMark, Element};
use crate::computer::mac::{apps, input, settle};
use crate::computer::policy::EXTENSION_REFUSAL;

/// The target app reads the clipboard asynchronously after ⌘V: the longest hold before the
/// clipboard is restored (`settle::await_value` ends it at the field's AXValueChanged, or
/// once its length or selection moved, polled every 20 ms).
const PASTE_HOLD: Duration = Duration::from_millis(300);
/// An unconfirmed paste keeps the agent's text on the clipboard this much longer, so a slow
/// app that reads it late pastes the agent's text, not the user's restored clipboard.
const PASTE_LATE: Duration = Duration::from_millis(700);
/// Why a paste was not sent: no key gives V with Command in the current layout.
const NO_V_KEY: &str = "couldn't find the V key on this keyboard layout.";
/// Keys that pick or move through an open menu: Return, keypad Enter, Space and the arrows.
const MENU_KEYS: [u16; 7] = [36, 76, 49, 123, 124, 125, 126];
/// Tab and Return (main and keypad), which can move focus to another field.
const FOCUS_KEYS: [u16; 3] = [TAB, 36, 76];
const TAB: u16 = 48;
/// The longest wait for the app to move focus after Tab or Return before the password check
/// reads it: the wait ends at the app's AXFocusedUIElementChanged (`settle::await_focus`).
/// T3 Code measured background apps taking up to 85 ms.
const FOCUS_MOVE: Duration = Duration::from_millis(100);
// ponytail: after focusing a ref, the password check reads where focus landed once the app's
// focus changes stop for `FOCUS_QUIET` (it may move focus on again after the first), within
// `FOCUS_SETTLE`. An app slower than that could take text into a password field it focused.
const FOCUS_SETTLE: Duration = Duration::from_millis(100);
const FOCUS_QUIET: Duration = Duration::from_millis(30);
/// One paste at a time across all tasks, from saving the clipboard to restoring it.
static CLIPBOARD: Mutex<()> = Mutex::new(());
/// The most text `select_text` by text reads from an element (UTF-16 units).
const MAX_SELECT_TEXT: usize = 1 << 20;

impl Run<'_> {
    /// Refuses text for the focused element when it is a password field or cannot be read;
    /// else whether it is a multi-line text area.
    fn focus_multiline(&self) -> Result<bool, Failure> {
        match self.focused()? {
            Some((_, field)) if field.secure => Err(Failure::refused(secure_refusal("The focused field"))),
            Some((_, field)) => Ok(field.multiline),
            None => Ok(false),
        }
    }

    /// Refuses text for a password field: the ref'd element, or else the app's focused one.
    pub(super) fn not_secure(&self, reference: Option<&str>) -> Result<(), Failure> {
        match reference {
            Some(r) if self.element_of(r)?.is_secure() => Err(Failure::refused(secure_refusal(r))),
            Some(_) => Ok(()),
            None => self.focus_multiline().map(|_| ()),
        }
    }

    /// The check between typed chunks: a stop, or a protected app coming to the front.
    fn typing_check(&self) -> Result<(), Failure> {
        if let Some(stop) = self.halted() {
            return Err(stop);
        }
        crate::computer::mac::protected_front().map_or(Ok(()), |refused| Err(refused.prefixed("Typing stopped: ")))
    }

    /// After focusing a ref (sent after `settle::reset`): until the app's focus moves stop
    /// (`FOCUS_QUIET` without one after the first), at most `FOCUS_SETTLE` (all of it when no
    /// observer is kept); about 20 ms when the app sends no notification at all. Not called
    /// when focus was already on the ref (`focus_wait_needed`).
    fn await_focus_settle(&self) {
        let until = std::time::Instant::now() + FOCUS_SETTLE;
        let (mut wait, mut first) = (FOCUS_SETTLE, true);
        while settle::await_focus(self.pid(), wait, first, &|| self.cancelled()) {
            first = false;
            settle::reset(self.pid());
            wait = FOCUS_QUIET.min(until.saturating_duration_since(std::time::Instant::now()));
            if wait.is_zero() {
                break;
            }
        }
    }

    /// Whether focusing `element` needs the focus wait: not when the app's focus (read once)
    /// is already on it, which sends no focus change to wait for.
    fn focus_wait_needed(&self, element: &crate::computer::mac::ax::Element) -> bool {
        focus_moves(crate::computer::mac::ax::Element::application(self.pid()).focused().ok().flatten(), element)
    }

    /// Waits for a focus move after a Tab or Return sent after `settle::reset`.
    fn await_focus(&self) {
        settle::await_focus(self.pid(), FOCUS_MOVE, true, &|| self.cancelled());
    }

    pub(super) fn type_text(&self, text: &str, reference: &Option<String>) -> Result<String, Failure> {
        if typing_refused(text, self.menu_open()) {
            return Err(Failure::refused(format!("A menu of {} is open, and typed characters would move through or choose its items. Choose menu items by ref from a snapshot, or press escape to close it.", self.target.app.name)));
        }
        let mut multiline = match reference {
            None => match self.focused()? {
                Some((_, field)) if field.secure => return Err(Failure::refused(secure_refusal("The focused field"))),
                // Two calls instead of one key event per character, as with a ref: in a
                // multi-line text area any text (Tabs and Returns as characters); elsewhere
                // only text without them, which go as keys there (they move focus or submit).
                Some((element, field)) if inserts_whole(text, field.multiline) && element.settable("AXSelectedText") && element.set_text("AXSelectedText", text).is_ok() => {
                    return Ok(format!("inserted {} characters into the focused element", text.chars().count()));
                }
                Some((_, field)) => field.multiline,
                None => false,
            },
            Some(r) => {
                self.not_secure(Some(r))?;
                let element = self.element(r)?;
                if element.settable("AXSelectedText") && element.set_text("AXSelectedText", text).is_ok() {
                    return Ok(format!("inserted {} characters into {r}", text.chars().count()));
                }
                // Typed keys go to whatever has focus: when focus could not be put on the ref,
                // the first piece goes only to the ref itself, never to another (password) field.
                let wait = self.focus_wait_needed(&element);
                settle::reset(self.pid());
                if element.set_bool("AXFocused", true).is_err() {
                    match self.focused()? {
                        Some((focused, field)) if focused == element => field.multiline,
                        Some((_, field)) if field.secure => return Err(Failure::refused(secure_refusal("The focused field"))),
                        _ => return Err(format!("{r} could not be focused, so nothing was typed; click it first, or use set_value.").into()),
                    }
                } else {
                    // The app may move focus on (to a password field) as it takes it.
                    if wait {
                        self.await_focus_settle();
                    }
                    self.focus_multiline()?
                }
            }
        };
        // A typed Tab, or a Return outside a multi-line text area, can move focus into a
        // password field: checked before the rest, once the app reports the focus move.
        let (mut rest, mut typed) = (text, 0);
        while !rest.is_empty() {
            let (piece, after) = next_piece(rest, multiline);
            if !after.is_empty() {
                settle::reset(self.pid());
            }
            input::type_text(self.pid(), piece, &|| self.typing_check())?;
            typed += piece.chars().count();
            rest = after;
            if !rest.is_empty() {
                self.await_focus();
                multiline = self.focus_multiline().map_err(|refused| refused.prefixed(&format!("Typed {typed} characters, then stopped: ")))?;
            }
        }
        Ok(format!("typed {typed} characters"))
    }

    pub(super) fn paste(&self, text: &str, reference: &Option<String>) -> Result<String, Failure> {
        if let Some(r) = reference {
            self.not_secure(Some(r))?;
            let element = self.element(r)?;
            let wait = self.focus_wait_needed(&element);
            settle::reset(self.pid());
            element.set_bool("AXFocused", true)?;
            // Checked again where focus landed, before the clipboard is touched.
            if wait {
                self.await_focus_settle();
            }
        }
        let into = match self.focused()? {
            Some((_, field)) if field.secure => return Err(Failure::refused(secure_refusal("The focused field"))),
            focused => focused.map(|(element, _)| element),
        };
        // The field's length and selection before the paste: one that moves shows the app
        // read the clipboard. Unreadable, only the notification (or the whole hold) ends it.
        let mark = into.as_ref().and_then(|field| field.edit_mark());
        // ⌘V where this layout has V (key 9 is "." on Dvorak), before the clipboard is touched.
        let (flags, v_key) = paste_key()?;
        under_clipboard(&CLIPBOARD, |waited| self.clipboard_check(waited, into.as_ref()), || self.paste_held(text, into.as_ref(), mark.as_ref(), (flags, v_key)))
    }

    /// Run once the clipboard lock is held, before anything is written: a stop always ends
    /// the paste here; after a wait for another paste, the app's policy and focus are read
    /// again too (a protected app may have come forward, focus may have moved).
    fn clipboard_check(&self, waited: bool, into: Option<&Element>) -> Result<(), Failure> {
        if let Some(stop) = self.halted() {
            return Err(stop);
        }
        if !waited {
            return Ok(());
        }
        (self.guard)().map_err(|error| error.prefixed("Not pasted: "))?;
        match self.focused()? {
            Some((_, field)) if field.secure => Err(Failure::refused(secure_refusal("The focused field"))),
            focused if focused.as_ref().map(|(element, _)| element) != into => Err(Failure::not_done(FOCUS_MOVED)),
            _ => Ok(()),
        }
    }

    /// The paste itself, under the clipboard lock: save, write, ⌘V, hold, restore.
    fn paste_held(&self, text: &str, into: Option<&Element>, mark: Option<&EditMark>, (flags, v_key): (u64, u16)) -> Result<String, Failure> {
        let save = || apps::save_clipboard().map_err(Failure::not_done);
        let post = || {
            settle::reset(self.pid());
            input::key(self.pid(), flags, v_key)
        };
        let (saved, ours, result) = save_write_post(save, || apps::set_clipboard(text), || self.halted(), post, apps::restore_clipboard)?;
        // Held until the field changes (the app has read the clipboard), else the whole
        // hold, even on a stop: restoring early could paste the user's clipboard.
        let mut confirmed = false;
        if result.is_ok() {
            let moved = || pasted(mark, || into.and_then(|field| field.edit_mark()));
            confirmed = settle::await_value(self.pid(), into, PASTE_HOLD, &moved) || settle::await_value(self.pid(), into, PASTE_LATE, &moved);
        } else {
            sleep(PASTE_HOLD);
        }
        // A copy the user made during the hold stays: only our own write is put back.
        let restored = apps::restore_clipboard(saved, ours);
        Ok(result.map(|()| paste_report(text.chars().count(), confirmed, restored))?)
    }

    /// `last`: no action follows in the batch, so the settle wait (or the agent's next call)
    /// covers a focus move and no pause is needed here.
    pub(super) fn key(&self, keys: &str, last: bool) -> Result<String, Failure> {
        let (flags, code) = crate::computer::actions::parse_combo(keys)?;
        // Only keys that leave a password field reach one: no characters, paste or Return. A
        // key that enters text is not sent when the focus cannot be read.
        let mut multiline = false;
        if !secure_key_allowed(flags, code) {
            match self.focused() {
                Ok(Some((_, field))) if field.secure => return Err(Failure::refused(secure_key_refusal(keys))),
                Ok(field) => multiline = field.is_some_and(|(_, field)| field.multiline),
                Err(refused) if enters_text(flags, code) || refused.body() == EXTENSION_REFUSAL => return Err(refused),
                Err(_) => {}
            }
        }
        // A chord fires the app's menu items by their key equivalents, the Apple menu's and
        // Services' included: the same items `menu` refuses are refused here.
        let shortcuts = if flags & (COMMAND | CONTROL | OPTION) != 0 { menu_shortcuts(self.pid(), &|| self.cancelled()) } else { None };
        if let Some(reason) = shortcut_refused(shortcuts.as_deref(), keys, flags, code) {
            return Err(Failure::refused(reason));
        }
        if pastes(flags, code) && concealed() {
            return Err(Failure::refused(format!("{keys} would paste the clipboard, which holds something marked concealed (a password, say). Use the paste action with the text instead.")));
        }
        // Keys would pick a menu item without any of the menu checks.
        if MENU_KEYS.contains(&code) && self.menu_open() {
            return Err(Failure::refused(format!("A menu of {} is open: {keys} would move through or choose its items. Choose menu items by ref from a snapshot, or press escape to close it.", self.target.app.name)));
        }
        // So a `type` right after it checks the field that now has focus. A Return in a
        // multi-line text area adds a line and leaves focus where it is.
        let stays = multiline && code != TAB;
        let moves_focus = FOCUS_KEYS.contains(&code) && !last && !stays;
        if moves_focus {
            settle::reset(self.pid());
        }
        input::key(self.pid(), flags, code)?;
        if moves_focus {
            self.await_focus();
        }
        Ok(format!("pressed {keys}"))
    }

    /// Selects a UTF-16 range, or the `occurrence`-th match of `text` in the element's value.
    pub(super) fn select_text(&self, reference: &str, start: Option<usize>, len: Option<usize>, text: Option<&str>, occurrence: Option<usize>) -> Result<String, Failure> {
        let element = self.element(reference)?;
        let (start, len) = match (start, len, text) {
            (Some(start), Some(len), _) => (start, len),
            (_, _, Some(wanted)) => {
                // Reading the value: never a password field's.
                self.not_secure(Some(reference))?;
                let value = element.full_text(MAX_SELECT_TEXT)?;
                let occurrence = occurrence.unwrap_or(1);
                utf16_range_of(&value, wanted, occurrence).ok_or_else(|| format!("{reference} does not hold the given text ({} chars, occurrence {occurrence}).", wanted.chars().count()))?
            }
            _ => return Err("give start and len, or text".into()),
        };
        Ok(element.set_range("AXSelectedTextRange", start, len).map(|()| format!("selected {start}+{len} in {reference}"))?)
    }
}

/// Why a paste that waited for another paste's clipboard was not sent.
const FOCUS_MOVED: &str = "focus moved while this paste waited for another paste to finish, so nothing was pasted; take a new snapshot and paste again.";

/// Holds `lock` (one paste at a time) and runs `check` once it is held, then `then` under
/// it; a failed check returns before `then`, so nothing is written or posted. `check` is
/// told whether the lock had to be waited for.
fn under_clipboard<T>(lock: &Mutex<()>, check: impl FnOnce(bool) -> Result<(), Failure>, then: impl FnOnce() -> Result<T, Failure>) -> Result<T, Failure> {
    let (held, waited) = match lock.try_lock() {
        Ok(held) => (held, false),
        Err(TryLockError::Poisoned(poisoned)) => (poisoned.into_inner(), false),
        Err(TryLockError::WouldBlock) => (lock.lock().unwrap_or_else(|p| p.into_inner()), true),
    };
    check(waited)?;
    let result = then();
    drop(held);
    result
}

/// The paste's clipboard steps, under the clipboard lock: `save` the clipboard, `write` the
/// text (our change count and whether it was written), then ⌘V with `post`. The save can
/// read megabytes, so a stop (`halted`) is asked again right before posting: on one the saved
/// clipboard goes straight back (`restore`) and nothing is posted. Otherwise returns what the
/// restore after the hold needs and how the write and post went.
fn save_write_post<S, O>(
    save: impl FnOnce() -> Result<S, Failure>,
    write: impl FnOnce() -> (O, Result<(), String>),
    halted: impl FnOnce() -> Option<Failure>,
    post: impl FnOnce() -> Result<(), String>,
    restore: impl FnOnce(S, O) -> bool,
) -> Result<(S, O, Result<(), String>), Failure> {
    let saved = save()?;
    let (ours, written) = write();
    if let Some(stop) = halted() {
        restore(saved, ours);
        return Err(stop);
    }
    Ok((saved, ours, written.and_then(|()| post())))
}

/// Whether focus must move to `element`: unless it is the `focused` one (unreadable counts as not).
fn focus_moves<E: PartialEq>(focused: Option<E>, element: &E) -> bool {
    focused.as_ref() != Some(element)
}

/// ⌘V in the current (or pinned) layout; not done when no key gives V.
fn paste_key() -> Result<(u64, u16), Failure> {
    crate::computer::actions::parse_combo("cmd+v").map_err(|_| Failure::not_done(NO_V_KEY))
}

/// Whether a field's mark (`Element::edit_mark`: length, selection) moved from `before`; an
/// unreadable one never counts as moved.
fn pasted<M: PartialEq>(before: Option<&M>, now: impl FnOnce() -> Option<M>) -> bool {
    before.is_some_and(|before| now().is_some_and(|now| now != *before))
}

/// What a paste reports: only one the field was seen to take counts as pasted.
fn paste_report(chars: usize, moved: bool, restored: bool) -> String {
    let note = if restored { "clipboard restored" } else { "the clipboard changed meanwhile, so it was left as it is" };
    if moved {
        format!("pasted {chars} characters; {note}")
    } else {
        format!("paste not confirmed: sent ⌘V with {chars} characters, but the focused field did not show them arriving; snapshot to check before pasting again; {note}")
    }
}

#[cfg(test)]
mod tests {
    use super::{focus_moves, paste_key, paste_report, pasted, save_write_post, under_clipboard};
    use crate::computer::mac::input::{self, Event};
    use crate::computer::activity::Failure;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Mutex,
    };
    use crate::computer::actions::{with_layout, Layout, COMMAND};
    use std::sync::Arc;

    #[test]
    fn paste_posts_the_key_the_layout_has_for_v() {
        assert_eq!(paste_key().map_err(|f| f.message), Ok((COMMAND, 9)), "US");
        let mut dvorak = Layout::us().plain;
        dvorak[9] = Some('.');
        dvorak[47] = Some('v');
        let found = with_layout(Arc::new(Layout::same(dvorak)), || paste_key().map_err(|f| f.message));
        assert_eq!(found, Ok((COMMAND, 47)), "Dvorak: V is key 47, key 9 is '.'");
        let none = with_layout(Arc::new(Layout::unreadable()), || paste_key().map_err(|f| f.message));
        assert_eq!(none, Err("Not done: couldn't find the V key on this keyboard layout.".to_string()));
    }

    #[test]
    fn focus_already_on_the_ref_skips_the_focus_wait() {
        assert!(!focus_moves(Some(3), &3), "already focused: no focus change will come");
        assert!(focus_moves(Some(4), &3), "elsewhere: wait for the move");
        assert!(focus_moves(None, &3), "nothing focused, or unreadable: wait");
    }

    #[test]
    fn a_paste_counts_as_read_once_the_field_moved() {
        let before = (Some(3), Some((3, 0)));
        assert!(!pasted(Some(&before), || Some(before)), "nothing yet");
        assert!(pasted(Some(&before), || Some((Some(8), Some((8, 0))))), "the text grew");
        assert!(pasted(Some(&before), || Some((Some(3), Some((6, 0))))), "same length, the caret moved");
        assert!(!pasted(Some(&before), || None), "unreadable now: not moved");
        assert!(!pasted(None::<&crate::computer::mac::ax::EditMark>, || panic!("no baseline: never polled")), "unreadable before");
    }

    #[test]
    fn an_unconfirmed_paste_is_not_reported_as_done() {
        assert_eq!(paste_report(5, true, true), "pasted 5 characters; clipboard restored");
        let unconfirmed = paste_report(5, false, true);
        assert!(unconfirmed.starts_with("paste not confirmed") && !unconfirmed.contains("pasted 5"), "{unconfirmed}");
        assert!(paste_report(5, false, false).contains("left as it is"));
    }

    #[test]
    fn paste_waiting_for_clipboard_lock_stops_without_posting() {
        let lock = Mutex::new(());
        let (stop, writes) = (AtomicBool::new(false), AtomicUsize::new(0));
        let check = |_waited: bool| if stop.load(Ordering::SeqCst) { Err(Failure::not_done("stopped by the user.")) } else { Ok(()) };
        let write = || {
            writes.fetch_add(1, Ordering::SeqCst);
            Ok("pasted")
        };
        let held = lock.lock().unwrap();
        let (started, on_start) = mpsc::channel();
        let result = std::thread::scope(|scope| {
            let paste = scope.spawn(|| {
                started.send(()).unwrap();
                under_clipboard(&lock, check, write)
            });
            on_start.recv().unwrap();
            // The stop comes while the paste can only be waiting for (or about to take) the lock.
            stop.store(true, Ordering::SeqCst);
            drop(held);
            paste.join().unwrap()
        });
        assert_eq!(result.map_err(|f| f.message), Err("Not done: stopped by the user.".to_string()));
        assert_eq!(writes.load(Ordering::SeqCst), 0, "no clipboard write and no ⌘V after the stop");
        stop.store(false, Ordering::SeqCst);
        assert_eq!(under_clipboard(&lock, check, write).map_err(|f| f.message), Ok("pasted"), "no stop: the paste goes");
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stop_during_clipboard_save_posts_no_paste() {
        let lock = Mutex::new(());
        let (stop, restored) = (AtomicBool::new(false), AtomicUsize::new(0));
        let paste = || {
            under_clipboard(&lock, |_| Ok(()), || {
                // The stop comes while the clipboard is being saved, after the lock's check.
                let save = || {
                    stop.store(true, Ordering::SeqCst);
                    Ok("saved")
                };
                let halted = || stop.load(Ordering::SeqCst).then(|| Failure::not_done("stopped by the user."));
                let restore = |saved: &str, ours: isize| {
                    assert_eq!((saved, ours), ("saved", 7), "the saved clipboard, over our own write");
                    restored.fetch_add(1, Ordering::SeqCst);
                    true
                };
                save_write_post(save, || (7, Ok(())), halted, || input::key(1, COMMAND, 9), restore)
            })
        };
        let (result, events) = input::recording(paste);
        assert_eq!(result.map(|_| ()).map_err(|f| f.message), Err("Not done: stopped by the user.".to_string()));
        assert!(!events.iter().any(|event| matches!(event, Event::Key { .. })), "no ⌘V after the stop: {events:?}");
        assert_eq!(restored.load(Ordering::SeqCst), 1, "the saved clipboard went back at once");
        // No stop: ⌘V goes, and the restore is left for after the hold.
        let (posted, events) = input::recording(|| save_write_post(|| Ok("saved"), || (7, Ok(())), || None, || input::key(1, COMMAND, 9), |_, _| panic!("not restored before the hold")));
        assert_eq!(posted.map_err(|f| f.message), Ok(("saved", 7, Ok(()))));
        assert!(events.contains(&Event::Key { code: 9, down: true, flags: COMMAND }), "{events:?}");
    }

    #[test]
    fn a_paste_that_waited_for_the_lock_is_told_so() {
        let lock = Mutex::new(());
        let waited = |expect: bool| move |waited: bool| if waited == expect { Ok(()) } else { Err(Failure::from("wrong wait")) };
        assert!(under_clipboard(&lock, waited(false), || Ok(())).is_ok(), "a free lock: no wait, so no re-read of policy and focus");
    }
}
