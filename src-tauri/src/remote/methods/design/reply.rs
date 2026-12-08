//! `design.reply`: a phone (Control or Full) answers a comment thread. Same gates as
//! `design.resolve` (bot projects refused, the root rule below Full, the Full-access checkout
//! checks, the checkout pin, the comments revision and a dedicated per-device budget) and the same
//! reply shape, `{comment}`.
//!
//! The host signs the `user` reply's own effective access along with the comment entry.
use super::super::files::{device_has_full, target_param, Target};
use super::super::{text_param, Ctx, Reply, Run};
use super::authorize::{effective_access, with_budgeted_comment_checkout, CommentRequest};
use super::budgets::{with_reply_budget, Attempt, REPLY_BUDGET};
use super::writes::require_current_phone;
use super::{changed, comment_id_param};
use crate::design::{self as canvas, Comment, ConnectAccess};
use crate::storage::Store;
use crate::Result;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Instant;

/// Replies one comment may hold; `comments.json` refuses more.
pub(super) const MAX_REPLIES: usize = 100;
/// The refusal for a comment whose thread is full.
pub(super) const TOO_MANY_REPLIES: &str = "This comment has too many replies to add another.";

#[derive(Debug)]
pub(super) struct AddReply {
    target: Target,
    comment_id: String,
    text: String,
    expected_checkout: String,
    /// The `commentsModified` of the list the phone acted on: a reply never lands on
    /// comments that changed since (renumbered, deleted or edited meanwhile).
    expected_comments_modified: u64,
}

/// `comments` with a `user` reply holding `text` appended to comment `id` at its
/// checkout-wide `index`, written by a phone with `access` at `now` (see the module notes
/// for provenance); an error when there is no such comment or its thread is full. Free text
/// goes through the shared [`canvas::normalized_comment`], and the save validates it
/// (hidden characters, length).
pub(super) fn with_reply(
    comments: &[Comment],
    id: &str,
    text: &str,
    now: i64,
    access: ConnectAccess,
) -> Result<(Vec<Comment>, Comment, usize)> {
    let index = comments
        .iter()
        .position(|c| c.id == id)
        .ok_or("That comment is gone. Pull to refresh.")?;
    let mut changed = comments[index].clone();
    if changed.replies.len() >= MAX_REPLIES {
        return Err(TOO_MANY_REPLIES.into());
    }
    let reply = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "author": "user",
        "text": canvas::normalize_comment_text(text),
        "createdAt": now,
        "connectAccess": access,
    });
    changed
        .replies
        .push(serde_json::from_value(reply).map_err(|error| error.to_string())?);
    let changed = canvas::normalized_comment(changed);
    let mut next = comments.to_vec();
    next[index] = changed.clone();
    Ok((next, changed, index))
}

impl AddReply {
    #[cfg(test)]
    pub(super) fn save(self, store: &Mutex<Store>, full_access: bool, device_full: bool) -> Result<Comment> {
        self.save_attempt(store, full_access, device_full, &Attempt::default())
            .map(|(_, comment)| comment)
    }

    /// Saves the reply under the checkout lock, against the comments revision the phone saw,
    /// and returns the comment with its checkout-wide index for the bounded acknowledgment.
    pub(super) fn save_attempt(
        self,
        store: &Mutex<Store>,
        full_access: bool,
        device_full: bool,
        attempt: &Attempt,
    ) -> Result<(usize, Comment)> {
        let access = effective_access(full_access, device_full);
        let request = CommentRequest {
            target: &self.target,
            full_access,
            device_full,
            expected_checkout: Some(&self.expected_checkout),
        };
        with_budgeted_comment_checkout(store, request, attempt, |root| {
            canvas::update_comments_checked_unlocked(
                root,
                Some(&self.expected_checkout),
                Some(super::checkout_comments_revision(&self.expected_checkout, self.expected_comments_modified)),
                |current| {
                    let (next, comment, index) = with_reply(
                        current,
                        &self.comment_id,
                        &self.text,
                        crate::storage::now(),
                        access,
                    )?;
                    *current = next;
                    Ok((index, comment))
                },
            )
        })
    }
}

impl Run for AddReply {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let store = ctx.state().store.clone();
            let (full_access, device_full) = (ctx.full_access, device_has_full(&ctx));
            let target = self.target.clone();
            let device = ctx.from.to_owned();
            let (index, comment) = crate::blocking(move || {
                with_reply_budget(&REPLY_BUDGET, &device, Instant::now(), |attempt| {
                    self.save_attempt(&store, full_access, device_full, attempt)
                })
            })
            .await?;
            let ack = super::listing::write_ack(index, comment)?;
            changed(&ctx, &target).await;
            Ok(json!({"comment": ack}))
        })
    }
}

pub(super) fn parse_reply(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(parse_reply_params(params)?))
}

pub(super) fn parse_reply_params(params: &Value) -> Result<AddReply> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedComments {
        expected_checkout: String,
        expected_comments_modified: u64,
    }
    require_current_phone(params, &["expectedCheckout", "expectedCommentsModified"])?;
    let expected: ExpectedComments = serde::Deserialize::deserialize(params)
        .map_err(|error| format!("Invalid comments revision: {error}"))?;
    if expected.expected_checkout.trim().is_empty() {
        return Err("Expected a non-empty expectedCheckout.".into());
    }
    let text = text_param(params, "text")?;
    if text.len() > canvas::MAX_COMMENT_BYTES {
        return Err(canvas::comment_too_long());
    }
    Ok(AddReply {
        target: target_param(params)?,
        comment_id: comment_id_param(params)?,
        text,
        expected_checkout: expected.expected_checkout,
        expected_comments_modified: expected.expected_comments_modified,
    })
}
