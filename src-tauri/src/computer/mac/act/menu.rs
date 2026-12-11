//! Menu bar reads for an `act` batch: the refused shortcuts a key chord is checked against
//! (cached per app), and the `menu` action.
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use super::{concealed, Run};
use crate::computer::actions::{menu_item_refused, resolve_menu_path, system_shortcuts_with, MenuElement, PasteChecks, Shortcut};
use crate::computer::activity::Failure;
use crate::computer::mac::ax::Element;

/// Pid → until when its menu bar read is reused, and the refused shortcuts found.
type ShortcutCache = HashMap<i32, (Instant, Vec<Shortcut>)>;
/// The refused shortcuts per app; a walk cut short is kept only briefly.
static SHORTCUTS: Mutex<Option<ShortcutCache>> = Mutex::new(None);
/// How long a menu bar read is reused for key chords: the Apple menu and the application
/// menu's submenus rarely change while an app runs.
const SHORTCUTS_TTL: Duration = Duration::from_secs(300);
/// How long a walk cut short is reused: repeated chords in a slow app do not each pay
/// `MENU_WALK`, and a fresh walk soon tries for the whole bar again.
const CUT_TTL: Duration = Duration::from_secs(2);
/// Apps whose menu bar walk is kept at once.
const SHORTCUTS_KEPT: usize = 16;
/// The longest a menu bar walk may take before a key chord is sent.
const MENU_WALK: Duration = Duration::from_millis(300);
/// The longest finding a `menu` action's item may take.
const MENU_PATH: Duration = Duration::from_millis(1500);

/// A menu element read with the short 0.25 s messaging timeout, its children and parent too
/// (the timeout is set per element; children otherwise get the 1 s default).
#[derive(Clone, PartialEq)]
struct Quick(Element);
impl MenuElement for Quick {
    fn role(&self) -> String {
        self.0.role()
    }
    fn title(&self) -> String {
        self.0.title()
    }
    fn identifier(&self) -> String {
        self.0.identifier()
    }
    fn parent(&self) -> Option<Self> {
        self.0.parent().map(|e| Quick(e.quick()))
    }
    fn children(&self) -> Vec<Self> {
        self.0.children().into_iter().map(|e| Quick(e.quick())).collect()
    }
    fn shortcut(&self) -> (String, i64) {
        self.0.shortcut()
    }
    fn title_and_shortcut(&self) -> (String, (String, i64)) {
        self.0.title_and_shortcut()
    }
}

/// The shortcuts of `pid`'s Apple menu, Services and application submenus
/// (`system_shortcuts_with`), read with short timeouts for at most `MENU_WALK` or until
/// `cancelled()` (`cached_or_walk`). None when the menu bar cannot be read (unknown); the list
/// of a walk cut short ends with `Shortcut::unread()` (cut), also while it is cached, so
/// `shortcut_refused` refuses the chords it could not check either way.
pub(super) fn menu_shortcuts(pid: i32, cancelled: &dyn Fn() -> bool) -> Option<Vec<Shortcut>> {
    let walk = || {
        let bar = Element::application(pid).quick().element("AXMenuBar")?;
        let walk = system_shortcuts_with(&Quick(bar.quick()), Instant::now() + MENU_WALK, cancelled);
        Some((walk.shortcuts, walk.cut))
    };
    cached_or_walk(Instant::now(), &SHORTCUTS, pid, walk, cancelled)
}

/// `pid`'s refused shortcuts from `cache` while they are fresh at `now`, else from `walk`
/// (shortcuts, cut short), which runs without the lock so a slow app never holds up another
/// task's keys. A whole walk is kept for `SHORTCUTS_TTL`; one cut short by its time for
/// `CUT_TTL`, so repeated chords in a slow app do not each pay `MENU_WALK`; one a stop cut short
/// says nothing about the app and is not kept. A walk cut short still returns what it found,
/// marked unread by `system_shortcuts_with`, and is cached with that mark.
fn cached_or_walk(now: Instant, cache: &Mutex<Option<ShortcutCache>>, pid: i32, walk: impl FnOnce() -> Option<(Vec<Shortcut>, bool)>, cancelled: &dyn Fn() -> bool) -> Option<Vec<Shortcut>> {
    let cached = cache.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|map| map.get(&pid)).filter(|(until, _)| now < *until).map(|(_, list)| list.clone());
    if cached.is_some() {
        return cached;
    }
    let (shortcuts, cut) = walk()?;
    if !(cut && cancelled()) {
        let until = now + if cut { CUT_TTL } else { SHORTCUTS_TTL };
        let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
        let map = guard.get_or_insert_with(HashMap::new);
        map.retain(|_, (until, _)| now < *until);
        crate::computer::tree::evict_oldest(map, SHORTCUTS_KEPT, |(until, _)| until.saturating_duration_since(now).as_millis() as u64);
        map.insert(pid, (until, shortcuts.clone()));
    }
    Some(shortcuts)
}

