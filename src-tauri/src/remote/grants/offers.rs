//! The Control grant root binds to a device at approval (Connect to PandaOS, docs/pandaos.md): on the
//! server's own relay, `sudo panda-connect approve <request id> --grant control` (the relay's admin
//! `approve`, relay/selfhost/admin.ts) makes the relay list the device with a `hostGrant` offer
//! (relay/selfhost/hub.ts) for an hour. The approval page has only Approve and Deny and never binds one:
//! any connect user can read the connect secret and confirm a request of its own. The server's own
//! PandaCode host applies the offer, so the device can work there with no separate
//! `sudo panda-connect grant` step.
//!
//! Only a host that trusts that relay for this applies offers: one enrolled through the relay's
//! root-only admin socket (`pandacode serve --sign-in --relay-token-file`, `host_enroll.rs`) over the
//! relay's host socket, still signed in to the same relay and account ([`config::OwnRelay`]), on a
//! connection made through that same socket (never the TCP port, which any local user could bind while
//! the relay is down), and only after the relay there answered a fresh challenge with the `proofKey`
//! recorded at enrollment (`attest.rs`). A missing, wrong or unrecorded proof trusts nothing. Any other
//! relay (PandaCode Connect, a PandaOS relay a desktop paired with) is never trusted to grant anything here.
//!
//! An offer gives Control only to a device this host has no decision for yet: no entry, or a pending
//! entry under the same key. It never overrides a block, never changes an approved scope, never applies
//! to a key the host knows under another fingerprint, and applies once per offer id (taking the grant
//! back with `ungrant` sticks while the relay still lists the offer).
use super::{Entry, Grants, Peer, Scope};
use crate::remote::config;

/// The one scope an offer may carry.
pub(crate) const OFFER_SCOPE: &str = "control";

/// A device's `hostGrant` as the relay lists it: the offer id when it is a well-formed Control offer.
pub(crate) fn offer_id(offer: Option<&crate::remote::HostGrantOffer>) -> Option<String> {
    let offer = offer?;
    let ok = offer.scope == OFFER_SCOPE && offer.id.len() == 22 && offer.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| offer.id.clone())
}

/// Whether this host applies the relay's grant offers: enrolled at this very relay through its admin
/// socket, still signed in there under the account that enrollment returned, connected through the
/// host socket recorded then (`build`), and `attested` (the key this connection's relay proved it
/// holds, `Inner::attested_key`) is the `proofKey` recorded then.
pub(crate) fn trusted(settings: &config::Settings, build: Option<&config::Build>, attested: Option<&str>) -> bool {
    let (Some(own), Some(build)) = (settings.own_relay.as_ref(), build) else { return false };
    let account = settings.account.as_ref().map(|account| account.id.as_str());
    settings.host_enabled
        && account == Some(own.account.as_str())
        && crate::remote::attest::applies(Some(own), build)
        && attested.is_some_and(|key| crate::remote::crypto::same(key, &own.proof_key))
}

impl Grants {
    /// Applies the relay's Control offers to `peers` (see the module docs). Returns the ids granted.
    pub(super) fn apply_offers(&mut self, peers: &[Peer]) -> Vec<String> {
        let mut granted = Vec::new();
        for peer in peers.iter().filter(|peer| !peer.fingerprint.is_empty()) {
            let Some(offer) = peer.offer.as_deref() else { continue };
            let applies = match self.store.devices.get(&peer.id) {
                None => true,
                Some(entry) => entry.scope == Scope::Pending && entry.fingerprint == peer.fingerprint && entry.offer.as_deref() != Some(offer),
            };
            if !applies {
                continue;
            }
            self.store.devices.insert(peer.id.clone(), Entry { scope: Scope::Control, fingerprint: peer.fingerprint.clone(), name: peer.name.clone(), offer: Some(offer.to_owned()) });
            self.announced.remove(&format!("{}|{}", peer.id, peer.fingerprint));
            self.dirty = true;
            granted.push(peer.id.clone());
        }
        granted
    }
}

