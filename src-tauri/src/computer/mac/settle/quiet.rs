//! The settle wait's timing, on any clock: the quiet window, the early exit for a wait that
//! hears nothing, the burst fingerprint, and the polls of the focus and paste waits. Pure.
use std::time::Duration;

/// No notification for this long: the UI is still.
pub(super) const QUIET: Duration = Duration::from_millis(100);
/// No notification at all this long into a wait armed before a batch of synchronous
/// Accessibility actions in an app that is no web engine: the act changed nothing the app
/// reports, so the wait ends without the full `QUIET`.
pub(super) const EARLY: Duration = Duration::from_millis(20);
/// `EARLY` after synthetic input or in a web engine (Chromium, Electron, WebKit views), which
/// notify later: T3 Code measured up to 85 ms.
pub(super) const SILENT: Duration = Duration::from_millis(120);
/// The longest the wait may take, however busy the app is.
pub const CAP: Duration = Duration::from_millis(500);
/// Notifications still coming this long after the start: the fingerprint is compared every
/// `QUIET` from here, and the wait ends when it holds still.
pub(super) const BURST: Duration = Duration::from_millis(200);
/// One run of the run loop; the stop check runs between runs.
pub(super) const SLICE: Duration = Duration::from_millis(20);
/// A focus wait that has heard no notification of any kind this long ends (`await_focus`).
pub(super) const FOCUS_SILENT: Duration = Duration::from_millis(20);

/// What is left of a wait of `cap` at `elapsed`: none once `silent` passed without a
/// notification (`heard`).
pub(super) fn time_left(elapsed: Duration, cap: Duration, silent: Option<Duration>, heard: bool) -> Duration {
    match silent {
        Some(silent) if !heard && elapsed >= silent => Duration::ZERO,
        _ => cap.saturating_sub(elapsed),
    }
}

/// Until `ready()`, asked now and after each `wait` of at most `SLICE`, while time is
/// `left` and not `cancelled()`. True when it was ready.
pub(super) fn poll_until(ready: &dyn Fn() -> bool, left: &dyn Fn() -> Duration, cancelled: &dyn Fn() -> bool, mut wait: impl FnMut(Duration)) -> bool {
    loop {
        if ready() {
            return true;
        }
        let left = left();
        if left.is_zero() || cancelled() {
            return false;
        }
        wait(left.min(SLICE));
    }
}

/// How long an armed wait that hears nothing runs: `EARLY` after synchronous Accessibility
/// actions in an app that is no web engine, else `SILENT` (late notifiers).
pub(super) fn early_for(sync_ax: bool) -> Duration {
    if sync_ax {
        EARLY
    } else {
        SILENT
    }
}

/// What `quiet_with` reads: `now` and `last` (the latest notification, or when the observer
/// was registered or last reset) as offsets from the start, and whether any notification
/// came since the start (`heard`).
pub(super) struct Clock<'a> {
    pub(super) now: &'a dyn Fn() -> Duration,
    pub(super) last: &'a dyn Fn() -> Duration,
    pub(super) heard: &'a dyn Fn() -> bool,
}