impl Run<'_> {
    /// Presses the menu bar item at `path` by Accessibility, which works in the background.
    /// Only the last item is pressed: pressing the menus above it would pop them open on
    /// screen. The Apple menu is out of reach.
    pub(super) fn menu(&self, path: &[String]) -> Result<String, Failure> {
        let bar = Element::application(self.pid()).quick().element("AXMenuBar").ok_or_else(|| format!("{} has no menu bar Accessibility can read.", self.target.app.name))?;
        let (Quick(item), mut checked) = resolve_menu_path(&Quick(bar.quick()), path, Instant::now() + MENU_PATH, &|| self.cancelled())?;
        if item.attribute("AXEnabled").is_some_and(|v| crate::computer::mac::ax::text(&v) == "false") {
            return Err(format!("{} is disabled right now.", path.join(" > ")).into());
        }
        (checked.cmd_char, checked.modifiers) = item.shortcut();
        checked.has_submenu = false;
        let secure = || self.focused_secure();
        if let Some(reason) = menu_item_refused(&checked, &PasteChecks { clipboard_concealed: &concealed, focused_secure: &secure }) {
            return Err(Failure::refused(reason));
        }
        let done = item.perform_quick("AXPress")?;
        Ok(format!("chose {}{}", path.join(" > "), done.note()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn menu_bar_reads_are_reused_unless_a_stop_cut_them() {
        let cache = Mutex::new(None);
        let walks = Cell::new(0);
        let walk = |cut: bool| {
            let walks = &walks;
            move || {
                walks.set(walks.get() + 1);
                Some((vec![Shortcut { key: "Q".into(), modifiers: 0, path: "Apple > Log Out".into() }], cut))
            }
        };
        let (never, stopped) = (|| false, || true);
        let t0 = Instant::now();
        assert_eq!(cached_or_walk(t0, &cache, 1, walk(false), &never).map(|list| list.len()), Some(1));
        assert!(cached_or_walk(t0 + Duration::from_secs(240), &cache, 1, walk(false), &never).is_some());
        assert_eq!(walks.get(), 1, "two chords within the TTL walk once");
        cached_or_walk(t0 + SHORTCUTS_TTL, &cache, 1, walk(false), &never);
        assert_eq!(walks.get(), 2, "walked again once the TTL ran out");
        assert!(cached_or_walk(t0, &cache, 2, walk(true), &stopped).is_some(), "a cut walk still returns what it found");
        cached_or_walk(t0, &cache, 2, walk(false), &never);
        assert_eq!(walks.get(), 4, "a walk a stop cut short is not kept");
        cached_or_walk(t0, &cache, 3, walk(true), &never);
        cached_or_walk(t0 + Duration::from_millis(1999), &cache, 3, walk(true), &never);
        assert_eq!(walks.get(), 5, "a walk its time cut short is reused briefly");
        cached_or_walk(t0 + CUT_TTL, &cache, 3, walk(false), &never);
        assert_eq!(walks.get(), 6, "and expires after 2 s");
        assert!(cached_or_walk(t0, &cache, 4, || None, &never).is_none(), "no menu bar");
    }

    #[test]
    fn a_cut_walk_stays_cut_while_cached() {
        let cache = Mutex::new(None);
        let never = || false;
        let cut = || Some((vec![Shortcut::unread()], true));
        let t0 = Instant::now();
        let first = cached_or_walk(t0, &cache, 1, cut, &never).unwrap();
        let again = cached_or_walk(t0 + Duration::from_millis(500), &cache, 1, || panic!("cached"), &never).unwrap();
        assert!(first.iter().any(Shortcut::is_unread) && again.iter().any(Shortcut::is_unread));
    }
}
