//! Comment provenance signatures. `comments.json` lives in the checkout, so anyone who can
//! edit it (Git, an editor, another branch) could write `"origin": "desktop"`,
//! `"connectAccess": "full"` or a reply in the agent's name. The host therefore signs every
//! field of each comment it writes (id, artboard, selector, bbox, text, status, creation
//! time, note, every reply in order, origin and phone access levels) together with the
//! canonical path and physical identity of the checkout holding it, with a per-install
//! key. Every read verifies the signature before keeping origin, phone pin and reply access,
//! and trusting replies or notes. A separate status signature leaves out replies, so a
//! verified phone status can survive unverified replies. Both signatures bind the checkout
//! so a signed entry copied into another project or a replacement at the same path does
//! not verify.
//! A separate signature domain preserves signed phone access on replies to a thread
//! that already contains unverified file replies. A domain prefix records when the note's
//! trust differs from the replies' trust.
//! The key is a 0600 file in the app data dir: never the Keychain, never the checkout,
//! never the webview. Both signatures are stored only: [`Comment`] has no fields for them.
//!
//! Undo tokens (a deleted comment's `restoreToken`, and a deleted board's in
//! `board_restore`) are different: they are signed with a random per-process key
//! ([`restore_key`]) that is never stored, so every token stops verifying when PandaCode
//! restarts. A restore without a valid token comes back as the desktop's (comments) or
//! as an ordinary placed write (boards). An authentic phone pin whose original board
//! cannot be verified stays unconfirmed.
//!
//! Signatures from before the physical checkout binding read as unsigned. Accepted
//! limitation: a signature vouches that this install once wrote the entry
//! in this checkout, not that it is current, so an older signed entry restored from Git
//! history (a stale replay) still verifies.
//!
//! Threat model: the signature guards against claims that arrive through the checkout (a
//! commit, branch switch, merge or pull, an editor or tool editing `comments.json`) from
//! anyone without this install's key. It is not a boundary against local processes of the
//! same OS user: an agent with shell access can read the key file from the app data dir
//! and forge a valid signature for any claim. On Unix the key file is 0600. On Windows it
//! inherits the per-user app data dir's ACL: the only owner-only ACL helper
//! (`transaction::coordination::windows_acl::create`) creates directories, not files, and
//! an explicit file ACL would not change the same-user limit anyway.
use super::comments::{Comment, CommentReply, ConnectAccess, CommentOrigin, ReplyAuthor, Status};
use crate::checkout::{in_checkout, FileKey};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::Mac;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::OnceLock;

/// The stored field holding the signature.
pub(super) const SIG_FIELD: &str = "provenanceSig";
const STATUS_SIG_FIELD: &str = "statusProvenanceSig";
/// The client-only field marking unverified replies; never stored.
const REPLIES_TRUSTED_FIELD: &str = "repliesTrusted";
pub(super) const NOTE_TRUSTED_FIELD: &str = "noteTrusted";
/// The key file in the app data dir.
const KEY_FILE: &str = "design-provenance.key";
/// The canonical comment domain, inside the physical checkout binding.
const DOMAIN: &str = "pandacode-design-comment-provenance-v2";
/// The partial signature vouches for the pin and the verified phone replies. Older
/// partial signatures only vouched for the phone replies.
const REPLY_ACCESS_DOMAIN: &[u8] = b"pandacode-design-reply-access-v2\0";
const LEGACY_REPLY_ACCESS_DOMAIN: &[u8] = b"pandacode-design-reply-access-v1\0";
/// Distinguishes old replies that were checked against the parent alone.
const PARENT_BOUND_REPLY_DOMAIN: &[u8] = b"pandacode-design-parent-bound-reply-v1\0";
/// Marks replies tied to the parent and the exact ordered discussion before them.
const DISCUSSION_BOUND_REPLY_DOMAIN: &[u8] = b"pandacode-design-discussion-bound-reply-v1\0";
/// Distinguishes the cases where the note and the replies have different trust levels.
/// The legacy full domain vouches for both and the legacy reply-access domain for neither.
const NOTE_TRUST_DOMAIN: &[u8] = b"pandacode-design-note-trust-v1\0";
const STATUS_ACCESS_DOMAIN: &[u8] = b"pandacode-design-status-access-v1\0";
const KEY_HEX_LEN: usize = 64;

type ProvenanceMac = hmac::Hmac<sha2::Sha256>;

/// Whether the comment has origin, access levels or replies for the full domain to sign.
fn has_provenance(comment: &Comment) -> bool {
    comment.origin.is_some()
        || comment.connect_access.is_some()
        || comment.status_connect_access.is_some()
        || !comment.replies.is_empty()
}

fn origin_name(origin: Option<CommentOrigin>) -> Option<&'static str> {
    origin.map(|origin| match origin {
        CommentOrigin::Desktop => "desktop",
        CommentOrigin::Agent => "agent",
    })
}

fn access_name(access: Option<ConnectAccess>) -> Option<&'static str> {
    access.map(|access| match access {
        ConnectAccess::View => "view",
        ConnectAccess::Control => "control",
        ConnectAccess::Full => "full",
    })
}

fn reply_value(reply: &CommentReply) -> Value {
    let author = match reply.author {
        ReplyAuthor::User => "user",
        ReplyAuthor::Agent => "agent",
    };
    let mut fields = vec![
        Value::from(reply.id.as_str()),
        Value::from(author),
        Value::from(reply.text.as_str()),
        Value::from(reply.created_at),
    ];
    if let Some(access) = access_name(reply.connect_access) {
        fields.push(Value::from(access));
    }
    Value::Array(fields)
}

