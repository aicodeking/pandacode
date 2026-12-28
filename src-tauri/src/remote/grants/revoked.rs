//! A device revoked at the relay (`sudo panda-connect revoke <id>`, the PandaCode Connect device
//! list) loses its grant here too. Relays delete a device row only on revoke (or account
//! deletion), and every presence frame lists every registered device, online or not, so a
//! device missing from a whole presence list was revoked. Without this, pairing the same id and
//! key again at the relay would bring back the old access with no approval here.
//!
//! `blocked` stays: revoking a blocked device must not let it come back unblocked. Only a whole
//! list counts: one that names this host (the relay's list for this account) and that
//! `socket::parse_devices` did not cut.
use super::{Grants, Peer, Scope};
use crate::remote::{socket::MAX_PRESENCE_DEVICES, Device};

/// Whether `devices` is the account's whole list as the latest presence frame gave it.
pub(in crate::remote) fn complete_list(presence: bool, devices: &[Device], own_id: &str) -> bool {
    presence && !own_id.is_empty() && devices.len() < MAX_PRESENCE_DEVICES && devices.iter().any(|device| device.id == own_id)
}

impl Grants {
    /// Forgets the grant of every device missing from `present` (a whole presence list, this
    /// host left out) except a blocked one. Returns the ids forgotten.
    pub(super) fn forget_revoked(&mut self, present: &[Peer]) -> Vec<String> {
        let gone: Vec<String> = self
            .store
            .devices
            .iter()
            .filter(|(id, entry)| entry.scope != Scope::Blocked && !present.iter().any(|peer| &peer.id == *id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            self.store.devices.remove(id);
            self.announced.retain(|key| !key.starts_with(&format!("{id}|")));
        }
        if !gone.is_empty() {
            self.dirty = true;
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::super::Verdict;
    use super::*;
    use serde_json::Value;

    fn peer(id: &str, fingerprint: &str) -> Peer {
        Peer { id: id.into(), name: format!("Device {id}"), platform: "macos".into(), fingerprint: fingerprint.into(), online: false, offer: None }
    }

    fn device(id: &str) -> Device {
        Device { id: id.into(), name: String::new(), platform: String::new(), public_key: "k".into(), host: false, online: true, last_seen: Value::Null, host_grant: None }
    }

    #[test]
    fn a_device_revoked_at_the_relay_waits_for_approval_again_when_it_pairs_back() {
        let mut grants = Grants::default();
        let laptop = peer("laptop", "aa11");
        let phone = peer("phone", "bb22");
        grants.set(&laptop, Scope::Full);
        grants.set(&phone, Scope::Control);
        grants.dirty = false;
        // The relay revoked the laptop: presence lists only the phone (and this host).
        assert_eq!(grants.forget_revoked(std::slice::from_ref(&phone)), vec!["laptop".to_owned()]);
        assert!(grants.dirty);
        assert_eq!(grants.scope_of(&phone), Scope::Control);
        // Paired again at the relay with the same id and key: it is a new device here.
        assert_eq!(grants.scope_of(&laptop), Scope::Pending);
        assert_eq!(grants.decide(&laptop, "tasks.list"), Verdict::Pending { announce: true });
    }

    #[test]
    fn a_blocked_device_stays_blocked_after_a_revoke() {
        let mut grants = Grants::default();
        let laptop = peer("laptop", "aa11");
        grants.set(&laptop, Scope::Blocked);
        grants.dirty = false;
        assert!(grants.forget_revoked(&[]).is_empty());
        assert!(!grants.dirty);
        assert_eq!(grants.scope_of(&laptop), Scope::Blocked);
    }

    #[test]
    fn nothing_is_forgotten_while_every_device_is_listed() {
        let mut grants = Grants::default();
        let laptop = peer("laptop", "aa11");
        grants.set(&laptop, Scope::View);
        grants.dirty = false;
        assert!(grants.forget_revoked(&[laptop]).is_empty());
        assert!(!grants.dirty);
    }

    #[test]
    fn only_a_whole_presence_list_for_this_host_counts() {
        let host = "host-id";
        let listed = vec![device(host), device("phone")];
        assert!(complete_list(true, &listed, host));
        assert!(!complete_list(false, &listed, host), "before the first presence frame");
        assert!(!complete_list(true, &[device("phone")], host), "a list without this host");
        assert!(!complete_list(true, &listed, ""), "no device id yet");
        let cut: Vec<Device> = std::iter::once(device(host)).chain((1..MAX_PRESENCE_DEVICES).map(|n| device(&format!("d{n}")))).collect();
        assert!(!complete_list(true, &cut, host), "a list parse_devices may have cut");
    }
}
