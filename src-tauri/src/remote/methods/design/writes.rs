//! Phone comment writes: `design.comment` (a pin on the preview) and `design.resolve` (a
//! status change). Both run under [`with_budgeted_comment_checkout`] and spend a token of
//! their device's budget per attempt that reached the checkout lock (`super::budgets`).
use super::super::files::{device_has_full, target_param, Target};
use super::super::{text_param, Ctx, Reply, Run};
use super::authorize::{effective_access, with_budgeted_comment_checkout, CommentRequest};
use super::budgets::{
    with_pin_budget, with_resolve_budget, Attempt, PIN_BUDGET, RESOLVE_BUDGET,
};
use super::{artboard_param, changed, comment_id_param, coord_param, preview};
use crate::design::{self as canvas, Bbox, Comment, ConnectAccess, Status};
use crate::storage::Store;
use crate::Result;
use serde_json::{json, Value};
#[cfg(test)]
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

/// The box a phone pin marks around the tapped point, in CSS pixels.
pub(super) const PIN: f64 = 24.0;
/// The selector a phone pin names: the phone cannot see the artboard's elements.
pub(super) const PIN_SELECTOR: &str = "body";

/// A pin comment at (`x`, `y`) on `artboard`, written by a phone with `access`.
pub(super) fn pin_comment(
    artboard: String,
    x: f64,
    y: f64,
    text: String,
    now: i64,
    access: ConnectAccess,
) -> Comment {
    let half = PIN / 2.0;
    Comment {
        id: uuid::Uuid::new_v4().to_string(),
        artboard,
        selector: PIN_SELECTOR.into(),
        bbox: Bbox { x: (x - half).max(0.0), y: (y - half).max(0.0), width: PIN, height: PIN },
        text,
        status: Status::Open,
        created_at: now,
        note: None,
        note_trusted: None,
        replies: Vec::new(),
        origin: None,
        connect_access: Some(access),
        status_connect_access: None,
        replies_trusted: true,
    }
}

/// `comments` with `id` set to `status` by a phone with `access`, recorded as the comment's
/// `statusConnectAccess` (an agent sees a reopen below Full as unconfirmed), at its
/// checkout-wide `index`; an error when there is no such comment. The comment's free text
/// goes through the shared [`canvas::normalized_comment`] so it saves cleanly.
pub(super) fn with_status(
    comments: &[Comment],
    id: &str,
    status: Status,
    access: ConnectAccess,
) -> Result<(Vec<Comment>, Comment, usize)> {
    let index = comments
        .iter()
        .position(|c| c.id == id)
        .ok_or("That comment is gone. Pull to refresh.")?;
    let changed = canvas::normalized_comment(Comment {
        status,
        status_connect_access: Some(access),
        ..comments[index].clone()
    });
    let mut next = comments.to_vec();
    next[index] = changed.clone();
    Ok((next, changed, index))
}

// ---- design.comment ----

#[derive(Debug)]
pub(super) struct AddComment {
    target: Target,
    artboard: String,
    x: f64,
    y: f64,
    text: String,
    expected_checkout: String,
    expected_modified: Option<u64>,
    expected_render_revision: String,
}

impl AddComment {
    #[cfg(test)]
    pub(super) fn save(self, store: &Mutex<Store>, full_access: bool, device_full: bool) -> Result<Comment> {
        self.save_attempt(store, full_access, device_full, &Attempt::default())
    }

    /// Saves the pin, recording the effective access level ([`effective_access`]).
    fn save_attempt(
        self,
        store: &Mutex<Store>,
        full_access: bool,
        device_full: bool,
        attempt: &Attempt,
    ) -> Result<Comment> {
        let access = effective_access(full_access, device_full);
        let request = CommentRequest {
            target: &self.target,
            full_access,
            device_full,
            expected_checkout: Some(&self.expected_checkout),
        };
        with_budgeted_comment_checkout(
            store,
            request,
            attempt,
            |root| {
                let text = canvas::normalize_comment_text(&self.text);
                let check_render = |name: &str| {
                    let (width, height) = preview::verify_render_revision(
                        root,
                        name,
                        &self.expected_render_revision,
                    )?;
                    if !(0.0..=f64::from(width)).contains(&self.x)
                        || !(0.0..=f64::from(height)).contains(&self.y)
                    {
                        return Err("Comment coordinates are outside the rendered preview.".into());
                    }
                    if let Some(expected) = self.expected_modified {
                        canvas::verify_pin_revision_unlocked(root, name, expected)?;
                    }
                    Ok(())
                };
                canvas::add_comment_unlocked(root, &self.artboard, check_render, |name| {
                    Ok(pin_comment(
                        name,
                        self.x,
                        self.y,
                        text,
                        crate::storage::now(),
                        access,
                    ))
                })
            },
        )
    }
}

impl Run for AddComment {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let store = ctx.state().store.clone();
            let (full_access, device_full) = (ctx.full_access, device_has_full(&ctx));
            let target = self.target.clone();
            let device = ctx.from.to_owned();
            let comment = crate::blocking(move || {
                with_pin_budget(&PIN_BUDGET, &device, Instant::now(), |attempt| {
                    self.save_attempt(&store, full_access, device_full, attempt)
                })
            })
            .await?;
            changed(&ctx, &target).await;
            Ok(json!({"comment": comment}))
        })
    }
}