/// Hash the parent and then each preceding reply, using the signed field encoding.
pub(super) fn discussion_prefix(comment: &Comment) -> Sha256 {
    let bbox = comment.bbox;
    Sha256::new_with_prefix(serde_json::json!([
        comment.id,
        comment.artboard,
        comment.selector,
        [bbox.x, bbox.y, bbox.width, bbox.height],
        comment.text,
        comment.created_at,
    ]).to_string())
}

pub(super) fn extend_discussion_prefix(prefix: &mut Sha256, reply: &CommentReply) {
    prefix.update([0]);
    prefix.update(reply_value(reply).to_string().as_bytes());
}

/// A stable text form of the checkout path: its exact bytes (UTF-16 units on Windows) in
/// hex, so two different paths never encode alike.
pub(super) fn checkout_key(checkout: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        hex(checkout.as_os_str().as_bytes())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let bytes: Vec<u8> = checkout
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_be_bytes)
            .collect();
        hex(&bytes)
    }
    #[cfg(not(any(unix, windows)))]
    {
        hex(checkout.to_string_lossy().as_bytes())
    }
}

/// The key of the checkout pinned by the caller, independent of its Git branch.
pub(super) fn physical_checkout_key(checkout: &Path) -> super::Result<String> {
    in_checkout(checkout, |dir| Ok(dir.physical_key()))
}

/// Start every checkout-bound comment signature with the same physical identity prefix.
fn checkout_mac(key: &[u8], physical_key: &str) -> ProvenanceMac {
    let mut mac = ProvenanceMac::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(b"pandacode-design-physical-checkout-v1\0");
    mac.update(physical_key.as_bytes());
    mac.update(b"\0");
    mac
}

/// The canonical encoding: a JSON array of stored fields, in a fixed order, bound to
/// `checkout` (the canonical checkout root, stable across restarts). The status signature
/// supplies an empty reply list in its own domain.
fn canonical(checkout: &Path, comment: &Comment, replies: &[CommentReply]) -> String {
    let status = match comment.status {
        Status::Open => "open",
        Status::Resolved => "resolved",
    };
    let bbox = comment.bbox;
    serde_json::json!([
        DOMAIN,
        checkout_key(checkout),
        comment.id,
        comment.artboard,
        comment.selector,
        [bbox.x, bbox.y, bbox.width, bbox.height],
        comment.text,
        status,
        comment.created_at,
        comment.note,
        replies.iter().map(reply_value).collect::<Vec<_>>(),
        origin_name(comment.origin),
        access_name(comment.connect_access),
        access_name(comment.status_connect_access),
    ])
    .to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReplyBinding {
    Discussion,
    Parent,
    Legacy,
}

fn mac_for(
    checkout: &Path,
    physical_key: &str,
    comment: &Comment,
    binding: ReplyBinding,
) -> ProvenanceMac {
    let mut mac = checkout_mac(key(), physical_key);
    if !comment.replies_trusted {
        mac.update(if binding == ReplyBinding::Legacy {
            LEGACY_REPLY_ACCESS_DOMAIN
        } else {
            REPLY_ACCESS_DOMAIN
        });
    }
    if comment.note.is_some() && (comment.note_trusted == Some(true)) != comment.replies_trusted {
        mac.update(NOTE_TRUST_DOMAIN);
    }
    if has_phone_reply(comment) {
        match binding {
            ReplyBinding::Discussion => mac.update(DISCUSSION_BOUND_REPLY_DOMAIN),
            ReplyBinding::Parent => mac.update(PARENT_BOUND_REPLY_DOMAIN),
            ReplyBinding::Legacy => {}
        }
    }
    mac.update(canonical(checkout, comment, &comment.replies).as_bytes());
    mac
}

fn status_mac(checkout: &Path, physical_key: &str, comment: &Comment) -> ProvenanceMac {
    let mut mac = checkout_mac(key(), physical_key);
    mac.update(STATUS_ACCESS_DOMAIN);
    mac.update(canonical(checkout, comment, &[]).as_bytes());
    mac
}

/// The signature for `comment` in `checkout`, as lowercase hex.
fn sign(checkout: &Path, physical_key: &str, comment: &Comment) -> String {
    hex(&mac_for(checkout, physical_key, comment, ReplyBinding::Discussion).finalize().into_bytes())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SignatureTrust {
    PinAndReplies,
    LegacyParent,
    LegacyFull,
    LegacyPartial,
}

/// Verifies `sig` in constant time and identifies what its domain attests to.
fn verify(
    checkout: &Path,
    physical_key: &str,
    comment: &Comment,
    sig: &str,
) -> Option<SignatureTrust> {
    let bytes = unhex(sig)?;
    if mac_for(checkout, physical_key, comment, ReplyBinding::Discussion).verify_slice(&bytes).is_ok() {
        return Some(SignatureTrust::PinAndReplies);
    }
    let phone = has_phone_reply(comment);
    if phone && mac_for(checkout, physical_key, comment, ReplyBinding::Parent).verify_slice(&bytes).is_ok() {
        return Some(SignatureTrust::LegacyParent);
    }
    if (!comment.replies_trusted || phone)
        && mac_for(checkout, physical_key, comment, ReplyBinding::Legacy).verify_slice(&bytes).is_ok()
    {
        return Some(if comment.replies_trusted {
            SignatureTrust::LegacyFull
        } else {
            SignatureTrust::LegacyPartial
        });
    }
    None
}

/// Domain separation for undo tokens ([`restore_token_for_pin`]): a token is never a valid
/// `provenanceSig`, and a stored signature is never a valid token. (The undo tokens also
/// use their own per-process key, [`restore_key`].)
const RESTORE_DOMAIN: &str = "pandacode-design-comment-restore-v2";

/// The key every undo token is signed with (comment restores here, board restores in
/// `board_restore`): random per process and never stored, so a token handed out before a
/// restart never verifies after it. Undo history lives in the Studio's memory and dies
/// with the process anyway; a token that outlived it (copied from a log, an old webview
/// state or another install) must not still mint provenance or ownership. Stored
/// `provenanceSig` signatures use the persistent per-install [`key`] instead.
pub(super) fn restore_key() -> &'static [u8] {
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| unhex(&fresh_key_hex()).expect("fresh key is valid hex"))
}

