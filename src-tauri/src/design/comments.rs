//! Comment pins on artboard elements, stored in `comments.json`: the comment model and the
//! validation every entry point shares. Reading, revisions and mutations live in submodules.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use super::{
    artboard_name, checked_characters, has_disallowed_invisible, MAX_COMMENT_BYTES, MAX_SELECTOR,
    Result,
};

mod mutate;
mod read;
mod restore;
mod revision;
pub use restore::DeletedComment;
pub use read::{comments_snapshot, CommentsSnapshot};
#[cfg(test)]
pub use read::comments;
pub(crate) use mutate::{add_comment_unlocked, update_comments_checked_unlocked};
pub(crate) use read::comments_snapshot_unlocked;
#[cfg(test)]
pub(crate) use mutate::{save_comments, update_comments_unlocked, COMMENT_EXISTS};
pub(super) use mutate::{
    check_comments, mutate_comment_unlocked, resolve_unlocked, save_comments_checked,
};
pub(super) use read::{
    comments_snapshot_from, comments_snapshot_in, open_snapshot, COMMENTS_CORRUPT_REFUSAL,
    COMMENTS_SKIPPED_REFUSAL,
};
pub(super) use revision::{check_snapshot_revision, stored_revision};
#[cfg(test)]
pub(super) use mutate::{mutate_comment, resolve};
#[cfg(test)]
pub(super) use read::{COMMENTS_BACKUP, COMMENTS_OVERSIZED};
#[cfg(test)]
pub(super) use revision::{canvas_revision, comments_revision, snapshot_revision};

const MAX_SAFE_TIMESTAMP: i64 = (1i64 << 53) - 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Bbox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Open,
    Resolved,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CommentMutation {
    Add {
        comment: Comment,
        #[serde(default, rename = "expectedBoardModified")]
        expected_board_modified: Option<u64>,
        #[serde(default, rename = "expectedCanvasModified")]
        expected_canvas_modified: Option<u64>,
        #[serde(default, rename = "expectedSystemModified")]
        expected_system_modified: Option<u64>,
    },
    SetStatus {
        id: String,
        status: Status,
        #[serde(default, rename = "statusRestoreToken")]
        status_restore_token: Option<String>,
    },
    Delete {
        id: String,
    },
    /// Undo of a delete. `index` puts the comment back where it stood (comment numbers are
    /// 1 + index, so they stay stable across delete and undo); `restoreToken` is the
    /// host's [`DeletedComment::restore_token`]. Both may also arrive inside `comment`, as
    /// the Delete result carries them, and a value given here wins. `originalArtboard` is
    /// the board the comment was deleted from when the Studio has since renamed that board
    /// (the comment now names the new board): the token is checked for that board, and
    /// accepted only when this process renamed it to the comment's board after the delete.
    /// `expectedBoardModified` guards the recreated board when undoing a board delete.
    Restore {
        comment: DeletedComment,
        #[serde(default)]
        index: Option<usize>,
        #[serde(default, rename = "restoreToken")]
        restore_token: Option<String>,
        #[serde(default, rename = "originalArtboard")]
        original_artboard: Option<String>,
        #[serde(default, rename = "expectedBoardModified")]
        expected_board_modified: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    pub artboard: String,
    pub selector: String,
    pub bbox: Bbox,
    pub text: String,
    pub status: Status,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Whether the host signature vouches for the note. Omitted when there is no note
    /// and never stored in comments.json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_trusted: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<CommentReply>,
    /// Who wrote the comment on this computer: the Studio (`desktop`) or an agent
    /// (`agent`). Absent for phone pins (see `connect_access`), for comments from before it
    /// was recorded and for comments that arrived in the file some other way (Git, an
    /// editor). An unknown value reads as absent, and so does any origin or access level
    /// without this install's provenance signature (see `provenance`), so a hand-edited
    /// file cannot claim one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_origin"
    )]
    pub origin: Option<CommentOrigin>,
    /// The Connect access level of the phone that pinned this comment; absent for comments
    /// written on the computer (and in files from before it was recorded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_access: Option<ConnectAccess>,
    /// The Connect access level of the phone that last changed this comment's status
    /// (resolved or reopened it); absent when the computer (the Studio or an agent) set it
    /// last, and in files from before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_connect_access: Option<ConnectAccess>,
    /// Whether this install's provenance signature vouches for replies without phone access
    /// (see `provenance`). Sent to clients only as `repliesTrusted: false`, never stored.
    /// A Studio save or undo can preserve `false` without granting trust to file replies.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub replies_trusted: bool,
}

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// Where on this computer a comment was written ([`Comment::origin`]).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CommentOrigin {
    /// Design Studio on this computer.
    Desktop,
    /// An agent through the design tools.
    Agent,
}