/// Saves a pin on `artboard` in `root`; the caller holds the checkout lock. The board
/// resolves to its stored spelling (`Home` pins `home.html`), as `design.read` opens it,
/// and must exist, as on the desktop: one stat in the pinned design folder, so a board past
/// the first 100 can be pinned and no board is read.
#[cfg(test)]
pub(super) fn add_pin(root: &Path, artboard: &str, x: f64, y: f64, text: String) -> Result<Comment> {
    let text = canvas::normalize_comment_text(&text);
    canvas::add_comment_unlocked(root, artboard, |_| Ok(()), |name| {
        Ok(pin_comment(
            name,
            x,
            y,
            text,
            crate::storage::now(),
            ConnectAccess::Full,
        ))
    })
}

pub(super) fn parse_comment(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(parse_add_comment(params)?))
}

/// What a phone on a release before checkout-pinned comments is told when it adds or
/// resolves a comment: it omits `expectedCheckout` (and `expectedRenderRevision` for pins,
/// `expectedCommentsModified` for status changes), so nothing is written and the user sees
/// what to do instead of a serde error.
pub(super) const OUTDATED_PHONE: &str = "Update PandaCode on your phone to add or resolve comments.";

/// Refuses a request from a phone that predates the given checkout-pinning fields.
pub(super) fn require_current_phone(params: &Value, fields: &[&str]) -> Result<()> {
    let absent = |field: &&str| params.get(*field).is_none_or(Value::is_null);
    if fields.iter().any(absent) {
        return Err(OUTDATED_PHONE.into());
    }
    Ok(())
}

pub(super) fn parse_add_comment(params: &Value) -> Result<AddComment> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ExpectedPreview {
        expected_checkout: String,
        expected_modified: Option<u64>,
        expected_render_revision: String,
    }
    require_current_phone(params, &["expectedCheckout", "expectedRenderRevision"])?;
    let expected: ExpectedPreview = serde::Deserialize::deserialize(params)
        .map_err(|error| format!("Invalid preview revision: {error}"))?;
    if expected.expected_checkout.trim().is_empty() {
        return Err("Expected a non-empty expectedCheckout.".into());
    }
    if expected.expected_render_revision.trim().is_empty() {
        return Err("Expected a non-empty expectedRenderRevision.".into());
    }
    let text = text_param(params, "text")?;
    if text.len() > canvas::MAX_COMMENT_BYTES {
        return Err(canvas::comment_too_long());
    }
    Ok(AddComment {
        target: target_param(params)?,
        artboard: artboard_param(params, "artboard")?,
        x: coord_param(params, "x")?,
        y: coord_param(params, "y")?,
        text,
        expected_checkout: expected.expected_checkout,
        expected_modified: expected.expected_modified,
        expected_render_revision: expected.expected_render_revision,
    })
}

// ---- design.resolve ----

#[derive(Debug)]
pub(super) struct Resolve {
    target: Target,
    comment_id: String,
    status: Status,
    expected_checkout: String,
    /// The `commentsModified` of the list the phone acted on: a status change never lands
    /// on comments that changed since (renumbered, reopened or resolved meanwhile).
    expected_comments_modified: u64,
}

impl Resolve {
    #[cfg(test)]
    pub(super) fn save(self, store: &Mutex<Store>, full_access: bool, device_full: bool) -> Result<Comment> {
        self.save_attempt(store, full_access, device_full, &Attempt::default())
            .map(|(_, comment)| comment)
    }

    /// Saves the status change, recording the effective access level ([`effective_access`]),
    /// and returns the comment with its checkout-wide index for the bounded acknowledgment.
    fn save_attempt(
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
        with_budgeted_comment_checkout(
            store,
            request,
            attempt,
            |root| {
                canvas::update_comments_checked_unlocked(
                    root,
                    Some(&self.expected_checkout),
                    Some(super::checkout_comments_revision(&self.expected_checkout, self.expected_comments_modified)),
                    |current| {
                        let (next, comment, index) =
                            with_status(current, &self.comment_id, self.status, access)?;
                        *current = next;
                        Ok((index, comment))
                    },
                )
            },
        )
    }
}

impl Run for Resolve {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let store = ctx.state().store.clone();
            let (full_access, device_full) = (ctx.full_access, device_has_full(&ctx));
            let target = self.target.clone();
            let device = ctx.from.to_owned();
            let (index, comment) = crate::blocking(move || {
                with_resolve_budget(&RESOLVE_BUDGET, &device, Instant::now(), |attempt| {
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

pub(super) fn parse_resolve(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(parse_resolve_params(params)?))
}

pub(super) fn parse_resolve_params(params: &Value) -> Result<Resolve> {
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
    let status = match params.get("status").filter(|v| !v.is_null()).map(Value::as_str) {
        None | Some(Some("resolved")) => Status::Resolved,
        Some(Some("open")) => Status::Open,
        Some(_) => return Err("Invalid status.".into()),
    };
    Ok(Resolve {
        target: target_param(params)?,
        comment_id: comment_id_param(params)?,
        status,
        expected_checkout: expected.expected_checkout,
        expected_comments_modified: expected.expected_comments_modified,
    })
}