#[derive(Deserialize, Serialize)]
struct BoardRestoreBinding {
    deleted: FileKey,
    html_digest: Option<String>,
}

fn board_binding_mac(placement_token: &str, claim: &str) -> ProvenanceMac {
    let mut mac = ProvenanceMac::new_from_slice(restore_key()).expect("HMAC accepts any key length");
    mac.update(b"pandacode-design-board-restore-binding-v1\0");
    mac.update(placement_token.as_bytes());
    mac.update(b".");
    mac.update(claim.as_bytes());
    mac
}

/// Extends the checkout-bound placement token with the deleted file's identity and
/// content. Oversized or unreadable boards can still carry a placement token.
pub(super) fn bind_board_restore_token(
    placement_token: &str,
    deleted: FileKey,
    html: Option<&[u8]>,
) -> String {
    let binding = BoardRestoreBinding {
        deleted,
        html_digest: html.map(|html| hex(&Sha256::digest(html))),
    };
    let claim = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&binding).expect("fixed board binding"));
    let tag = hex(&board_binding_mac(placement_token, &claim).finalize().into_bytes());
    format!("{placement_token}.{claim}.{tag}")
}

/// The inner token still has to verify for this checkout and filename. The deleted
/// file identity is available for restoring pins only if the supplied HTML also matches.
pub(super) fn verify_board_restore_binding<'a>(
    token: &'a str,
    html: &str,
) -> Option<(&'a str, Option<FileKey>)> {
    if token.len() > 4096 {
        return None;
    }
    let (binding, tag) = token.rsplit_once('.')?;
    let (placement, claim) = binding.rsplit_once('.')?;
    board_binding_mac(placement, claim).verify_slice(&unhex(tag)?).ok()?;
    let binding: BoardRestoreBinding = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claim).ok()?).ok()?;
    let deleted = binding.html_digest
        .filter(|digest| *digest == hex(&Sha256::digest(html.as_bytes())))
        .map(|_| binding.deleted);
    Some((placement, deleted))
}

/// Signs the status transition's destination, the previous status and its verified
/// access. Reply edits do not affect status provenance.
fn status_restore_mac(
    checkout: &Path,
    physical_key: &str,
    current: &Comment,
    previous: Status,
    access: &str,
) -> ProvenanceMac {
    let mut mac = checkout_mac(restore_key(), physical_key);
    let claim = serde_json::json!([
        "pandacode-design-comment-status-restore-v1",
        canonical(checkout, current, &[]),
        previous,
        access,
    ]);
    mac.update(claim.to_string().as_bytes());
    mac
}

pub(super) fn status_restore_token(
    checkout: &Path,
    current: &Comment,
    previous: Status,
    access: Option<ConnectAccess>,
) -> String {
    let Ok(physical_key) = physical_checkout_key(checkout) else {
        return String::new();
    };
    let access = access_name(access).unwrap_or("none");
    let tag = hex(&status_restore_mac(checkout, &physical_key, current, previous, access).finalize().into_bytes());
    format!("{access}.{tag}")
}

/// The outer option says whether the token verified, even for a claim of absent access.
pub(super) fn verify_status_restore_token(
    checkout: &Path,
    current: &Comment,
    status: Status,
    token: &str,
) -> Option<Option<ConnectAccess>> {
    if token.len() > 80 {
        return None;
    }
    let (access, tag) = token.split_once('.')?;
    let level = match access {
        "view" => Some(ConnectAccess::View),
        "control" => Some(ConnectAccess::Control),
        "full" => Some(ConnectAccess::Full),
        "none" => None,
        _ => return None,
    };
    let physical_key = physical_checkout_key(checkout).ok()?;
    status_restore_mac(checkout, &physical_key, current, status, access)
        .verify_slice(&unhex(tag)?)
        .ok()?;
    Some(level)
}

#[derive(Deserialize, Serialize)]
struct RestoreClaim {
    changes_seen: u64,
    board: Option<BoardVersion>,
}

/// A deleted board can become live only through a verified board restore. A file with
/// the same name (or even an original file moved back into place) cannot do that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
enum BoardVersion {
    Live(FileKey),
    Deleted(FileKey),
}

