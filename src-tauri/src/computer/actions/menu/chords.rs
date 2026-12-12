//! Key chords: which chords are refused because they fire a menu item the `menu` action
//! refuses (the Apple menu, Services, submenus of the application menu), read from the app's
//! menu bar. A bar that cannot be read, or is read only in part, refuses every chord with
//! Command, Control or Option except a few editing chords.
use super::super::{key_char, COMMAND, CONTROL, OPTION, SHIFT};
use super::MenuElement;

/// A menu item's key equivalent, uppercase char and `AXMenuItemCmdModifiers`, with where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub key: String,
    pub modifiers: i64,
    pub path: String,
}

impl Shortcut {
    /// Stands for the menu items a walk did not read (cut short by its deadline, a stop or its
    /// element limit): they may hold any shortcut. Real shortcuts never have an empty key.
    pub fn unread() -> Self {
        Shortcut { key: String::new(), modifiers: 0, path: "the part of the menu bar that was not read".into() }
    }
    pub fn is_unread(&self) -> bool {
        self.key.is_empty()
    }
}

/// Chords refused even when the menu bar cannot be read: Log Out (⇧⌘Q), Log Out at once
/// (⌥⇧⌘Q), Lock Screen (⌃⌘Q) and Force Quit (⌥⌘⎋), all in the Apple menu. By the character
/// the current layout gives the posted key (`key_char`), as the menu matches it.
const ALWAYS_REFUSED: [(u64, char); 4] = [(COMMAND | SHIFT, 'Q'), (COMMAND | SHIFT | OPTION, 'Q'), (COMMAND | CONTROL, 'Q'), (COMMAND | OPTION, '\u{1b}')];
/// Chords still sent when the menu bar cannot be read in full: ⌘C, ⌘V, ⌘X, ⌘A, ⌘Z, ⇧⌘Z,
/// ⌘S, ⌘F, ⌘W, ⌘T, ⌘L (by character), and the arrow keys with any modifiers.
const SAFE_UNCHECKED: [(u64, char); 11] = [(COMMAND, 'C'), (COMMAND, 'V'), (COMMAND, 'X'), (COMMAND, 'A'), (COMMAND, 'Z'), (COMMAND | SHIFT, 'Z'), (COMMAND, 'S'), (COMMAND, 'F'), (COMMAND, 'W'), (COMMAND, 'T'), (COMMAND, 'L')];
const ARROWS: std::ops::RangeInclusive<u16> = 123..=126;
/// Menu elements read at most when collecting the bar's refused shortcuts.
const MAX_MENU_ELEMENTS: usize = 600;

/// The refused shortcuts a menu bar walk found; `cut` when its deadline, a stop or its element
/// limit ended it before it was through: the list may be missing some, and then ends with
/// `Shortcut::unread()`, so a cut list is never taken for a whole one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walk {
    pub shortcuts: Vec<Shortcut>,
    pub cut: bool,
}

/// The shortcuts a key chord must not fire, from the menu bar: every item of the Apple menu,
/// and the items inside the application menu's submenus (Services among them) up to two
/// levels deep. Plain items of the application menu (Quit, Hide, Settings…) stay allowed.
/// The walk stops once `deadline` passes or `cancelled()` turns true, checked before every
/// read, and then reports `cut`, as it does once it has read `MAX_MENU_ELEMENTS` items.
pub fn system_shortcuts_with<E: MenuElement>(bar: &E, deadline: std::time::Instant, cancelled: &dyn Fn() -> bool) -> Walk {
    system_shortcuts_at(bar, deadline, &std::time::Instant::now, cancelled)
}

/// `system_shortcuts_with` on the clock `now` (tests drive it with a fake one).
fn system_shortcuts_at<E: MenuElement>(bar: &E, deadline: std::time::Instant, now: &dyn Fn() -> std::time::Instant, cancelled: &dyn Fn() -> bool) -> Walk {
    let stop = || now() >= deadline || cancelled();
    let mut walker = Walker { stop: &stop, budget: MAX_MENU_ELEMENTS, walk: Walk::default() };
    if walker.halted() {
        walker.walk.shortcuts.push(Shortcut::unread());
        return walker.walk;
    }
    for (index, top) in bar.children().into_iter().take(2).enumerate() {
        if walker.halted() {
            break;
        }
        // Apple menu: from its first level; application menu: from inside its submenus.
        let (from, to) = if index == 0 { (1, 4) } else { (2, 3) };
        let title = top.title();
        walker.collect(&top, title, 0, from, to);
    }
    if walker.walk.cut {
        walker.walk.shortcuts.push(Shortcut::unread());
    }
    walker.walk
}

