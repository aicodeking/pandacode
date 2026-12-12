//! Menu checks: which menu items, element presses and key chords (`chords`) are refused (the
//! Apple menu, Services and Quick Actions, installed services in context menus (`services`),
//! submenus of the application menu, pastes of a concealed clipboard or into a focused
//! password field). `mac::act` reads the elements.
mod chords;
#[cfg(test)]
mod fake;
mod services;
pub use chords::*;
pub use services::*;

/// A menu title for comparing: trimmed, lowercase, curly quotes straightened, without a
/// trailing ellipsis ("Save As…" and "save as..." are the same item).
fn menu_key(title: &str) -> String {
    let flat: String = title.trim().to_lowercase().chars().map(|c| match c {
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        c => c,
    }).collect();
    flat.trim_end_matches('…').trim_end_matches("...").trim_end().to_string()
}

/// Whether a menu item titled `title` is the one the agent named.
pub fn menu_title_matches(title: &str, wanted: &str) -> bool {
    !title.trim().is_empty() && menu_key(title) == menu_key(wanted)
}

/// Whether a menu item's shortcut is a paste: `AXMenuItemCmdChar` V with Command and no
/// Control (`AXMenuItemCmdModifiers` bits: 1 Shift, 2 Option, 4 Control, 8 no Command).
pub fn menu_item_pastes(cmd_char: &str, modifiers: i64) -> bool {
    const CONTROL: i64 = 4;
    const NO_COMMAND: i64 = 8;
    cmd_char.trim().eq_ignore_ascii_case("v") && modifiers & (CONTROL | NO_COMMAND) == 0
}

// ponytail: fixed title lists for the languages macOS ships most; a paste item without a ⌘V
// shortcut or identifier in another language still gets through. Upgrade path: read the
// localized titles from AppKit's own bundle (NSMenu "Paste"/"Services" strings).
/// "Paste" in the main macOS languages; "Paste and Match Style" and the like match by prefix.
const PASTE_TITLES: [&str; 19] = ["Paste", "Einfügen", "Coller", "Pegar", "Incolla", "ペースト", "粘贴", "贴上", "貼上", "붙여넣기", "Colar", "Вставить", "Wklej", "Plakken", "Klistra in", "Lim inn", "Liitä", "Indsæt", "Sett inn"];

/// Whether `title` is `word` or starts with it as a whole word ("Paste and Match Style").
/// Scripts without spaces between words (CJK) match any prefix.
fn starts_with_word(title: &str, word: &str) -> bool {
    let (title, word) = (menu_key(title), menu_key(word));
    let Some(rest) = title.strip_prefix(&word) else { return false };
    let spaced = word.chars().last().is_some_and(|c| (c as u32) < 0x2E80);
    !spaced || rest.chars().next().is_none_or(|c| !c.is_alphanumeric())
}

/// Whether a menu item pastes, by its shortcut, its title in any listed language, or its
/// identifier (`paste:`, `pasteAsPlainText:`…).
pub fn menu_item_is_paste(title: &str, identifier: &str, cmd_char: &str, modifiers: i64) -> bool {
    menu_item_pastes(cmd_char, modifiers) || PASTE_TITLES.iter().any(|word| starts_with_word(title, word)) || identifier.to_ascii_lowercase().starts_with("paste")
}


/// A menu item as the refusal rules see it. `path`: titles from the menu bar item (or a
/// context menu's first level) down to the item; `identifiers`: their AXIdentifiers, where
/// read; `bar`: the menu bar item's position in the menu bar (0 is the Apple menu, 1 the
/// application menu), None in a context or pop-up menu; `has_submenu`: the item opens one.
#[derive(Clone, Debug, Default)]
pub struct MenuItem {
    pub path: Vec<String>,
    pub identifiers: Vec<String>,
    pub bar: Option<usize>,
    pub has_submenu: bool,
    pub cmd_char: String,
    pub modifiers: i64,
}

