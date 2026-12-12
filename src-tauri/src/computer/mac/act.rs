//! Running an `act` batch: Accessibility actions first (nothing comes forward), synthetic
//! events posted to the app as the fallback, then an adaptive wait for the UI to settle.
//! Pointer actions are in `pointer`, text and keys in `text`, menu bar reads in `menu`.
use std::{
    cell::RefCell,
    thread::sleep,
    time::{Duration, Instant},
};

use super::{apps, ax::Element, capture, input, Target};
use crate::computer::actions::{bare_modifier, drag_points, element_refused, flag_names, layout, popup_hit_refused, unresolved, with_layout, Action, Button, Field, PasteChecks, UNCONFIRMED_FOCUS};
use crate::computer::activity::Failure;
use crate::computer::policy::{EXTENSION_REFUSAL, UNKNOWN_POINT_REFUSAL};

mod menu;
mod pointer;
mod text;

const POLL: Duration = Duration::from_millis(40);
/// One cap for the whole settle, the observer wait included.
const SETTLE_CAP: Duration = super::settle::CAP;

pub struct Run<'a> {
    pub session: &'a str,
    pub target: &'a Target,
    /// Why the call must stop (`Stop::why`: the user, a cancel or its deadline), once it must.
    pub stopped: &'a dyn Fn() -> Option<&'static str>,
    /// Policy re-checked before each action (`mac::guard`).
    pub guard: &'a dyn Fn() -> Result<(), Failure>,
    /// Called with screen points before each pointer action the user can see (agent
    /// cursor overlay): only where the target's window is the topmost one.
    pub point: &'a dyn Fn(f64, f64),
    /// Called after each action that worked; a note it returns is added to the report
    /// (the focus guard putting the user's app back in front).
    pub after: &'a dyn Fn() -> Option<String>,
    /// The on-screen windows of every app, listed once per action (and reused across
    /// scroll, hover and wait, which cannot open a window); cleared after any other action.
    pub windows: RefCell<Option<Vec<capture::Shown>>>,
}


/// A button `mouse_down` left down: released by its `mouse_up`, or where it was pressed when
/// the batch ends without one (a failure or a stop).
#[derive(Clone, Copy)]
struct Pressed {
    button: Button,
    window: capture::Listed,
    at: (f64, f64),
    /// Where the pointer is now (a `hover` while it is down drags it).
    now: (f64, f64),
}

/// What a batch holds down: buttons (`mouse_down`) and modifiers (`hold` of a bare modifier,
/// as (flag, key code)), all released when the batch ends.
#[derive(Default)]
struct Down {
    buttons: RefCell<Vec<Pressed>>,
    modifiers: RefCell<Vec<(u64, u16)>>,
}
impl Down {
    /// The flags of the modifiers held, which later events carry.
    fn flags(&self) -> u64 {
        self.modifiers.borrow().iter().fold(0, |flags, (flag, _)| flags | flag)
    }
}

/// Whether the clipboard holds something concealed; read only when a paste is at stake.
fn concealed() -> bool {
    apps::clipboard_sensitive()
}