struct Walker<'a> {
    stop: &'a dyn Fn() -> bool,
    budget: usize,
    walk: Walk,
}
impl Walker<'_> {
    /// Whether the walk must end now; once true it stays true.
    fn halted(&mut self) -> bool {
        if !self.walk.cut && (self.stop)() {
            self.walk.cut = true;
        }
        self.walk.cut
    }

    /// Items under `element` (a menu bar item or menu item) at levels `from..=to` below the
    /// bar item. Every element read is preceded by a stop check, so a slow app overshoots
    /// the deadline by one read at most.
    fn collect<E: MenuElement>(&mut self, element: &E, path: String, level: usize, from: usize, to: usize) {
        if self.halted() {
            return;
        }
        for child in element.children() {
            if self.halted() {
                return;
            }
            let items = if child.role() == "AXMenu" {
                if self.halted() {
                    return;
                }
                child.children()
            } else {
                vec![child]
            };
            for item in items {
                if self.budget == 0 {
                    self.walk.cut = true;
                }
                if self.halted() {
                    return;
                }
                self.budget -= 1;
                // An item whose shortcut counts is read in one call.
                let (title, shortcut) = if level + 1 >= from {
                    let (title, shortcut) = item.title_and_shortcut();
                    (title, Some(shortcut))
                } else {
                    (item.title(), None)
                };
                let path = format!("{path} > {title}");
                if let Some((key, modifiers)) = shortcut.filter(|(key, _)| !key.trim().is_empty()) {
                    self.walk.shortcuts.push(Shortcut { key: key.trim().to_uppercase(), modifiers, path: path.clone() });
                }
                if level + 1 < to {
                    self.collect(&item, path, level + 1, from, to);
                }
            }
        }
    }
}

/// Whether chord (`flags`, `code`) fires `shortcut`. A chord with Shift also matches an item
/// without it (an uppercase key equivalent can stand for Shift), so the check errs on refusing.
fn fires(shortcut: &Shortcut, flags: u64, code: u16) -> bool {
    const SHIFT_BIT: i64 = 1;
    const OPTION_BIT: i64 = 2;
    const CONTROL_BIT: i64 = 4;
    const NO_COMMAND_BIT: i64 = 8;
    let m = shortcut.modifiers;
    let same = |flag: u64, bit: i64| (flags & flag != 0) == (m & bit != 0);
    let char_matches = key_char(code, flags).is_some_and(|c| shortcut.key.chars().eq(std::iter::once(c)));
    char_matches && (flags & COMMAND != 0) == (m & NO_COMMAND_BIT == 0) && same(OPTION, OPTION_BIT) && same(CONTROL, CONTROL_BIT) && (same(SHIFT, SHIFT_BIT) || flags & SHIFT != 0)
}

/// Why key chord `keys` (`flags`, `code`) is refused: it is one of `ALWAYS_REFUSED`; it fires
/// one of `shortcuts` (`system_shortcuts_with`); or the menu bar is unknown (`shortcuts` None)
/// or was read only in part (`Shortcut::unread()` in the list) and the chord holds Command,
/// Control or Option and is not one of `SAFE_UNCHECKED` or an arrow: an unread item, a Service
/// or a Shortcuts action among them, may be bound to it.
pub fn shortcut_refused(shortcuts: Option<&[Shortcut]>, keys: &str, flags: u64, code: u16) -> Option<String> {
    shortcut_refused_with(shortcuts, super::installed_service_shortcuts().as_deref(), keys, flags, code)
}