/// What a paste is checked against, asked only for a paste: whether the clipboard holds
/// something concealed, and whether the focused element is a password field (true too when
/// it cannot be read).
pub struct PasteChecks<'a> {
    pub clipboard_concealed: &'a dyn Fn() -> bool,
    pub focused_secure: &'a dyn Fn() -> bool,
}

/// Why a paste named `shown` is refused now, if it is.
fn paste_refused(shown: &str, checks: &PasteChecks) -> Option<String> {
    if (checks.clipboard_concealed)() {
        return Some(format!("{shown} would paste the clipboard, which holds something marked concealed (a password, say). Use the paste action with the text instead."));
    }
    (checks.focused_secure)().then(|| format!("{shown} would paste into the focused field, which is a password field (or could not be read): computer use never pastes there. Ask the user to enter it with pandacode_computer_handoff."))
}

/// Why pressing a menu item is refused, if it is: the Apple menu, any Services or Quick
/// Actions menu (by title in the listed languages, by identifier, or by position as a submenu
/// of the application menu), in a context or pop-up menu an item titled like an installed
/// service (`installed_service`; every item when they cannot be read), and a paste (by
/// shortcut, title or identifier) while the clipboard holds something concealed or a password
/// field has focus. `checks` are asked only for a paste item.
pub fn menu_item_refused(item: &MenuItem, checks: &PasteChecks) -> Option<String> {
    menu_item_refused_with(item, checks, &installed_service)
}

/// `menu_item_refused` with the installed-service lookup given: Some(true) a service,
/// Some(false) not, None unknown.
fn menu_item_refused_with(item: &MenuItem, checks: &PasteChecks, installed: &dyn Fn(&str) -> Option<bool>) -> Option<String> {
    let shown = item.path.join(" > ");
    if item.bar == Some(0) {
        return Some(format!("{shown} is in the Apple menu, which is out of reach."));
    }
    let depth = item.path.len().saturating_sub(1);
    let services = item.path.iter().any(|t| services_title(t)) || item.identifiers.iter().any(|id| id.to_ascii_lowercase().contains("service"));
    if services || (item.bar == Some(1) && (depth >= 2 || (depth == 1 && item.has_submenu))) {
        return Some(format!("{shown} opens a submenu of the application menu or a Services menu (they run other apps' actions); it is not available."));
    }
    // Context menus list services inline, with no Services parent or identifier to tell.
    if item.bar.is_none() {
        let lookups: Vec<Option<bool>> = item.path.iter().map(|title| installed(title)).collect();
        if lookups.contains(&None) {
            return Some(format!("{shown} is in a context or pop-up menu, and the installed services it could be one of could not be read; it is not available. Use the menu action on the menu bar instead."));
        }
        if lookups.contains(&Some(true)) {
            return Some(format!("{shown} is titled like an installed service or Quick Action (they run other apps' actions and scripts); it is not available."));
        }
    }
    let title = item.path.last().map_or("", String::as_str);
    let identifier = item.identifiers.last().map_or("", String::as_str);
    if menu_item_is_paste(title, identifier, &item.cmd_char, item.modifiers) {
        return paste_refused(&shown, checks);
    }
    None
}

/// What the menu checks read from an element: an Accessibility element, or a fake in tests.
pub trait MenuElement: Sized + PartialEq + Clone {
    fn role(&self) -> String;
    fn title(&self) -> String;
    fn identifier(&self) -> String;
    fn parent(&self) -> Option<Self>;
    fn children(&self) -> Vec<Self>;
    /// `AXMenuItemCmdChar` and `AXMenuItemCmdModifiers`.
    fn shortcut(&self) -> (String, i64);
    /// `title` and `shortcut`; one read where the element can batch them.
    fn title_and_shortcut(&self) -> (String, (String, i64)) {
        (self.title(), self.shortcut())
    }
}

fn is_menu_item(role: &str) -> bool {
    role == "AXMenuItem" || role == "AXMenuBarItem"
}