impl Run<'_> {
    fn cancelled(&self) -> bool {
        (self.stopped)().is_some()
    }
    /// The stop as a failure (not done, with its reason), once the call must stop.
    fn halted(&self) -> Option<Failure> {
        (self.stopped)().map(Failure::not_done)
    }
    /// The element behind a ref, refused when it belongs to another process (a ref into an
    /// embedded view of another app must not reach that app) or lies inside a browser
    /// extension or password page (its web area's URL is read again: a page may have turned
    /// into one since the snapshot).
    fn element(&self, reference: &str) -> Result<Element, Failure> {
        let element = self.element_of(reference)?;
        if super::in_walled_page(self.session, &self.target.app.bundle_id, &element) {
            return Err(Failure::refused(EXTENSION_REFUSAL));
        }
        Ok(element)
    }
    /// `element` without the extension check (the pid check only).
    fn element_of(&self, reference: &str) -> Result<Element, String> {
        let element = super::element(self.session, &self.target.app.bundle_id, reference)?;
        if self.owns(&element) {
            return Ok(element);
        }
        Err(format!("{reference} does not belong to {}; take a new snapshot.", self.target.app.name))
    }
    /// Whether an element is the target app's to act on: its own process's, or an AppKit panel
    /// service hosted in its window (`policy::ref_pid_allowed`: a sandboxed app's save panel).
    fn owns(&self, element: &Element) -> bool {
        let Some(owner) = element.pid() else { return false };
        owner == self.pid() || crate::computer::policy::ref_pid_allowed(owner, self.pid(), apps::by_pid(owner).as_ref().map(|app| app.bundle_id.as_str()))
    }
    /// The app's windows among the on-screen ones, listed once per action.
    fn owned(&self) -> Vec<capture::Listed> {
        let mut cached = self.windows.borrow_mut();
        capture::owned(cached.get_or_insert_with(capture::on_screen), self.pid())
    }
    /// The on-screen window list if this action already has one (`mac::read` reuses it).
    pub fn shown(&self) -> Option<Vec<capture::Shown>> {
        self.windows.borrow().clone()
    }
    /// The app's on-screen window under a screen point, which pointer events are addressed
    /// to. A point inside one of its menu or pop-up windows goes through the menu checks:
    /// the item there is read by position and refused like a press by ref would be.
    fn window_at(&self, (x, y): (f64, f64)) -> Result<capture::Listed, Failure> {
        let window = capture::window_for(&self.owned(), self.target.frame, (x, y)).ok_or_else(|| {
            format!("No visible window of {} is at {},{} (screen points); the point is off its windows, or the window is hidden, minimized or on another Space. Nothing was sent.", self.target.app.name, x.round(), y.round())
        })?;
        let hit = Element::at(self.pid(), x, y).filter(|e| self.owns(e));
        // A point in a browser extension's page (a password manager's popup or autofill): the
        // snapshots' web-area map and one URL read, walking up only for an unknown element.
        // No element there (the app did not answer) in an app that may show a page: refused.
        match &hit {
            Some(hit) if super::in_walled_page(self.session, &self.target.app.bundle_id, hit) => return Err(Failure::refused(EXTENSION_REFUSAL)),
            None if super::may_show_web(&self.target.app.bundle_id, Some(self.pid())) => return Err(Failure::refused(UNKNOWN_POINT_REFUSAL)),
            _ => {}
        }
        if window.layer > 0 {
            let secure = || self.focused_secure();
            if let Some(reason) = popup_hit_refused(hit, &PasteChecks { clipboard_concealed: &concealed, focused_secure: &secure }) {
                return Err(Failure::refused(reason));
            }
        }
        Ok(window)
    }
    /// Whether a menu of the app is open on screen.
    fn menu_open(&self) -> bool {
        capture::menu_open(&self.owned())
    }
    fn center(&self, reference: &str) -> Result<(f64, f64), Failure> {
        let [x, y, w, h] = self.element(reference)?.frame().ok_or_else(|| format!("{reference} has no position on screen."))?;
        Ok((x + w / 2.0, y + h / 2.0))
    }
    /// Screen point for a ref or window point.
    fn place(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>) -> Result<(f64, f64), Failure> {
        match (reference, x, y) {
            (Some(r), _, _) => self.center(r),
            (None, Some(x), Some(y)) => Ok(self.target.screen(x, y)),
            _ => Err("give ref, or x and y".into()),
        }
    }
    fn pid(&self) -> i32 {
        self.target.app.pid
    }


    /// Whether a paste would land in a password field: the focused element is one, or the
    /// focus cannot be read (`PasteChecks::focused_secure`).
    fn focused_secure(&self) -> bool {
        !matches!(self.focused(), Ok(None) | Ok(Some((_, Field { secure: false, .. }))))
    }

    /// Refuses pressing a menu item by ref when `menu` would refuse it by path: the Apple
    /// menu, Services, submenus of the application menu, a paste of a concealed clipboard or
    /// into a password field.
    fn menu_item_allowed(&self, element: &Element) -> Result<(), Failure> {
        let secure = || self.focused_secure();
        element_refused(element, &PasteChecks { clipboard_concealed: &concealed, focused_secure: &secure }).map_or(Ok(()), |reason| Err(Failure::refused(reason)))
    }

    /// The app's focused element read as a field (`focused_field`): the one check before a
    /// type, key or paste without a ref.
    fn focused(&self) -> Result<Option<(Element, Field)>, Failure> {
        let walled = |element: &Element| super::in_walled_page(self.session, &self.target.app.bundle_id, element);
        focused_field(Element::application(self.pid()).focused().map_err(|_| ()), Element::field, walled)
    }

    /// Sleeps up to `time`, ending early on a stop.
    fn pause(&self, time: Duration) -> Result<(), Failure> {
        let deadline = Instant::now() + time;
        while Instant::now() < deadline {
            if let Some(stop) = self.halted() {
                return Err(stop);
            }
            sleep(POLL.min(deadline.saturating_duration_since(Instant::now())));
        }
        Ok(())
    }

    fn wait(&self, ms: u64) -> Result<String, Failure> {
        self.pause(Duration::from_millis(ms)).map(|()| format!("waited {ms} ms"))
    }

    /// `send` with `keys` behind the held modifiers ("shift+" + keys), so every key check sees
    /// the chord that is posted, under one read of the keyboard layout; a character that is on
    /// no key of the layout is refused.
    fn chord(&self, keys: &str, held: u64, send: impl FnOnce(&str) -> Result<String, Failure>) -> Result<String, Failure> {
        let keys = format!("{}{keys}", flag_names(held));
        with_layout(layout(), || match unresolved(&keys) {
            Some(reason) => Err(Failure::refused(reason)),
            None => send(&keys),
        })
    }

    /// `key` with every one of its checks (password field, menu chords, concealed paste, open
    /// menu), the key left down for `ms`; released after it, or at once on a stop. A bare
    /// modifier is pressed and stays down until the batch ends (`all`).
    fn hold(&self, keys: &str, ms: u64, last: bool, down: &Down) -> Result<String, Failure> {
        if let Some((flag, code)) = bare_modifier(keys) {
            input::modifier(self.pid(), code, down.flags() | flag)?;
            down.modifiers.borrow_mut().push((flag, code));
            self.pause(Duration::from_millis(ms))?;
            return Ok(format!("holding {} until the batch ends", keys.trim().to_lowercase()));
        }
        let (sent, held) = input::key_down_only(|| self.chord(keys, down.flags(), |keys| self.key(keys, last)));
        let paused = sent.and_then(|_| self.pause(Duration::from_millis(ms)));
        let released = held.map_or(Ok(()), |held| input::key_up(self.pid(), held));
        paused?;
        released?;
        Ok(format!("held {keys} for {ms} ms"))
    }

    /// Refuses a drop at `end` when another app's window is over it there (`what` says which
    /// action, `after` what became of it).
    fn drop_allowed(&self, end: (f64, f64), what: &str, after: &str) -> Result<(), Failure> {
        let on_top = capture::drop_owner(self.windows.borrow_mut().get_or_insert_with(capture::on_screen), end);
        match on_top.filter(|owner| *owner != self.pid()) {
            Some(other) => {
                let owner = apps::by_pid(other).map_or_else(|| format!("process {other}"), |app| app.name);
                Err(Failure::refused(format!("{what} on a window of {owner}, not {}; only drops inside the app's own visible windows are allowed. {after}", self.target.app.name)))
            }
            None => Ok(()),
        }
    }

    /// The screen point and window of a press or release, with a click's checks: a ref's
    /// element must be the app's, outside walled pages, and not a refused menu item; a point
    /// goes through `window_at`.
    fn press_point(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>) -> Result<((f64, f64), capture::Listed), Failure> {
        let at = match reference {
            Some(r) => {
                let element = self.element(r)?;
                self.menu_item_allowed(&element)?;
                let [x, y, w, h] = element.frame().ok_or_else(|| format!("{r} has no position on screen."))?;
                (x + w / 2.0, y + h / 2.0)
            }
            None => self.place(reference, x, y)?,
        };
        Ok((at, self.window_at(at)?))
    }

    fn mouse_down(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>, button: Button, down: &Down) -> Result<String, Failure> {
        let (at, window) = self.press_point(reference, x, y)?;
        self.pointer(at.0, at.1);
        input::press(self.pid(), &window, at.0, at.1, button, down.flags())?;
        down.buttons.borrow_mut().push(Pressed { button, window, at, now: at });
        Ok(format!("pressed {button:?} at {},{}", at.0.round(), at.1.round()).to_lowercase())
    }

    /// Releases the press of `button`; at another point it is a drag, whose end must be on one
    /// of the app's windows with no other app's window over it (as `drag`).
    fn mouse_up(&self, reference: &Option<String>, x: Option<f64>, y: Option<f64>, button: Button, down: &Down) -> Result<String, Failure> {
        let found = down.buttons.borrow().iter().position(|p| p.button == button);
        let index = found.ok_or_else(|| Failure::from(format!("The {button:?} button is not down.")))?;
        let press = down.buttons.borrow()[index];
        let (end, _) = self.press_point(reference, x, y)?;
        if end != press.at {
            self.drop_allowed(end, "The release would land", "The button is released where it was pressed.")?;
        }
        self.pointer(end.0, end.1);
        input::release(self.pid(), &press.window, press.now, end, button, down.flags())?;
        down.buttons.borrow_mut().remove(index);
        Ok(format!("released {button:?} at {},{}", end.0.round(), end.1.round()).to_lowercase())
    }

    /// One action (`last` when no other follows it in the batch), with whether the window
    /// list it leaves is current after it: scroll, hover and wait cannot open a window; a
    /// press whose list was taken after it may say so.
    fn one(&self, action: &Action, last: bool, down: &Down) -> Result<(String, bool), Failure> {
        let held = down.flags();
        let report = match action {
            Action::Click { reference, x, y, button, count, modifiers } => return self.click(reference, *x, *y, *button, count.unwrap_or(1), modifiers, held),
            Action::Scroll { reference, x, y, dx, dy, modifiers } => return self.scroll(reference, *x, *y, (*dx, *dy), modifiers, held).map(|report| (report, true)),
            Action::Hover { reference, x, y } => return self.hover(reference, *x, *y, down).map(|report| (report, true)),
            Action::Wait { ms } => return self.wait(*ms).map(|report| (report, true)),
            Action::Type { text, reference } => self.type_text(text, reference),
            Action::Key { keys } => self.chord(keys, held, |keys| self.key(keys, last)),
            Action::Drag { button, modifiers, .. } => self.drag(&drag_points(action)?, *button, modifiers, held),
            Action::Paste { text, reference } => self.paste(text, reference),
            Action::SetValue { reference, text } => {
                self.not_secure(Some(reference))?;
                Ok(self.element(reference)?.set_text("AXValue", text).map(|()| format!("set {reference}"))?)
            }
            Action::SelectText { reference, start, len, text, occurrence } => self.select_text(reference, *start, *len, text.as_deref(), *occurrence),
            Action::Focus { reference } => Ok(self.element(reference)?.set_bool("AXFocused", true).map(|()| format!("focused {reference}"))?),
            Action::Perform { reference, name } => {
                let element = self.element(reference)?;
                self.menu_item_allowed(&element)?;
                Ok(element.perform_quick(name).map(|done| format!("{name} {reference}{}", done.note()))?)
            }
            Action::Menu { path } => self.menu(path),
            Action::Hold { key, ms } => self.hold(key, *ms, last, down),
            Action::MouseDown { reference, x, y, button } => self.mouse_down(reference, *x, *y, *button, down),
            Action::MouseUp { reference, x, y, button } => self.mouse_up(reference, *x, *y, *button, down),
        };
        report.map(|report| (report, false))
    }

    /// Each action in turn; stops at the first failure or a stop. Returns the reports and
    /// the failure (index, failure). A failure that comes with a stop counts as not done.
    /// The app's observer is armed first (`settle::arm`), so the settle after the batch sees
    /// its notifications from the first action on and pays no registration.
    /// A button still down at the end (a failure or stop came before its `mouse_up`) is
    /// released where it was pressed; then the held modifiers, newest first.
    pub fn all(&self, actions: &[Action]) -> (Vec<String>, Option<(usize, Failure)>) {
        self.all_with(actions, Down::default())
    }

    /// `all` starting from what `down` already holds.
    fn all_with(&self, actions: &[Action], down: Down) -> (Vec<String>, Option<(usize, Failure)>) {
        let result = self.each(actions, &down);
        release_all(&down.buttons.take(), |press| input::release(self.pid(), &press.window, press.at, press.at, press.button, 0));
        let mut modifiers = down.modifiers.take();
        while let Some((_, code)) = modifiers.pop() {
            let rest = modifiers.iter().fold(0, |flags, (flag, _)| flags | flag);
            if let Err(error) = input::modifier(self.pid(), code, rest) {
                eprintln!("Computer use: could not release modifier key {code}: {error}");
            }
        }
        result
    }

    fn each(&self, actions: &[Action], down: &Down) -> (Vec<String>, Option<(usize, Failure)>) {
        super::settle::arm(self.pid());
        let mut done = Vec::new();
        for (index, action) in actions.iter().enumerate() {
            if let Some(stop) = self.halted() {
                return (done, Some((index, stop)));
            }
            if let Err(error) = (self.guard)() {
                return (done, Some((index, error.prefixed("Not run: "))));
            }
            let outcome = self.one(action, index + 1 == actions.len(), down);
            if !matches!(outcome, Ok((_, true))) {
                self.windows.take();
            }
            // Notifications from this action are delivered now, not counted against the
            // settle's quiet window.
            super::settle::reset(self.pid());
            match outcome {
                Ok((report, _)) => done.push(match (self.after)() {
                    Some(note) => format!("{report}. {note}"),
                    None => report,
                }),
                Err(error) => match (self.stopped)() {
                    Some(why) => return (done, Some((index, error.during_stop(why)))),
                    None => return (done, Some((index, error))),
                },
            }
        }
        (done, None)
    }
}

