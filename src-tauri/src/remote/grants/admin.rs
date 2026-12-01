//! This host's grants store edited from a shell: `pandacode serve --devices`, `--grant` and
//! `--revoke` (docs/headless.md, Device grants). Works on `connect-grants.json` only, through
//! `secret_store::update` (0600 file, the `connect-grants.lock` file lock, atomic rename), so it is
//! safe while `serve` runs; the running host re-reads the file on the device's next request
//! (`Grants::sync`). It needs no window, relay or database.
//!
//! A device can be granted only once it has asked this host for access: that request records its
//! key fingerprint, which the grant is bound to (`Grants::scope_of`).
use super::{Entry, Scope, Store, FILE, LABEL};
use crate::Result;
use serde::Serialize;
use std::path::Path;

/// Longest device id accepted (relay ids are UUIDs, 36 characters).
pub(crate) const MAX_DEVICE_ID: usize = 128;

/// A device id as given on the command line: 1–128 ASCII letters, digits, `-`, `_`, `.` or
/// `:`, not starting with `-` (so a misplaced flag is never taken for an id).
pub(crate) fn device_id(text: &str) -> Result<String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':');
    if text.is_empty() || text.len() > MAX_DEVICE_ID || text.starts_with('-') || !text.chars().all(allowed) {
        return Err(format!("`{text}` is not a device id: use the id `--devices` lists (letters, digits, `-`, `_`, `.`, `:`; at most {MAX_DEVICE_ID} characters)."));
    }
    Ok(text.to_owned())
}

/// The level `--grant` takes: `view`, `control` or `full` (any case).
pub(crate) fn grant_level(text: &str) -> Result<Scope> {
    match text.to_ascii_lowercase().as_str() {
        "view" => Ok(Scope::View),
        "control" => Ok(Scope::Control),
        "full" => Ok(Scope::Full),
        "pending" => Err("`pending` is not a grant: use --revoke <device-id> to take a grant back.".into()),
        _ => Err(format!("`{text}` is not an access level: use view, control or full.")),
    }
}

/// One device in this host's store.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    pub(crate) device_id: String,
    pub(crate) name: String,
    /// `pending`, `view`, `control`, `full` or `blocked`.
    pub(crate) scope: Scope,
    /// Hex fingerprint of the key the scope is bound to.
    pub(crate) fingerprint: String,
}

/// The result of `--grant` / `--revoke`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    pub(crate) device: Device,
    pub(crate) previous: Scope,
}

impl Change {
    pub(crate) fn changed(&self) -> bool {
        self.previous != self.device.scope
    }
}

fn device(id: &str, entry: &Entry) -> Device {
    Device { device_id: id.to_owned(), name: entry.name.clone(), scope: entry.scope, fingerprint: entry.fingerprint.clone() }
}

fn read(dir: &Path) -> Result<Store> {
    crate::secret_store::load(&dir.join(FILE), LABEL)
}

/// Every device this host has recorded, those waiting for a grant first, then by id.
pub(crate) fn list(dir: &Path) -> Result<Vec<Device>> {
    let store = read(dir)?;
    let mut devices: Vec<Device> = store.devices.iter().map(|(id, entry)| device(id, entry)).collect();
    devices.sort_by_key(|device| device.scope != Scope::Pending);
    Ok(devices)
}

/// `store` with `id` set to `scope`, and what changed. Fails for a device this host never saw
/// or one without a key (a grant binds to the key).
fn apply(store: &Store, id: &str, scope: Scope) -> Result<(Store, Change)> {
    let entry = store.devices.get(id).ok_or_else(|| {
        format!("This host has no device `{id}`. Connect to this server from that device first: it then shows as pending in `sudo panda-connect devices` on PandaOS (or `pandacode serve --devices`).")
    })?;
    if scope != Scope::Pending && entry.fingerprint.is_empty() {
        return Err(format!("Device `{id}` has no key on record, so it cannot be granted. Connect to this server from that device again."));
    }
    let next = Entry { scope, ..entry.clone() };
    let change = Change { device: device(id, &next), previous: entry.scope };
    let mut devices = store.devices.clone();
    devices.insert(id.to_owned(), next);
    Ok((Store { devices, ..store.clone() }, change))
}