/// The menu item `element` is, read by walking AXParent: titles and identifiers from the top
/// down, and the menu bar position. A menu bar item whose position cannot be read counts as
/// the Apple menu (refused).
pub fn menu_item_of<E: MenuElement>(element: &E, role: String) -> MenuItem {
    let (cmd_char, modifiers) = element.shortcut();
    let has_submenu = element.children().iter().any(|child| child.role() == "AXMenu");
    let (mut path, mut identifiers) = (vec![element.title()], vec![element.identifier()]);
    let mut bar = None;
    let (mut current, mut role) = (element.clone(), role);
    for _ in 0..12 {
        if role == "AXMenuBarItem" {
            let index = current.parent().and_then(|menu_bar| menu_bar.children().iter().position(|child| *child == current));
            bar = Some(index.unwrap_or(0));
            break;
        }
        let Some(parent) = current.parent() else { break };
        let parent_role = parent.role();
        match parent_role.as_str() {
            "AXMenuItem" | "AXMenuBarItem" => {
                path.push(parent.title());
                identifiers.push(parent.identifier());
            }
            "AXMenu" => {}
            _ => break,
        }
        (current, role) = (parent, parent_role);
    }
    path.reverse();
    identifiers.reverse();
    MenuItem { path, identifiers, bar, has_submenu, cmd_char, modifiers }
}

/// Why pressing `element` is refused: a menu item by `menu_item_refused`; a button (a toolbar
/// or ribbon Paste button) when it pastes, by title or identifier, under the same `checks`.
/// Other elements cost no read past their role.
pub fn element_refused<E: MenuElement>(element: &E, checks: &PasteChecks) -> Option<String> {
    described_refused(element, element.role(), || (element.title(), element.identifier()), checks)
}

/// `element_refused` with the role already read and the title (or the description of an
/// untitled element) and identifier read by `named` only for a button, so a click by ref
/// reads them in its one batched call (`Element::describe`). A menu item still walks its menu.
pub fn described_refused<E: MenuElement>(element: &E, role: String, named: impl FnOnce() -> (String, String), checks: &PasteChecks) -> Option<String> {
    if is_menu_item(&role) {
        return menu_item_refused(&menu_item_of(element, role), checks);
    }
    if role != "AXButton" {
        return None;
    }
    let (title, identifier) = named();
    if !menu_item_is_paste(&title, &identifier, "", 0) {
        return None;
    }
    paste_refused(&format!("{title:?}"), checks)
}


/// The refusal when a menu path walk runs out of time or is stopped.
pub const MENU_SLOW: &str = "The menu bar answered too slowly, or the action was stopped: nothing was chosen. Try again, or choose the item by ref from a snapshot.";

/// Finds the menu bar item at `path` (titles from the menu bar down) and checks every level
/// with `menu_item_refused` on the way, so a refused menu is never opened further. Each read
/// is preceded by a deadline and stop check: a slow app overshoots `deadline` by one read at
/// most. Returns the item and what the checks saw (its shortcut is read by the caller).
pub fn resolve_menu_path<E: MenuElement>(bar: &E, path: &[String], deadline: std::time::Instant, cancelled: &dyn Fn() -> bool) -> Result<(E, MenuItem), crate::computer::activity::Failure> {
    resolve_menu_path_at(bar, path, deadline, &std::time::Instant::now, cancelled)
}