#[cfg(test)]
mod tests {
    use super::super::Verdict;
    use super::*;
    use crate::remote::HostGrantOffer;

    const OFFER: &str = "AAAAAAAAAAAAAAAAAAAAAA";

    fn peer(id: &str, fingerprint: &str, offer: Option<&str>) -> Peer {
        Peer { id: id.into(), name: format!("Device {id}"), platform: "macos".into(), fingerprint: fingerprint.into(), online: true, offer: offer.map(str::to_owned) }
    }

    #[test]
    fn an_offer_grants_control_to_a_new_or_waiting_device_once() {
        let mut grants = Grants::default();
        let laptop = peer("laptop", "aa11", Some(OFFER));
        assert_eq!(grants.apply_offers(std::slice::from_ref(&laptop)), ["laptop"]);
        assert_eq!(grants.scope_of(&laptop), Scope::Control);
        assert_eq!(grants.decide(&laptop, "task.send"), Verdict::Allow);
        assert_eq!(grants.decide(&laptop, "task.start"), Verdict::Denied(Scope::Control), "Control, not Full");

        // Ungranted on the server while the relay still lists the same offer: it stays pending.
        grants.store.devices.get_mut("laptop").unwrap().scope = Scope::Pending;
        assert!(grants.apply_offers(std::slice::from_ref(&laptop)).is_empty());
        assert_eq!(grants.scope_of(&laptop), Scope::Pending);

        // A device that already asked (pending under the same key) takes a fresh offer.
        let phone = peer("phone", "bb22", None);
        assert!(matches!(grants.decide(&phone, "tasks.list"), Verdict::Pending { .. }));
        let offered = peer("phone", "bb22", Some("BBBBBBBBBBBBBBBBBBBBBB"));
        assert_eq!(grants.apply_offers(std::slice::from_ref(&offered)), ["phone"]);
        assert_eq!(grants.scope_of(&offered), Scope::Control);
    }

    #[test]
    fn an_offer_never_overrides_a_decision_or_another_key() {
        let mut grants = Grants::default();
        let blocked = peer("blocked", "aa11", Some(OFFER));
        grants.set(&blocked, Scope::Blocked);
        let viewer = peer("viewer", "bb22", Some(OFFER));
        grants.set(&viewer, Scope::View);
        let full = peer("full", "cc33", Some(OFFER));
        grants.set(&full, Scope::Full);
        // Known under another key: the offer is for the new key, which this host has not seen approved.
        grants.set(&peer("rekeyed", "old0", None), Scope::Pending);
        let rekeyed = peer("rekeyed", "new1", Some(OFFER));
        let keyless = peer("keyless", "", Some(OFFER));
        assert!(grants.apply_offers(&[blocked.clone(), viewer.clone(), full.clone(), rekeyed.clone(), keyless]).is_empty());
        assert_eq!(grants.scope_of(&blocked), Scope::Blocked);
        assert_eq!(grants.scope_of(&viewer), Scope::View);
        assert_eq!(grants.scope_of(&full), Scope::Full);
        assert_eq!(grants.scope_of(&rekeyed), Scope::Pending);
        // No offer listed: nothing happens.
        assert!(grants.apply_offers(&[peer("plain", "dd44", None)]).is_empty());
        assert!(!grants.store.devices.contains_key("plain"));
    }

    #[test]
    fn only_well_formed_control_offers_are_read() {
        let offer = |id: &str, scope: &str| HostGrantOffer { id: id.into(), scope: scope.into() };
        assert_eq!(offer_id(Some(&offer(OFFER, "control"))).as_deref(), Some(OFFER));
        assert_eq!(offer_id(Some(&offer(OFFER, "full"))), None, "only Control is ever offered");
        assert_eq!(offer_id(Some(&offer("short", "control"))), None);
        assert_eq!(offer_id(Some(&offer("AAAAAAAAAAAAAAAAAAAA/=", "control"))), None);
        assert_eq!(offer_id(None), None);
    }

