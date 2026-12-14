//! Per-thread budget for `pandacode_design_screenshot`. The tool is read-only and needs no
//! approval, but every call is an offline Chrome render that holds one of the shared render
//! slots (phone previews use them too), so an agent looping on screenshots could starve
//! everyone else. Each session (the running task) gets a token bucket: [`BURST`] renders
//! back to back, then [`PER_MINUTE`] a minute. Every call spends a token, including one
//! whose render fails: a failing render still ran Chrome.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Screenshots one session may take back to back.
pub(super) const BURST: u32 = 8;
/// Screenshots one session may take per minute once its burst is spent.
pub(super) const PER_MINUTE: u32 = 4;
/// Sessions whose buckets are remembered; refilled buckets are dropped first.
const MAX_TRACKED_SESSIONS: usize = 256;

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// Token buckets keyed by session id.
#[derive(Default)]
pub(super) struct ScreenshotBudget {
    buckets: HashMap<String, Bucket>,
}

impl ScreenshotBudget {
    fn refill_interval() -> Duration {
        Duration::from_secs(60) / PER_MINUTE
    }

    fn refilled(bucket: Bucket, now: Instant) -> Bucket {
        let elapsed = now.saturating_duration_since(bucket.updated);
        let gained = elapsed.as_secs_f64() / Self::refill_interval().as_secs_f64();
        Bucket {
            tokens: (bucket.tokens + gained).min(f64::from(BURST)),
            updated: now.max(bucket.updated),
        }
    }

    /// Takes one token for `session` at `now`, or says how long until one is free.
    pub(super) fn take(&mut self, session: &str, now: Instant) -> Result<(), Duration> {
        let full = Bucket {
            tokens: f64::from(BURST),
            updated: now,
        };
        let bucket = self
            .buckets
            .get(session)
            .map_or(full, |bucket| Self::refilled(*bucket, now));
        if bucket.tokens < 1.0 {
            return Err(Self::refill_interval().mul_f64(1.0 - bucket.tokens));
        }
        if self.buckets.len() >= MAX_TRACKED_SESSIONS {
            self.buckets
                .retain(|_, kept| Self::refilled(*kept, now).tokens < f64::from(BURST));
        }
        self.buckets.insert(
            session.to_owned(),
            Bucket {
                tokens: bucket.tokens - 1.0,
                ..bucket
            },
        );
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn tracked(&self) -> usize {
        self.buckets.len()
    }
}

/// The process-wide screenshot budget of every agent thread.
static BUDGET: LazyLock<Mutex<ScreenshotBudget>> = LazyLock::new(Default::default);

/// The refusal for a session whose screenshot budget is spent, naming when to retry and
/// what to use meanwhile.
pub(super) fn screenshots_rate_limited(retry: Duration) -> String {
    let seconds = (retry.as_secs_f64() - 1e-6).ceil().max(1.0) as u64;
    format!(
        "Design screenshots are rate-limited for this thread ({BURST} back to back, then \
         {PER_MINUTE} a minute). Try again in {seconds} s; meanwhile check the board with \
         pandacode_design_inspect (audit or tree)."
    )
}

/// Spends one screenshot token for `session` now, or refuses with
/// [`screenshots_rate_limited`].
pub(super) fn take_screenshot_token(session: &str) -> Result<(), String> {
    BUDGET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take(session, Instant::now())
        .map_err(screenshots_rate_limited)
}

/// Refusal for `pandacode_design_screenshot` in a thread it is withheld from.
pub(super) const SCREENSHOTS_WITHHELD: &str = "Design screenshots are not available in this \
     thread (a bot below Full access); check the board with pandacode_design_inspect instead.";

/// Whether `pandacode_design_screenshot` may render now for `session_id` in a turn offered
/// `tools`: refused where it is withheld, and otherwise spends one token of the session's
/// screenshot budget, refusing with the wait when it is spent.
pub(super) fn screenshot_gate(
    tools: super::DesignTools,
    session_id: &str,
) -> Result<(), String> {
    if !tools.screenshots() {
        return Err(SCREENSHOTS_WITHHELD.into());
    }
    take_screenshot_token(session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_gets_its_burst_then_refills_per_minute() {
        let mut budget = ScreenshotBudget::default();
        let start = Instant::now();
        for _ in 0..BURST {
            assert!(budget.take("a", start).is_ok());
        }
        let retry = budget.take("a", start).unwrap_err();
        assert_eq!(retry, Duration::from_secs(60) / PER_MINUTE);
        // Other sessions keep their own budget.
        assert!(budget.take("b", start).is_ok());
        // One refill interval later, exactly one more render is allowed.
        let later = start + Duration::from_secs(60) / PER_MINUTE;
        assert!(budget.take("a", later).is_ok());
        assert!(budget.take("a", later).is_err());
    }

    #[test]
    fn the_refusal_names_the_wait_and_an_alternative() {
        let message = screenshots_rate_limited(Duration::from_millis(14_200));
        assert!(message.contains("Try again in 15 s"), "{message}");
        assert!(message.contains("pandacode_design_inspect"), "{message}");
        assert!(message.starts_with("Design screenshots are rate-limited"), "{message}");
    }

    #[test]
    fn refilled_buckets_are_forgotten_to_stay_bounded() {
        let mut budget = ScreenshotBudget::default();
        let start = Instant::now();
        for session in 0..MAX_TRACKED_SESSIONS {
            budget.take(&session.to_string(), start).unwrap();
        }
        let later = start + Duration::from_secs(600);
        budget.take("new", later).unwrap();
        assert_eq!(budget.tracked(), 1);
    }
}
