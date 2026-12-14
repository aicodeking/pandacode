//! Bounded comment pages and independently paged reply threads for Connect.
use super::{comment_id_param, Comment, Status, COMMENTS_CHANGED, MAX_LISTED};
use crate::Result;
use serde_json::{json, Value};

/// Leave space for checkout/revision/warning metadata and the RPC envelope.
const LIST_BUDGET: usize = super::super::PAGE_BUDGET - 1024;
/// A long discussion must leave room for other pins on the first page.
const COMMENT_BUDGET: usize = 48 * 1024;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Listing {
    after_index: Option<usize>,
    limit: Option<usize>,
    comment_id: Option<String>,
    before_reply: Option<usize>,
    expected_comments_modified: Option<u64>,
}

impl Listing {
    pub(super) fn parse(params: &Value) -> Result<Self> {
        let mut page: Self = serde_json::from_value(params.clone())
            .map_err(|error| format!("Invalid comments page: {error}"))?;
        if page.limit.is_some_and(|limit| !(1..=MAX_LISTED).contains(&limit))
            || page.before_reply.is_some_and(|index| index > 100)
        {
            return Err("Invalid comments page cursor or limit.".into());
        }
        if page.comment_id.is_some() {
            page.comment_id = Some(comment_id_param(params)?);
            if page.after_index.is_some() || page.limit.is_some() {
                return Err("Use commentId separately from afterIndex and limit.".into());
            }
        } else if page.before_reply.is_some() {
            return Err("beforeReply requires commentId.".into());
        }
        Ok(page)
    }

    pub(super) fn check_revision(&self, current: u64) -> Result<()> {
        let continuation = self.after_index.is_some() || self.before_reply.is_some();
        match self.expected_comments_modified {
            Some(expected) if expected == current => Ok(()),
            None if !continuation => Ok(()),
            _ => Err(COMMENTS_CHANGED.into()),
        }
    }
}

/// Keep the newest replies before `before`, in stored order, without cutting any text.
fn comment_page(index: usize, comment: Comment, before: Option<usize>) -> Result<Value> {
    let total = comment.replies.len();
    let end = before.unwrap_or(total);
    if end > total {
        return Err("That reply cursor is no longer available. Refresh comments.".into());
    }
    let mut value = serde_json::to_value(comment).expect("design comments serialize to JSON");
    value["index"] = json!(index);
    let mut replies = match value.as_object_mut().unwrap().remove("replies") {
        Some(Value::Array(replies)) => replies,
        _ => Vec::new(),
    };
    replies.truncate(end);
    value["replyCount"] = json!(total);
    // Reserve the largest cursor metadata before selecting the reply slice.
    value["replyOffset"] = json!(100);
    value["nextBeforeReply"] = json!(100);
    value["repliesTruncated"] = json!(false);
    let mut bytes = value.to_string().len() + r#","replies":[]"#.len();
    let mut start = end;
    for reply in replies.iter().rev() {
        let size = reply.to_string().len() + usize::from(start < end);
        if bytes + size > COMMENT_BUDGET {
            break;
        }
        bytes += size;
        start -= 1;
    }
    // Validated comment bodies and individual replies are each far below this budget.
    debug_assert!(end == 0 || start < end);
    value["replies"] = json!(&replies[start..end]);
    value["replyOffset"] = json!(start);
    value["nextBeforeReply"] = if start > 0 { json!(start) } else { Value::Null };
    value["repliesTruncated"] = json!(start > 0 || end < total);
    Ok(value)
}

/// The acknowledgment for a phone comment write (`design.reply`, `design.resolve`): the
/// saved comment with its newest replies in the same 48 KiB slice, and the same
/// `replyCount`/`replyOffset`/`repliesTruncated`/`nextBeforeReply` cursors, as a listing
/// page, so a long discussion never pushes the sealed reply past the frame limit after the
/// write itself committed.
pub(super) fn write_ack(index: usize, comment: Comment) -> Result<Value> {
    comment_page(index, comment, None)
}

/// Open first then newest, with a checkout-wide file index as the continuation anchor.
/// The cursor is an anchor in this ordering, never a numeric lower bound on file indices.
pub(super) fn listed(
    comments: impl IntoIterator<Item = (usize, Comment)>,
    artboard: Option<&str>,
    page: &Listing,
) -> Result<Value> {
    let mut candidates: Vec<_> = comments.into_iter()
        .filter(|(_, comment)| artboard.is_none_or(|name| comment.artboard == name))
        .collect();
    candidates.sort_by(|(_, a), (_, b)| {
        (a.status == Status::Resolved).cmp(&(b.status == Status::Resolved))
            .then(b.created_at.cmp(&a.created_at))
    });
    if let Some(id) = &page.comment_id {
        let (index, comment) = candidates.into_iter().find(|(_, comment)| &comment.id == id)
            .ok_or("That comment is gone. Pull to refresh.")?;
        let value = comment_page(index, comment, page.before_reply)?;
        return Ok(json!({"truncated": value["repliesTruncated"], "comments": [value],
            "hasMore": false, "nextAfterIndex": null}));
    }
    let skip = match page.after_index {
        Some(after) => candidates.iter().position(|(index, _)| *index == after)
            .ok_or("That comment cursor is no longer available. Refresh comments.")? + 1,
        None => 0,
    };
    let remaining = candidates.len() - skip;
    let mut admitted = Vec::new();
    let mut bytes = 128; // Page metadata, including both continuation fields.
    for (index, comment) in candidates.into_iter().skip(skip).take(page.limit.unwrap_or(MAX_LISTED)) {
        let value = comment_page(index, comment, None)?;
        let next_bytes = bytes + usize::from(!admitted.is_empty()) + value.to_string().len();
        if next_bytes > LIST_BUDGET {
            break;
        }
        bytes = next_bytes;
        admitted.push(value);
    }
    let has_more = admitted.len() < remaining;
    let next = if has_more { admitted.last().map(|value| &value["index"]) } else { None };
    Ok(json!({
        "truncated": has_more || admitted.iter().any(|value| value["repliesTruncated"] == true),
        "hasMore": has_more, "nextAfterIndex": next, "comments": admitted,
    }))
}