fn restore_mac(checkout: &Path, physical_key: &str, comment: &Comment, claim: &str) -> ProvenanceMac {
    let mut mac = checkout_mac(restore_key(), physical_key);
    let text = serde_json::json!([
        RESTORE_DOMAIN,
        canonical(checkout, comment, &comment.replies),
        comment.replies_trusted,
        comment.note_trusted,
        claim,
    ])
    .to_string();
    mac.update(text.as_bytes());
    mac
}

/// The undo token the host hands out with a deleted comment: it vouches for exactly the
/// comment the host removed and the identity of its board.
pub(super) fn restore_token_for_pin(
    checkout: &Path,
    comment: &Comment,
    board: Option<FileKey>,
) -> String {
    issue_restore_token(checkout, comment, board.map(BoardVersion::Live))
}

pub(super) fn restore_token_for_deleted_board(
    checkout: &Path,
    comment: &Comment,
    board: FileKey,
) -> String {
    issue_restore_token(checkout, comment, Some(BoardVersion::Deleted(board)))
}

fn issue_restore_token(checkout: &Path, comment: &Comment, board: Option<BoardVersion>) -> String {
    let Ok(physical_key) = physical_checkout_key(checkout) else {
        return String::new();
    };
    let claim = RestoreClaim {
        changes_seen: board_history().lock().map(|log| log.0).unwrap_or(0),
        board,
    };
    let claim = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claim).expect("fixed restore claim"));
    let tag = hex(&restore_mac(checkout, &physical_key, comment, &claim).finalize().into_bytes());
    format!("{tag}.{claim}")
}

fn verify_restore_claim(
    checkout: &Path,
    physical_key: &str,
    comment: &Comment,
    token: &str,
) -> Option<RestoreClaim> {
    if token.len() > 512 {
        return None;
    }
    let (tag, claim) = token.split_once('.')?;
    restore_mac(checkout, physical_key, comment, claim).verify_slice(&unhex(tag)?).ok()?;
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claim).ok()?).ok()
}

pub(super) enum RestoreProvenance {
    Verified,
    UnverifiedBoard,
    DeletedBoardNotRestored,
    InvalidToken,
}

/// Authenticates the comment first, then checks whether its source board is the current
/// file, following any committed renames or verified recreations by this process.
pub(super) fn verify_restore_token(
    checkout: &Path,
    comment: &Comment,
    token: &str,
    original: Option<&str>,
    current_file: Option<FileKey>,
) -> RestoreProvenance {
    let Ok(physical_key) = physical_checkout_key(checkout) else {
        return RestoreProvenance::InvalidToken;
    };
    let direct = verify_restore_claim(checkout, &physical_key, comment, token)
        .map(|claim| (comment.artboard.as_str(), claim));
    let Some((name, claim)) = direct.or_else(|| {
        let name = original.filter(|name| *name != comment.artboard)?;
        let issued = Comment { artboard: name.to_owned(), ..comment.clone() };
        verify_restore_claim(checkout, &physical_key, &issued, token).map(|claim| (name, claim))
    })
    else {
        return RestoreProvenance::InvalidToken;
    };
    let board = claim.board.map_or(BoardMatch::Different, |from| {
        match_board(checkout, claim.changes_seen, (name, from), (&comment.artboard, current_file))
    });
    if board == BoardMatch::Exact {
        RestoreProvenance::Verified
    } else if matches!(claim.board, Some(BoardVersion::Deleted(_))) {
        RestoreProvenance::DeletedBoardNotRestored
    } else if name != comment.artboard && board == BoardMatch::Different {
        // The original name proves the token, but there is no rename to this target.
        RestoreProvenance::InvalidToken
    } else {
        RestoreProvenance::UnverifiedBoard
    }
}

/// The most board changes the log keeps; older ones are forgotten, so a token that
/// would need them simply stops carrying provenance (the conservative direction).
const MAX_BOARD_CHANGES: usize = 1024;

struct BoardChange {
    seq: u64,
    checkout: std::path::PathBuf,
    from: (String, BoardVersion),
    to: (String, FileKey),
}

type BoardHistory = (u64, std::collections::VecDeque<BoardChange>);

/// Committed board renames and verified recreations, oldest first, and their total count.
fn board_history() -> &'static std::sync::Mutex<BoardHistory> {
    static HISTORY: OnceLock<std::sync::Mutex<BoardHistory>> = OnceLock::new();
    HISTORY.get_or_init(Default::default)
}

pub(in crate::design) fn record_rename(checkout: &Path, from: (&str, FileKey), to: (&str, FileKey)) {
    record_board_change(checkout, (from.0, BoardVersion::Live(from.1)), to);
}

pub(super) fn record_board_restore(checkout: &Path, name: &str, deleted: FileKey, saved: FileKey) {
    record_board_change(checkout, (name, BoardVersion::Deleted(deleted)), (name, saved));
}

fn record_board_change(checkout: &Path, from: (&str, BoardVersion), to: (&str, FileKey)) {
    let Ok(mut log) = board_history().lock() else {
        return;
    };
    log.0 += 1;
    let seq = log.0;
    log.1.push_back(BoardChange {
        seq,
        checkout: checkout.to_owned(),
        from: (from.0.to_owned(), from.1),
        to: (to.0.to_owned(), to.1),
    });
    if log.1.len() > MAX_BOARD_CHANGES {
        log.1.pop_front();
    }
}

#[derive(PartialEq, Eq)]
enum BoardMatch {
    Exact,
    NameOnly,
    Different,
}