/// Releases each press in turn (newest first); one that fails is logged, the rest still go.
fn release_all(pressed: &[Pressed], release: impl Fn(&Pressed) -> Result<(), String>) {
    for press in pressed.iter().rev() {
        if let Err(error) = release(press) {
            eprintln!("Computer use: could not release the {:?} button: {error}", press.button);
        }
    }
}

/// A focused element as a field: None when nothing has focus; refused when the focus or its
/// role cannot be read (it may be a password field), or when it lies inside a walled page
/// (`walled`: a browser extension's popup, a password or internal page), where a ref click
/// may have moved focus.
fn focused_field<E>(focused: Result<Option<E>, ()>, field: impl Fn(&E) -> Option<Field>, walled: impl Fn(&E) -> bool) -> Result<Option<(E, Field)>, Failure> {
    let unconfirmed = || Failure::refused(UNCONFIRMED_FOCUS);
    let Some(element) = focused.map_err(|()| unconfirmed())? else { return Ok(None) };
    let field = field(&element).ok_or_else(unconfirmed)?;
    if walled(&element) {
        return Err(Failure::refused(EXTENSION_REFUSAL));
    }
    Ok(Some((element, field)))
}

/// Waits for the UI to stop changing, then reads it once. First choice: no Accessibility
/// notification from the app for 100 ms (`settle::wait_quiet`, at most 500 ms; an app that
/// keeps notifying is let go once the `fingerprint` holds still). Where no observer can be
/// made, a cheap `fingerprint` (a few Accessibility calls) right away and every 40 ms until
/// two in a row are the same, until 500 ms after the start (one cap shared with the
/// observer's registration, which may have run late) or `cancelled()`. Then the one full
/// `read`. Returns that read. Silence ends the observer wait after 120 ms (`settle_after`).
/// For the evals, which run batches of any kind.
#[cfg(test)]
pub fn settle<F: PartialEq, T>(pid: i32, cancelled: &dyn Fn() -> bool, fingerprint: impl FnMut() -> F, read: impl FnOnce() -> T) -> T {
    settle_after(pid, false, cancelled, fingerprint, None, read)
}

