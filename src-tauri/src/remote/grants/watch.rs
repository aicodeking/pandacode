//! Watching a running agent sign-in (`methods/agents.rs`): every device holding Full may read its
//! link and Codex's code, so the sign-in stops once any of them loses Full or hosting is turned off.
use super::{remote, snapshot, with, Grants, Peer, Scope};
use std::collections::BTreeSet;


/// The devices holding Full access here, each with the key fingerprint it was granted under.
pub(crate) type FullKeys = BTreeSet<(String, String)>;

/// What a running agent sign-in's check of the grants found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    Kept,
    /// A watched device was revoked, blocked, lowered below Full or re-keyed.
    AccessChanged,
    /// Hosting (remote control) is off here.
    HostingOff,
}

/// One check of a running agent sign-in, which every Full device can read (its link and Codex's
/// code): every device in `watched` must still hold Full under the same key (`current`), and any
/// device holding Full now joins `watched`, so one granted Full mid-sign-in is watched from then on.
pub(crate) fn watch_keys(current: &FullKeys, hosting: bool, watched: &mut FullKeys) -> Watch {
    if !hosting {
        return Watch::HostingOff;
    }
    if !watched.is_subset(current) {
        return Watch::AccessChanged;
    }
    watched.extend(current.iter().cloned());
    Watch::Kept
}

impl Grants {
    /// The devices holding Full now by [`Grants::scope_of`]'s rule: a saved Full entry with a key
    /// fingerprint the relay (when it lists the device) still reports. A relay outage (the device
    /// unlisted) keeps it.
    fn full_keys(&self, peers: &[Peer]) -> FullKeys {
        self.store
            .devices
            .iter()
            .filter(|(id, entry)| entry.scope == Scope::Full && !entry.fingerprint.is_empty() && peers.iter().filter(|peer| peer.id == **id).all(|peer| peer.fingerprint == entry.fingerprint))
            .map(|(id, entry)| (id.clone(), entry.fingerprint.clone()))
            .collect()
    }
}

/// The devices with Full access here now (an agent sign-in starts watching them).
pub(crate) fn full_keys(app: &tauri::AppHandle) -> FullKeys {
    let snap = snapshot(app);
    with(&snap.dir, |grants| grants.full_keys(&snap.peers))
}

/// [`watch_keys`] against this host's grants and hosting switch now.
pub(crate) fn watch_full(app: &tauri::AppHandle, watched: &mut FullKeys) -> Watch {
    let hosting = remote(app).lock().settings.host_enabled;
    let snap = snapshot(app);
    let current = with(&snap.dir, |grants| grants.full_keys(&snap.peers));
    watch_keys(&current, hosting, watched)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(id: &str, fingerprint: &str) -> Peer {
        Peer { id: id.into(), name: format!("Device {id}"), platform: "iOS".into(), fingerprint: fingerprint.into(), online: true, offer: None }
    }

    #[test]
    fn an_agent_sign_in_ends_once_any_watched_device_loses_full_or_hosting_is_off() {
        let (a, b, c) = (peer("3f2a9c1e-0000-4000-8000-00000000000a", "aa11"), peer("3f2a9c1e-0000-4000-8000-00000000000b", "bb22"), peer("3f2a9c1e-0000-4000-8000-00000000000c", "cc33"));
        let base = || {
            let mut grants = Grants::default();
            grants.set(&a, Scope::Full);
            grants.set(&b, Scope::Full);
            grants
        };
        let peers = [a.clone(), b.clone(), c.clone()];
        let start = base().full_keys(&peers);
        assert_eq!(start.len(), 2);
        let check = |grants: &Grants, listed: &[Peer], hosting: bool| watch_keys(&grants.full_keys(listed), hosting, &mut start.clone());
        assert_eq!(check(&base(), &peers, true), Watch::Kept);
        assert_eq!(check(&base(), &[], true), Watch::Kept, "a relay outage alone keeps it");
        assert_eq!(check(&base(), &peers, false), Watch::HostingOff);
        assert_eq!(check(&base(), &[a.clone(), peer(&b.id, "ffff")], true), Watch::AccessChanged, "a different fingerprint at the relay");
        let mut saved_rekey = base();
        saved_rekey.set(&peer(&b.id, "ffff"), Scope::Full);
        assert_eq!(check(&saved_rekey, &[], true), Watch::AccessChanged, "a different saved fingerprint");
        for scope in [Scope::Control, Scope::View, Scope::Blocked, Scope::Pending] {
            let mut lowered = base();
            lowered.set(&b, scope);
            assert_eq!(check(&lowered, &peers, true), Watch::AccessChanged, "{scope:?}");
        }
        let mut forgotten = base();
        forgotten.store.devices.remove(&b.id);
        assert_eq!(check(&forgotten, &peers, true), Watch::AccessChanged, "forgotten");

        // A device granted Full later is watched from then on: losing Full ends the sign-in too.
        let mut watched = start.clone();
        let mut more = base();
        more.set(&c, Scope::Full);
        assert_eq!(watch_keys(&more.full_keys(&peers), true, &mut watched), Watch::Kept);
        assert!(watched.contains(&(c.id.clone(), c.fingerprint.clone())));
        more.set(&c, Scope::Control);
        assert_eq!(watch_keys(&more.full_keys(&peers), true, &mut watched), Watch::AccessChanged);
    }
}