/// Reads `origin` leniently: anything but a known value (another string, a number, an
/// object) is absent rather than an invalid comment.
fn known_origin<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<CommentOrigin>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

impl Comment {
    /// Neither an origin nor a phone access level: the comment came from the file alone
    /// (Git, an editor, an older PandaCode), so nobody here is known to have written it.
    pub fn origin_unknown(&self) -> bool {
        self.origin.is_none() && self.connect_access.is_none()
    }

    pub(super) fn clear_reply_access(&mut self) {
        for reply in &mut self.replies {
            reply.connect_access = None;
        }
    }
}

/// A Connect device's access level (see `remote::methods::Access`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConnectAccess {
    View,
    Control,
    Full,
}

impl Comment {
    /// A phone pin from a device below Full access: nobody with Full access confirmed it.
    pub fn unconfirmed_phone_pin(&self) -> bool {
        self.connect_access
            .is_some_and(|access| access != ConnectAccess::Full)
    }

    /// An open comment that a phone below Full access reopened: nobody with Full access
    /// confirmed that it still needs work, whoever wrote it.
    pub fn unconfirmed_phone_reopen(&self) -> bool {
        self.status == Status::Open
            && self
                .status_connect_access
                .is_some_and(|access| access != ConnectAccess::Full)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CommentReply {
    pub id: String,
    pub author: ReplyAuthor,
    pub text: String,
    pub created_at: i64,
    /// The phone's effective access when it replied, vouched for by the host signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_access: Option<ConnectAccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ReplyAuthor {
    User,
    Agent,
}

/// A comment id: what the desktop writes (`crypto.randomUUID()`) and the tools accept.
fn valid_comment_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !has_disallowed_invisible(id, false)
}

/// "No comment with id …", echoing the id only when it is a well-formed comment id.
pub(super) fn missing_comment(id: &str) -> String {
    if valid_comment_id(id) {
        format!("No comment with id {id}.")
    } else {
        "No comment with that id.".into()
    }
}

/// Free text a comment may carry: bounded, and free of [`has_disallowed_invisible`]
/// characters, so a hostile checkout's `comments.json` cannot hide instructions from the
/// person reviewing the pin.
fn valid_text(text: &str, required: bool) -> bool {
    (!required || !text.trim().is_empty())
        && text.len() <= MAX_COMMENT_BYTES
        && !has_disallowed_invisible(text, true)
}

pub(super) fn check(comment: &Comment) -> Result<()> {
    let finite = [
        comment.bbox.x,
        comment.bbox.y,
        comment.bbox.width,
        comment.bbox.height,
    ]
    .iter()
    .all(|n| n.is_finite());
    // The stored name exactly, as canvas placement keys require: no surrounding
    // whitespace (vertical tab, form feed, NEL, newlines) or missing `.html` to normalize.
    let ok = artboard_name(&comment.artboard).ok().as_deref() == Some(comment.artboard.as_str())
        && valid_comment_id(&comment.id)
        && !comment.selector.is_empty()
        && comment.selector.len() <= MAX_SELECTOR
        && !has_disallowed_invisible(&comment.selector, false)
        && valid_text(&comment.text, true)
        && (0..=MAX_SAFE_TIMESTAMP).contains(&comment.created_at)
        && comment.note.as_deref().is_none_or(|n| valid_text(n, false))
        && comment.replies.len() <= 100
        && comment.replies.iter().all(|r| {
            valid_comment_id(&r.id)
                && valid_text(&r.text, true)
                && (0..=MAX_SAFE_TIMESTAMP).contains(&r.created_at)
        })
        && finite;
    if ok {
        Ok(())
    } else if comment_has_hidden_characters(comment) {
        Err(COMMENT_HIDDEN.into())
    } else if comment_text_too_long(comment) {
        Err(comment_too_long())
    } else {
        Err("A comment entry is not valid.".into())
    }
}

/// Refusal for comment text, notes, selectors or replies holding hidden or control
/// characters ([`has_disallowed_invisible`]), so the person can fix the text.
pub(super) const COMMENT_HIDDEN: &str = "Comment text cannot contain hidden or control characters.";

/// Refusal for comment text, a note or a reply past [`MAX_COMMENT_BYTES`]. The limit counts
/// UTF-8 bytes, so the message says bytes and why fewer characters can fit.
pub(crate) fn comment_too_long() -> String {
    format!(
        "Comments are limited to {MAX_COMMENT_BYTES} bytes; emoji and many non-Latin letters count as several bytes each."
    )
}

fn comment_text_too_long(comment: &Comment) -> bool {
    let long = |text: &str| text.len() > MAX_COMMENT_BYTES;
    long(&comment.text)
        || comment.note.as_deref().is_some_and(long)
        || comment.replies.iter().any(|reply| long(&reply.text))
}

/// Whether any free text of `comment` (or its selector, which also refuses newlines)
/// holds a hidden or control character.
fn comment_has_hidden_characters(comment: &Comment) -> bool {
    has_disallowed_invisible(&comment.selector, false)
        || has_disallowed_invisible(&comment.text, true)
        || comment
            .note
            .as_deref()
            .is_some_and(|note| has_disallowed_invisible(note, true))
        || comment
            .replies
            .iter()
            .any(|reply| has_disallowed_invisible(&reply.text, true))
}

/// The emoji presentation selector. Keyboards append it to many ordinary emoji (`❤️`,
/// `⚠️`, `✔️`, `1️⃣`). The shared hidden-text rule ([`has_disallowed_invisible`]) allows it
/// right after a visible base character ([`contextually_allowed`]) and refuses a stray one.
pub(crate) const EMOJI_PRESENTATION: char = '\u{FE0F}';

/// The text presentation selector, kept or stripped by the same rule.
const TEXT_PRESENTATION: char = '\u{FE0E}';

/// `text` without its stray variation selectors: the one normaliser for comment free text,
/// applied before validation at every entry point (Studio saves and edits, Connect pins and
/// status changes, agent resolutions). A selector that follows a visible base character
/// (what keyboards produce for `❤️`) is kept, so comments store emoji exactly as typed; one
/// the hidden-text rule would refuse (at the start, after a space or a control) is removed,
/// so an ordinary emoji is never refused. Every other character is left alone, so hidden
/// characters still fail validation.
pub(crate) fn normalize_comment_text(text: &str) -> String {
    checked_characters(text, true)
        .filter(|&(c, hidden)| !(hidden && matches!(c, EMOJI_PRESENTATION | TEXT_PRESENTATION)))
        .map(|(c, _)| c)
        .collect()
}

/// `comment` with its free text (text, note and replies) normalised by
/// [`normalize_comment_text`]. Selectors and IDs are left alone, so they stay strict.
pub(crate) fn normalized_comment(comment: Comment) -> Comment {
    Comment {
        text: normalize_comment_text(&comment.text),
        note: comment.note.as_deref().map(normalize_comment_text),
        replies: comment
            .replies
            .into_iter()
            .map(|reply| CommentReply {
                text: normalize_comment_text(&reply.text),
                ..reply
            })
            .collect(),
        ..comment
    }
}

fn normalized_comments(list: &[Comment]) -> Vec<Comment> {
    list.iter().cloned().map(normalized_comment).collect()
}
