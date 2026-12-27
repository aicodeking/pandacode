//! Asks before quitting with running agents or an unsent native draft. Called from the one `ExitRequested`
//! handler, so the tray, Cmd+Q, closing the last window and `app.exit` all pass through it.

use std::sync::atomic::{AtomicBool, Ordering};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// Set once the user picks Quit, so the follow-up exit request goes through.
static CONFIRMED: AtomicBool = AtomicBool::new(false);
/// True while the dialog is up, so a repeated Cmd+Q does not stack a second one.
static ASKING: AtomicBool = AtomicBool::new(false);

/// Whether this exit request must wait for the user. Headless has no UI, a shutdown
/// already under way is past asking, and a restart (updater) must never be held.
pub(crate) fn warning(
    local_running: usize,
    headless: bool,
    confirmed: bool,
    shutting_down: bool,
    restart: bool,
    unsent: impl FnOnce() -> bool,
) -> Option<String> {
    if headless || confirmed || shutting_down || restart {
        return None;
    }
    let unsent = unsent();
    (local_running > 0 || unsent).then(|| quit_message(local_running, unsent))
}

pub(crate) fn quit_message(local_running: usize, unsent: bool) -> String {
    let mut message = match local_running {
        0 => String::new(),
        1 => "1 agent is still running. Quitting stops it.".into(),
        n => format!("{n} agents are still running. Quitting stops them."),
    };
    if unsent {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str("Your unsent draft will be lost.");
    }
    message
}

pub(crate) fn confirmed() -> bool {
    CONFIRMED.load(Ordering::SeqCst)
}

/// Shows the warning without blocking the event loop; Quit re-requests the exit.
pub(crate) fn ask(app: &tauri::AppHandle, message: String) {
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    app.dialog()
        .message(message)
        .title("Quit PandaCode?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Quit".into(), "Cancel".into()))
        .show(move |quit| {
            if quit {
                CONFIRMED.store(true, Ordering::SeqCst);
                handle.exit(0);
            }
            ASKING.store(false, Ordering::SeqCst);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_exits_never_consult_the_desktop_editor() {
        let no_desktop = || panic!("no startup window managed");
        assert_eq!(warning(1, true, false, false, false, no_desktop), None);
        assert_eq!(warning(1, false, true, false, false, no_desktop), None);
        assert_eq!(warning(1, false, false, true, false, no_desktop), None);
        assert_eq!(warning(1, false, false, false, true, no_desktop), None);
    }

    #[test]
    fn quit_warns_for_agents_or_an_unsent_draft() {
        let ask = |local, unsent| warning(local, false, false, false, false, || unsent);
        assert_eq!(ask(0, false), None);
        assert_eq!(ask(3, false), Some(quit_message(3, false)));
        assert_eq!(ask(0, true).unwrap(), "Your unsent draft will be lost.");
        assert_eq!(ask(1, true).unwrap(), "1 agent is still running. Quitting stops it. Your unsent draft will be lost.");
    }

    #[test]
    fn quit_message_counts_agents() {
        assert_eq!(quit_message(1, false), "1 agent is still running. Quitting stops it.");
        assert_eq!(quit_message(2, false), "2 agents are still running. Quitting stops them.");
    }
}
