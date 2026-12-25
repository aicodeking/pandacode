//! macOS app menu: Tauri's default menu, with its Quit item swapped for one that calls
//! `app.exit(0)`. The default Quit sends `terminate:`, and tao has no
//! `applicationShouldTerminate:`, so it skips `RunEvent::ExitRequested` (agent shutdown,
//! `app-quitting`) and goes straight to `RunEvent::Exit`.
//!
//! It also carries a Solid Surfaces checkbox after About: the way back from Settings → Solid
//! surfaces that works even when the page cannot be read (#556). It stores the choice natively
//! for the next launch and tells the page, which turns the setting off or on.
//!
//! For #663 it puts an Open PandaCode item directly above Quit and replaces every predefined
//! Close Window — File's, which is the canonical Cmd+W slot, and Window's — with our own Close
//! Window that hides the main window through `tray::close_main` when the main window is the
//! focused one (another PandaCode window closes instead): the native close goes through
//! `performClose:`, whose route to the window can differ on newer macOS, so the shortcut hides
//! through the close button's own path instead, and the Open item is an always-visible way back
//! to a hidden window. The item keeps the Close Window title, because the app menu's Hide
//! PandaCode (Cmd+H) already exists (#683). Only the first replacement carries CmdOrCtrl+W,
//! because macOS shows an accelerator once.
//! Every other item stays as Tauri makes it.
//!
//! The menu normally follows the first frame (earlier for Keep Editing), never before the
//! run loop: a main menu set before `finishLaunching` makes AppKit customize it there
//! (`_customizeMainMenu` → `_addTextInputMenuItems`), which loads WritingToolsUI on the main thread
//! (≈300 ms on a cold launch) while the web content process waits on that run loop. Set after
//! launch, `setMainMenu:` customizes it then, so the Edit menu still gains Writing Tools, Start
//! Dictation and Emoji & Symbols, and every key equivalent works from that point.

use serde::Serialize;
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind, Submenu};
use tauri::{AppHandle, Emitter, Manager, Wry};

const QUIT_ID: &str = "pandacode-app-quit";
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";
/// The app menu's always-visible way back to a hidden main window, directly above Quit (#663).
const OPEN_ID: &str = "pandacode-app-open";
const OPEN_TITLE: &str = "Open PandaCode";
/// The items replacing every predefined Close Window; the first of them keeps Cmd+W (#663).
const HIDE_ID: &str = "pandacode-app-hide-window";
const HIDE_TITLE: &str = "Close Window";
const HIDE_ACCELERATOR: &str = "CmdOrCtrl+W";
const SOLID_ID: &str = "pandacode-solid-surfaces";
const SOLID_TITLE: &str = "Solid Surfaces";
/// The page's `subscribe('app-menu://solid-surfaces')` (src/main.ts).
pub(crate) const SOLID_EVENT: &str = "app-menu://solid-surfaces";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct SolidSurfaces {
    enabled: bool,
}

/// The checkbox, kept so a change made in Settings can tick it.
struct SolidItem(CheckMenuItem<Wry>);

pub(crate) fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() else {
        return Ok(menu);
    };
    if let Some((index, title)) = quit_item(&texts_of(&app_menu)?) {
        app_menu.remove_at(index)?;
        let quit = MenuItem::with_id(app, QUIT_ID, title, true, Some(QUIT_ACCELERATOR))?;
        app_menu.insert(&quit, index)?;
        // "Open PandaCode" takes the Quit item's place: inserting pushes Quit down one, so it
        // sits directly above Quit PandaCode, where it stays visible even with the window
        // hidden (#663). The predefined Quit cannot be reused for this: the swap removed it.
        let open = MenuItem::with_id(app, OPEN_ID, OPEN_TITLE, true, None::<&str>)?;
        app_menu.insert(&open, index)?;
    }
    let solid = CheckMenuItem::with_id(
        app,
        SOLID_ID,
        SOLID_TITLE,
        true,
        crate::appearance::solid_stored(),
        None::<&str>,
    )?;
    app_menu.insert(&solid, solid_item_index(&texts_of(&app_menu)?))?;
    app.manage(SolidItem(solid));
    // The default menu carries its predefined Close Window more than once, and File's is the
    // canonical Cmd+W slot: whichever is left keeps going through the native `performClose:`,
    // whose route to the window can differ on newer macOS (#663). Replacing every one of them
    // with our Close Window routes the shortcut through `tray::close_main`, the close button's
    // own decision tree, wherever it sits.
    let submenus: Vec<Submenu<Wry>> = menu.items()?.into_iter().filter_map(|item| match item {
        MenuItemKind::Submenu(submenu) => Some(submenu),
        _ => None,
    }).collect();
    let texts = submenus.iter().map(texts_of).collect::<tauri::Result<Vec<_>>>()?;
    for (menu_index, index, accelerator) in close_replacements(&texts) {
        submenus[menu_index].remove_at(index)?;
        let hide = MenuItem::with_id(app, HIDE_ID, HIDE_TITLE, true, accelerator)?;
        submenus[menu_index].insert(&hide, index)?;
    }
    Ok(menu)
}

