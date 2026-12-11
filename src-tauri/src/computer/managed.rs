//! The organization's lock on computer use: a machine-wide managed setting read at startup
//! and on each `computer_status`. Either source turns computer use off:
//! - `ComputerUseDisabled = true` in PandaCode's preferences (`CFPreferencesCopyAppValue`,
//!   which honours MDM configuration profiles in /Library/Managed Preferences);
//! - `/Library/Application Support/PandaCode/managed.json` with `{"computerUse": false}`.
//!
//! With neither present nothing changes. No network.
use std::sync::atomic::{AtomicBool, Ordering};

/// The refusal body every computer command and tool returns under the lock (after
/// `Refused: `), and the sentence Settings shows.
pub const LOCKED: &str = "Computer use is turned off by your organization.";
const PREF_KEY: &str = "ComputerUseDisabled";
const BUNDLE_ID: &str = "ai.pandacode.desktop";
const FILE: &str = "/Library/Application Support/PandaCode/managed.json";

static ON: AtomicBool = AtomicBool::new(false);

/// Whether the lock was on at the last read (`refresh`).
pub fn locked() -> bool {
    ON.load(Ordering::SeqCst)
}

/// Reads both sources again; returns true when the lock just turned on.
pub fn refresh() -> bool {
    let file = match std::fs::read(FILE) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        // Present but unreadable: fail closed, an admin put it there.
        Err(error) => {
            eprintln!("Computer use: could not read {FILE}: {error}");
            Some(Vec::new())
        }
    };
    let now = decide(preference(), file.as_deref());
    !ON.swap(now, Ordering::SeqCst) && now
}

/// The lock from the preference (None when unset) and the file's bytes (None when absent).
/// A file that is present but not `{"computerUse": <bool>}` locks: an admin wrote it, and a
/// typo must not quietly leave computer use available.
pub fn decide(preference: Option<bool>, file: Option<&[u8]>) -> bool {
    preference == Some(true) || file.is_some_and(|bytes| file_allows(bytes) != Some(true))
}

/// `{"computerUse": bool}` → that bool; anything else → None.
fn file_allows(bytes: &[u8]) -> Option<bool> {
    serde_json::from_slice::<serde_json::Value>(bytes).ok()?.get("computerUse")?.as_bool()
}

#[cfg(target_os = "macos")]
fn preference() -> Option<bool> {
    use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
    extern "C" {
        // CoreFoundation (already linked); Create rule: the caller owns the result.
        fn CFPreferencesCopyAppValue(key: &CFString, application: &CFString) -> *mut CFType;
    }
    let (key, app) = (CFString::from_static_str(PREF_KEY), CFString::from_static_str(BUNDLE_ID));
    // SAFETY: both arguments are valid CFStrings; a non-null result is a +1 CFType we own.
    let value = unsafe { std::ptr::NonNull::new(CFPreferencesCopyAppValue(&key, &app)).map(|raw| CFRetained::from_raw(raw)) }?;
    if let Some(flag) = value.downcast_ref::<CFBoolean>() {
        return Some(flag.as_bool());
    }
    // `defaults write … -int 1` and profiles that use an integer.
    value.downcast_ref::<CFNumber>().and_then(|n| n.as_i64()).map(|n| n != 0)
}
#[cfg(not(target_os = "macos"))]
fn preference() -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_managed_changes_nothing() {
        assert!(!decide(None, None), "the default: no preference, no file");
        assert!(!decide(Some(false), None));
        assert!(!decide(None, Some(br#"{"computerUse": true}"#)));
        assert!(!decide(Some(false), Some(br#"{"computerUse": true, "other": 1}"#)));
    }

    #[test]
    fn either_source_locks() {
        assert!(decide(Some(true), None), "MDM profile or defaults");
        assert!(decide(None, Some(br#"{"computerUse": false}"#)), "managed.json");
        assert!(decide(Some(true), Some(br#"{"computerUse": true}"#)), "the preference wins over a permissive file");
    }

    #[test]
    fn a_broken_file_fails_closed() {
        for bytes in [&b""[..], b"not json", b"{}", br#"{"computerUse": "no"}"#, b"[]", br#"{"computeruse": true}"#] {
            assert!(decide(None, Some(bytes)), "{:?}", String::from_utf8_lossy(bytes));
        }
    }

    #[test]
    fn the_refusal_reads_as_a_policy() {
        assert_eq!(super::super::activity::Failure::refused(LOCKED).message, "Refused: Computer use is turned off by your organization.");
    }

    /// The real sources on this machine: whatever they say, reading them must not panic.
    #[test]
    fn reading_the_machine_does_not_panic() {
        let _ = preference();
        let _ = std::fs::read(FILE).ok().map(|bytes| file_allows(&bytes));
    }
}
