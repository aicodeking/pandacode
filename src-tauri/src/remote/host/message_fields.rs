use super::UNAVAILABLE_CONTENT;
use rusqlite::{types::ValueRef, Row};
use serde_json::{json, Value};

/// Shared by the ordinary message page and the worker's bounded history page.
pub(super) struct MessageFields {
    pub role: String,
    pub content: String,
    pub created_at: i64,
    pub turn_duration_ms: Option<i64>,
    pub unreadable: Vec<&'static str>,
}

impl MessageFields {
    pub fn read(row: &Row<'_>, at: usize, cut: bool) -> rusqlite::Result<Self> {
        let role = row.get_ref(at)?.as_str().ok();
        let raw = row.get_ref(at + 1)?;
        let content = role.and_then(|_| {
            let bytes = raw.as_bytes().ok()?;
            match std::str::from_utf8(bytes) {
                Ok(text) => Some(text),
                // A bounded assistant preview may end inside the next code point.
                Err(error) if cut && error.error_len().is_none() => std::str::from_utf8(&bytes[..error.valid_up_to()]).ok(),
                Err(_) => None,
            }
        });
        let created = row.get_ref(at + 2)?.as_i64().ok();
        let duration = row.get_ref(at + 3)?;
        let turn_duration_ms = duration.as_i64().ok().filter(|ms| *ms >= 0);
        let mut unreadable = Vec::new();
        for (missing, field) in [
            (role.is_none(), "role"),
            (role.is_some() && content.is_none(), "content"),
            (created.is_none(), "createdAt"),
            (duration != ValueRef::Null && turn_duration_ms.is_none(), "turnDurationMs"),
        ] {
            if missing {
                unreadable.push(field);
            }
        }
        let text = content.unwrap_or(UNAVAILABLE_CONTENT);
        Ok(Self {
            role: role.unwrap_or("unknown").to_owned(),
            content: if role == Some("error") { crate::storage::error_text(text).into_owned() } else { text.to_owned() },
            created_at: created.unwrap_or_default(),
            turn_duration_ms,
            unreadable,
        })
    }
}

pub(super) fn mark_unreadable(message: &mut Value, fields: &[&str]) {
    if !fields.is_empty() {
        message["unreadableFields"] = json!(fields);
    }
}
