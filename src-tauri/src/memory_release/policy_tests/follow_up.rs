//! Virtual-clock tests for the background follow-up during a continuous stream.

use super::*;

fn hidden_stream(output_sequence: u64) -> Signals {
    Signals { output_sequence, ..shown(true, Foreground::Idle, false) }
}

fn after_first_release() -> (Policy, Instant) {
    let mut policy = Policy::default();
    let start = Instant::now();
    let released_at = start + BACKGROUND_QUIET;
    assert_eq!(policy.tick(start, hidden_stream(1)), Settling);
    assert_eq!(policy.step(released_at, hidden_stream(2)), ReleaseBackground);
    (policy, released_at)
}

#[test]
fn follow_up_needs_new_output_and_the_full_interval() {
    let (mut policy, released_at) = after_first_release();
    let first_due = released_at + secs(6);
    assert_eq!(policy.tick(first_due - TICK, hidden_stream(2)), Background);
    assert_eq!(policy.tick(first_due - Duration::from_millis(1), hidden_stream(3)), TooSoon);
    assert_eq!(policy.step(first_due, hidden_stream(3)), ReleaseBackground);

    let second_due = first_due + secs(6);
    assert_eq!(policy.tick(second_due, hidden_stream(3)), Background);
    assert_eq!(policy.tick(second_due - Duration::from_millis(1), hidden_stream(4)), TooSoon);
    assert_eq!(policy.step(second_due, hidden_stream(4)), ReleaseBackground);
    assert_eq!(policy.tick(second_due + BACKGROUND_FOLLOWUP_INTERVAL, hidden_stream(5)), Background);

    let quiet = Signals { streaming: false, ..hidden_stream(5) };
    assert_eq!(policy.tick(second_due + secs(7), quiet), Settling);
    let next_release = second_due + secs(20);
    assert_eq!(policy.tick(next_release - Duration::from_millis(1), quiet), TooSoon);
    assert_eq!(policy.step(next_release, quiet), Release);
}

#[test]
fn visibility_changes_cannot_substitute_for_new_output() {
    let (mut policy, released_at) = after_first_release();
    let unchanged = hidden_stream(2);
    assert_eq!(policy.tick(released_at + BACKGROUND_FOLLOWUP_INTERVAL, unchanged), Background);
    let switched_at = released_at + BACKGROUND_FOLLOWUP_INTERVAL + TICK;
    let switched = Signals { foreground: Foreground::Active, switched: true, ..unchanged };
    assert_eq!(policy.tick(switched_at, switched), Streaming);
    policy.tick(switched_at + TICK, unchanged);
    assert_eq!(policy.tick(switched_at + TICK + BACKGROUND_QUIET, unchanged), Background);
}

#[test]
fn output_during_the_first_attempt_does_not_qualify_for_the_follow_up() {
    let mut policy = Policy::default();
    let start = Instant::now();
    assert_eq!(policy.tick(start, hidden_stream(1)), Settling);
    assert_eq!(policy.tick(start + BACKGROUND_QUIET, hidden_stream(2)), ReleaseBackground);
    let released_at = start + BACKGROUND_QUIET + TICK;
    let ran = Outcome::Ran { method: "suspend", rearmed: true };
    assert_eq!(policy.finish_attempt(released_at, ReleaseBackground, ran, 3), Pace::Tick);

    let due = released_at + BACKGROUND_FOLLOWUP_INTERVAL;
    assert_eq!(policy.tick(due, hidden_stream(3)), Background);
    assert_eq!(policy.step(due + TICK, hidden_stream(4)), ReleaseBackground);
}

