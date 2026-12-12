//! Unit tests for releases that found the window covered: main-only retries back off and exhaust
//! instead of shedding forever, and uncovering the window owes no release of its own.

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
    // Each attempt sheds, waits the shed grace and finds the covered view already released on the
    // main thread, so the retries wait 1, 2, 4, 8, 8 ticks like every other failed attempt.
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
fn a_release_on_a_covered_window_completes_and_uncovering_owes_nothing() {
    let none = HashSet::new();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.step(start, reported_signals(&mut reports, start, 0, Some(&none))), NotArmed);

    // New output, then the window is covered: the all-views release runs there and completes.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(2)).unwrap();
    assert_eq!(policy.step(start + secs(2), reported_signals(&mut reports, start + secs(2), 1, Some(&none))), Settling);
    let released_at = start + secs(7);
    assert_eq!(policy.sample(released_at, reported_signals(&mut reports, released_at, 1, Some(&none))), Release);
    assert_eq!(view_can_release(true, 1, 0), Ok(()), "a covered view releases what new output added");
    let ran = Outcome::Ran(release_method(false, true, false).unwrap());
    assert_eq!(ran, Outcome::Ran(ReleaseMethod::PoolGc));
    assert_eq!(policy.finish(released_at, Release, ran), Pace::Tick);
    assert!(!policy.unreleased_output && !policy.armed);
    assert_eq!(policy.sample(start + secs(9), reported_signals(&mut reports, start + secs(9), 1, Some(&none))), NotArmed);

    // Uncovered with no new output: nothing arms, so the watcher sleeps, through any cooldown.
    for (step, at) in [12, 30, 60].into_iter().enumerate() {
        let now = start + secs(at);
        let hidden = step == 1;
        let report = format!(r#"{{"visible":{},"painting":false,"hidden":{hidden}}}"#, if hidden { "[]" } else { r#"["a"]"# });
        reports.note(&report, now).unwrap();
        let decision = policy.tick(now, reported_signals(&mut reports, now, 1, Some(&none)));
        assert_eq!(decision, NotArmed, "at {at}s");
        assert_eq!(pace(decision, false), Pace::UntilWoken);
    }
    // Only new output arms the next release.
    let later = start + secs(70);
    assert_eq!(policy.tick(later, reported_signals(&mut reports, later, 2, Some(&none))), Settling);
}

#[test]
fn a_covered_view_with_nothing_new_disarms_without_retrying() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.tick(start, Signals { output_sequence: 1, ..plain(true, IDLE) });
    policy.tick(start + secs(2), Signals { output_sequence: 1, ..plain(false, IDLE) });
    let quiet = Signals { output_sequence: 1, ..plain(false, IDLE) };
    assert_eq!(policy.tick(start + secs(8), quiet), Release);
    // The view was already released since this output: the all-views attempt disarms, no retry.
    assert_eq!(view_can_release(true, 1, 1), Err(Skip::Occluded));
    assert_eq!(policy.finish(start + secs(8), Release, Outcome::Skipped(Skip::Occluded)), Pace::UntilWoken);
    assert!(!policy.armed && policy.retry_at.is_none());
    let hidden = Signals { occluded: true, ..quiet };
    for at in [30, 60, 90] {
        let decision = policy.tick(start + secs(at), hidden);
        assert_eq!(decision, NotArmed);
        assert_eq!(pace(decision, false), Pace::UntilWoken);
    }
}

#[test]
fn a_main_only_release_on_a_covered_window_with_new_output_completes_without_pool_gc() {
    let (mut policy, start, idle) = background_episode();
    assert_eq!(policy.sample(start + secs(8), idle), ReleaseBackground);
    assert_eq!(view_can_release(true, 2, 1), Ok(()));
    let ran = Outcome::Ran(release_method(false, true, true).unwrap());
    assert_eq!(ran, Outcome::Ran(ReleaseMethod::CacheOnly));
    assert_eq!(policy.finish(start + secs(8), ReleaseBackground, ran), Pace::Tick);
    assert_eq!(policy.failed_attempts, 0);
    assert_eq!(policy.last_release, Some((start + secs(8), ReleaseBackground)));
    assert!(matches!(policy.background_release, BackgroundRelease::FollowUp { remaining: 2, .. }));
}