/// Called once on the main thread by `install_desktop_menus`.
pub(crate) fn install(app: &AppHandle) {
    if let Err(error) = build(app).and_then(|menu| app.set_menu(menu)) {
        eprintln!("The app menu is unavailable: {error}");
    }
}

/// The close replacements a menu needs, in menu order: the submenu's and the item's index to
/// replace, plus the accelerator the replacement carries. Only the first keeps CmdOrCtrl+W —
/// File's close is the shortcut's canonical slot, and macOS shows an accelerator once, so the
/// Window menu's second Close Window comes without one (#663).
fn close_replacements(menus: &[Vec<Option<String>>]) -> Vec<(usize, usize, Option<&'static str>)> {
    let mut accelerator = Some(HIDE_ACCELERATOR);
    menus
        .iter()
        .enumerate()
        .filter_map(|(menu_index, texts)| {
            close_item(texts).map(|(index, _)| (menu_index, index, accelerator.take()))
        })
        .collect()
}

/// The titles of a submenu's predefined items, in order: `None` where muda cannot name an item
/// (separators, our own items), so the finders match on what the system labels.
fn texts_of(submenu: &Submenu<Wry>) -> tauri::Result<Vec<Option<String>>> {
    Ok(submenu
        .items()?
        .iter()
        .map(|item| match item {
            MenuItemKind::Predefined(predefined) => predefined.text().ok(),
            _ => None,
        })
        .collect())
}

/// Quit takes the same exit path as the menu bar item's Quit; Open PandaCode brings the main
/// window back (`tray::show` rebuilds it if a close left nothing behind) and Close Window
/// hides it through `tray::close_main` like the close button does when it is the focused
/// window, or closes whichever other PandaCode window has focus; Solid Surfaces stores the
/// new state for the next launch, then hands it to the page.
pub(crate) fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        QUIT_ID => app.exit(0),
        OPEN_ID => crate::tray::show(app),
        HIDE_ID => close_focused(app),
        SOLID_ID => {
            let Some(item) = app.try_state::<SolidItem>() else { return };
            let enabled = match item.0.is_checked() {
                Ok(enabled) => enabled,
                Err(error) => {
                    eprintln!("Could not read the Solid Surfaces menu item: {error}");
                    return;
                }
            };
            if let Err(error) = crate::appearance::store_solid(enabled) {
                eprintln!("Could not store Solid Surfaces: {error}");
            }
            if let Err(error) = app.emit(SOLID_EVENT, SolidSurfaces { enabled }) {
                eprintln!("Could not send Solid Surfaces to the page: {error}");
            }
        }
        _ => {}
    }
}

/// What Close Window acts on: the main window only when it has focus (#683), else the focused
/// other window, else nothing.
#[derive(Debug, PartialEq, Eq)]
enum CloseTarget<'a> {
    Main,
    Other(&'a str),
    Nothing,
}

fn close_target<'a, W>(windows: impl IntoIterator<Item = (&'a str, W)>, focused: impl Fn(W) -> bool) -> CloseTarget<'a> {
    match windows.into_iter().find_map(|(label, window)| focused(window).then_some(label)) {
        Some("main") => CloseTarget::Main,
        Some(label) => CloseTarget::Other(label),
        None => CloseTarget::Nothing,
    }
}

