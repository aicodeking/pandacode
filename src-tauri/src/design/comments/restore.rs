//! Undo of a comment delete: what a Delete returns ([`DeletedComment`]: the comment, where
//! it stood and the host's undo token) and how a Restore or an Add puts a comment back
//! without letting the webview mint provenance.
use crate::design::{artboard_name, provenance, Result};
use crate::design::fs::DesignDir;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use super::{normalized_comment, Comment, CommentOrigin, ConnectAccess, ReplyAuthor};
use super::mutate::COMMENT_EXISTS;

/// A comment a Delete removed, as the Delete result returns it: the comment's own fields
/// plus where it stood (`index`) and the host's undo token (`restoreToken`), which vouches
/// for exactly this comment and its provenance ([`provenance::restore_token_for_pin`]). A client
/// sends it back unchanged as a Restore's `comment`; without a valid token the restored
/// comment is the desktop's, so the webview can never mint phone (or agent) provenance.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeletedComment {
    #[serde(flatten)]
    pub comment: Comment,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore_token: Option<String>,
}

impl From<Comment> for DeletedComment {
    fn from(comment: Comment) -> Self {
        Self {
            comment,
            index: None,
            restore_token: None,
        }
    }
}

impl<'de> Deserialize<'de> for DeletedComment {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = Value::deserialize(deserializer)?;
        let object = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("comment must be an object"))?;
        let index = match object.remove("index") {
            None | Some(Value::Null) => None,
            Some(index) => Some(
                index
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or_else(|| D::Error::custom("index must be a non-negative integer"))?,
            ),
        };
        let restore_token = match object.remove("restoreToken") {
            None | Some(Value::Null) => None,
            Some(Value::String(token)) => Some(token),
            Some(_) => return Err(D::Error::custom("restoreToken must be a string")),
        };
        let comment = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(Self {
            comment,
            index,
            restore_token,
        })
    }
}

/// `comment` as the desktop's own: origin `desktop`, no phone access levels and every reply
/// written by the desktop's user, whatever the client sent. The webview can so never mint
/// phone or agent provenance, for the comment or for a reply. Replies the client already
/// marks unverified (`repliesTrusted: false`, echoed from a read) stay unverified instead.
pub(super) fn desktop_comment(mut comment: Comment) -> Comment {
    comment.clear_reply_access();
    if comment.replies_trusted {
        for reply in &mut comment.replies {
            reply.author = ReplyAuthor::User;
        }
    }
    Comment {
        origin: Some(CommentOrigin::Desktop),
        connect_access: None,
        status_connect_access: None,
        note_trusted: comment.note.as_ref().map(|_| false),
        ..comment
    }
}

pub(super) const RESTORED_BOARD_CHANGED: &str =
    "Artboard changed since it was restored. Its comments could not be restored.";

/// Restore the exact provenance only when the token authenticates the pin and its board.
/// Authentic phone pins retain an unconfirmed phone origin if the board cannot be verified.
pub(super) fn restored_comment(
    dir: &DesignDir,
    comment: Comment,
    token: Option<&str>,
    original: Option<&str>,
) -> Result<Comment> {
    use provenance::RestoreProvenance;
    let provenance = token.map_or(RestoreProvenance::InvalidToken, |token| {
        let file = dir.stat_entry(&comment.artboard).ok().flatten().and_then(|stat| stat.key);
        provenance::verify_restore_token(&dir.checkout_root, &comment, token, original, file)
    });
    match provenance {
        RestoreProvenance::Verified => Ok(comment),
        RestoreProvenance::DeletedBoardNotRestored => Err(RESTORED_BOARD_CHANGED.into()),
        RestoreProvenance::UnverifiedBoard if comment.connect_access.is_some() => {
            let access = comment.connect_access.map(|access| match access {
                ConnectAccess::Full => ConnectAccess::Control,
                other => other,
            });
            let mut comment = desktop_comment(comment);
            comment.origin = None;
            comment.connect_access = access;
            comment.replies_trusted = comment.replies.is_empty();
            Ok(comment)
        }
        _ => Ok(desktop_comment(comment)),
    }
}

/// Puts an added or restored comment into `current`: at `index` (clamped to the list) when
/// given, otherwise at the end. Its board must still exist. A comment whose id is already
/// present is refused for an add ([`COMMENT_EXISTS`]) and a no-op for a restore (an undo
/// retried).
pub(super) fn insert_restorable(
    dir: &DesignDir,
    current: &mut Vec<Comment>,
    comment: Comment,
    index: Option<usize>,
    restore: bool,
) -> Result<()> {
    let comment = normalized_comment(comment);
    let name = artboard_name(&comment.artboard)?;
    let missing = || format!("Artboard {name} no longer exists.");
    if !dir.names()?.contains(&name) {
        return Err(missing());
    }
    dir.stat_file(&name)?.ok_or_else(missing)?;
    if current.iter().any(|c| c.id == comment.id) {
        return if restore {
            Ok(())
        } else {
            Err(COMMENT_EXISTS.into())
        };
    }
    let at = index.map_or(current.len(), |index| index.min(current.len()));
    current.insert(at, comment);
    Ok(())
}
