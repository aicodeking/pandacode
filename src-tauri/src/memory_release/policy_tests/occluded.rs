//! Unit tests for releases that found the window covered: main-only retries back off and exhaust
//! instead of shedding forever, and a GC-only all-views release owes one suspension once visible.

use super::*;
use Decision::*;

/// A stream in a hidden thread with the page reporting a visible document (`document.hidden` is
/// false) while the window itself is covered: the policy sees a normal background release, and
/// only the main thread finds the view occluded.
fn background_episode() -> (Policy, Instant, Signals) {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Foreground::Active, true));
    policy.step(start + secs(2), shown(true, Foreground::Idle, false));
    (policy, start, shown(true, Foreground::Idle, false))
}

#[test]
fn a_main_only_release_that_finds_the_window_covered_backs_off_like_any_other_failure() {
    let (mut policy, start, idle) = background_episode();
    let covered = Outcome::Skipped(Skip::Occluded);
    let mut now = start + secs(8);
    // Each attempt sheds, waits the shed grace and skips on the main thread, so the retries wait
    // 1, 2, 4, 8, 8 ticks like every other failed attempt.
    for (attempt, multiplier) in [1, 2, 4, 8, 8].into_iter().enumerate() {
        assert_eq!(policy.sample(now, idle), ReleaseBackground);
        assert_eq!(policy.finish(now, ReleaseBackground, covered), Pace::Tick);
        assert_eq!(policy.failed_attempts, attempt as u32 + 1);
        assert!(policy.armed && matches!(policy.background_release, BackgroundRelease::First));
        let next = now + TICK * multiplier;
        assert_eq!(policy.sample(next - Duration::from_millis(1), idle), RetryBackoff);
        assert_eq!(policy.sample(next, idle), ReleaseBackground);
        now = next;
    }
    // The sixth skip spends the budget: the watcher waits the stream out instead of shedding again.
    assert_eq!(policy.finish(now, ReleaseBackground, covered), Pace::UntilSettled);
    assert_eq!(policy.failed_attempts, MAX_ATTEMPTS);
    for step in 0..30 {
        let decision = policy.sample(now + TICK * step, idle);
        assert_eq!(decision, RetryExhausted);
        assert_eq!(pace(decision, true), Pace::UntilSettled);
    }
    // The stream ending is the state change that starts a new episode.
    let quiet = shown(false, Foreground::Idle, false);
    assert_eq!(policy.sample(now + secs(200), quiet), Settling);
    assert_eq!(policy.sample(now + secs(200) + QUIET, quiet), Release);
}

#[test]
fn uncovering_the_window_retries_at_once_instead_of_waiting_out_the_backoff() {
    let (mut policy, start, idle) = background_episode();
    let covered = Outcome::Skipped(Skip::Occluded);
    assert_eq!(policy.sample(start + secs(8), idle), ReleaseBackground);
    assert_eq!(policy.finish(start + secs(8), ReleaseBackground, covered), Pace::Tick);
    assert_eq!(policy.sample(start + secs(10), idle), ReleaseBackground);
    assert_eq!(policy.finish(start + secs(10), ReleaseBackground, covered), Pace::Tick);
    assert_eq!(policy.sample(start + secs(11), idle), RetryBackoff);
    // The page reports the document hidden, then visible again: the retry budget starts over, so
    // the release runs once the settle has passed, not after the four-tick backoff.
    assert_eq!(policy.sample(start + secs(12), Signals { occluded: true, ..idle }), Occluded);
    assert_eq!(policy.sample(start + secs(14), idle), Settling);
    assert_eq!(policy.failed_attempts, 0);
    assert!(policy.retry_at.is_none());
    assert_eq!(policy.sample(start + secs(20), idle), ReleaseBackground);
}