// Keep Editing can leave the focused launch editor without a webview.
fn close_focused(app: &AppHandle) {
    let windows = app.windows();
    let candidates = windows.iter().map(|(label, window)| (label.as_str(), window));
    match close_target(candidates, |window| window.is_focused().unwrap_or(false)) {
        CloseTarget::Main => crate::tray::close_main(app),
        CloseTarget::Other(label) => {
            if let Some(window) = windows.get(label) {
                if let Err(error) = window.close() {
                    eprintln!("Could not close the {label} window: {error}");
                }
            }
        }
        CloseTarget::Nothing => {}
    }
}

/// Ticks the checkbox to match a change made in Settings. A no-op without the menu.
pub(crate) fn sync_solid(app: &AppHandle, enabled: bool) {
    let Some(item) = app.try_state::<SolidItem>() else { return };
    if item.0.is_checked().ok() != Some(enabled) {
        if let Err(error) = item.0.set_checked(enabled) {
            eprintln!("Could not update the Solid Surfaces menu item: {error}");
        }
    }
}

/// Position and title ("Quit PandaCode") of the predefined Quit item in the app submenu.
fn quit_item(texts: &[Option<String>]) -> Option<(usize, String)> {
    texts.iter().enumerate().find_map(|(index, text)| {
        let text = text.as_deref()?;
        (text == "Quit" || text.starts_with("Quit ")).then(|| (index, text.to_string()))
    })
}

/// Position and title ("Close Window") of a submenu's predefined close item, whose Cmd+W slot
/// `build` replaces (#663). Matching by text: muda names every predefined item it creates,
/// falling back to the label it made the item with.
fn close_item(texts: &[Option<String>]) -> Option<(usize, String)> {
    texts.iter().enumerate().find_map(|(index, text)| {
        let text = text.as_deref()?;
        text.starts_with("Close").then(|| (index, text.to_string()))
    })
}

/// Where Solid Surfaces goes: right after "About …", where Settings would sit, or first.
fn solid_item_index(texts: &[Option<String>]) -> usize {
    texts
        .iter()
        .position(|text| text.as_deref().is_some_and(|text| text == "About" || text.starts_with("About ")))
        .map_or(0, |index| index + 1)
}

#[cfg(test)]
mod tests {
    use super::{
        close_item, close_replacements, close_target, quit_item, solid_item_index, CloseTarget, SolidSurfaces,
        HIDE_ACCELERATOR, HIDE_TITLE, OPEN_TITLE, SOLID_EVENT,
    };

    fn texts(items: &[Option<&str>]) -> Vec<Option<String>> {
        items.iter().map(|t| t.map(str::to_string)).collect()
    }

    #[test]
    fn finds_the_quit_item_of_the_default_app_submenu_and_keeps_its_title() {
        // Tauri's default app submenu: About, -, Services, -, Hide, Hide Others, -, Quit.
        let menu = texts(&[
            Some("About PandaCode"), Some(""), Some("Services"), Some(""),
            Some("Hide PandaCode"), Some("Hide Others"), Some(""), Some("Quit PandaCode"),
        ]);
        assert_eq!(quit_item(&menu), Some((7, "Quit PandaCode".to_string())));
        assert_eq!(quit_item(&texts(&[Some("About"), Some("Quit")])), Some((1, "Quit".to_string())));
    }

    #[test]
    fn leaves_the_menu_alone_without_a_quit_item() {
        assert_eq!(quit_item(&texts(&[Some("About PandaCode"), None, Some("Quitting soon")])), None);
        assert_eq!(quit_item(&[]), None);
    }

    #[test]
    fn solid_surfaces_sits_right_after_about_or_first() {
        let menu = texts(&[Some("About PandaCode"), Some(""), Some("Services"), None]);
        assert_eq!(solid_item_index(&menu), 1);
        assert_eq!(solid_item_index(&texts(&[Some(""), Some("About")])), 2);
        assert_eq!(solid_item_index(&texts(&[Some("Abouts"), Some("Services")])), 0);
        assert_eq!(solid_item_index(&[]), 0);
    }