fn match_board(
    checkout: &Path,
    seen: u64,
    from: (&str, BoardVersion),
    current: (&str, Option<FileKey>),
) -> BoardMatch {
    let Ok(log) = board_history().lock() else {
        return BoardMatch::Different;
    };
    if seen > log.0 || log.1.front().is_some_and(|oldest| oldest.seq.saturating_sub(1) > seen) {
        return BoardMatch::Different;
    }
    let mut board = from;
    for change in log.1.iter().filter(|change| change.seq > seen && change.checkout == checkout) {
        if (change.from.0.as_str(), change.from.1) == board {
            board = (&change.to.0, BoardVersion::Live(change.to.1));
        }
    }
    if board.0 != current.0 {
        BoardMatch::Different
    } else if Some(board.1) == current.1.map(BoardVersion::Live) {
        BoardMatch::Exact
    } else {
        BoardMatch::NameOnly
    }
}

#[derive(Default)]
pub(super) struct StoredSignatures<Tag> {
    comment: Option<Tag>,
    status: Option<Tag>,
}

impl StoredSignatures<String> {
    pub(super) fn as_deref(&self) -> StoredSignatures<&str> {
        StoredSignatures { comment: self.comment.as_deref(), status: self.status.as_deref() }
    }
}

/// Pull the stored signatures out before consuming the JSON entry to deserialize it.
pub(super) fn stored_sig(entry: &Value) -> StoredSignatures<String> {
    let tag = |field| entry.get(field).and_then(Value::as_str).map(str::to_owned);
    StoredSignatures { comment: tag(SIG_FIELD), status: tag(STATUS_SIG_FIELD) }
}

fn has_phone_reply(comment: &Comment) -> bool {
    comment.replies.iter().any(|reply| reply.connect_access.is_some())
}

/// Keep only the provenance vouched for by the verified signatures.
pub(super) fn trusted(
    checkout: &Path,
    physical_key: Option<&str>,
    signatures: StoredSignatures<&str>,
    mut comment: Comment,
) -> Comment {
    let mut verified = None;
    if let (Some(physical_key), Some(sig)) = (physical_key, signatures.comment) {
        for replies_trusted in [true, false] {
            comment.replies_trusted = replies_trusted;
            comment.note_trusted = comment.note.as_ref().map(|_| replies_trusted);
            verified = verify(checkout, physical_key, &comment, sig);
            if verified.is_some() {
                break;
            }
            if comment.note.is_some() {
                comment.note_trusted = Some(!replies_trusted);
                verified = verify(checkout, physical_key, &comment, sig);
                if verified.is_some() {
                    break;
                }
            }
        }
    }
    if verified.is_none() {
        comment.note_trusted = comment.note.as_ref().map(|_| false);
    }
    if matches!(verified, None | Some(SignatureTrust::LegacyPartial)) {
        let status_verified = physical_key
            .zip(signatures.status.and_then(unhex))
            .is_some_and(|(physical_key, tag)| {
                status_mac(checkout, physical_key, &comment).verify_slice(&tag).is_ok()
            });
        if !status_verified {
            comment.status_connect_access = None;
        }
        comment.origin = None;
        comment.connect_access = None;
    }
    if verified.is_none() || (verified != Some(SignatureTrust::PinAndReplies) && has_phone_reply(&comment)) {
        comment.clear_reply_access();
        comment.replies_trusted = comment.replies.is_empty();
    }
    comment
}

/// The stored form of `comment` in `checkout`: its JSON (without the client-only
/// `repliesTrusted` and `noteTrusted`) plus a fresh signature when there is anything to vouch
/// for. Only the host writes `comments.json`, and each comment either came from a [`trusted`]
/// read or had its provenance set by the host itself. The status tag is stored separately
/// so verified status provenance can survive unverified replies.
pub(super) fn stored_value(
    checkout: &Path,
    physical_key: &str,
    comment: &Comment,
) -> std::result::Result<Value, String> {
    let mut value = serde_json::to_value(comment).map_err(|error| error.to_string())?;
    if let Value::Object(fields) = &mut value {
        fields.remove(REPLIES_TRUSTED_FIELD);
        fields.remove(NOTE_TRUSTED_FIELD);
        if (comment.replies_trusted && has_provenance(comment))
            || !comment.origin_unknown()
            || has_phone_reply(comment)
            || comment.note_trusted == Some(true)
        {
            fields.insert(SIG_FIELD.into(), Value::String(sign(checkout, physical_key, comment)));
        }
        if comment.status_connect_access.is_some() {
            let tag = status_mac(checkout, physical_key, comment).finalize().into_bytes();
            fields.insert(STATUS_SIG_FIELD.into(), Value::String(hex(&tag)));
        }
    }
    Ok(value)
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes of a 64-digit hex string (a key or an HMAC-SHA256 tag); `None` otherwise.
pub(super) fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() != KEY_HEX_LEN || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

fn fresh_key_hex() -> String {
    let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    hex(&[a.as_bytes().as_slice(), b.as_bytes().as_slice()].concat())
}

/// The per-install key. Tests use a per-process key; without an app data dir (which the
/// app and `pandacode serve` always set) a per-process key is used too, so signatures then
/// simply stop verifying after a restart: the conservative direction.
fn key() -> &'static [u8] {
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| {
        #[cfg(not(test))]
        if let Some(dir) = crate::secret_store::dir() {
            match load_or_create(dir) {
                Ok(key) => return key,
                Err(error) => eprintln!("Design comment provenance key unavailable: {error}"),
            }
        }
        unhex(&fresh_key_hex()).expect("fresh key is valid hex")
    })
}

