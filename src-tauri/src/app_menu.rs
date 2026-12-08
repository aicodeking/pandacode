//! macOS app menu: Tauri's default menu, with its Quit item swapped for one that calls
//! `app.exit(0)`. The default Quit sends `terminate:`, and tao has no
//! `applicationShouldTerminate:`, so it skips `RunEvent::ExitRequested` (agent shutdown,
//! `app-quitting`) and goes straight to `RunEvent::Exit`. Every other item stays as Tauri makes it.
//!
//! The menu is installed once the window has drawn its first frame (`install`), never before the
//! run loop: a main menu set before `finishLaunching` makes AppKit customize it there
//! (`_customizeMainMenu` → `_addTextInputMenuItems`), which loads WritingToolsUI on the main thread
//! (≈300 ms on a cold launch) while the web content process waits on that run loop. Set after
//! launch, `setMainMenu:` customizes it then, so the Edit menu still gains Writing Tools, Start
//! Dictation and Emoji & Symbols, and every key equivalent works from that point.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::{AppHandle, Wry};

const QUIT_ID: &str = "pandacode-app-quit";
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";

pub(crate) fn build(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() else {
        return Ok(menu);
    };
    let texts: Vec<Option<String>> = app_menu
        .items()?
        .iter()
        .map(|item| match item {
            MenuItemKind::Predefined(predefined) => predefined.text().ok(),
            _ => None,
        })
        .collect();
    let Some((index, title)) = quit_item(&texts) else {
        return Ok(menu);
    };
    app_menu.remove_at(index)?;
    let quit = MenuItem::with_id(app, QUIT_ID, title, true, Some(QUIT_ACCELERATOR))?;
    app_menu.insert(&quit, index)?;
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

/// The same exit path as the menu bar item's Quit.
pub(crate) fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    if event.id.as_ref() == QUIT_ID {
        app.exit(0);
    }
}

/// Position and title ("Quit PandaCode") of the predefined Quit item in the app submenu.
fn quit_item(texts: &[Option<String>]) -> Option<(usize, String)> {
    texts.iter().enumerate().find_map(|(index, text)| {
        let text = text.as_deref()?;
        (text == "Quit" || text.starts_with("Quit ")).then(|| (index, text.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::quit_item;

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
}