    #[test]
    fn finds_the_window_submenus_predefined_close_item() {
        // Tauri's default Window submenu: Minimize, Zoom, -, Close Window; the models stand for
        // both ways a separator can report itself.
        let menu = texts(&[Some("Minimize"), Some("Zoom"), Some(""), Some("Close Window")]);
        assert_eq!(close_item(&menu), Some((3, "Close Window".to_string())));
        assert_eq!(
            close_item(&texts(&[Some("Minimize"), None, Some("Close Window")])),
            Some((2, "Close Window".to_string())),
            "a separator that reports no text does not hide the close item"
        );
        assert_eq!(close_item(&texts(&[Some("Close")])), Some((0, "Close".to_string())), "Windows' label starts with Close too");
        assert_eq!(
            close_item(&texts(&[Some("Minimize"), Some("Zoom"), Some("Bring All to Front")])),
            None,
            "nothing to replace without a close item"
        );
    }

    #[test]
    fn only_the_first_close_replacement_keeps_the_shortcut() {
        // The default menu carries two predefined Close Windows: File's, the canonical Cmd+W
        // slot, and Window's. Both get replaced, in menu order, but the accelerator shows once.
        let app = texts(&[Some("About pandacode"), Some(""), Some("Services")]);
        let file = texts(&[Some("Close Window")]);
        let edit = texts(&[Some("Undo"), Some("Redo"), Some(""), Some("Paste")]);
        let window = texts(&[Some("Minimize"), Some("Zoom"), Some(""), Some("Close Window")]);
        let replacements = close_replacements(&[app, file, edit, window]);
        assert_eq!(
            replacements,
            vec![(1, 0, Some(HIDE_ACCELERATOR)), (3, 3, None)],
            "File's close takes the shortcut, Window's second Close Window does not"
        );
        assert_eq!(replacements.len(), 2, "submenus without a close item get no replacement");
    }

    #[test]
    fn open_pandacode_lands_at_the_quit_items_index_directly_above_it() {
        // Build puts our Quit at the predefined Quit's index, then inserts Open at that same
        // index, which pushes Quit down one: the app submenu reads …, ─, Open PandaCode, Quit.
        let menu = texts(&[
            Some("About PandaCode"), Some(""), Some("Services"), Some(""),
            Some("Hide PandaCode"), Some("Hide Others"), Some(""), Some("Quit PandaCode"),
        ]);
        let Some((quit_index, _)) = quit_item(&menu) else {
            panic!("the default app submenu has a Quit item");
        };
        let mut menu = menu;
        menu.insert(quit_index, Some(OPEN_TITLE.to_string()));
        assert_eq!(menu[quit_index].as_deref(), Some(OPEN_TITLE), "Open lands at the Quit item's index");
        assert_eq!(menu[quit_index + 1].as_deref(), Some("Quit PandaCode"), "directly above Quit");
    }

    #[test]
    fn solid_surfaces_event_matches_the_page_contract() {
        assert_eq!(SOLID_EVENT, "app-menu://solid-surfaces");
        assert_eq!(
            serde_json::to_value(SolidSurfaces { enabled: false }).unwrap(),
            serde_json::json!({"enabled": false})
        );
    }

    #[test]
    fn close_window_keeps_its_title_and_never_duplicates_hide() {
        assert_eq!(HIDE_TITLE, "Close Window");
        assert_eq!(HIDE_ACCELERATOR, "CmdOrCtrl+W");
    }

    #[test]
    fn close_window_hides_the_main_window_only_when_it_has_focus() {
        let focused = |value: bool| value;
        assert_eq!(close_target([("main", true), ("local-monitor", false)], focused), CloseTarget::Main);
        assert_eq!(close_target([("main", false), ("local-monitor", true)], focused), CloseTarget::Other("local-monitor"));
        assert_eq!(close_target([("main", false), ("local-monitor", false)], focused), CloseTarget::Nothing);
        assert_eq!(close_target(std::iter::empty(), focused), CloseTarget::Nothing);
    }

    #[test]
    fn keep_editing_leaves_a_native_only_main_eligible_for_close() {
        let windows = [("launcher", 1), ("main", 0)];
        assert_eq!(close_target(windows, |webview_count| webview_count == 0), CloseTarget::Main);
        assert_eq!(close_target(windows, |webview_count| webview_count == 1), CloseTarget::Other("launcher"));
    }
}