#[test]
fn only_a_new_streaming_burst_restores_the_follow_up_allowance() {
    let (mut policy, released_at) = after_first_release();
    let first_follow_up = released_at + BACKGROUND_FOLLOWUP_INTERVAL;
    assert_eq!(policy.step(first_follow_up, hidden_stream(3)), ReleaseBackground);
    let second_follow_up = first_follow_up + BACKGROUND_FOLLOWUP_INTERVAL;
    assert_eq!(policy.step(second_follow_up, hidden_stream(4)), ReleaseBackground);
    let later = second_follow_up + MIN_INTERVAL;
    assert_eq!(policy.tick(later, hidden_stream(5)), Background);
    let switched = Signals { foreground: Foreground::Active, switched: true, ..hidden_stream(6) };
    assert_eq!(policy.tick(later + TICK, switched), Streaming);
    let occluded = Signals { occluded: true, hid: true, ..hidden_stream(7) };
    assert_eq!(policy.tick(later + TICK * 2, occluded), Occluded);
    assert_eq!(policy.tick(later + TICK * 3, hidden_stream(8)), Background);
    assert_eq!(policy.tick(later + TICK * 3 + BACKGROUND_QUIET, hidden_stream(9)), Background);

    let quiet_at = later + secs(20);
    assert_eq!(policy.tick(quiet_at, Signals { streaming: false, ..hidden_stream(9) }), Settling);
    let restarted_at = quiet_at + TICK;
    assert_eq!(policy.tick(restarted_at, hidden_stream(10)), Settling);
    let first_at = restarted_at + BACKGROUND_QUIET;
    assert_eq!(policy.step(first_at, hidden_stream(11)), ReleaseBackground);
    assert_eq!(policy.step(first_at + BACKGROUND_FOLLOWUP_INTERVAL, hidden_stream(12)), ReleaseBackground);
    assert_eq!(policy.step(first_at + BACKGROUND_FOLLOWUP_INTERVAL * 2, hidden_stream(13)), ReleaseBackground);
    assert_eq!(policy.tick(first_at + MIN_INTERVAL * 2, hidden_stream(14)), Background);
}

#[test]
fn follow_up_respects_foreground_and_input_holds() {
    let (mut policy, released_at) = after_first_release();
    let due = released_at + BACKGROUND_FOLLOWUP_INTERVAL;
    let fresh = hidden_stream(3);
    let active = Signals { foreground: Foreground::Active, ..fresh };
    assert_eq!(policy.tick(due, active), Streaming);
    let unknown = Signals { foreground: Foreground::Unknown, ..fresh };
    assert_eq!(policy.tick(due + TICK, unknown), Streaming);
    let idle_at = due + TICK * 2;
    assert_eq!(policy.tick(idle_at, fresh), Settling);
    let typing = Signals { typing_idle: Duration::ZERO, ..fresh };
    assert_eq!(policy.tick(idle_at + BACKGROUND_QUIET, typing), Typing);
    let clicking = Signals { pointer_idle: Duration::ZERO, ..fresh };
    assert_eq!(policy.tick(idle_at + BACKGROUND_QUIET + TICK, clicking), Pointer);
    assert_eq!(policy.step(idle_at + BACKGROUND_QUIET + TICK * 2, fresh), ReleaseBackground);
}

#[test]
fn follow_up_waits_through_reported_occlusion_and_resettles_after_uncovering() {
    let (mut policy, released_at) = after_first_release();
    let due = released_at + BACKGROUND_FOLLOWUP_INTERVAL;
    for step in 0..4 {
        let occluded = Signals { occluded: true, ..hidden_stream(3 + u64::from(step)) };
        let decision = policy.tick(due + OCCLUDED_TICK * step, occluded);
        assert_eq!(decision, Occluded);
        assert_eq!(pace(decision, true), Pace::Occluded);
        assert_eq!(policy.failed_attempts, 0);
    }
    let uncovered_at = due + OCCLUDED_TICK * 4;
    let fresh = hidden_stream(7);
    assert_eq!(policy.tick(uncovered_at, fresh), Settling);
    assert_eq!(policy.step(uncovered_at + BACKGROUND_QUIET, fresh), ReleaseBackground);
}

#[test]
fn covered_follow_up_attempts_back_off_and_exhaust_despite_new_output() {
    let (mut policy, released_at) = after_first_release();
    let mut now = released_at + BACKGROUND_FOLLOWUP_INTERVAL;
    let covered = Outcome::Skipped(Skip::Occluded);
    let mut sequence = 3;
    for multiplier in [1, 2, 4, 8, 8] {
        assert_eq!(policy.tick(now, hidden_stream(sequence)), ReleaseBackground);
        assert_eq!(policy.finish(now, ReleaseBackground, covered), Pace::Tick);
        now += TICK * multiplier;
        sequence += 1;
        assert_eq!(policy.tick(now - Duration::from_millis(1), hidden_stream(sequence)), RetryBackoff);
    }
    assert_eq!(policy.tick(now, hidden_stream(sequence)), ReleaseBackground);
    assert_eq!(policy.finish(now, ReleaseBackground, covered), Pace::UntilSettled);
    for step in 1..=3 {
        let decision = policy.tick(now + TICK * step, hidden_stream(sequence + u64::from(step)));
        assert_eq!(decision, RetryExhausted);
        assert_eq!(pace(decision, true), Pace::UntilSettled);
    }
    let quiet_at = now + TICK * 4;
    let quiet = Signals { streaming: false, ..hidden_stream(sequence + 3) };
    assert_eq!(policy.tick(quiet_at, quiet), Settling);
    assert_eq!(policy.tick(quiet_at + QUIET, quiet), Release);
}
