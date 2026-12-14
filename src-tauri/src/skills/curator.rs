//! Deterministic lifecycle decisions for library entries (issue #394's curator).
//!
//! Nothing here reads a clock or the filesystem: `next_state` takes `now` so the thresholds are
//! testable, and the worst transition is `archived`. No state ever means deleted.
use super::Meta;

/// A freshly imported agent entry is never demoted sooner than this.
pub const MIN_IDLE_HOURS: u64 = 24;
/// Idle time after which an agent entry becomes `stale`.
pub const STALE_AFTER_DAYS: u64 = 30;
/// Idle time after which an agent entry becomes `archived`.
pub const ARCHIVE_AFTER_DAYS: u64 = 90;

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// The state `meta` should be in at `now` (Unix milliseconds).
///
/// Only `agent` entries are eligible, `pinned` entries are exempt, and an entry that was never
/// used keeps its state so a fresh import is not demoted on the first pass.
pub fn next_state(meta: &Meta, now: u64) -> &'static str {
    if meta.pinned || meta.created_by != "agent" {
        return match meta.state.as_str() {
            "stale" => "stale",
            "archived" => "archived",
            _ => "active",
        };
    }
    let Some(last) = meta.last_used_at else { return "active" };
    let idle = now.saturating_sub(last);
    if idle < MIN_IDLE_HOURS * HOUR_MS {
        "active"
    } else if idle >= ARCHIVE_AFTER_DAYS * DAY_MS {
        "archived"
    } else if idle >= STALE_AFTER_DAYS * DAY_MS {
        "stale"
    } else {
        "active"
    }
}

/// The entries whose state actually changes at `now`, as `(id, new_state)`.
pub fn transition(metas: Vec<Meta>, now: u64) -> Vec<(String, String)> {
    metas
        .into_iter()
        .filter_map(|meta| {
            let state = next_state(&meta, now);
            (state != meta.state).then(|| (meta.id, state.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::{Activation, Kind, Source};

    const NOW: u64 = 1_000_000_000_000;

    fn meta(created_by: &str, age: u64, pinned: bool) -> Meta {
        Meta {
            id: "test".into(),
            name: "Test".into(),
            kind: Kind::Skill,
            description: String::new(),
            source: Source { kind: "folder".into(), location: String::new(), git_ref: None, commit: None },
            sha256: String::new(),
            imported_at: 0,
            acknowledged: None,
            activations: Vec::<Activation>::new(),
            created_by: created_by.into(),
            use_count: 0,
            last_used_at: Some(NOW - age),
            state: "active".into(),
            pinned,
        }
    }

    #[test]
    fn pinned_is_exempt() {
        assert_eq!(next_state(&meta("agent", 100 * DAY_MS, true), NOW), "active");
    }

    #[test]
    fn a_user_entry_is_never_demoted() {
        assert_eq!(next_state(&meta("user", 100 * DAY_MS, false), NOW), "active");
        assert_eq!(next_state(&meta("bundled", 100 * DAY_MS, false), NOW), "active");
    }

    #[test]
    fn a_fresh_agent_entry_stays_active() {
        assert_eq!(next_state(&meta("agent", HOUR_MS, false), NOW), "active");
        assert_eq!(next_state(&meta("agent", 0, false), NOW), "active");
    }

    #[test]
    fn an_unused_agent_entry_keeps_its_state() {
        let mut fresh = meta("agent", 100 * DAY_MS, false);
        fresh.last_used_at = None;
        assert_eq!(next_state(&fresh, NOW), "active");
    }

    #[test]
    fn an_agent_entry_crosses_each_threshold_exactly() {
        for (age, expected) in [
            (MIN_IDLE_HOURS * HOUR_MS - 1, "active"),
            (MIN_IDLE_HOURS * HOUR_MS, "active"),
            (STALE_AFTER_DAYS * DAY_MS - 1, "active"),
            (STALE_AFTER_DAYS * DAY_MS, "stale"),
            (STALE_AFTER_DAYS * DAY_MS + 1, "stale"),
            (ARCHIVE_AFTER_DAYS * DAY_MS - 1, "stale"),
            (ARCHIVE_AFTER_DAYS * DAY_MS, "archived"),
            (ARCHIVE_AFTER_DAYS * DAY_MS + 1, "archived"),
        ] {
            assert_eq!(next_state(&meta("agent", age, false), NOW), expected, "age {age}ms");
        }
    }

    #[test]
    fn transition_reports_only_what_changes() {
        assert!(transition(vec![meta("agent", HOUR_MS, false)], NOW).is_empty());
        let changed = transition(vec![meta("agent", ARCHIVE_AFTER_DAYS * DAY_MS, false)], NOW);
        assert_eq!(changed, vec![("test".to_string(), "archived".to_string())]);
    }
}
