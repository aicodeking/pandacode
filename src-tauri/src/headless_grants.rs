//! `pandacode serve --devices | --grant <device-id> <level> | --revoke <device-id> [--json]`
//! (docs/headless.md, Device grants): lists and edits this host's device grants from a shell.
//! Runs before the app is built (no display, relay, database or second host), on the app data dir
//! `serve` uses, and only as the user that owns it, so the grants file never changes owner. The
//! store work is `remote::grants::admin`; a running serve applies a change on the device's next
//! request.
use crate::remote::grants::admin::{self, Change, Device};
use crate::remote::grants::Scope;
use serde_json::json;
use std::path::{Path, PathBuf};

/// One grants command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Op {
    List,
    Grant { device: String, scope: Scope },
    Revoke { device: String },
}

/// Runs `op` and returns the process exit status: 0 done, 1 failed (said on stderr, or as
/// `{"ok":false,"error"}` on stdout with `json`).
pub(crate) fn run(op: Op, json: bool) -> i32 {
    let result = data_dir().and_then(|dir| match op {
        Op::List => admin::list(&dir).map(|devices| list_output(&devices, json)),
        Op::Grant { device, scope } => admin::set(&dir, &device, scope).map(|change| change_output(&change, json)),
        Op::Revoke { device } => admin::set(&dir, &device, Scope::Pending).map(|change| change_output(&change, json)),
    });
    match result {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) if json => {
            println!("{}", json!({"ok": false, "error": error}));
            1
        }
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// The app data dir `serve` uses (the same as Tauri's), when this user owns it.
fn data_dir() -> crate::Result<PathBuf> {
    let dir = crate::crash_guard::app_data_dir().ok_or("Could not find the app data directory (no home directory).")?;
    let meta = std::fs::metadata(&dir).map_err(|_| {
        format!("No PandaCode data directory at {}: run this as the user that runs `pandacode serve`, with its HOME.", dir.display())
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        owned_by_me(&dir, meta.uid(), unsafe { libc::geteuid() })?;
    }
    #[cfg(not(unix))]
    let _ = meta;
    Ok(dir)
}

/// Refuses another user's data dir (root with the serve user's HOME, say): a write would leave
/// the grants file owned by the wrong user, unreadable to `serve`.
#[cfg_attr(not(unix), allow(dead_code))]
fn owned_by_me(dir: &Path, owner: u32, me: u32) -> crate::Result<()> {
    if owner == me {
        return Ok(());
    }
    Err(format!(
        "{} belongs to uid {owner}, not to this user (uid {me}). Run this as the user that runs the host: on PandaOS, `sudo panda-connect devices` does (or `sudo -u <that user> -H pandacode serve --devices` elsewhere).",
        dir.display()
    ))
}

/// The first 16 hex digits in groups of four, as the desktop shows a key (`groupFingerprint`).
fn short_key(fingerprint: &str) -> String {
    let head: Vec<char> = fingerprint.chars().take(16).collect();
    head.chunks(4).map(|group| group.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

fn scope_word(scope: Scope) -> &'static str {
    match scope {
        Scope::Pending => "pending",
        Scope::View => "view",
        Scope::Control => "control",
        Scope::Full => "full",
        Scope::Blocked => "blocked",
    }
}

fn list_output(devices: &[Device], json: bool) -> String {
    if json {
        return json!({"ok": true, "devices": devices}).to_string();
    }
    if devices.is_empty() {
        return "No device has asked this host for access yet. Connect to this server from the device; it then shows here as pending.".into();
    }
    let width = devices.iter().map(|device| device.device_id.len()).max().unwrap_or(0).max("DEVICE ID".len());
    let mut lines = vec![format!("{:<width$}  {:<8} {:<19}  NAME", "DEVICE ID", "ACCESS", "KEY")];
    lines.extend(devices.iter().map(|device| format!("{:<width$}  {:<8} {:<19}  {}", device.device_id, scope_word(device.scope), short_key(&device.fingerprint), device.name)));
    lines.join("\n")
}

fn change_output(change: &Change, json: bool) -> String {
    let device = &change.device;
    if json {
        return json!({
            "ok": true,
            "deviceId": device.device_id,
            "name": device.name,
            "scope": device.scope,
            "previous": change.previous,
            "changed": change.changed(),
            "fingerprint": device.fingerprint,
        })
        .to_string();
    }
    let who = if device.name.is_empty() { device.device_id.clone() } else { format!("{} ({})", device.name, device.device_id) };
    let (now, before) = (scope_word(device.scope), scope_word(change.previous));
    match (change.changed(), device.scope) {
        (false, Scope::Pending) => format!("{who} is already pending; nothing changed."),
        (false, _) => format!("{who} already has {now} access; nothing changed."),
        (true, Scope::Pending) => format!("Revoked {who}: it had {before} access and now waits for approval again. A running pandacode serve applies this on the device's next request."),
        (true, _) => format!("Granted {who} {now} access (was {before}). A running pandacode serve applies this on the device's next request."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(scope: Scope) -> Device {
        Device { device_id: "3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f".into(), name: "Pixel".into(), scope, fingerprint: "ab12cd34ef567890aabbccddeeff0011".into() }
    }

    #[test]
    fn headless_grants_list_output_is_a_table_or_json() {
        let devices = [device(Scope::Pending), Device { device_id: "laptop".into(), ..device(Scope::Full) }];
        let text = list_output(&devices, false);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("DEVICE ID") && lines[0].contains("ACCESS") && lines[0].ends_with("NAME"));
        assert!(lines[1].contains("pending") && lines[1].contains("ab12 cd34 ef56 7890") && lines[1].ends_with("Pixel"));
        assert!(lines[2].starts_with("laptop ") && lines[2].contains("full"));
        let parsed: serde_json::Value = serde_json::from_str(&list_output(&devices, true)).unwrap();
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["devices"][0], json!({"deviceId": "3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f", "name": "Pixel", "scope": "pending", "fingerprint": "ab12cd34ef567890aabbccddeeff0011"}));
        assert!(list_output(&[], false).contains("No device"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&list_output(&[], true)).unwrap(), json!({"ok": true, "devices": []}));
    }

    #[test]
    fn headless_grants_change_output_says_what_happened() {
        let granted = Change { device: device(Scope::Control), previous: Scope::Pending };
        assert!(change_output(&granted, false).starts_with("Granted Pixel (3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f) control access (was pending)."));
        let parsed: serde_json::Value = serde_json::from_str(&change_output(&granted, true)).unwrap();
        assert_eq!(
            parsed,
            json!({"ok": true, "deviceId": "3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f", "name": "Pixel", "scope": "control", "previous": "pending", "changed": true, "fingerprint": "ab12cd34ef567890aabbccddeeff0011"})
        );
        let revoked = Change { device: device(Scope::Pending), previous: Scope::Full };
        assert!(change_output(&revoked, false).starts_with("Revoked Pixel"));
        let same = Change { device: device(Scope::View), previous: Scope::View };
        assert!(change_output(&same, false).contains("nothing changed"));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&change_output(&same, true)).unwrap()["changed"], false);
    }

    #[test]
    fn headless_grants_refuse_another_users_data_dir() {
        let dir = Path::new("/home/panda/.local/share/ai.pandacode.desktop");
        assert!(owned_by_me(dir, 1000, 1000).is_ok());
        let error = owned_by_me(dir, 1000, 0).unwrap_err();
        assert!(error.contains("uid 1000") && error.contains("sudo -u"), "{error}");
        // `pandacode` is not on PATH on PandaOS: the hint names its own command first.
        assert!(error.contains("`sudo panda-connect devices`"), "{error}");
        assert_eq!(short_key("ab12cd34ef567890ffff"), "ab12 cd34 ef56 7890");
        assert_eq!(short_key(""), "");
    }
}