#[test]
fn a_gc_only_release_on_a_covered_view_owes_one_suspension_once_visible() {
    let none = HashSet::new();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.step(start, reported_signals(&mut reports, start, 0, Some(&none))), NotArmed);

    // New output, then the window is covered: the helper cannot re-arm the suspension, so the
    // all-views release runs only the pool GC.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(2)).unwrap();
    assert_eq!(policy.step(start + secs(2), reported_signals(&mut reports, start + secs(2), 1, Some(&none))), Settling);
    let gc_at = start + secs(7);
    assert_eq!(policy.sample(gc_at, reported_signals(&mut reports, gc_at, 1, Some(&none))), Release);
    assert_eq!(release_method(false, false, true, true, false), Ok(ReleaseMethod::Gc));
    let owed = Outcome::RanGcOccluded;
    assert!(owed.ran(), "the GC is a release of what the output added");
    assert_eq!(owed.to_string(), "ran(gc while occluded; suspension owed)");
    assert_eq!(combine(&[("main".into(), owed)]), owed);
    assert_eq!(policy.finish(gc_at, Release, owed), Pace::Tick);
    assert!(policy.suspend_owed);
    assert!(!policy.unreleased_output, "the GC released what the output added");
    assert_eq!(policy.sample(start + secs(9), reported_signals(&mut reports, start + secs(9), 1, Some(&none))), NotArmed);

    // Uncovered with no new output: the owed suspension gets exactly one release, through the
    // normal quiet, interval and input gates.
    let visible_at = start + secs(12);
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, visible_at).unwrap();
    fn same_output(reports: &mut Reported, now: Instant, none: &HashSet<String>) -> Signals {
        reported_signals(reports, now, 1, Some(none))
    }
    assert_eq!(policy.tick(visible_at, same_output(&mut reports, visible_at, &none)), Settling);
    assert_eq!(policy.tick(start + secs(17), same_output(&mut reports, start + secs(17), &none)), TooSoon);
    assert_eq!(policy.tick(start + secs(26), same_output(&mut reports, start + secs(26), &none)), TooSoon);
    let typing = Signals { typing_idle: Duration::from_millis(500), ..same_output(&mut reports, start + secs(27), &none) };
    assert_eq!(policy.tick(start + secs(27), typing), Typing);
    assert_eq!(policy.tick(start + secs(28), same_output(&mut reports, start + secs(28), &none)), Release);
    assert_eq!(policy.finish(start + secs(28), Release, Outcome::Ran { method: "suspend", rearmed: true }), Pace::Tick);
    assert!(!policy.suspend_owed, "paid");
    assert_eq!(policy.tick(start + secs(50), same_output(&mut reports, start + secs(50), &none)), NotArmed);
    // Covering and uncovering again owes nothing more.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(60)).unwrap();
    assert_eq!(policy.tick(start + secs(60), same_output(&mut reports, start + secs(60), &none)), NotArmed);
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start + secs(70)).unwrap();
    assert_eq!(policy.tick(start + secs(70), same_output(&mut reports, start + secs(70), &none)), NotArmed);
}

#[test]
fn a_still_covered_view_keeps_the_owed_suspension_for_the_next_uncover() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.tick(start, Signals { output_sequence: 1, ..plain(true, IDLE) });
    policy.tick(start + secs(2), Signals { output_sequence: 1, ..plain(false, IDLE) });
    policy.finish(start + secs(8), Release, Outcome::RanGcOccluded);
    assert!(policy.suspend_owed);
    let quiet = Signals { output_sequence: 1, ..plain(false, IDLE) };
    let hidden = Signals { occluded: true, ..quiet };
    // The page reports the document visible, but the window is still covered: the owed release
    // is skipped there and disarms, and the debt survives for the next uncover.
    policy.tick(start + secs(30), hidden);
    assert_eq!(policy.tick(start + secs(32), quiet), Settling);
    assert_eq!(policy.tick(start + secs(38), quiet), Release);
    assert_eq!(policy.finish(start + secs(38), Release, Outcome::Skipped(Skip::Occluded)), Pace::UntilWoken);
    assert!(policy.suspend_owed);
    policy.tick(start + secs(60), hidden);
    assert_eq!(policy.tick(start + secs(62), quiet), Settling);
    assert_eq!(policy.tick(start + secs(68), quiet), Release);
    policy.finish(start + secs(68), Release, Outcome::Ran { method: "suspend", rearmed: true });
    assert!(!policy.suspend_owed);
}

#[test]
fn only_a_gc_forced_by_occlusion_owes_a_suspension() {
    // A GC on a visible view (the helper timed out) or a suspension completes the release.
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.sample(start + secs(8), plain(false, IDLE)), Release);
    policy.finish(start + secs(8), Release, Outcome::Ran { method: "gc", rearmed: false });
    assert!(!policy.suspend_owed);
    assert_eq!(policy.at(start + secs(10), false, IDLE), NotArmed);
    // A main-only release that ran owes nothing either: it never falls back to the pool GC.
    let mut background = Policy::default();
    background.finish(start, ReleaseBackground, Outcome::Ran { method: "suspend", rearmed: true });
    assert!(!background.suspend_owed);
    assert!(!Outcome::Skipped(Skip::Occluded).ran());
}
