//! Undo of a board delete. `design_delete` returns a `restoreToken` for the board it removed
//! ([`board_restore_token`]); a later `design_write` that presents it while recreating that
//! board gets back the board's original owner thread (or none) and placement, instead of
//! being stamped with the viewing thread and placed anew. Without a valid token the write
//! behaves exactly as before.
//!
//! The token carries its claim, `name` and `placement` (owner included), as base64url JSON,
//! followed by an HMAC-SHA256 tag over that claim, canonical checkout path and physical
//! directory identity, keyed by the per-process undo key ([`restore_key`]). A token restores the
//! same board in the same checkout, the webview cannot mint ownership for a board, and every
//! token dies when PandaCode restarts.
use super::canvas::BoardPlacement;
use super::provenance::{checkout_key, hex, restore_key, unhex};
use super::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::Mac;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Domain separation: a board token never verifies as a comment token or a stored signature.
const BOARD_RESTORE_DOMAIN: &str = "pandacode-design-board-restore-v2";
/// Longest token accepted; a real one is a few hundred bytes.
const MAX_BOARD_RESTORE_TOKEN: usize = 4096;

type RestoreMac = hmac::Hmac<sha2::Sha256>;

/// What a board token vouches for: the board as it stood when it was deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BoardRestore {
    pub(super) name: String,
    /// The board's placement with its owner (`sessionId`), or `None` when it had none.
    pub(super) placement: Option<BoardPlacement>,
}

fn board_mac(checkout: &Path, physical_key: &str, claim: &str) -> RestoreMac {
    let mut mac = RestoreMac::new_from_slice(restore_key()).expect("HMAC accepts any key length");
    let text =
        serde_json::json!([BOARD_RESTORE_DOMAIN, checkout_key(checkout), physical_key, claim])
            .to_string();
    mac.update(text.as_bytes());
    mac
}

/// The undo token for the board `name` deleted from `checkout` (its canonical root) while it
/// stood at `placement` (owner included), or unplaced.
pub(super) fn board_restore_token(
    checkout: &Path,
    physical_key: &str,
    name: &str,
    placement: Option<&BoardPlacement>,
) -> Result<String> {
    let claim = serde_json::to_string(&BoardRestore {
        name: name.to_owned(),
        placement: placement.cloned(),
    })
    .map_err(|error| error.to_string())?;
    let claim = URL_SAFE_NO_PAD.encode(claim);
    let tag = hex(&board_mac(checkout, physical_key, &claim).finalize().into_bytes());
    Ok(format!("{claim}.{tag}"))
}

/// What `token` vouches for when it is a board token this process issued for the board
/// `name` in `checkout`; `None` for anything else (another board, checkout or process, a
/// tampered or malformed token).
pub(super) fn verify_board_restore_token(
    checkout: &Path,
    physical_key: &str,
    name: &str,
    token: &str,
) -> Option<BoardRestore> {
    if token.len() > MAX_BOARD_RESTORE_TOKEN {
        return None;
    }
    let (claim, tag) = token.split_once('.')?;
    board_mac(checkout, physical_key, claim).verify_slice(&unhex(tag)?).ok()?;
    let restore: BoardRestore =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claim).ok()?).ok()?;
    (restore.name == name).then_some(restore)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHYSICAL_KEY: &str = "unix-1-2";

    fn placement(owner: Option<&str>) -> BoardPlacement {
        BoardPlacement {
            x: 10.0,
            y: 20.0,
            width: Some(390.0),
            group: Some("Flow".into()),
            theme: None,
            session_id: owner.map(str::to_owned),
            auto: false,
        }
    }

    #[test]
    fn a_board_token_round_trips_only_for_its_board_and_checkout() {
        let checkout = Path::new("/work/app");
        let owned = placement(Some("thread-1"));
        let token = board_restore_token(checkout, PHYSICAL_KEY, "home.html", Some(&owned)).unwrap();
        let restored = verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", &token).unwrap();
        assert_eq!(restored.placement, Some(owned));
        assert!(verify_board_restore_token(checkout, PHYSICAL_KEY, "other.html", &token).is_none());
        let elsewhere = Path::new("/work/other");
        assert!(verify_board_restore_token(elsewhere, PHYSICAL_KEY, "home.html", &token).is_none());
        let unplaced = board_restore_token(checkout, PHYSICAL_KEY, "home.html", None).unwrap();
        let restored = verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", &unplaced).unwrap();
        assert_eq!(restored.placement, None);
    }

    #[test]
    fn a_tampered_or_foreign_board_token_never_verifies() {
        let checkout = Path::new("/work/app");
        let token = board_restore_token(checkout, PHYSICAL_KEY, "home.html", Some(&placement(None))).unwrap();
        let (_, tag) = token.split_once('.').unwrap();
        // Swap in a claim naming another owner, keeping the tag.
        let forged = board_restore_token(checkout, PHYSICAL_KEY, "home.html", Some(&placement(Some("evil"))))
            .unwrap();
        let (forged_claim, _) = forged.split_once('.').unwrap();
        assert!(verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", &format!("{forged_claim}.{tag}"))
            .is_none());
        assert!(verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", "e30.00").is_none());
        assert!(verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", "").is_none());
        assert!(verify_board_restore_token(checkout, PHYSICAL_KEY, "home.html", &"a".repeat(5000)).is_none());
    }
}
