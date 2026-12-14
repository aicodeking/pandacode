//! macOS app menu: Tauri's default menu, with its Quit item swapped for one that calls
//! `app.exit(0)`. The default Quit sends `terminate:`, and tao has no
//! `applicationShouldTerminate:`, so it skips `RunEvent::ExitRequested` (agent shutdown,
//! `app-quitting`) and goes straight to `RunEvent::Exit`.
//!
//! It also carries a Solid Surfaces checkbox after About: the way back from Settings → Solid
//! surfaces that works even when the page cannot be read (#556). It stores the choice natively
//! for the next launch and tells the page, which turns the setting off or on.
//! Every other item stays as Tauri makes it.
//!
//! The menu is installed once the window has drawn its first frame (`install`), never before the
//! run loop: a main menu set before `finishLaunching` makes AppKit customize it there
//! (`_customizeMainMenu` → `_addTextInputMenuItems`), which loads WritingToolsUI on the main thread
//! (≈300 ms on a cold launch) while the web content process waits on that run loop. Set after
//! launch, `setMainMenu:` customizes it then, so the Edit menu still gains Writing Tools, Start
//! Dictation and Emoji & Symbols, and every key equivalent works from that point.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Emitter, Manager, Wry};

const QUIT_ID: &str = "pandacode-app-quit";
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";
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
    let texts = || -> tauri::Result<Vec<Option<String>>> {
        Ok(app_menu
            .items()?
            .iter()
            .map(|item| match item {
                MenuItemKind::Predefined(predefined) => predefined.text().ok(),
                _ => None,
            })
            .collect())
    };
    if let Some((index, title)) = quit_item(&texts()?) {
        app_menu.remove_at(index)?;
        let quit = MenuItem::with_id(app, QUIT_ID, title, true, Some(QUIT_ACCELERATOR))?;
        app_menu.insert(&quit, index)?;
    }
    let solid = CheckMenuItem::with_id(
        app,
        SOLID_ID,
        SOLID_TITLE,
        true,
        crate::appearance::solid_stored(),
        None::<&str>,
    )?;
    app_menu.insert(&solid, solid_item_index(&texts()?))?;
    app.manage(SolidItem(solid));
    Ok(menu)
}

/// Builds and sets the app menu once, on the main thread. Called at the first frame
/// (`boot_painted`) and, if the window never reports one, from the startup fallback.
pub(crate) fn install(app: &AppHandle) {
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let scheduled = app.run_on_main_thread(move || {
        let result = build(&handle).and_then(|menu| handle.set_menu(menu).map(|_| ()));
        if let Err(error) = result {
            eprintln!("The app menu is unavailable: {error}");
        }
    });
    if let Err(error) = scheduled {
        eprintln!("The app menu is unavailable: {error}");
    }
}

/// Quit takes the same exit path as the menu bar item's Quit; Solid Surfaces stores the new
/// state for the next launch, then hands it to the page.
pub(crate) fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        QUIT_ID => app.exit(0),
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

/// Where Solid Surfaces goes: right after "About …", where Settings would sit, or first.
fn solid_item_index(texts: &[Option<String>]) -> usize {
    texts
        .iter()
        .position(|text| text.as_deref().is_some_and(|text| text == "About" || text.starts_with("About ")))
        .map_or(0, |index| index + 1)
}

#[cfg(test)]
mod tests {
    use super::{quit_item, solid_item_index, SolidSurfaces, SOLID_EVENT};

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
    fn solid_surfaces_event_matches_the_page_contract() {
        assert_eq!(SOLID_EVENT, "app-menu://solid-surfaces");
        assert_eq!(
            serde_json::to_value(SolidSurfaces { enabled: false }).unwrap(),
            serde_json::json!({"enabled": false})
        );
    }
}