/// `shortcut_refused` with the installed services' key equivalents (`services`, from `pbs`;
/// None when they could not be read): the Services submenu fills only when opened, so the
/// menu bar walk may not see them. Unreadable, every Command-Shift chord but ⇧⌘Z and the
/// arrows is refused, where services sit by default.
pub fn shortcut_refused_with(shortcuts: Option<&[Shortcut]>, services: Option<&[Shortcut]>, keys: &str, flags: u64, code: u16) -> Option<String> {
    let bits = flags & (COMMAND | SHIFT | OPTION | CONTROL);
    let char = key_char(code, bits);
    if char.is_some_and(|c| ALWAYS_REFUSED.contains(&(bits, c))) {
        return Some(format!("{keys} is a system shortcut in the Apple menu (log out, lock the screen or force quit); it is not available."));
    }
    let list = shortcuts.unwrap_or_default();
    if let Some(hit) = list.iter().find(|s| !s.is_unread() && fires(s, bits, code)) {
        return Some(format!("{keys} would choose {} (the Apple menu, Services or a submenu of the application menu, which run system or other apps' actions); it is not available.", hit.path));
    }
    // The layout tables have no Shift layer, so a symbol key equivalent (`*`) cannot be told
    // from its unshifted key: it is taken to be any Command-Shift chord on a non-letter key.
    let shifted_symbol = |s: &Shortcut| bits & (COMMAND | SHIFT) == COMMAND | SHIFT && !s.key.chars().all(char::is_alphanumeric) && !char.is_some_and(char::is_alphabetic);
    if let Some(hit) = services.unwrap_or_default().iter().find(|s| bits & COMMAND != 0 && (fires(s, bits, code) || shifted_symbol(s))) {
        return Some(format!("{keys} would run an installed service ({}); it is not available.", hit.path));
    }
    let unread = shortcuts.is_none() || list.iter().any(Shortcut::is_unread);
    let safe = char.is_some_and(|c| SAFE_UNCHECKED.contains(&(bits, c))) || ARROWS.contains(&code);
    if services.is_none() && bits & (COMMAND | SHIFT) == COMMAND | SHIFT && !safe {
        return Some(format!("{keys} could not be checked against the installed services' shortcuts (they could not be read), and a service may be bound to it; it is not available."));
    }
    (unread && bits & (COMMAND | CONTROL | OPTION) != 0 && !safe).then(|| format!("{keys} could not be checked against the app's menu bar (it did not answer, or only in part), and a Service or Shortcuts action may be bound to it; it is not available. Use the menu action, or one of the editing chords ⌘C, ⌘V, ⌘X, ⌘A, ⌘Z, ⇧⌘Z, ⌘S, ⌘F, ⌘W, ⌘T, ⌘L or an arrow key."))
}

/// Why key combo `keys` is refused, given the app's menu bar (None when it cannot be read):
/// what `mac::act` checks, there with the walk cached for a few seconds.
#[cfg(test)]
pub fn key_refused<E: MenuElement>(bar: Option<&E>, keys: &str) -> Option<String> {
    let (flags, code) = super::super::parse_combo(keys).ok()?;
    let far = std::time::Instant::now() + std::time::Duration::from_secs(60);
    shortcut_refused(bar.map(|bar| system_shortcuts_with(bar, far, &|| false).shortcuts).as_deref(), keys, flags, code)
}

#[cfg(test)]
mod tests {
    use super::super::fake::{menu_bar, Fake, Slow};
    use super::*;