/// `resolve_menu_path` on the clock `now` (tests drive it with a fake one).
fn resolve_menu_path_at<E: MenuElement>(bar: &E, path: &[String], deadline: std::time::Instant, now: &dyn Fn() -> std::time::Instant, cancelled: &dyn Fn() -> bool) -> Result<(E, MenuItem), crate::computer::activity::Failure> {
    // Pastes are checked on the item the caller presses, once its shortcut is read.
    let unchecked = PasteChecks { clipboard_concealed: &|| false, focused_secure: &|| false };
    use crate::computer::activity::Failure;
    let halt = || -> Result<(), Failure> { if now() >= deadline || cancelled() { Err(Failure::not_done(MENU_SLOW)) } else { Ok(()) } };
    halt()?;
    // The Apple menu (first) is out of reach.
    let mut items: Vec<E> = bar.children().into_iter().skip(1).collect();
    let (mut chosen, mut checked) = (None, MenuItem::default());
    for (level, wanted) in path.iter().enumerate() {
        let (mut titles, mut found) = (Vec::new(), None);
        for (index, item) in items.iter().enumerate() {
            halt()?;
            let title = item.title();
            let hit = menu_title_matches(&title, wanted);
            titles.push(title);
            if hit {
                found = Some(index);
                break;
            }
        }
        let index = found.ok_or_else(|| {
            let shown: Vec<String> = titles.iter().filter(|t| !t.is_empty()).take(40).map(|t| format!("{t:?}")).collect();
            let under = if level == 0 { "the menu bar".to_string() } else { path[..level].join(" > ") };
            Failure::from(format!("No menu item {wanted:?} in {under}. Items: [{}]", shown.join(", ")))
        })?;
        if level == 0 {
            checked.bar = Some(index + 1);
        }
        let item = items.swap_remove(index);
        checked.path.push(titles.swap_remove(index));
        halt()?;
        checked.identifiers.push(item.identifier());
        // A menu bar item or menu item holds its items inside one AXMenu child.
        let mut next = Vec::new();
        halt()?;
        for child in item.children() {
            halt()?;
            if child.role() == "AXMenu" {
                halt()?;
                next.extend(child.children());
            } else {
                next.push(child);
            }
        }
        items = next;
        checked.has_submenu = !items.is_empty();
        if let Some(reason) = menu_item_refused(&checked, &unchecked) {
            return Err(Failure::refused(reason));
        }
        chosen = Some(item);
    }
    let item = chosen.ok_or_else(|| Failure::from("path is empty"))?;
    Ok((item, checked))
}

/// Whether a `type` action is refused: any text while one of the target's menus is open,
/// because typed characters pick and move through menu items (a space, Return, a first
/// letter, the arrow keys' private-use characters) without any of the menu checks.
pub fn typing_refused(_text: &str, menu_open: bool) -> bool {
    menu_open
}

const UNREADABLE_POPUP: &str = "That point is in a menu or pop-up window whose item Accessibility cannot read; take a snapshot and choose the item by ref.";

