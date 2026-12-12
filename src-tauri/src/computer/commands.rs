//! The window's Tauri commands for computer use: status, settings, permissions, answers to
//! prompts and handoffs, Stop, the activity list and the apps that may be allowed.
use super::*;

#[tauri::command]
pub async fn computer_status(app: tauri::AppHandle) -> Result<Status, String> {
    // The managed setting is read again on each status; when the lock just came on, computer
    // use stops as if turned off (open prompts and handoffs end, grants go).
    if crate::blocking(|| Ok(managed::refresh())).await? {
        turned_off(&emitter(&app));
        sync_stop_hotkey(&app);
        crate::tray::sync_computer(&app);
        let _ = app.emit("computer-changed", ());
    }
    crate::blocking(|| Ok(status())).await
}

#[tauri::command]
pub async fn computer_set_settings(app: tauri::AppHandle, settings: SettingsPatch) -> Result<Status, String> {
    unmanaged()?;
    let emit = emitter(&app);
    // Writes the settings file: off the async runtime.
    crate::blocking(move || set_settings_in(RUNTIME.get(), settings, || turned_off(&emit))).await?;
    sync_stop_hotkey(&app);
    crate::tray::sync_computer(&app);
    let _ = app.emit("computer-changed", ());
    crate::blocking(|| Ok(status())).await
}

#[tauri::command]
pub async fn computer_request_permission(app: tauri::AppHandle, kind: String) -> Result<Status, String> {
    unmanaged()?;
    let pane = match kind.as_str() {
        "accessibility" => "Privacy_Accessibility",
        "screenRecording" => "Privacy_ScreenCapture",
        _ => return Err("kind is accessibility or screenRecording".into()),
    };
    crate::blocking(move || {
        #[cfg(target_os = "macos")]
        {
            if pane == "Privacy_Accessibility" {
                mac::ax::trusted(true);
            } else {
                mac::capture::request();
            }
            let mut command = std::process::Command::new("/usr/bin/open");
            command.arg(format!("x-apple.systempreferences:com.apple.preference.security?{pane}"));
            crate::workspace::run_process(command, "open", 16 * 1024, std::time::Duration::from_secs(10))?;
        }
        #[cfg(not(target_os = "macos"))]
        let _ = pane;
        Ok(status())
    })
    .await
    .inspect(|_| {
        let _ = app.emit("computer-changed", ());
    })
}

#[tauri::command]
pub async fn computer_approval_answer(app: tauri::AppHandle, id: String, decision: String) -> Result<(), String> {
    // "Always" writes the settings file: off the async runtime.
    crate::blocking(move || approval::answer(&app, &id, &decision)).await
}

#[tauri::command]
pub async fn computer_handoff_answer(app: tauri::AppHandle, id: String, done: bool) -> Result<(), String> {
    handoff::answer(&emitter(&app), &id, done)
}

/// The window's Stop on the "<agent> is using <app>" chip: the same as the menu bar item's.
#[tauri::command]
pub async fn computer_stop(app: tauri::AppHandle) -> Result<(), String> {
    user_stop(&app);
    Ok(())
}

/// What agents did with the computer since launch, newest first (at most 200).
#[tauri::command]
pub async fn computer_activity() -> Result<Vec<activity::Entry>, String> {
    // The first call reads the log: file IO, kept off the async runtime.
    crate::blocking(|| Ok(activity::list())).await
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunningApp {
    pub name: String,
    pub bundle_id: String,
}

/// Running apps the user could allow: regular GUI apps, without PandaCode, the apps that are
/// never driven, and terminals while their switch is off. Works with computer use off; empty
/// off macOS.
#[tauri::command]
pub async fn computer_apps() -> Result<Vec<RunningApp>, String> {
    #[cfg(target_os = "macos")]
    return crate::blocking(|| Ok(drivable(mac::apps::list().into_iter().map(|a| (a.name, a.bundle_id, a.pid as u32 == std::process::id())), settings().allow_terminals))).await;
    #[cfg(not(target_os = "macos"))]
    Ok(Vec::new())
}

/// (name, bundle id, is PandaCode's process) → the apps that may be offered, sorted by name.
pub(super) fn drivable(apps: impl Iterator<Item = (String, String, bool)>, allow_terminals: bool) -> Vec<RunningApp> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<RunningApp> = apps
        .filter(|(_, bundle, own)| !bundle.is_empty() && policy::denied(bundle, *own, allow_terminals).is_none())
        .filter(|(_, bundle, _)| seen.insert(bundle.clone()))
        .map(|(name, bundle_id, _)| RunningApp { name, bundle_id })
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_list_leaves_out_protected_apps_and_pandacode() {
        let app = |name: &str, bundle: &str, own| (name.to_string(), bundle.to_string(), own);
        let apps = vec![app("TextEdit", "com.apple.TextEdit", false), app("1Password", "com.1password.1password", false), app("PandaCode", "ai.pandacode.desktop", false), app("Dev build", "com.example.dev", true), app("Terminal", "com.apple.Terminal", false), app("helper", "", false), app("TextEdit", "com.apple.TextEdit", false)];
        let names = |list: &[RunningApp]| list.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        let list = drivable(apps.clone().into_iter(), true);
        assert_eq!(names(&list), ["Terminal", "TextEdit"], "terminals with their switch on, protected apps never");
        assert_eq!(serde_json::to_value(&list[1]).unwrap(), serde_json::json!({"name":"TextEdit","bundleId":"com.apple.TextEdit"}));
        assert_eq!(names(&drivable(apps.into_iter(), false)), ["TextEdit"], "terminals follow their switch");
    }
}