/// Sets `id`'s scope in this host's store: `view`, `control` or `full` grants it (also a
/// blocked device), `pending` revokes it (it then waits for approval again). A no-op leaves
/// the file untouched.
pub(crate) fn set(dir: &Path, id: &str, scope: Scope) -> Result<Change> {
    let id = device_id(id)?;
    if scope == Scope::Blocked {
        return Err("Blocking is not available here: revoke the device instead.".into());
    }
    let (_, preview) = apply(&read(dir)?, &id, scope)?;
    if !preview.changed() {
        return Ok(preview);
    }
    // Again under the file lock: a running host may have written since the read above.
    let mut outcome: Result<Change> = Err("The grants file was not updated.".into());
    crate::secret_store::update(dir, FILE, LABEL, |store: Store| match apply(&store, &id, scope) {
        Ok((next, change)) => {
            outcome = Ok(change);
            next
        }
        Err(error) => {
            outcome = Err(error);
            store
        }
    })?;
    outcome
}

#[cfg(test)]
mod tests {
    use super::super::{Grants, Peer, Verdict};
    use super::*;

    struct Dir(std::path::PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp() -> Dir {
        let dir = std::env::temp_dir().join(format!("pandacode-grants-admin-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn peer(id: &str, fingerprint: &str) -> Peer {
        Peer { id: id.into(), name: format!("Device {id}"), platform: "linux".into(), fingerprint: fingerprint.into(), online: true, offer: None }
    }

    /// A running host as `grants::with` drives it: re-read, decide, save if changed.
    fn ask(host: &mut Grants, dir: &Path, peer: &Peer, method: &str) -> Verdict {
        host.sync(dir);
        let verdict = host.decide(peer, method);
        if std::mem::take(&mut host.dirty) {
            host.save(dir);
        }
        verdict
    }

    #[test]
    fn a_pending_device_becomes_usable_at_the_granted_level_without_a_restart() {
        let dir = temp();
        let mut host = Grants::load(&dir.0);
        let phone = peer("3f2a9c1e-0000-4000-8000-000000000001", "aa11bb22");
        assert_eq!(ask(&mut host, &dir.0, &phone, "tasks.list"), Verdict::Pending { announce: true });
        let listed = list(&dir.0).unwrap();
        assert_eq!(listed, vec![Device { device_id: phone.id.clone(), name: phone.name.clone(), scope: Scope::Pending, fingerprint: "aa11bb22".into() }]);

        let change = set(&dir.0, &phone.id, Scope::Control).unwrap();
        assert_eq!((change.previous, change.device.scope, change.changed()), (Scope::Pending, Scope::Control, true));
        // The same running host, no reload call of its own: the next request sees the grant.
        assert_eq!(ask(&mut host, &dir.0, &phone, "task.send"), Verdict::Allow);
        assert_eq!(ask(&mut host, &dir.0, &phone, "tasks.list"), Verdict::Allow);
        assert_eq!(ask(&mut host, &dir.0, &phone, "task.start"), Verdict::Denied(Scope::Control));

        set(&dir.0, &phone.id, Scope::Full).unwrap();
        assert_eq!(ask(&mut host, &dir.0, &phone, "task.start"), Verdict::Allow);
        // The grant stays bound to the key: a new key waits again.
        assert_eq!(ask(&mut host, &dir.0, &peer(&phone.id, "cc33"), "tasks.list"), Verdict::Pending { announce: true });
    }

    #[test]
    fn grant_then_revoke_round_trips_through_the_private_file() {
        let dir = temp();
        let mut host = Grants::load(&dir.0);
        let laptop = peer("laptop-1", "dd44");
        ask(&mut host, &dir.0, &laptop, "subscribe");
        assert_eq!(set(&dir.0, "laptop-1", Scope::View).unwrap().device.scope, Scope::View);
        assert_eq!(list(&dir.0).unwrap()[0].scope, Scope::View);
        assert_eq!(ask(&mut host, &dir.0, &laptop, "tasks.list"), Verdict::Allow);
        assert_eq!(ask(&mut host, &dir.0, &laptop, "task.send"), Verdict::Denied(Scope::View));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.0.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }

        let again = set(&dir.0, "laptop-1", Scope::View).unwrap();
        assert!(!again.changed(), "granting the same level again is a no-op");

        let revoked = set(&dir.0, "laptop-1", Scope::Pending).unwrap();
        assert_eq!((revoked.previous, revoked.device.scope), (Scope::View, Scope::Pending));
        assert_eq!(list(&dir.0).unwrap()[0].scope, Scope::Pending);
        // The running host picks the revoke up and the device waits again (already announced).
        assert_eq!(ask(&mut host, &dir.0, &laptop, "tasks.list"), Verdict::Pending { announce: false });
        assert!(!set(&dir.0, "laptop-1", Scope::Pending).unwrap().changed(), "revoking twice is a no-op");
    }

    #[test]
    fn the_host_keeps_its_own_changes_when_merging_a_shell_grant() {
        let dir = temp();
        let mut host = Grants::load(&dir.0);
        let (a, b) = (peer("a", "aa"), peer("b", "bb"));
        ask(&mut host, &dir.0, &a, "tasks.list");
        set(&dir.0, "a", Scope::Full).unwrap();
        // The host records another device before it next reads the file; its save keeps the grant.
        host.decide(&b, "tasks.list");
        host.save(&dir.0);
        let listed = list(&dir.0).unwrap();
        let scope = |id: &str| listed.iter().find(|device| device.device_id == id).unwrap().scope;
        assert_eq!((scope("a"), scope("b")), (Scope::Full, Scope::Pending));
        assert_eq!(listed[0].device_id, "b", "waiting devices come first");
        assert_eq!(ask(&mut host, &dir.0, &a, "task.start"), Verdict::Allow);
    }

    #[test]
    fn an_unknown_or_invalid_device_id_is_refused_without_writing() {
        let dir = temp();
        assert!(list(&dir.0).unwrap().is_empty());
        let unknown = set(&dir.0, "nobody", Scope::Full).unwrap_err();
        assert!(unknown.contains("no device `nobody`"), "{unknown}");
        // Valid on PandaOS too, where `pandacode` is not on PATH.
        assert!(unknown.contains("`sudo panda-connect devices` on PandaOS (or `pandacode serve --devices`)"), "{unknown}");
        assert!(!dir.0.join(FILE).exists(), "a refused grant writes nothing");
        for bad in ["", "--json", "has space", "semi;colon", "../etc", &"x".repeat(MAX_DEVICE_ID + 1)] {
            assert!(device_id(bad).is_err(), "{bad:?}");
            assert!(set(&dir.0, bad, Scope::View).is_err(), "{bad:?}");
        }
        for good in ["3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f", "local:relay_1", "a.b", &"x".repeat(MAX_DEVICE_ID)] {
            assert_eq!(device_id(good).as_deref(), Ok(good));
        }
        // A device recorded without a key cannot be granted, only revoked.
        let mut host = Grants::load(&dir.0);
        ask(&mut host, &dir.0, &peer("keyless", ""), "tasks.list");
        assert!(set(&dir.0, "keyless", Scope::Full).unwrap_err().contains("no key"));
        assert!(set(&dir.0, "keyless", Scope::Pending).is_ok());
        assert!(set(&dir.0, "keyless", Scope::Blocked).is_err());
    }

    #[test]
    fn only_view_control_and_full_are_grant_levels() {
        assert_eq!(grant_level("view"), Ok(Scope::View));
        assert_eq!(grant_level("Control"), Ok(Scope::Control));
        assert_eq!(grant_level("FULL"), Ok(Scope::Full));
        assert!(grant_level("pending").unwrap_err().contains("--revoke"));
        for bad in ["blocked", "admin", "", "read", "full "] {
            assert!(grant_level(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_corrupt_store_is_reported_not_replaced() {
        let dir = temp();
        std::fs::write(dir.0.join(FILE), "{nope").unwrap();
        assert!(list(&dir.0).unwrap_err().contains("corrupt"));
        assert!(set(&dir.0, "phone", Scope::Full).is_err());
        assert_eq!(std::fs::read_to_string(dir.0.join(FILE)).unwrap(), "{nope");
    }

    #[test]
    fn devices_serialize_with_camel_case_names_and_scope_words() {
        let row = Device { device_id: "d1".into(), name: "Pixel".into(), scope: Scope::Control, fingerprint: "ab".into() };
        assert_eq!(serde_json::to_value(&row).unwrap(), serde_json::json!({"deviceId": "d1", "name": "Pixel", "scope": "control", "fingerprint": "ab"}));
    }
}