/// The wait itself, on any clock; `run` runs the loop for up to the given time (delivering
/// notifications). The loop runs once first, so notifications queued while registering count
/// before anything is decided. With `early`, a wait that heard nothing ends exactly then
/// (not at `QUIET` before it).
/// From `BURST` on, `unchanged` is asked every `QUIET` (its first answer only takes the
/// baseline unless it was seeded with the fingerprint from before the batch:
/// `act::still_since`, which can end the wait at `BURST`).
pub(super) fn quiet_with(clock: &Clock, mut run: impl FnMut(Duration), early: Option<Duration>, cancelled: &dyn Fn() -> bool, unchanged: &mut dyn FnMut() -> bool) {
    run(Duration::ZERO);
    let mut check = BURST;
    loop {
        let at = (clock.now)();
        if cancelled() || at >= CAP {
            return;
        }
        let silent = early.filter(|_| !(clock.heard)());
        if silent.is_some_and(|early| at >= early) {
            return;
        }
        let still = at.saturating_sub((clock.last)());
        if silent.is_none() && still >= QUIET {
            return;
        }
        if at >= check {
            if unchanged() {
                return;
            }
            check = at + QUIET;
        }
        // A silent wait runs to `early`, not to the quiet window.
        let (to_quiet, to_early) = match silent {
            Some(early) => (SLICE, early.saturating_sub(at)),
            None => (QUIET - still, SLICE),
        };
        run(to_quiet.min(CAP - at).min(SLICE).min(to_early).min(check.saturating_sub(at).max(Duration::from_millis(1))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    /// Runs `quiet_with` on a fake clock; notifications arrive at the given offsets (ms).
    fn run(events: &[u64], stop_at: Option<u64>) -> Duration {
        run_from(0, events, stop_at)
    }

    /// `run`, with the observer registered at `registered` ms (the clock starts there): a
    /// notification from before then is queued and delivered by the first run of the loop.
    fn run_from(registered: u64, events: &[u64], stop_at: Option<u64>) -> Duration {
        run_with(registered, events, stop_at, &mut || false)
    }

    fn run_with(registered: u64, events: &[u64], stop_at: Option<u64>, unchanged: &mut dyn FnMut() -> bool) -> Duration {
        run_early(registered, events, stop_at, None, unchanged)
    }

    fn run_early(registered: u64, events: &[u64], stop_at: Option<u64>, early: Option<Duration>, unchanged: &mut dyn FnMut() -> bool) -> Duration {
        let clock = Cell::new(Duration::from_millis(registered));
        let last = Cell::new(clock.get());
        let delivered = Cell::new(Duration::ZERO);
        let cancelled = || stop_at.is_some_and(|stop| clock.get() >= Duration::from_millis(stop));
        quiet_with(
            &Clock { now: &|| clock.get(), last: &|| last.get(), heard: &|| delivered.get() > Duration::ZERO },
            |slice| {
                let to = clock.get() + slice;
                if let Some(at) = events.iter().map(|ms| Duration::from_millis(*ms)).filter(|at| *at > delivered.get() && *at <= to).max() {
                    last.set(at);
                    delivered.set(at);
                }
                clock.set(to);
            },
            early,
            &cancelled,
            unchanged,
        );
        clock.get()
    }

    #[test]
    fn a_slow_registration_still_drains_queued_notifications() {
        let end = run_from(150, &[140], None);
        assert!(end >= Duration::from_millis(235) && end <= Duration::from_millis(250), "waits out the queued notification's quiet window: {end:?}");
        assert_eq!(run_from(150, &[], None), Duration::from_millis(250), "the window starts at registration");
    }

    #[test]
    fn a_paste_hold_ends_at_the_first_poll_that_sees_a_change() {
        let (clock, polls) = (Cell::new(Duration::ZERO), Cell::new(0));
        let changed = || {
            polls.set(polls.get() + 1);
            clock.get() >= Duration::from_millis(30)
        };
        let left = || Duration::from_millis(300).saturating_sub(clock.get());
        assert!(poll_until(&changed, &left, &|| false, |slice| clock.set(clock.get() + slice)));
        assert_eq!((clock.get(), polls.get()), (Duration::from_millis(40), 3), "polled every 20 ms, not held 300 ms");
        clock.set(Duration::ZERO);
        assert!(!poll_until(&|| false, &left, &|| false, |slice| clock.set(clock.get() + slice)));
        assert_eq!(clock.get(), Duration::from_millis(300), "no change: the whole hold");
    }

    #[test]
    fn a_still_ui_settles_after_the_quiet_window() {
        assert_eq!(run(&[], None), QUIET);
    }

    #[test]
    fn an_armed_wait_after_sync_ax_actions_that_hears_nothing_ends_early() {
        let early = Some(early_for(true));
        let mut never_asked = || panic!("no fingerprint");
        assert_eq!(run_early(0, &[], None, early, &mut never_asked), EARLY, "nothing in the first 20 ms");
        assert_eq!(run_early(0, &[15], None, early, &mut || false), Duration::from_millis(115), "a notice in time: the usual quiet window");
        assert_eq!(run_early(0, &[30, 100], None, early, &mut || false), EARLY, "one after 20 ms is too late to count");
        let busy: Vec<u64> = (1..100).map(|i| i * 10).collect();
        assert_eq!(run_early(0, &busy, None, Some(EARLY), &mut || false), CAP, "the cap still holds");
    }

    #[test]
    fn a_late_notification_after_synthetic_input_is_not_missed() {
        // A synthetic click in Chrome: its notification comes 60 ms later.
        let early = Some(early_for(false));
        let mut never_asked = || panic!("no fingerprint");
        assert_eq!(run_early(0, &[60], None, early, &mut never_asked), Duration::from_millis(160), "heard at 60 ms, then the quiet window");
        assert_eq!(run_early(0, &[], None, early, &mut || false), SILENT, "silence waits 120 ms, past QUIET, before deciding nothing happened");
        assert_eq!(run_early(0, &[60], None, Some(EARLY), &mut || false), EARLY, "the sync early exit would have missed it");
    }

    #[test]
    fn a_focus_wait_that_hears_nothing_ends_after_twenty_ms() {
        let clock = Cell::new(Duration::ZERO);
        let heard = Cell::new(false);
        let cap = Duration::from_millis(100);
        let left = || time_left(clock.get(), cap, Some(FOCUS_SILENT), heard.get());
        assert!(!poll_until(&|| false, &left, &|| false, |slice| clock.set(clock.get() + slice)));
        assert_eq!(clock.get(), FOCUS_SILENT, "nothing came: 20 ms, not 100");
        clock.set(Duration::ZERO);
        heard.set(true);
        assert!(!poll_until(&|| false, &left, &|| false, |slice| clock.set(clock.get() + slice)));
        assert_eq!(clock.get(), cap, "something came but no focus change yet: the whole cap");
        clock.set(Duration::ZERO);
        let quiet = || time_left(clock.get(), Duration::from_millis(30), None, false);
        assert!(!poll_until(&|| false, &quiet, &|| false, |slice| clock.set(clock.get() + slice)));
        assert_eq!(clock.get(), Duration::from_millis(30), "the quiet period after a focus change is kept");
    }

    #[test]
    fn notifications_push_the_end_back() {
        assert_eq!(run(&[30, 100], None), Duration::from_millis(200), "100 ms after the last one");
    }

    #[test]
    fn a_gap_longer_than_the_window_settles_before_the_next_one() {
        assert_eq!(run(&[30, 150], None), Duration::from_millis(130));
    }

    #[test]
    fn a_ui_that_never_stops_is_capped() {
        let busy: Vec<u64> = (1..100).map(|i| i * 10).collect();
        assert_eq!(run(&busy, None), CAP);
    }

    #[test]
    fn a_stop_ends_the_wait() {
        let busy: Vec<u64> = (1..100).map(|i| i * 10).collect();
        assert_eq!(run(&busy, Some(40)), Duration::from_millis(40));
    }

    #[test]
    fn a_seeded_fingerprint_lets_a_busy_app_settle_at_the_first_check() {
        let busy: Vec<u64> = (1..100).map(|i| i * 10).collect();
        assert_eq!(run_with(0, &busy, None, &mut || true), BURST, "the same print as before the batch: no second check a QUIET later");
    }

    #[test]
    fn a_busy_app_with_a_still_fingerprint_ends_early() {
        let busy: Vec<u64> = (1..100).map(|i| i * 10).collect();
        let asked = Cell::new(0);
        let mut still = || {
            asked.set(asked.get() + 1);
            asked.get() > 1
        };
        assert_eq!(run_with(0, &busy, None, &mut still), BURST + QUIET, "the baseline at BURST, the same print a QUIET later");
        assert_eq!(asked.get(), 2);
        let mut changing = || false;
        assert_eq!(run_with(0, &busy, None, &mut changing), CAP, "a changing fingerprint waits to the cap");
        let mut never_asked = || panic!("a quick settle takes no fingerprint");
        assert_eq!(run_with(0, &[], None, &mut never_asked), QUIET);
    }
}