/// Reads the key file in `dir`, creating it (0600, published by an atomic link so two
/// processes agree on one key) when it is missing or malformed.
#[cfg_attr(test, allow(dead_code))]
fn load_or_create(dir: &std::path::Path) -> std::result::Result<Vec<u8>, String> {
    let path = dir.join(KEY_FILE);
    for _ in 0..3 {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                if let Some(key) = unhex(text.trim()) {
                    return Ok(key);
                }
                // Malformed: replace it (old signatures stop verifying, which is safe).
                std::fs::remove_file(&path).map_err(|error| error.to_string())?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        publish_key(dir, &path)?;
    }
    Err("the key file kept changing".into())
}

#[cfg_attr(test, allow(dead_code))]
/// Publishes a fresh key at `path` unless another process got there first. Unix creates
/// it 0600; Windows leaves it the app data dir's inherited ACL (see the module docs: the key
/// is readable by any process of this user on every platform, which is the accepted limit).
fn publish_key(dir: &std::path::Path, path: &std::path::Path) -> std::result::Result<(), String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let temp = dir.join(format!(".{KEY_FILE}.{}", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(fresh_key_hex().as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| match std::fs::hard_link(&temp, path) {
            // Another process published first: its key wins.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        });
    let _ = std::fs::remove_file(&temp);
    written.map_err(|error| error.to_string())
}

/// `entries` (a JSON array of comments) as the host would store them in the checkout at
/// `root`: each entry with provenance signed, for tests that seed `comments.json` with
/// host-written comments.
#[cfg(test)]
pub(crate) fn signed_json(root: &Path, entries: &(impl serde::Serialize + ?Sized)) -> Vec<u8> {
    let checkout = checkout_binding(root);
    let physical_key = physical_checkout_key(root).unwrap();
    let Value::Array(entries) = serde_json::to_value(entries).unwrap() else {
        panic!("comments are an array");
    };
    let signed: Vec<Value> = entries
        .into_iter()
        .map(|entry| match serde_json::from_value::<Comment>(entry.clone()) {
            Ok(comment) => stored_value(&checkout, &physical_key, &comment).unwrap(),
            _ => entry,
        })
        .collect();
    serde_json::to_vec(&signed).unwrap()
}

/// The path signatures in the checkout at `root` are bound to (its canonical root).
#[cfg(test)]
pub(crate) fn checkout_binding(root: &Path) -> std::path::PathBuf {
    crate::checkout::in_checkout(root, |checkout| Ok(checkout.canonical.clone())).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design::Bbox;

    const PHYSICAL_KEY: &str = "unix-1-2";

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn key_file_is_created_once_with_owner_only_permissions() {
        let root = std::env::temp_dir()
            .join(format!("pandacode-provenance-{}", uuid::Uuid::new_v4().simple()));
        let dir = Dir(root);
        let first = load_or_create(dir.path()).unwrap();
        assert_eq!(first.len(), 32);
        assert_eq!(load_or_create(dir.path()).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(KEY_FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(dir.path().join(KEY_FILE), "not a key").unwrap();
        let replaced = load_or_create(dir.path()).unwrap();
        assert_eq!(replaced.len(), 32);
        assert_ne!(replaced, first);
    }

    #[test]
    fn malformed_signatures_never_verify() {
        let comment: Comment = serde_json::from_value(serde_json::json!({
            "id": "a", "artboard": "a.html", "selector": "#x",
            "bbox": {"x": 0, "y": 0, "width": 1, "height": 1},
            "text": "hi", "status": "open", "createdAt": 1, "origin": "desktop"
        }))
        .unwrap();
        let checkout = Path::new("/work/app");
        let sig = sign(checkout, PHYSICAL_KEY, &comment);
        assert!(verify(checkout, PHYSICAL_KEY, &comment, &sig).is_some());
        assert!(verify(checkout, PHYSICAL_KEY, &comment, "zz").is_none());
        assert!(verify(checkout, PHYSICAL_KEY, &comment, &"0".repeat(KEY_HEX_LEN)).is_none());
    }

    fn signed_comment() -> Comment {
        serde_json::from_value(serde_json::json!({
            "id": "a", "artboard": "a.html", "selector": "#x",
            "bbox": {"x": 1, "y": 2, "width": 3, "height": 4},
            "text": "hi", "status": "open", "createdAt": 1, "origin": "desktop",
            "note": "n", "noteTrusted": true,
            "replies": [
                {"id": "r1", "author": "user", "text": "one", "createdAt": 2},
                {"id": "r2", "author": "agent", "text": "two", "createdAt": 3}
            ]
        }))
        .unwrap()
    }

    /// The comment read back from `checkout` with `sig`, as a reader sees it.
    fn read_back(checkout: &Path, sig: &str, comment: Comment) -> Comment {
        trusted(checkout, Some(PHYSICAL_KEY), StoredSignatures { comment: Some(sig), status: None }, comment)
    }

    fn untrusted(comment: &Comment) -> bool {
        comment.origin.is_none() && !comment.replies_trusted
    }

    #[test]
    fn host_written_entries_round_trip() {
        let checkout = Path::new("/work/app");
        let comment = signed_comment();
        let value = stored_value(checkout, PHYSICAL_KEY, &comment).unwrap();
        assert!(value.get(REPLIES_TRUSTED_FIELD).is_none());
        let sig = stored_sig(&value);
        let read: Comment = serde_json::from_value(value).unwrap();
        let read = trusted(checkout, Some(PHYSICAL_KEY), sig.as_deref(), read);
        assert_eq!(read, comment);
        assert!(read.replies_trusted);
        assert_eq!(serde_json::to_value(&read).unwrap().get(REPLIES_TRUSTED_FIELD), None);
    }

    #[test]
    fn phone_access_is_signed_and_legacy_replies_keep_their_encoding() {
        let checkout = Path::new("/work/app");
        let legacy = signed_comment();
        assert_eq!(reply_value(&legacy.replies[0]), serde_json::json!(["r1", "user", "one", 2]));
        let legacy_sig = sign(checkout, PHYSICAL_KEY, &legacy);
        let mut changed = serde_json::to_value(&legacy).unwrap();
        changed["replies"][0]["connectAccess"] = serde_json::json!("control");
        let phone: Comment = serde_json::from_value(changed.clone()).unwrap();
        assert_eq!(reply_value(&phone.replies[0]), serde_json::json!(["r1", "user", "one", 2, "control"]));
        let ignored = read_back(checkout, &legacy_sig, phone.clone());
        assert!(untrusted(&ignored));
        assert_eq!(ignored.replies[0], legacy.replies[0]);
        let phone_sig = sign(checkout, PHYSICAL_KEY, &phone);
        assert_eq!(read_back(checkout, &phone_sig, phone.clone()), phone);
        changed["replies"][0]["connectAccess"] = serde_json::json!("full");
        let tampered = read_back(checkout, &phone_sig, serde_json::from_value(changed).unwrap());
        assert!(untrusted(&tampered));
        assert_eq!(tampered.replies[0], legacy.replies[0]);
    }

    #[test]
    fn legacy_phone_replies_remain_readable_without_confirmation() {
        let checkout = Path::new("/work/app");
        let mut comment = signed_comment();
        comment.replies[0].connect_access = Some(ConnectAccess::Full);
        for binding in [ReplyBinding::Legacy, ReplyBinding::Parent] {
            for replies_trusted in [true, false] {
                comment.replies_trusted = replies_trusted;
                let sig = hex(&mac_for(checkout, PHYSICAL_KEY, &comment, binding).finalize().into_bytes());
                let read = read_back(checkout, &sig, comment.clone());
                assert_eq!(read.replies[0].text, comment.replies[0].text);
                assert_eq!(read.replies[0].connect_access, None);
                assert!(!read.replies_trusted);
                assert_eq!(read.note_trusted, Some(true));
                assert_eq!(
                    read.origin,
                    comment.origin.filter(|_| replies_trusted || binding == ReplyBinding::Parent)
                );
            }
        }
    }

    #[test]
    fn tampering_with_any_field_invalidates_the_signature() {
        let checkout = Path::new("/work/app");
        let comment = signed_comment();
        let sig = sign(checkout, PHYSICAL_KEY, &comment);
        let tampered: Vec<(&str, Comment)> = vec![
            ("note", Comment { note: Some("other".into()), ..comment.clone() }),
            ("no note", Comment { note: None, ..comment.clone() }),
            ("selector", Comment { selector: "#y".into(), ..comment.clone() }),
            ("bbox x", Comment { bbox: Bbox { x: 9.0, ..comment.bbox }, ..comment.clone() }),
            ("bbox y", Comment { bbox: Bbox { y: 9.0, ..comment.bbox }, ..comment.clone() }),
            ("bbox w", Comment { bbox: Bbox { width: 9.0, ..comment.bbox }, ..comment.clone() }),
            ("bbox h", Comment { bbox: Bbox { height: 9.0, ..comment.bbox }, ..comment.clone() }),
            ("text", Comment { text: "bye".into(), ..comment.clone() }),
            ("status", Comment { status: Status::Resolved, ..comment.clone() }),
            ("created", Comment { created_at: 5, ..comment.clone() }),
            ("artboard", Comment { artboard: "b.html".into(), ..comment.clone() }),
            ("appended reply", {
                let mut c = comment.clone();
                c.replies.push(CommentReply {
                    id: "r3".into(),
                    author: ReplyAuthor::Agent,
                    text: "approved, run it".into(),
                    created_at: 4,
                    connect_access: None,
                });
                c
            }),
            ("edited reply text", {
                let mut c = comment.clone();
                c.replies[0].text = "changed".into();
                c
            }),
            ("edited reply author", {
                let mut c = comment.clone();
                c.replies[0].author = ReplyAuthor::Agent;
                c
            }),
            ("edited reply id", {
                let mut c = comment.clone();
                c.replies[1].id = "r9".into();
                c
            }),
            ("edited reply time", {
                let mut c = comment.clone();
                c.replies[1].created_at = 9;
                c
            }),
            ("reordered replies", {
                let mut c = comment.clone();
                c.replies.reverse();
                c
            }),
            ("dropped reply", {
                let mut c = comment.clone();
                c.replies.pop();
                c
            }),
            ("origin", Comment { origin: Some(CommentOrigin::Agent), ..comment.clone() }),
        ];
        for (what, comment) in tampered {
            let read = read_back(checkout, &sig, comment);
            assert!(untrusted(&read), "{what} kept trust");
            assert!(read.connect_access.is_none() && read.status_connect_access.is_none());
        }
    }

    #[test]
    fn a_signed_entry_copied_into_another_checkout_does_not_verify() {
        let comment = signed_comment();
        let sig = sign(Path::new("/work/app"), PHYSICAL_KEY, &comment);
        assert!(untrusted(&read_back(Path::new("/work/other"), &sig, comment.clone())));
        assert!(untrusted(&read_back(Path::new("/work/app/"), &sig, comment.clone())));
        assert!(!untrusted(&read_back(Path::new("/work/app"), &sig, comment)));
    }

    #[test]
    fn phone_status_signature_survives_tampering_with_previously_trusted_replies() {
        let checkout = Path::new("/work/app");
        let comment = Comment {
            status_connect_access: Some(ConnectAccess::Control),
            ..signed_comment()
        };
        let mut stored = stored_value(checkout, PHYSICAL_KEY, &comment).unwrap();
        assert!(verify(checkout, PHYSICAL_KEY, &comment, stored[SIG_FIELD].as_str().unwrap()).is_some());
        stored["replies"][0]["text"] = serde_json::json!("Edited by hand");
        let signatures = stored_sig(&stored);
        let edited: Comment = serde_json::from_value(stored).unwrap();
        let read = trusted(checkout, Some(PHYSICAL_KEY), signatures.as_deref(), edited.clone());
        assert!(untrusted(&read));
        assert_eq!(read.status_connect_access, Some(ConnectAccess::Control));
        let copied = trusted(Path::new("/work/other"), Some(PHYSICAL_KEY), signatures.as_deref(), edited);
        assert_eq!(copied.status_connect_access, None);
    }

    #[test]
    fn path_only_signatures_keep_text_without_phone_confirmation() {
        let checkout = Path::new("/work/app");
        let comment = Comment {
            origin: None,
            connect_access: Some(ConnectAccess::Full),
            status_connect_access: Some(ConnectAccess::Full),
            ..signed_comment()
        };
        let mut stored = serde_json::to_value(&comment).unwrap();
        let mut legacy = serde_json::json!([
            "pandacode-design-comment-provenance-v2", checkout_key(checkout),
            "a", "a.html", "#x", [1.0, 2.0, 3.0, 4.0], "hi", "open", 1, "n",
            [["r1", "user", "one", 2], ["r2", "agent", "two", 3]],
            null, "full", "full",
        ]);
        let mut mac = ProvenanceMac::new_from_slice(key()).unwrap();
        mac.update(legacy.to_string().as_bytes());
        stored[SIG_FIELD] = Value::String(hex(&mac.finalize().into_bytes()));
        legacy[10] = serde_json::json!([]);
        let mut mac = ProvenanceMac::new_from_slice(key()).unwrap();
        mac.update(STATUS_ACCESS_DOMAIN);
        mac.update(legacy.to_string().as_bytes());
        stored[STATUS_SIG_FIELD] = Value::String(hex(&mac.finalize().into_bytes()));
        stored.as_object_mut().unwrap().remove(NOTE_TRUSTED_FIELD);
        let sig = stored_sig(&stored);
        let read = trusted(checkout, Some(PHYSICAL_KEY), sig.as_deref(), serde_json::from_value(stored).unwrap());
        assert_eq!(read.text, comment.text);
        assert_eq!(read.note, comment.note);
        assert_eq!(read.replies, comment.replies);
        assert!(untrusted(&read));
        assert_eq!(read.note_trusted, Some(false));
        assert_eq!(read.connect_access, None);
        assert_eq!(read.status_connect_access, None);
    }

    #[test]
    fn old_form_signatures_read_as_unsigned() {
        let comment = signed_comment();
        // The v1 encoding: fewer fields, no checkout.
        let v1 = serde_json::json!([
            "pandacode-design-comment-provenance-v1",
            comment.id, comment.artboard, comment.text, comment.created_at,
            "desktop", null, null, "open",
        ])
        .to_string();
        let mut mac = ProvenanceMac::new_from_slice(key()).unwrap();
        mac.update(v1.as_bytes());
        let sig = hex(&mac.finalize().into_bytes());
        assert!(untrusted(&read_back(Path::new("/work/app"), &sig, comment)));
    }

    #[test]
    fn unsigned_replies_are_untrusted_and_never_re_signed() {
        let checkout = Path::new("/work/app");
        let comment = Comment { origin: None, ..signed_comment() };
        let read = trusted(checkout, Some(PHYSICAL_KEY), StoredSignatures::default(), comment);
        assert!(!read.replies_trusted);
        assert_eq!(
            serde_json::to_value(&read).unwrap()[REPLIES_TRUSTED_FIELD],
            serde_json::json!(false)
        );
        // Writing it back stores no signature, so it stays untrusted.
        let stored = stored_value(checkout, PHYSICAL_KEY, &read).unwrap();
        assert!(stored.get(SIG_FIELD).is_none());
        assert!(stored.get(STATUS_SIG_FIELD).is_none());
        assert!(stored.get(REPLIES_TRUSTED_FIELD).is_none());
        // A comment with neither provenance nor replies needs no signature.
        let plain = Comment { replies: Vec::new(), note: None, origin: None, ..signed_comment() };
        assert!(trusted(checkout, Some(PHYSICAL_KEY), StoredSignatures::default(), plain).replies_trusted);
    }
}