/// `settle`; `sync_ax`: the batch was synchronous Accessibility actions only, in an app that
/// is no web engine, so silence ends the observer wait after 20 ms. `before`: the fingerprint
/// taken before the batch, the first one the wait compares against (`still_since`).
pub fn settle_after<F: PartialEq, T>(pid: i32, sync_ax: bool, cancelled: &dyn Fn() -> bool, mut fingerprint: impl FnMut() -> F, before: Option<F>, read: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let quiet = {
        let mut unchanged = still_since(before, &mut fingerprint);
        super::settle::wait_quiet(pid, sync_ax, cancelled, &mut unchanged)
    };
    if quiet {
        return read();
    }
    settle_with(fingerprint, read, || start.elapsed(), sleep, cancelled)
}

/// Asked each time the settle wait checks a busy app: whether the `fingerprint` now is the
/// one before it. Seeded with `before` (the one from before the batch), the first check can
/// already end the wait; without it, the first only takes the baseline.
fn still_since<F: PartialEq>(before: Option<F>, mut fingerprint: impl FnMut() -> F) -> impl FnMut() -> bool {
    let mut previous = before;
    move || {
        let next = fingerprint();
        let same = previous.as_ref() == Some(&next);
        previous = Some(next);
        same
    }
}

fn settle_with<F: PartialEq, T>(mut fingerprint: impl FnMut() -> F, read: impl FnOnce() -> T, elapsed: impl Fn() -> Duration, mut wait: impl FnMut(Duration), cancelled: &dyn Fn() -> bool) -> T {
    let mut previous = fingerprint();
    while elapsed() < SETTLE_CAP && !cancelled() {
        wait(POLL);
        let next = fingerprint();
        if next == previous {
            break;
        }
        previous = next;
    }
    read()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Runs `settle_with` on a fake clock that only moves when it waits; returns the
    /// fingerprints taken, the full reads and the fake time spent.
    fn run(fingerprint: impl FnMut(u32) -> u32) -> (u32, u32, Duration) {
        run_until(fingerprint, u32::MAX)
    }

    /// `run`, stopped once `stop_after` fingerprints were taken.
    fn run_until(mut fingerprint: impl FnMut(u32) -> u32, stop_after: u32) -> (u32, u32, Duration) {
        let (prints, reads, clock) = (Cell::new(0), Cell::new(0), Cell::new(Duration::ZERO));
        settle_with(
            || {
                prints.set(prints.get() + 1);
                fingerprint(prints.get())
            },
            || reads.set(reads.get() + 1),
            || clock.get(),
            |time| clock.set(clock.get() + time),
            &|| prints.get() >= stop_after,
        );
        (prints.get(), reads.get(), clock.get())
    }

    fn this_process() -> Target {
        let pid = std::process::id() as i32;
        let app = apps::App { name: "Tests".into(), bundle_id: "com.example.tests".into(), pid, active: false, hidden: false };
        Target { app, window: Element::application(pid), title: String::new(), frame: [0.0, 0.0, 100.0, 100.0] }
    }

    #[test]
    fn a_seeded_settle_can_end_at_its_first_check() {
        let mut seeded = still_since(Some(7), || 7);
        assert!(seeded(), "the same print as before the batch: still at the first check");
        let mut moved = still_since(Some(6), || 7);
        assert!(!moved() && moved(), "a changed print first takes the baseline, then holds");
        let mut unseeded = still_since(None, || 7);
        assert!(!unseeded() && unseeded(), "no print from before: the first check only takes it");
    }

    #[test]
    fn a_late_registration_does_not_add_the_poll_cap() {
        // The observer's registration already took 600 ms of the shared 500 ms cap.
        let (prints, reads, clock) = (Cell::new(0), Cell::new(0), Cell::new(Duration::from_millis(600)));
        settle_with(|| prints.set(prints.get() + 1), || reads.set(reads.get() + 1), || clock.get(), |time| clock.set(clock.get() + time), &|| false);
        assert_eq!((prints.get(), reads.get(), clock.get()), (1, 1, Duration::from_millis(600)), "no poll: straight to the read");
        // 450 ms in: the poll gets only what is left of the cap.
        clock.set(Duration::from_millis(450));
        settle_with(|| clock.get(), || (), || clock.get(), |time| clock.set(clock.get() + time), &|| false);
        assert!(clock.get() <= SETTLE_CAP + POLL, "{:?}", clock.get());
    }

    #[test]
    fn guard_failure_stops_the_batch() {
        let target = this_process();
        let calls = Cell::new(0);
        let guard = || {
            calls.set(calls.get() + 1);
            if calls.get() == 1 { Ok(()) } else { Err(Failure::from("TextEdit is no longer running.")) }
        };
        let (never, point, after) = (|| None, |_: f64, _: f64| {}, || None);
        let run = Run { session: "guard-test", target: &target, stopped: &never, guard: &guard, point: &point, after: &after, windows: Default::default() };
        let actions = crate::computer::actions::parse(&serde_json::json!([{"type":"wait","ms":0},{"type":"wait","ms":0}])).unwrap();
        let (done, failure) = run.all(&actions);
        assert_eq!(done, ["waited 0 ms"]);
        assert_eq!(failure, Some((1, Failure::from("Not run: TextEdit is no longer running."))));
    }

    #[test]
    fn a_stop_mid_batch_skips_the_rest() {
        let target = this_process();
        let calls = Cell::new(0);
        let cancelled = || {
            calls.set(calls.get() + 1);
            (calls.get() >= 2).then_some("Stopped.")
        };
        let (ok, point, after) = (|| Ok(()), |_: f64, _: f64| {}, || Some("Focus note.".to_string()));
        let run = Run { session: "stop-test", target: &target, stopped: &cancelled, guard: &ok, point: &point, after: &after, windows: Default::default() };
        let actions = crate::computer::actions::parse(&serde_json::json!([{"type":"wait","ms":0},{"type":"wait","ms":2000},{"type":"wait","ms":0}])).unwrap();
        let started = Instant::now();
        let (done, failure) = run.all(&actions);
        // Shared CI runners are slow: 1 s is still far below the multi-second wait the stop cuts.
        assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
        assert_eq!(done, ["waited 0 ms. Focus note."], "the after note joins the report");
        assert_eq!(failure.map(|(index, failure)| (index, failure.outcome)), Some((1, crate::computer::activity::Outcome::NotDone)), "a stop is not done");
    }

    #[test]
    fn typing_into_a_focused_extension_page_is_refused() {
        let plain = |_: &u8| Some(Field::default());
        let in_page = |element: &u8| *element == 2;
        // Type, key and paste without a ref all read the focus through `focused_field`.
        let refused = focused_field(Ok(Some(2u8)), plain, in_page).unwrap_err();
        assert_eq!(refused, Failure::refused(EXTENSION_REFUSAL), "focus a ref click moved into an extension's popup");
        assert_eq!(refused.body(), EXTENSION_REFUSAL, "the key check matches it by body");
        assert_eq!(focused_field(Ok(Some(1u8)), plain, in_page).unwrap(), Some((1, Field::default())));
        assert_eq!(focused_field(Ok(None::<u8>), plain, in_page).unwrap(), None);
        assert_eq!(focused_field(Err(()), plain, in_page).unwrap_err(), Failure::refused(UNCONFIRMED_FOCUS));
        assert_eq!(focused_field(Ok(Some(1u8)), |_| None, in_page).unwrap_err(), Failure::refused(UNCONFIRMED_FOCUS));
    }

    #[test]
    fn a_failure_during_a_stop_keeps_a_refusal_and_else_says_why() {
        let refused = Failure::refused("The field is a password field.");
        assert_eq!(refused.clone().during_stop("The user stopped."), refused);
        assert_eq!(Failure::from("AXError -25204").during_stop(crate::computer::run::OUT_OF_TIME), Failure::not_done(crate::computer::run::OUT_OF_TIME), "not the raw error");
        assert_eq!(Failure::not_done("Menu slow.").during_stop("The user stopped."), Failure::not_done("The user stopped."));
    }

    #[test]
    fn refs_must_belong_to_the_target_process() {
        let target = this_process();
        let (never, ok, point, after) = (|| None, || Ok(()), |_: f64, _: f64| {}, || None);
        let run = Run { session: "pid-test", target: &target, stopped: &never, guard: &ok, point: &point, after: &after, windows: Default::default() };
        assert!(run.element("e1").err().unwrap().message.contains("Unknown ref"));
        let node = |pid: i32, children| crate::computer::tree::Node { key: Element::application(pid), role: "AXWindow".into(), subrole: String::new(), title: format!("p{pid}"), value: String::new(), chars: None, enabled: true, focused: false, frame: None, other_app: false, children };
        let tree = node(target.app.pid, vec![node(1, Vec::new())]);
        let read = super::super::record("pid-test", &target.app.bundle_id, &tree, 10, super::super::Shape::default(), true, super::super::Filter::default());
        assert_eq!(read.lines.len(), 2);
        assert!(run.element("e1").is_ok(), "the target's own element");
        assert!(run.element("e2").err().unwrap().message.contains("does not belong"), "another process's element");
    }


    #[test]
    fn presses_left_down_are_all_released_newest_first() {
        let window = capture::Listed { id: 7, bounds: [0.0, 0.0, 100.0, 100.0], layer: 0 };
        let pressed = [Pressed { button: Button::Left, window, at: (1.0, 2.0), now: (1.0, 2.0) }, Pressed { button: Button::Right, window, at: (3.0, 4.0), now: (9.0, 9.0) }];
        let released = RefCell::new(Vec::new());
        release_all(&pressed, |press| {
            released.borrow_mut().push((press.button, press.at));
            if press.button == Button::Right { Err("no event".into()) } else { Ok(()) }
        });
        assert_eq!(released.into_inner(), [(Button::Right, (3.0, 4.0)), (Button::Left, (1.0, 2.0))], "a failed release does not stop the next");
    }

    #[test]
    fn a_stop_before_a_hold_sends_nothing() {
        let target = this_process();
        let (stopped, ok, point, after) = (|| Some("Stopped."), || Ok(()), |_: f64, _: f64| {}, || None);
        let run = Run { session: "hold-test", target: &target, stopped: &stopped, guard: &ok, point: &point, after: &after, windows: Default::default() };
        let actions = crate::computer::actions::parse(&serde_json::json!([{"type":"hold","key":"a","ms":5000},{"type":"mouse_down","x":1,"y":1},{"type":"mouse_up","x":1,"y":1}])).unwrap();
        let started = Instant::now();
        let (done, failure) = run.all(&actions);
        // Shared CI runners are slow: 1 s is still far below the multi-second wait the stop cuts.
        assert!(done.is_empty() && started.elapsed() < Duration::from_secs(1));
        assert_eq!(failure.map(|(index, failure)| (index, failure.outcome)), Some((0, crate::computer::activity::Outcome::NotDone)));
    }

    /// Runs `actions` on this process with every event recorded; stopped once `stop_ms` passed.
    type Recorded = (Vec<String>, Option<(usize, Failure)>, Vec<input::Event>, Duration);

    fn recorded(actions: serde_json::Value, stop_ms: u64, down: Down) -> Recorded {
        let target = this_process();
        let started = Instant::now();
        let stopped = move || (started.elapsed() >= Duration::from_millis(stop_ms)).then_some("Stopped.");
        let (ok, point, after) = (|| Ok(()), |_: f64, _: f64| {}, || None);
        let run = Run { session: "poster-test", target: &target, stopped: &stopped, guard: &ok, point: &point, after: &after, windows: Default::default() };
        let actions = crate::computer::actions::parse(&actions).unwrap();
        let ((done, failure), events) = input::recording(|| run.all_with(&actions, down));
        (done, failure, events, started.elapsed())
    }

    fn not_done(failure: Option<(usize, Failure)>) -> Option<(usize, crate::computer::activity::Outcome)> {
        failure.map(|(index, failure)| (index, failure.outcome))
    }

    #[test]
    fn a_stop_mid_hold_still_releases_the_key() {
        // Tab: a character key needs a readable focused field, which a unit test process lacks.
        let (done, failure, events, took) = recorded(serde_json::json!([{"type":"hold","key":"tab","ms":5000}]), 50, Down::default());
        let code = crate::computer::actions::parse_combo("tab").unwrap().1;
        assert_eq!(events, [input::Event::Key { code, down: true, flags: 0 }, input::Event::Key { code, down: false, flags: 0 }]);
        // Shared CI runners are slow: 1 s is still far below the multi-second wait the stop cuts.
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert!(done.is_empty());
        assert_eq!(not_done(failure), Some((0, crate::computer::activity::Outcome::NotDone)));
    }

    #[test]
    fn a_stop_while_a_button_is_down_releases_it_once_where_it_was_pressed() {
        // As `mouse_down` leaves it (a unit test has no window to press in), then a long wait.
        let window = capture::Listed { id: 7, bounds: [0.0, 0.0, 100.0, 100.0], layer: 0 };
        let down = Down::default();
        down.buttons.borrow_mut().push(Pressed { button: Button::Left, window, at: (10.0, 20.0), now: (40.0, 20.0) });
        let (_, failure, events, took) = recorded(serde_json::json!([{"type":"wait","ms":5000}]), 50, down);
        assert_eq!(events, [input::Event::Mouse { kind: objc2_core_graphics::CGEventType::LeftMouseUp, at: (10.0, 20.0), button: Button::Left, clicks: 1, flags: 0, window }]);
        // Shared CI runners are slow: 1 s is still far below the multi-second wait the stop cuts.
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(not_done(failure), Some((0, crate::computer::activity::Outcome::NotDone)));
    }

    #[test]
    fn a_held_modifier_is_released_on_a_stop_and_carried_by_later_keys() {
        use crate::computer::actions::{COMMAND, SHIFT};
        let (_, failure, events, took) = recorded(serde_json::json!([{"type":"hold","key":"shift","ms":5000}]), 50, Down::default());
        assert_eq!(events, [input::Event::Modifier { code: 56, flags: SHIFT }, input::Event::Modifier { code: 56, flags: 0 }]);
        // Shared CI runners are slow: 1 s is still far below the multi-second wait the stop cuts.
        assert!(took < Duration::from_secs(1), "{took:?}");
        assert_eq!(not_done(failure), Some((0, crate::computer::activity::Outcome::NotDone)));
        // Two modifiers, then a key that carries both; released newest first at the end.
        let (done, failure, events, _) = recorded(serde_json::json!([{"type":"hold","key":"cmd","ms":0},{"type":"hold","key":"shift","ms":0},{"type":"key","keys":"left"}]), 60_000, Down::default());
        assert!(failure.is_none(), "{failure:?}");
        assert_eq!(done[2], "pressed cmd+shift+left");
        let both = COMMAND | SHIFT;
        assert_eq!(
            events,
            [
                input::Event::Modifier { code: 55, flags: COMMAND },
                input::Event::Modifier { code: 56, flags: both },
                input::Event::Key { code: 123, down: true, flags: both },
                input::Event::Key { code: 123, down: false, flags: both },
                input::Event::Modifier { code: 56, flags: COMMAND },
                input::Event::Modifier { code: 55, flags: 0 },
            ]
        );
        // Clicks, scrolls and drags OR the held flags into theirs (`modifier_flags(..) | held`).
        let down = Down::default();
        down.modifiers.borrow_mut().extend([(SHIFT, 56), (COMMAND, 55)]);
        assert_eq!(down.flags(), both);
    }

    #[test]
    fn chords_post_the_layouts_code_and_refuse_what_it_lacks() {
        use crate::computer::actions::{azerty, with_layout};
        with_layout(azerty(), || {
            // Under AZERTY ⌥⇧⌘Q is the key that gives q (code 0): Log Out, refused.
            let (_, failure, events, _) = recorded(serde_json::json!([{"type":"key","keys":"cmd+opt+shift+q"}]), 60_000, Down::default());
            assert!(events.is_empty() && failure.unwrap().1.message.contains("Apple menu"), "refused, nothing sent");
            let (_, failure, events, _) = recorded(serde_json::json!([{"type":"key","keys":"cmd+1"}]), 60_000, Down::default());
            let failure = failure.unwrap().1;
            assert!(events.is_empty() && failure.message.starts_with("Refused: ") && failure.message.contains("keyboard layout"), "{failure:?}");
        });
    }

    #[test]
    fn a_still_ui_costs_exactly_one_full_read() {
        assert_eq!(run(|_| 7), (2, 1, POLL), "two matching fingerprints, then one read");
    }

    #[test]
    fn settles_once_the_ui_stops_changing() {
        assert_eq!(run(|n| n.min(3)), (4, 1, POLL * 3));
    }

    #[test]
    fn a_stop_ends_the_fallback_poll() {
        let (prints, reads, time) = run_until(|n| n, 2);
        assert!(time <= POLL, "{time:?}");
        assert_eq!((prints, reads), (2, 1), "no fingerprint after the stop, still exactly one full read");
    }

    #[test]
    fn a_ui_that_never_settles_is_capped() {
        let (prints, reads, time) = run(|n| n);
        assert_eq!(reads, 1, "still one full read, at the cap");
        assert!(time <= SETTLE_CAP + POLL, "{time:?}");
        assert_eq!(prints, 1 + SETTLE_CAP.as_millis().div_ceil(POLL.as_millis()) as u32);
    }
}