    const SOCKET: &str = "/run/panda-relay/host.sock";
    const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn via(url: &str, socket: Option<&str>) -> config::Build {
        config::Build { host_socket: socket.map(str::to_owned), ..config::Build::pairing(url.into()) }
    }

    #[test]
    fn only_a_host_enrolled_at_this_very_relay_trusts_its_offers() {
        let account = |id: &str| config::Account { id: id.into(), login: "box".into(), avatar_url: String::new() };
        let own = config::OwnRelay { account: "local:abc".into(), relay: "http://127.0.0.1:8790".into(), socket: SOCKET.into(), proof_key: KEY.into() };
        let settings = config::Settings { host_enabled: true, account: Some(account("local:abc")), own_relay: Some(own.clone()), ..Default::default() };
        let home = via("http://127.0.0.1:8790", Some(SOCKET));
        assert_eq!(trusted(&settings, Some(&home), Some(KEY)), cfg!(unix), "own relay, its host socket, the recorded key attested");
        assert!(!trusted(&settings, Some(&via("https://evil.example", Some(SOCKET))), Some(KEY)), "another relay URL");
        assert!(!trusted(&settings, None, Some(KEY)));
        assert!(!trusted(&config::Settings { account: Some(account("local:other")), ..settings.clone() }, Some(&home), Some(KEY)), "another account");
        assert!(!trusted(&config::Settings { host_enabled: false, ..settings.clone() }, Some(&home), Some(KEY)), "not hosting");
        assert!(!trusted(&config::Settings { own_relay: None, ..settings.clone() }, Some(&home), Some(KEY)), "never enrolled through the admin socket");
        let old = config::OwnRelay { socket: String::new(), proof_key: String::new(), ..own };
        assert!(!trusted(&config::Settings { own_relay: Some(old), ..settings }, Some(&via("http://127.0.0.1:8790", None)), Some("")), "enrolled before sockets and keys were recorded");
    }

    /// The reviewed impostor: something bound 127.0.0.1:8790 while panda-relay was down, took the host's
    /// token and lists a device with a Control offer. Over TCP, at another socket, or without (or with a
    /// wrong) proof of the recorded key, the offer is never applied; the real relay's proof is.
    #[test]
    fn an_impostor_relays_offers_are_refused() {
        let account = config::Account { id: "local:abc".into(), login: "box".into(), avatar_url: String::new() };
        let own = config::OwnRelay { account: "local:abc".into(), relay: "http://127.0.0.1:8790".into(), socket: SOCKET.into(), proof_key: KEY.into() };
        let settings = config::Settings { host_enabled: true, account: Some(account), own_relay: Some(own), ..Default::default() };
        let offer = |trusted: bool| {
            let mut grants = Grants::default();
            let laptop = peer("intruder", "ee55", Some(OFFER));
            let applied = if trusted { grants.apply_offers(std::slice::from_ref(&laptop)) } else { Vec::new() };
            (applied, grants.scope_of(&laptop))
        };
        let tcp = via("http://127.0.0.1:8790", None);
        let wrong_socket = via("http://127.0.0.1:8790", Some("/tmp/panda-relay/host.sock"));
        let home = via("http://127.0.0.1:8790", Some(SOCKET));
        for (build, attested, why) in [
            (&tcp, Some(KEY), "TCP, even with the right key"),
            (&wrong_socket, Some(KEY), "another socket"),
            (&home, None, "no proof"),
            (&home, Some("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB="), "a proof for another key"),
        ] {
            let (applied, scope) = offer(trusted(&settings, Some(build), attested));
            assert!(applied.is_empty(), "{why}");
            assert_ne!(scope, Scope::Control, "{why}");
        }
        let (applied, scope) = offer(trusted(&settings, Some(&home), Some(KEY)));
        if cfg!(unix) {
            assert_eq!((applied, scope), (vec!["intruder".to_owned()], Scope::Control), "the real relay's offer, proven: applied");
        }
    }
}