    #[test]
    fn key_chords_that_fire_system_menu_items_are_refused() {
        let bar = menu_bar();
        let refused = |keys: &str| key_refused(Some(&bar), keys);
        assert!(refused("cmd+shift+q").is_some(), "Log Out");
        assert!(refused("cmd+q").is_none(), "Quit is a plain item of the application menu");
        assert!(refused("cmd+n").is_none(), "File > New");
        assert!(refused("cmd+shift+l").unwrap().contains("Services > Search With Google"), "a Services item");
        assert!(refused("cmd+l").is_none(), "without Shift it is another chord");
        assert!(refused("cmd+opt+shift+l").is_none(), "with Option too");
        let walk = system_shortcuts_with(&bar, std::time::Instant::now() + std::time::Duration::from_secs(60), &|| false);
        assert!(!walk.cut);
        assert_eq!(walk.shortcuts.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["Apple > Log Out", "TextEdit > Services > Search With Google"]);
    }
    #[test]
    fn a_slow_menu_bar_walk_stops_at_its_deadline_or_a_stop() {
        use std::time::{Duration, Instant};
        // A fake clock that moves 20 ms per check (one read follows each): 600 items would take 12 s.
        let (started, step) = (Instant::now(), Duration::from_millis(20));
        let clock = std::cell::Cell::new(started);
        let tick = || { clock.set(clock.get() + step); clock.get() };
        let walk = system_shortcuts_at(&Slow(0, 0), started + Duration::from_millis(300), &tick, &|| false);
        assert_eq!(clock.get(), started + Duration::from_millis(300), "no check runs past the deadline");
        assert!(walk.cut, "the walk says it is incomplete");
        assert!(!walk.shortcuts.is_empty() && walk.shortcuts.len() < 600, "what it read is kept: {}", walk.shortcuts.len());
        // The stop is driven by a check count, not the clock: it ends the walk at the next check.
        let checks = std::cell::Cell::new(0);
        let walk = system_shortcuts_with(&Slow(0, 20), Instant::now() + Duration::from_secs(60), &|| { checks.set(checks.get() + 1); checks.get() > 3 });
        assert!(walk.cut);
        assert!(walk.shortcuts.len() <= 3, "nothing is read after the stop: {}", walk.shortcuts.len());
        assert_eq!(checks.get(), 4, "the walk ends at the first stop it sees");
        // A cut walk still refuses the always-refused chords and whatever it matched.
        assert!(shortcut_refused(Some(walk.shortcuts.as_slice()), "cmd+shift+q", COMMAND | SHIFT, 12).is_some());
        assert!(shortcut_refused(Some(&[][..]), "cmd+s", COMMAND, 1).is_none());
    }
    #[test]
    fn logout_lock_and_force_quit_are_refused_without_a_menu_bar() {
        for keys in ["cmd+shift+q", "cmd+opt+shift+q", "ctrl+cmd+q", "cmd+opt+esc", "Shift+Cmd+Q"] {
            assert!(key_refused(None::<&Fake>, keys).unwrap().contains("Apple menu"), "{keys}");
        }
    }

    #[test]
    fn checks_use_the_character_the_layout_gives_the_posted_key() {
        use crate::computer::actions::{azerty, with_layout};
        with_layout(azerty(), || {
            // ⌥⇧⌘A posts AZERTY's a (code 12, US q): not Log Out (only unchecked, with no bar).
            assert!(!key_refused(None::<&Fake>, "cmd+opt+shift+a").unwrap().contains("Apple menu"));
            assert!(key_refused(Some(&menu_bar()), "cmd+opt+shift+a").is_none());
            // ⌥⇧⌘Q posts code 0, which AZERTY reads as q: refused, whatever the input said.
            assert!(key_refused(None::<&Fake>, "cmd+opt+shift+q").unwrap().contains("Apple menu"));
            assert!(shortcut_refused(None, "x", COMMAND | SHIFT | OPTION, 0).unwrap().contains("Apple menu"));
            assert!(!shortcut_refused(None, "x", COMMAND | SHIFT | OPTION, 12).is_some_and(|r| r.contains("Apple menu")));
            // Safe editing chords by character: ⌘A and ⌘Z are codes 12 and 13 there.
            assert!(key_refused(None::<&Fake>, "cmd+a").is_none() && key_refused(None::<&Fake>, "cmd+z").is_none());
            assert!(shortcut_refused(None, "x", COMMAND, 0).unwrap().contains("could not be checked"), "code 0 is ⌘Q on AZERTY");
            // The menu bar's Log Out ('Q') matches the key that gives q.
            assert!(key_refused(Some(&menu_bar()), "cmd+shift+q").is_some());
        });
    }