/// Why a pointer action at a point inside one of the app's pop-up or menu-layer windows is
/// refused: `hit` is the element there (AXUIElementCopyElementAtPosition). One that cannot be
/// read, or whose parent cannot be read before reaching a menu, window or the app, is
/// refused; otherwise the menu item it is in, if any, goes through `element_refused`.
pub fn popup_hit_refused<E: MenuElement>(hit: Option<E>, checks: &PasteChecks) -> Option<String> {
    let Some(mut element) = hit else {
        return Some(UNREADABLE_POPUP.into());
    };
    // A hit is often the title text or image inside a menu item.
    for _ in 0..4 {
        let role = element.role();
        if is_menu_item(&role) {
            return element_refused(&element, checks);
        }
        // A menu's own background, or a pop-up window that is not a menu: no item here.
        if matches!(role.as_str(), "AXMenu" | "AXWindow" | "AXApplication") {
            return None;
        }
        let Some(parent) = element.parent() else { return Some(UNREADABLE_POPUP.into()) };
        element = parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::fake::{menu_bar, Fake, Slow};
    use super::*;

    fn no() -> bool {
        false
    }
    fn yes() -> bool {
        true
    }
    const PLAIN: PasteChecks<'static> = PasteChecks { clipboard_concealed: &no, focused_secure: &no };
    const CONCEALED: PasteChecks<'static> = PasteChecks { clipboard_concealed: &yes, focused_secure: &no };
    const SECURE: PasteChecks<'static> = PasteChecks { clipboard_concealed: &no, focused_secure: &yes };

    #[test]
    fn paste_menu_items_are_recognised_by_shortcut() {
        assert!(menu_item_pastes("V", 0), "Edit > Paste (⌘V)");
        assert!(menu_item_pastes("v", 3), "Paste and Match Style (⌥⇧⌘V)");
        assert!(!menu_item_pastes("V", 4), "with Control");
        assert!(!menu_item_pastes("V", 8), "without Command");
        assert!(!menu_item_pastes("C", 0));
        assert!(!menu_item_pastes("", 0), "no shortcut");
    }

    fn item(titles: &[&str], bar: Option<usize>, has_submenu: bool, cmd_char: &str) -> MenuItem {
        MenuItem { path: titles.iter().map(|t| t.to_string()).collect(), identifiers: vec![String::new(); titles.len()], bar, has_submenu, cmd_char: cmd_char.into(), modifiers: 0 }
    }

    #[test]
    fn menu_items_are_refused_by_place_and_paste() {
        let refused = |titles: &[&str], bar, submenu| menu_item_refused(&item(titles, bar, submenu, ""), &PLAIN).is_some();
        assert!(refused(&["App", "Services"], Some(1), true), "App menu > Services");
        assert!(refused(&["App", "Diensten", "Do it"], Some(1), false), "inside a submenu of the application menu, in any language");
        assert!(!refused(&["App", "Settings…"], Some(1), false), "a plain item of the application menu");
        assert!(!refused(&["App"], Some(1), true), "the application menu itself");
        assert!(!refused(&["File", "Open Recent", "a.txt"], Some(2), false));
        assert!(!refused(&["Format", "Font"], Some(4), true));
        assert!(refused(&["Apple", "About This Mac"], Some(0), false), "the Apple menu");
        assert!(refused(&["Services", "New Note"], None, false), "a context menu's Services");
        assert!(refused(&["Dienste", "Neue Notiz"], None, false), "a German context menu's Dienste submenu");
        assert!(refused(&["サービス", "新規メモ"], None, false), "Japanese");
        assert!(!refused(&["Copy"], None, false), "a context menu item");
        let mut by_id = item(&["Weird", "Thing"], None, false, "");
        by_id.identifiers = vec!["servicesMenu".into(), String::new()];
        assert!(menu_item_refused(&by_id, &PLAIN).is_some(), "a Services menu by identifier");
        assert!(menu_item_refused(&item(&["Paste"], None, false, "V"), &CONCEALED).unwrap().contains("concealed"), "a context-menu paste");
        assert!(menu_item_refused(&item(&["Paste"], None, false, "V"), &PLAIN).is_none(), "a plain clipboard");
        assert!(menu_item_refused(&item(&["Edit", "Copy"], Some(3), false, "C"), &CONCEALED).is_none(), "not a paste");
    }

    #[test]
    fn paste_items_without_a_shortcut_are_refused_while_concealed() {
        assert!(menu_item_refused(&item(&["Paste"], None, false, ""), &CONCEALED).is_some(), "context-menu Paste has no ⌘V shortcut");
        for title in ["Einfügen", "Coller", "ペースト", "Paste and Match Style", "Klistra in", "Вставить", "붙여넣기"] {
            assert!(menu_item_refused(&item(&["Edit", title], Some(2), false, ""), &CONCEALED).is_some(), "{title}");
        }
        let mut by_id = item(&["Mystery"], None, false, "");
        by_id.identifiers = vec!["pasteAsPlainText:".into()];
        assert!(menu_item_refused(&by_id, &CONCEALED).is_some(), "by identifier");
        assert!(!menu_item_is_paste("Pasteboard Viewer", "", "", 0), "a whole word only");
        assert!(menu_item_is_paste("ペーストしてスタイルを合わせる", "", "", 0), "CJK by prefix");
        let asked = std::cell::Cell::new(false);
        let ask = || {
            asked.set(true);
            true
        };
        assert!(menu_item_refused(&item(&["Edit", "Copy"], Some(2), false, "C"), &PasteChecks { clipboard_concealed: &ask, focused_secure: &ask }).is_none());
        assert!(!asked.get(), "the clipboard is read only for a paste item");
    }

    #[test]
    fn a_paste_item_into_a_focused_password_field_is_refused() {
        // Menu bar: Edit > Paste (⌘V); a context menu's Paste without a shortcut; a toolbar button.
        let bar = item(&["Edit", "Paste"], Some(3), false, "V");
        let context = item(&["Paste"], None, false, "");
        for paste in [&bar, &context] {
            let refused = menu_item_refused(paste, &SECURE).expect("a password field has focus");
            assert!(refused.contains("password field") && refused.contains("pandacode_computer_handoff"), "{refused}");
            assert!(menu_item_refused(paste, &PLAIN).is_none(), "a plain clipboard into a plain field");
        }
        assert!(menu_item_refused(&item(&["Edit", "Copy"], Some(3), false, "C"), &SECURE).is_none(), "not a paste");
        let nodes = std::rc::Rc::new(vec![("AXMenu", "", None), ("AXMenuItem", "Paste", Some(0)), ("AXToolbar", "", None), ("AXButton", "Paste", Some(2))]);
        assert!(element_refused(&Fake::new(1, nodes.clone()), &SECURE).is_some(), "a context menu item by ref");
        assert!(popup_hit_refused(Some(Fake::new(1, nodes.clone())), &SECURE).is_some(), "a context menu item by point");
        assert!(element_refused(&Fake::new(3, nodes.clone()), &SECURE).is_some(), "a toolbar Paste button");
        assert!(element_refused(&Fake::new(3, nodes), &PLAIN).is_none());
    }


    #[test]
    fn a_point_in_a_popup_window_resolves_through_the_menu_check() {
        // A context menu: Copy, Paste (no shortcut), Dienste > Neue Notiz; each item's title text inside it.
        let nodes = std::rc::Rc::new(vec![
            ("AXMenu", "", None),
            ("AXMenuItem", "Copy", Some(0)),
            ("AXMenuItem", "Paste", Some(0)),
            ("AXStaticText", "Paste", Some(2)),
            ("AXMenuItem", "Dienste", Some(0)),
            ("AXMenu", "", Some(4)),
            ("AXMenuItem", "Neue Notiz", Some(5)),
        ]);
        let at = |index| Some(Fake::new(index, nodes.clone()));
        assert!(popup_hit_refused(at(3), &CONCEALED).unwrap().contains("concealed"), "the text inside Paste");
        assert!(popup_hit_refused(at(3), &PLAIN).is_none(), "Paste with a plain clipboard");
        assert!(popup_hit_refused(at(6), &PLAIN).unwrap().contains("Services"), "inside the Dienste submenu");
        assert!(popup_hit_refused(at(1), &CONCEALED).is_none(), "Copy");
        assert!(popup_hit_refused(None::<Fake>, &PLAIN).unwrap().contains("by ref"), "an unreadable point is refused");
        assert!(popup_hit_refused(at(0), &PLAIN).is_none(), "the menu's own background");
        let bar = std::rc::Rc::new(vec![("AXMenuBar", "", None), ("AXMenuBarItem", "Apple", Some(0)), ("AXMenuBarItem", "TextEdit", Some(0)), ("AXMenu", "", Some(2)), ("AXMenuItem", "Services", Some(3))]);
        let services = Fake::new(4, bar.clone());
        let found = menu_item_of(&services, "AXMenuItem".into());
        assert_eq!((found.path, found.bar), (vec!["TextEdit".to_string(), "Services".to_string()], Some(1)));
        assert!(element_refused(&Fake::new(1, bar), &PLAIN).unwrap().contains("Apple menu"));
    }

    #[test]
    fn an_unreadable_parent_in_a_popup_is_refused() {
        // Text whose parent cannot be read: it may sit inside a Paste or Services item.
        let nodes = std::rc::Rc::new(vec![("AXStaticText", "Paste", None), ("AXWindow", "", None), ("AXButton", "OK", Some(1))]);
        let at = |index| Some(Fake::new(index, nodes.clone()));
        assert!(popup_hit_refused(at(0), &PLAIN).unwrap().contains("by ref"), "fails closed");
        assert!(popup_hit_refused(at(2), &PLAIN).is_none(), "a button in a pop-up window that is not a menu");
    }

    #[test]
    fn paste_buttons_are_refused_by_ref_while_concealed() {
        let nodes = std::rc::Rc::new(vec![("AXToolbar", "", None), ("AXButton", "Paste", Some(0)), ("AXButton", "Einfügen", Some(0)), ("AXButton", "Copy", Some(0)), ("AXButton", "Pasteboard Viewer", Some(0))]);
        let button = |index| Fake::new(index, nodes.clone());
        assert!(element_refused(&button(1), &CONCEALED).unwrap().contains("concealed"), "a toolbar Paste button");
        assert!(element_refused(&button(2), &CONCEALED).is_some(), "in German");
        assert!(element_refused(&button(1), &PLAIN).is_none(), "a plain clipboard");
        assert!(element_refused(&button(3), &CONCEALED).is_none(), "not a paste");
        assert!(element_refused(&button(4), &CONCEALED).is_none(), "a whole word only");
    }

    /// A click by ref decides from its one batched read: a button or plain element costs no
    /// further read (the element panics if asked); a menu item still walks its menu.
    #[test]
    fn a_described_element_needs_no_further_reads() {
        #[derive(Clone, PartialEq)]
        struct Unread;
        impl MenuElement for Unread {
            fn role(&self) -> String { panic!("role came from the batch") }
            fn title(&self) -> String { panic!("title came from the batch") }
            fn identifier(&self) -> String { panic!("identifier came from the batch") }
            fn parent(&self) -> Option<Self> { panic!("not a menu item") }
            fn children(&self) -> Vec<Self> { panic!("not a menu item") }
            fn shortcut(&self) -> (String, i64) { panic!("not a menu item") }
        }
        let named = |title: &str| { let title = title.to_string(); move || (title, String::new()) };
        assert!(described_refused(&Unread, "AXButton".into(), named("Paste"), &CONCEALED).unwrap().contains("concealed"));
        assert!(described_refused(&Unread, "AXButton".into(), named("Save"), &CONCEALED).is_none());
        assert!(described_refused(&Unread, "AXTextField".into(), || panic!("no names for other roles"), &CONCEALED).is_none());
        let bar = std::rc::Rc::new(vec![("AXMenuBar", "", None), ("AXMenuBarItem", "Apple", Some(0))]);
        assert!(described_refused(&Fake::new(1, bar), "AXMenuBarItem".into(), || unreachable!(), &PLAIN).unwrap().contains("Apple menu"), "a menu item walks its menu");
    }


    #[test]
    fn a_menu_path_resolves_within_its_deadline_or_a_stop() {
        use std::time::{Duration, Instant};
        let path = |titles: &[&str]| titles.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        // 600 items on a fake clock that moves 20 ms per check (one read follows each): the
        // last one is far past the deadline, and the walk ends at the first check past it.
        let (started, step) = (Instant::now(), Duration::from_millis(20));
        let clock = std::cell::Cell::new(started);
        let tick = || { clock.set(clock.get() + step); clock.get() };
        let error = resolve_menu_path_at(&Slow(0, 0), &path(&["item 2", "item 699"]), started + Duration::from_millis(300), &tick, &|| false).err().unwrap();
        assert_eq!(clock.get(), started + Duration::from_millis(300), "no check runs past the deadline");
        assert_eq!((error.message.as_str(), error.outcome), (format!("Not done: {MENU_SLOW}").as_str(), crate::computer::activity::Outcome::NotDone));
        // The stop is driven by a check count, not the clock: it ends the walk at the next check.
        let checks = std::cell::Cell::new(0);
        let error = resolve_menu_path(&Slow(0, 20), &path(&["item 2", "item 699"]), Instant::now() + Duration::from_secs(60), &|| { checks.set(checks.get() + 1); checks.get() > 3 }).err().unwrap();
        assert_eq!(checks.get(), 4, "the walk ends at the first stop it sees");
        assert_eq!(error.body(), MENU_SLOW);
        // A fast menu bar still resolves, with the checks' view of the item.
        let far = Instant::now() + Duration::from_secs(60);
        let (item, checked) = resolve_menu_path(&menu_bar(), &path(&["File", "New"]), far, &|| false).unwrap();
        assert_eq!((item.title(), checked.path, checked.bar, checked.has_submenu), ("New".to_string(), path(&["File", "New"]), Some(2), false));
        let error = |titles: &[&str]| resolve_menu_path(&menu_bar(), &path(titles), far, &|| false).err().unwrap().message;
        assert!(error(&["TextEdit", "Services"]).contains("not available"), "refused on the way");
        assert!(error(&["Apple"]).contains("No menu item"), "the Apple menu is out of reach");
        assert!(error(&["File", "Nope"]).contains("Items: [\"New\"]"));
    }


    #[test]
    fn typing_is_refused_while_a_menu_is_open() {
        for text in ["hello", " ", "\n", "\u{3}", "\u{F700}", "a"] {
            assert!(typing_refused(text, true), "{text:?} would pick or move through the menu");
            assert!(!typing_refused(text, false), "{text:?} with no menu open");
        }
    }

    #[test]
    fn context_menu_services_and_quick_actions_are_refused() {
        // A Finder context menu: Open, Quick Actions > Convert Image, and inline services
        // after a separator; a pop-up button's menu; and the same titles in the menu bar.
        let nodes = std::rc::Rc::new(vec![
            ("AXMenu", "", None),
            ("AXMenuItem", "Open", Some(0)),
            ("AXMenuItem", "Quick Actions", Some(0)),
            ("AXMenu", "", Some(2)),
            ("AXMenuItem", "Convert Image", Some(3)),
            ("AXMenuItem", "", Some(0)),
            ("AXMenuItem", "Run Shell Script…", Some(0)),
            ("AXMenuItem", "Schnellaktionen", Some(0)),
            ("AXPopUpButton", "", None),
            ("AXMenu", "", Some(8)),
            ("AXMenuItem", "Run Shell Script", Some(9)),
            ("AXMenuItem", "12 pt", Some(9)),
        ]);
        let installed = |title: &str| Some(["run shell script", "convert image"].contains(&menu_key(title).as_str()));
        let refused = |index| menu_item_refused_with(&menu_item_of(&Fake::new(index, nodes.clone()), "AXMenuItem".into()), &PLAIN, &installed);
        assert!(refused(4).unwrap().contains("Services"), "inside Quick Actions, by title");
        assert!(refused(7).is_some(), "Quick Actions in German");
        assert!(refused(6).unwrap().contains("installed service"), "an inline service");
        assert!(refused(10).unwrap().contains("installed service"), "in a pop-up button's menu");
        assert!(refused(1).is_none() && refused(5).is_none() && refused(11).is_none(), "plain items and a separator");
        let mut by_id = item(&["Mystery"], None, false, "");
        by_id.identifiers = vec!["com.apple.Services.Run".into()];
        assert!(menu_item_refused_with(&by_id, &PLAIN, &|_| Some(false)).is_some(), "an inline service by identifier");
        // In the menu bar a title alone refuses nothing: its Services are refused by place.
        assert!(menu_item_refused_with(&item(&["File", "Run Shell Script"], Some(2), false, ""), &PLAIN, &installed).is_none());
    }

    #[test]
    fn context_menu_items_are_refused_when_installed_services_cannot_be_read() {
        let unknown = |_: &str| None;
        let refused = menu_item_refused_with(&item(&["Copy"], None, false, ""), &PLAIN, &unknown).expect("fails closed");
        assert!(refused.contains("could not be read"), "{refused}");
        assert!(menu_item_refused_with(&item(&["Edit", "Copy"], Some(3), false, "C"), &PLAIN, &unknown).is_none(), "the menu bar does not depend on it");
    }
}