    #[test]
    fn chords_with_modifiers_are_refused_when_the_menu_bar_is_unknown_or_cut() {
        use std::time::{Duration, Instant};
        // Unknown: no menu bar. Cut: a walk stopped before its first read.
        let cut = system_shortcuts_with(&menu_bar(), Instant::now() + Duration::from_secs(60), &|| true);
        assert!(cut.cut && cut.shortcuts == [Shortcut::unread()], "{cut:?}");
        for shortcuts in [None, Some(cut.shortcuts.as_slice())] {
            let refused = |keys: &str| {
                let (flags, code) = super::super::super::parse_combo(keys).unwrap();
                shortcut_refused(shortcuts, keys, flags, code)
            };
            for keys in ["cmd+q", "ctrl+q", "opt+e", "cmd+shift+l", "ctrl+cmd+t", "cmd+opt+s", "cmd+shift+s", "cmd+k", "cmd+return"] {
                assert!(refused(keys).unwrap().contains("could not be checked"), "{keys}");
            }
            for keys in ["cmd+c", "cmd+v", "cmd+x", "cmd+a", "cmd+z", "cmd+shift+z", "cmd+s", "cmd+f", "cmd+w", "cmd+t", "cmd+l", "opt+left", "cmd+shift+right", "ctrl+up", "return", "esc", "shift+tab", "a"] {
                assert!(refused(keys).is_none(), "{keys}");
            }
        }
        // A safe chord a partial walk did find on a refused item is still refused.
        let partial = [Shortcut { key: "S".into(), modifiers: 0, path: "App > Services > Run Script".into() }, Shortcut::unread()];
        assert!(shortcut_refused(Some(&partial), "cmd+s", COMMAND, 1).unwrap().contains("Run Script"));
        // A whole walk allows the chords it did not find.
        assert!(key_refused(Some(&menu_bar()), "cmd+k").is_none());
    }

    #[test]
    fn a_walk_that_reaches_its_element_limit_is_cut() {
        // 600 items, no deadline: the limit ends the walk with items still unread.
        let walk = system_shortcuts_with(&Slow(0, 0), std::time::Instant::now() + std::time::Duration::from_secs(600), &|| false);
        assert!(walk.cut && walk.shortcuts.last() == Some(&Shortcut::unread()), "{} shortcuts", walk.shortcuts.len());
        assert!(shortcut_refused(Some(&walk.shortcuts), "cmd+j", COMMAND, 38).unwrap().contains("could not be checked"));
    }

    #[test]
    fn a_service_shortcut_is_refused_when_the_services_menu_is_unfilled() {
        use super::super::dumped_service_shortcuts;
        use std::time::{Duration, Instant};
        // Services fills lazily: its submenu holds nothing when the bar is walked.
        let nodes = std::rc::Rc::new(vec![("AXMenuBar", "", None), ("AXMenuBarItem", "Apple", Some(0)), ("AXMenu", "", Some(1)), ("AXMenuBarItem", "TextEdit", Some(0)), ("AXMenu", "", Some(3)), ("AXMenuItem", "Services", Some(4)), ("AXMenu", "", Some(5))]);
        let walk = system_shortcuts_with(&Fake::new(0, nodes), Instant::now() + Duration::from_secs(60), &|| false);
        assert!(!walk.cut && walk.shortcuts.is_empty(), "{walk:?}");
        let dump = "{\n NSMenuItem = {\n default = \"Make Sticky\";\n };\n NSKeyEquivalent = {\n default = \"@*\";\n };\n },\n {\n NSKeyEquivalent = {\n default = Y;\n };\n }";
        let services = dumped_service_shortcuts(dump);
        assert_eq!(services.iter().map(|s| (s.key.as_str(), s.modifiers)).collect::<Vec<_>>(), [("*", 0), ("Y", 1)]);
        let refused = |keys: &str, services: Option<&[Shortcut]>| {
            let (flags, code) = super::super::super::parse_combo(keys).unwrap();
            shortcut_refused_with(Some(&walk.shortcuts), services, keys, flags, code)
        };
        assert!(refused("cmd+shift+8", Some(&services)).unwrap().contains("installed service"), "⇧⌘8 gives * on US");
        assert!(refused("cmd+shift+k", Some(&services[..1])).is_none() && refused("cmd+8", Some(&services[..1])).is_none(), "a letter, or no Shift: not *");
        assert!(refused("cmd+shift+y", Some(&services)).unwrap().contains("installed service"), "an uppercase key equivalent");
        assert!(refused("cmd+y", Some(&services)).is_none() && refused("cmd+shift+k", Some(&services)).is_none());
        // Services unreadable: every Command-Shift chord but ⇧⌘Z and the arrows is refused.
        for keys in ["cmd+shift+k", "cmd+shift+8", "cmd+opt+shift+y"] {
            assert!(refused(keys, None).unwrap().contains("installed services"), "{keys}");
        }
        for keys in ["cmd+shift+z", "cmd+shift+left", "cmd+k", "cmd+c"] {
            assert!(refused(keys, None).is_none(), "{keys}");
        }
    }
}
