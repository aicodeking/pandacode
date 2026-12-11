//! Unit tests for `Policy`, output clocks, page reports, thread switching and occlusion.

#[path = "policy_tests/attempts.rs"]
mod attempts;
#[path = "policy_tests/follow_up.rs"]
mod follow_up;
#[path = "policy_tests/occluded.rs"]
mod occluded;

use super::*;
use Decision::*;

pub(super) const IDLE: Duration = Duration::from_secs(600);
pub(super) const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A tick as before the page reported anything: only the quiet path.
pub(super) fn plain(streaming: bool, typing_idle: Duration) -> Signals {
    Signals {
        output_sequence: 0,
        streaming,
        foreground: Foreground::Unknown,
        switched: false,
        hid: false,
        occluded: false,
        typing_idle,
        pointer_idle: IDLE,
    }
}

pub(super) fn shown(streaming: bool, foreground: Foreground, switched: bool) -> Signals {
    Signals {
        output_sequence: 0,
        streaming,
        foreground,
        switched,
        hid: false,
        occluded: false,
        typing_idle: IDLE,
        pointer_idle: IDLE,
    }
}

pub(super) fn reported_signals(
    reports: &mut Reported,
    now: Instant,
    output_sequence: u64,
    streaming: Option<&HashSet<String>>,
) -> Signals {
    let foreground = reports.foreground(now, streaming);
    Signals {
        output_sequence,
        streaming: streaming.is_none_or(|s| !s.is_empty()),
        foreground,
        switched: reports.take_switched(),
        hid: reports.take_hid(),
        occluded: reports.is_hidden(),
        typing_idle: IDLE,
        pointer_idle: IDLE,
    }
}

pub(super) trait Tick {
    /// Advances `output_sequence` on each `streaming: true` tick (unless explicitly stamped), as real streams do.
    fn sample(&mut self, now: Instant, signals: Signals) -> Decision;
    fn at(&mut self, now: Instant, streaming: bool, typing_idle: Duration) -> Decision;
    /// A tick whose release (if it asks for one) runs.
    fn step(&mut self, now: Instant, signals: Signals) -> Decision;
    /// Completes the attempt with no intervening output since the tick.
    fn finish(&mut self, now: Instant, decision: Decision, outcome: Outcome) -> Pace;
}

impl Tick for Policy {
    fn sample(&mut self, now: Instant, mut signals: Signals) -> Decision {
        if signals.output_sequence == 0 {
            signals.output_sequence = self.output_sequence + u64::from(signals.streaming);
        }
        self.tick(now, signals)
    }
    fn at(&mut self, now: Instant, streaming: bool, typing_idle: Duration) -> Decision {
        self.step(now, plain(streaming, typing_idle))
    }
    fn step(&mut self, now: Instant, signals: Signals) -> Decision {
        let decision = self.sample(now, signals);
        self.ran(now, decision, self.output_sequence);
        decision
    }
    fn finish(&mut self, now: Instant, decision: Decision, outcome: Outcome) -> Pace {
        self.finish_attempt(now, decision, outcome, self.output_sequence)
    }
}

#[test]
fn heartbeats_and_metadata_never_refresh_the_output_clock() {
    let clock = OutputClock::new(1_000);
    for kind in NOT_OUTPUT {
        clock.observe(kind, 9_000);
    }
    assert_eq!(clock.silent_for(10_000), 9_000);
    assert_eq!(clock.last_kind(), "start");
    clock.observe("text", 9_500);
    clock.observe(crate::providers::HEARTBEAT, 9_900);
    assert_eq!(clock.silent_for(10_000), 500);
    assert_eq!(clock.last_kind(), "text");
}

#[test]
fn model_tool_and_turn_events_refresh_the_output_clock() {
    let clock = OutputClock::new(0);
    for (at, kind) in [(1, "text"), (2, "tool"), (3, "turn_start"), (4, "done")] {
        clock.observe(kind, at);
        assert_eq!(clock.silent_for(at), 0);
        assert_eq!(clock.last_kind(), kind);
    }
}

#[test]
fn completed_output_bursts_survive_run_removal_and_restart_quiet() {
    let mut policy = Policy::default();
    let start = Instant::now();
    assert_eq!(policy.tick(start, plain(false, IDLE)), NotArmed);
    let before = output_sequence();
    let clock = OutputClock::new(1_000);
    clock.observe("text", 1_001);
    drop(clock); // The run leaves the registry before the next sample.
    let sequence = output_sequence();
    assert!(sequence > before);
    let quiet = Signals { output_sequence: sequence, ..plain(false, IDLE) };
    assert_eq!(policy.tick(start + secs(2), quiet), Settling);
    assert_eq!(policy.tick(start + secs(6), quiet), Settling);
    let burst = Signals { output_sequence: sequence + 1, ..quiet };
    assert_eq!(policy.tick(start + secs(6), burst), Settling);
    assert_eq!(policy.tick(start + secs(8), burst), Settling);
    assert_eq!(policy.tick(start + secs(11), burst), Release);
    policy.ran(start + secs(11), Release, policy.output_sequence);
    assert_eq!(policy.tick(start + secs(12), burst), NotArmed);
}

#[test]
fn launch_alone_never_releases() {
    let mut policy = Policy::default();
    let start = Instant::now();
    for step in 0..60 {
        assert_eq!(policy.at(start + TICK * step, false, IDLE), NotArmed);
    }
}

#[test]
fn releases_once_after_streams_have_been_quiet() {
    let mut policy = Policy::default();
    let start = Instant::now();
    assert_eq!(policy.at(start, true, IDLE), Streaming);
    assert_eq!(policy.at(start + secs(2), false, IDLE), Settling);
    assert_eq!(policy.at(start + secs(6), false, IDLE), Settling);
    assert_eq!(policy.at(start + secs(8), false, IDLE), Release);
    // Disarmed: no second release until another stream, however long the rest.
    assert_eq!(policy.at(start + secs(200), false, IDLE), NotArmed);
}

#[test]
fn only_recent_typing_holds_it_off() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.at(start + secs(8), false, Duration::from_millis(500)), Typing);
    // Two seconds without a key press is enough; pointer moves never count.
    assert_eq!(policy.at(start + secs(10), false, TYPING_WITHIN), Release);
}

#[test]
fn recent_clicks_and_scrolls_hold_the_quiet_release_off() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    let pointer = |idle: Duration| Signals { pointer_idle: idle, ..plain(false, IDLE) };
    assert_eq!(policy.step(start + secs(8), pointer(Duration::from_millis(400))), Pointer);
    assert_eq!(policy.step(start + secs(10), pointer(TYPING_WITHIN - Duration::from_millis(1))), Pointer);
    // Held, not disarmed: the same window as keys, then it releases.
    assert_eq!(policy.step(start + secs(12), pointer(TYPING_WITHIN)), Release);
    assert_eq!(policy.at(start + secs(14), false, IDLE), NotArmed);
}

#[test]
fn pointer_activity_is_mouse_downs_and_the_scroll_wheel() {
    assert_eq!(POINTER_EVENTS, [1, 3, 22]);
    let only = |kind: u32| move |event: u32| if event == kind { Duration::from_millis(250) } else { IDLE };
    // A scroll alone, a left click alone or a right click alone is pointer activity.
    for kind in POINTER_EVENTS {
        assert_eq!(pointer_idle_with(only(kind)), Duration::from_millis(250), "{kind}");
    }
    // A pointer move (5) or a key (10) is not.
    assert_eq!(pointer_idle_with(only(5)), IDLE);
    assert_eq!(pointer_idle_with(only(10)), IDLE);
}

#[test]
fn a_new_stream_restarts_the_quiet_period() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(4), false, IDLE);
    policy.at(start + secs(5), true, IDLE);
    assert_eq!(policy.at(start + secs(9), false, IDLE), Settling);
    assert_eq!(policy.at(start + secs(14), false, IDLE), Release);
}

#[test]
fn releases_again_after_each_burst_at_most_once_per_interval() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(1), false, IDLE);
    assert_eq!(policy.at(start + secs(6), false, IDLE), Release);
    policy.at(start + secs(8), true, IDLE);
    policy.at(start + secs(10), false, IDLE);
    assert_eq!(policy.at(start + secs(16), false, IDLE), TooSoon);
    // A normal release still waits the full 20 seconds.
    let due = start + secs(6) + secs(20);
    assert_eq!(policy.at(due - Duration::from_millis(1), false, IDLE), TooSoon);
    assert_eq!(policy.at(due, false, IDLE), Release);
    // A later burst arms it again.
    policy.at(start + secs(60), true, IDLE);
    policy.at(start + secs(62), false, IDLE);
    assert_eq!(policy.at(start + secs(68), false, IDLE), Release);
}

#[test]
fn a_report_reads_visible_threads_and_arms_only_on_a_change() {
    let mut reports = Reported::default();
    let start = Instant::now();
    let none = HashSet::new();
    assert_eq!(reports.foreground(start, Some(&none)), Foreground::Unknown);
    reports.note(r#"{"visible":["a"],"painting":false}"#, start).unwrap();
    // The first report (launch) neither switches nor counts as activity.
    assert!(!reports.take_switched());
    assert_eq!(reports.foreground(start, Some(&none)), Foreground::Idle);
    // The same set again is no switch.
    reports.note(r#"{"visible":["a"]}"#, start + secs(1)).unwrap();
    assert!(!reports.take_switched());
    reports.note(r#"{"visible":["b","a"]}"#, start + secs(2)).unwrap();
    assert_eq!(reports.foreground(start + secs(2), Some(&none)), Foreground::Active);
    assert!(reports.take_switched());
    assert_eq!(reports.foreground(start + secs(3), Some(&none)), Foreground::Active);
    assert_eq!(reports.foreground(start + secs(2) + ACTIVE_WITHIN, Some(&none)), Foreground::Idle);
    // A visible thread that streams keeps it active; one that is not shown does not.
    let streaming: HashSet<String> = ["b".to_owned()].into();
    assert_eq!(reports.foreground(start + secs(30), Some(&streaming)), Foreground::Active);
    let hidden: HashSet<String> = ["c".to_owned()].into();
    assert_eq!(reports.foreground(start + secs(30), Some(&hidden)), Foreground::Idle);
    // An unreadable registry never reads as idle.
    assert_eq!(reports.foreground(start + secs(30), None), Foreground::Active);
    // Streaming text painting counts as activity.
    reports.note(r#"{"visible":["a","b"],"painting":true}"#, start + secs(40)).unwrap();
    assert_eq!(reports.foreground(start + secs(41), Some(&hidden)), Foreground::Active);
}

#[test]
fn malformed_or_oversized_reports_are_refused() {
    let mut reports = Reported::default();
    let now = Instant::now();
    assert!(reports.note("not json", now).is_err());
    let many = format!(r#"{{"visible":[{}]}}"#, vec![r#""x""#; MAX_VISIBLE + 1].join(","));
    assert!(reports.note(&many, now).is_err());
    let long = format!(r#"{{"visible":["{}"]}}"#, "x".repeat(MAX_ID_LEN + 1));
    assert!(reports.note(&long, now).is_err());
    assert_eq!(reports.foreground(now, Some(&HashSet::new())), Foreground::Unknown);
}

#[test]
fn background_streams_alone_never_release_without_a_report() {
    let mut policy = Policy::default();
    let start = Instant::now();
    for step in 0..120 {
        assert_eq!(policy.at(start + TICK * step, true, IDLE), Streaming);
    }
    assert_eq!(policy.output_sequence, 120);
}

#[test]
fn a_switch_burst_allows_two_follow_ups_while_hidden_threads_stream() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    // A visible stream, then a burst of thread switches while hidden threads keep streaming.
    assert_eq!(policy.step(start, shown(true, Active, false)), Streaming);
    assert_eq!(policy.step(start + secs(2), shown(true, Active, true)), Streaming);
    assert_eq!(policy.step(start + secs(4), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(7) - Duration::from_millis(1), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(7), shown(true, Idle, false)), ReleaseBackground);
    // Hidden output permits up to two follow-ups.
    assert_eq!(policy.step(start + secs(40), shown(true, Idle, false)), ReleaseBackground);
    assert_eq!(policy.step(start + secs(80), shown(true, Idle, false)), ReleaseBackground);
    assert_eq!(policy.step(start + secs(120), shown(true, Idle, false)), Background);
    // When every stream ends, the quiet path releases what they added.
    assert_eq!(policy.step(start + secs(122), shown(false, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(128), shown(false, Idle, false)), Release);
}

#[test]
fn a_new_hidden_output_burst_rearms_background_release_without_visible_activity() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    policy.step(start + secs(2), shown(true, Idle, false));
    assert_eq!(policy.step(start + secs(8), shown(true, Idle, false)), ReleaseBackground);
    // The old burst finishes; a new hidden burst starts without a switch or visible paint.
    assert_eq!(policy.step(start + secs(10), shown(false, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(12), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(18), shown(true, Idle, false)), TooSoon);
    assert_eq!(policy.step(start + secs(28), shown(true, Idle, false)), ReleaseBackground);
    assert_eq!(policy.step(start + secs(60), shown(true, Idle, false)), ReleaseBackground);
    // Once the output finishes it gets one quiet release, then sleeps indefinitely.
    assert_eq!(policy.step(start + secs(62), shown(false, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(68), shown(false, Idle, false)), TooSoon);
    assert_eq!(policy.step(start + secs(60) + MIN_INTERVAL, shown(false, Idle, false)), Release);
    for step in 0..60 {
        assert_eq!(policy.step(start + secs(82) + TICK * step, shown(false, Idle, false)), NotArmed);
    }
}

#[test]
fn hidden_output_after_a_quiet_release_rearms_the_background_path() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, false));
    policy.step(start + secs(2), shown(false, Idle, false));
    assert_eq!(policy.step(start + secs(8), shown(false, Idle, false)), Release);
    assert_eq!(policy.step(start + secs(30), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(35), shown(true, Idle, false)), ReleaseBackground);
    assert_eq!(policy.step(start + secs(100), shown(true, Idle, false)), ReleaseBackground);
}

#[test]
fn a_visible_stream_holds_the_background_release_off() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    assert_eq!(policy.step(start + secs(2), shown(true, Idle, false)), Settling);
    // A visible thread starts streaming (or the reader switches to one) before the settle ends.
    assert_eq!(policy.step(start + secs(4), shown(true, Active, false)), Streaming);
    assert_eq!(policy.step(start + secs(6), shown(true, Active, false)), Streaming);
    // Its settle starts over once it is quiet again.
    assert_eq!(policy.step(start + secs(8), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(10), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(11), shown(true, Idle, false)), ReleaseBackground);
}

#[test]
fn keys_clicks_scrolls_and_the_interval_hold_the_background_release_off() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    policy.step(start + secs(2), shown(true, Idle, false));
    let recent = secs(2) - Duration::from_millis(1);
    let typing = Signals { typing_idle: recent, ..shown(true, Idle, false) };
    assert_eq!(policy.step(start + secs(5), typing), Typing);
    let pointer = Signals { typing_idle: secs(2), pointer_idle: recent, ..shown(true, Idle, false) };
    assert_eq!(policy.step(start + secs(7), pointer), Pointer);
    let idle = Signals { pointer_idle: secs(2), ..pointer };
    assert_eq!(policy.step(start + secs(9), idle), ReleaseBackground);
    // Visible activity restarts the settle, and the follow-up still waits for its cooldown.
    policy.step(start + secs(10), shown(true, Active, true));
    policy.step(start + secs(11), shown(true, Idle, false));
    let due = start + secs(9) + BACKGROUND_FOLLOWUP_INTERVAL;
    assert_eq!(policy.step(due - Duration::from_millis(1), shown(true, Idle, false)), TooSoon);
    assert_eq!(policy.step(due, shown(true, Idle, false)), ReleaseBackground);
}

#[test]
fn a_switch_burst_with_no_streams_arms_the_quiet_release() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    assert_eq!(policy.step(start, shown(false, Idle, false)), NotArmed);
    // Without unreleased output, switching between idle threads stays disarmed.
    assert_eq!(policy.step(start + secs(2), shown(false, Active, true)), NotArmed);
    assert_eq!(policy.step(start + secs(8), shown(false, Idle, false)), NotArmed);
    // Once output has arrived, a switch burst resets settle until visible activity ends, then releases.
    assert_eq!(policy.step(start + secs(10), Signals { output_sequence: 1, ..shown(false, Active, true) }), Settling);
    assert_eq!(policy.step(start + secs(12), Signals { output_sequence: 1, ..shown(false, Active, false) }), Settling);
    assert_eq!(policy.step(start + secs(14), Signals { output_sequence: 1, ..shown(false, Idle, false) }), Settling);
    assert_eq!(policy.step(start + secs(19), Signals { output_sequence: 1, ..shown(false, Idle, false) }), Release);
    assert_eq!(policy.step(start + secs(60), Signals { output_sequence: 1, ..shown(false, Idle, false) }), NotArmed);
}

#[test]
fn a_skipped_background_release_stays_armed() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    policy.step(start + secs(2), shown(true, Idle, false));
    // The release is asked for, then skipped at the last check: nothing is committed.
    assert_eq!(policy.sample(start + secs(8), shown(true, Idle, false)), ReleaseBackground);
    assert!(matches!(policy.background_release, BackgroundRelease::First));
    assert!(policy.last_release.is_none());
    assert!(policy.background_quiet_since.is_some(), "the retry keeps the background settle");
    // The quiet path is unaffected too.
    let mut quiet = Policy::default();
    quiet.at(start, true, IDLE);
    quiet.at(start + secs(2), false, IDLE);
    assert_eq!(quiet.sample(start + secs(8), plain(false, IDLE)), Release);
    assert!(quiet.armed);
    assert!(quiet.last_release.is_none());
}

#[test]
fn a_skipped_release_is_retried_on_the_next_tick() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    policy.step(start + secs(2), shown(true, Idle, false));
    assert_eq!(policy.sample(start + secs(8), shown(true, Idle, false)), ReleaseBackground);
    // Skipped: the very next tick asks again, and this time it runs and starts the interval.
    assert_eq!(policy.step(start + secs(10), shown(true, Idle, false)), ReleaseBackground);
    assert_eq!(policy.step(start + secs(11), shown(true, Idle, false)), TooSoon);
    // The interval counts from the release that ran, not from the skipped one.
    policy.step(start + secs(11) + Duration::from_millis(500), shown(true, Active, true));
    policy.step(start + secs(12), shown(true, Idle, false));
    let due = start + secs(10) + BACKGROUND_FOLLOWUP_INTERVAL;
    assert_eq!(policy.step(due - Duration::from_millis(1), shown(true, Idle, false)), TooSoon);
    assert_eq!(policy.step(due, shown(true, Idle, false)), ReleaseBackground);
    // Quiet path: a skipped release retries next tick, then disarms once it runs.
    let mut quiet = Policy::default();
    quiet.at(start, true, IDLE);
    quiet.at(start + secs(2), false, IDLE);
    assert_eq!(quiet.sample(start + secs(8), plain(false, IDLE)), Release);
    assert_eq!(quiet.at(start + secs(10), false, IDLE), Release);
    assert_eq!(quiet.at(start + secs(12), false, IDLE), NotArmed);
}

#[test]
fn a_retry_after_a_skip_still_waits_for_keys_clicks_and_visible_activity() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, true));
    policy.step(start + secs(2), shown(true, Idle, false));
    assert_eq!(policy.sample(start + secs(8), shown(true, Idle, false)), ReleaseBackground);
    let typing = Signals { typing_idle: Duration::from_millis(300), ..shown(true, Idle, false) };
    assert_eq!(policy.step(start + secs(10), typing), Typing);
    let clicking = Signals { pointer_idle: Duration::from_millis(300), ..shown(true, Idle, false) };
    assert_eq!(policy.step(start + secs(12), clicking), Pointer);
    // A visible stream resets the settle: no retry until the background quiet period passes again.
    assert_eq!(policy.step(start + secs(14), shown(true, Active, false)), Streaming);
    assert_eq!(policy.step(start + secs(16), shown(true, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(16) + BACKGROUND_QUIET, shown(true, Idle, false)), ReleaseBackground);
}

#[test]
fn page_input_holds_the_release_off_like_a_hid_key() {
    let mut reports = Reported::default();
    let start = Instant::now();
    assert_eq!(reports.input_idle(start), Duration::MAX, "no page input reported yet");
    reports.note(r#"{"visible":["a"],"inputMs":null}"#, start).unwrap();
    assert_eq!(reports.input_idle(start), Duration::MAX);
    // Typing through Screen Sharing: the HID clock sees nothing, the page saw input 300 ms ago.
    reports.note(r#"{"visible":["a"],"inputMs":300}"#, start + secs(10)).unwrap();
    let page = reports.input_idle(start + secs(10));
    assert_eq!(page, Duration::from_millis(300));
    assert_eq!(typing_idle_with(IDLE, page), page);
    assert_eq!(typing_idle_with(Duration::from_millis(100), page), Duration::from_millis(100), "the more recent clock wins");
    // An input-only report neither switches nor counts as visible activity.
    assert!(!reports.take_switched());
    assert_eq!(reports.foreground(start + secs(10), Some(&HashSet::new())), Foreground::Idle);
    // An older report never moves the clock back.
    reports.note(r#"{"visible":["a"],"inputMs":5000}"#, start + secs(10)).unwrap();
    assert_eq!(reports.input_idle(start + secs(10)), Duration::from_millis(300));

    let mut policy = Policy::default();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.at(start + secs(8), false, typing_idle_with(IDLE, page)), Typing);
    assert_eq!(hold_reason(false, false, Foreground::Unknown, typing_idle_with(IDLE, page), IDLE), Some(Skip::Typing));
    assert_eq!(hold_reason(false, true, Foreground::Idle, typing_idle_with(IDLE, page), IDLE), Some(Skip::Typing));
    // Two seconds after the page's last input, it releases.
    let later = reports.input_idle(start + secs(10) + TYPING_WITHIN);
    assert!(later >= TYPING_WITHIN);
    assert_eq!(policy.at(start + secs(12), false, typing_idle_with(IDLE, later)), Release);
}

#[test]
fn bad_page_input_ages_are_refused() {
    let mut reports = Reported::default();
    let now = Instant::now();
    assert!(reports.note(r#"{"visible":[],"inputMs":-1}"#, now).is_err());
    assert!(reports.note(r#"{"visible":[],"inputMs":"soon"}"#, now).is_err());
    assert_eq!(reports.input_idle(now), Duration::MAX);
    // A huge age is capped and reads as long idle, never as recent input.
    reports.note(r#"{"visible":[],"inputMs":1e300}"#, now + secs(1)).unwrap();
    assert!(reports.input_idle(now + secs(1)) >= TYPING_WITHIN);
}

#[test]
fn hiding_with_no_new_output_never_arms_or_fires_a_release() {
    let none = HashSet::new();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    // Fresh launch showing thread "a", then covered with no output at all.
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.step(start, reported_signals(&mut reports, start, 0, Some(&none))), NotArmed);
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(2)).unwrap();
    for step in 1..30 {
        let now = start + secs(2 + step * 2);
        let decision = policy.step(now, reported_signals(&mut reports, now, 0, Some(&none)));
        assert_eq!(decision, NotArmed);
        assert_eq!(pace(decision, false), Pace::UntilWoken);
    }
    // Uncovering back to the same thread "a" is not a thread switch either.
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start + secs(70)).unwrap();
    assert_eq!(policy.step(start + secs(70), reported_signals(&mut reports, start + secs(70), 0, Some(&none))), NotArmed);

    // Output runs and its release completes; covering afterwards with no new output stays disarmed.
    assert_eq!(policy.step(start + secs(80), reported_signals(&mut reports, start + secs(80), 1, Some(&none))), Settling);
    assert_eq!(policy.step(start + secs(86), reported_signals(&mut reports, start + secs(86), 1, Some(&none))), Release);
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(120)).unwrap();
    for step in 0..20 {
        let now = start + secs(120 + step * 2);
        let decision = policy.step(now, reported_signals(&mut reports, now, 1, Some(&none)));
        assert_eq!(decision, NotArmed);
        assert_eq!(pace(decision, false), Pace::UntilWoken);
    }

    // Neither switching nor covering afterwards without new output arms a release.
    reports.note(r#"{"visible":["b"],"painting":false,"hidden":false}"#, start + secs(200)).unwrap();
    assert_eq!(policy.step(start + secs(200), reported_signals(&mut reports, start + secs(200), 1, Some(&none))), NotArmed);
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(202)).unwrap();
    assert_eq!(policy.step(start + secs(202), reported_signals(&mut reports, start + secs(202), 1, Some(&none))), NotArmed);
    assert_eq!(view_can_release(true, false, 1, 1), Err(Skip::Occluded));
    assert_eq!(view_can_release(false, false, 1, 1), Ok(()));
    assert_eq!(view_can_release(true, true, 5, 1), Err(Skip::Occluded));
    assert_eq!(view_can_release(false, true, 5, 1), Ok(()));
}

#[test]
fn hiding_after_new_output_stays_armed_and_releases_once() {
    let none = HashSet::new();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.step(start, reported_signals(&mut reports, start, 0, Some(&none))), NotArmed);

    // Quiet path: new output arrives, then the window is hidden; all-views GC fires directly without rearming and sleeps.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(2)).unwrap();
    assert_eq!(policy.step(start + secs(2), reported_signals(&mut reports, start + secs(2), 1, Some(&none))), Settling);
    assert_eq!(view_can_release(true, false, 1, 0), Ok(()));
    assert_eq!(release_method(false, false, true, true, false), Ok(ReleaseMethod::Gc));
    assert_eq!(policy.step(start + secs(7), reported_signals(&mut reports, start + secs(7), 1, Some(&none))), Release);
    assert_eq!(view_can_release(true, false, 1, 1), Err(Skip::Occluded));
    assert_eq!(policy.step(start + secs(30), reported_signals(&mut reports, start + secs(30), 1, Some(&none))), NotArmed);

    // Background path: hidden output continues after a background release, then the window hides.
    // Main-only releases wait out occlusion and release once after the window becomes visible again.
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start + secs(40)).unwrap();
    let bg: HashSet<String> = ["bg".to_owned()].into();
    assert_eq!(policy.step(start + secs(40), reported_signals(&mut reports, start + secs(40), 2, Some(&bg))), Settling);
    assert_eq!(policy.step(start + secs(45), reported_signals(&mut reports, start + secs(45), 3, Some(&bg))), ReleaseBackground);
    assert_eq!(policy.step(start + secs(50), reported_signals(&mut reports, start + secs(50), 4, Some(&bg))), TooSoon);
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(70)).unwrap();
    assert_eq!(policy.step(start + secs(70), reported_signals(&mut reports, start + secs(70), 5, Some(&bg))), Occluded);
    assert_eq!(policy.step(start + secs(75), reported_signals(&mut reports, start + secs(75), 6, Some(&bg))), Occluded);
    assert_eq!(policy.step(start + secs(110), reported_signals(&mut reports, start + secs(110), 7, Some(&bg))), Occluded);
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start + secs(120)).unwrap();
    assert_eq!(policy.step(start + secs(120), reported_signals(&mut reports, start + secs(120), 8, Some(&bg))), Settling);
    assert_eq!(policy.step(start + secs(125), reported_signals(&mut reports, start + secs(125), 9, Some(&bg))), ReleaseBackground);
    assert_eq!(policy.step(start + secs(130), reported_signals(&mut reports, start + secs(130), 10, Some(&bg))), TooSoon);
    assert_eq!(policy.step(start + secs(131), reported_signals(&mut reports, start + secs(131), 11, Some(&bg))), ReleaseBackground);
    assert_eq!(policy.step(start + secs(137), reported_signals(&mut reports, start + secs(137), 12, Some(&bg))), Background);
}

#[test]
fn switching_between_visible_threads_arms_and_releases_as_before() {
    let none = HashSet::new();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.step(start, reported_signals(&mut reports, start, 0, Some(&none))), NotArmed);

    // Switching with output_sequence unchanged since launch never arms or releases.
    reports.note(r#"{"visible":["b"],"painting":false,"hidden":false}"#, start + secs(2)).unwrap();
    assert_eq!(policy.step(start + secs(2), reported_signals(&mut reports, start + secs(2), 0, Some(&none))), NotArmed);
    assert_eq!(policy.step(start + secs(4), reported_signals(&mut reports, start + secs(4), 0, Some(&none))), NotArmed);
    assert_eq!(policy.step(start + secs(9), reported_signals(&mut reports, start + secs(9), 0, Some(&none))), NotArmed);

    // Covering and uncovering onto a different thread with output_sequence unchanged stays disarmed too.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(12)).unwrap();
    assert_eq!(policy.step(start + secs(12), reported_signals(&mut reports, start + secs(12), 0, Some(&none))), NotArmed);
    reports.note(r#"{"visible":["c"],"painting":false,"hidden":false}"#, start + secs(14)).unwrap();
    assert_eq!(policy.step(start + secs(14), reported_signals(&mut reports, start + secs(14), 0, Some(&none))), NotArmed);
    assert_eq!(policy.step(start + secs(21), reported_signals(&mut reports, start + secs(21), 0, Some(&none))), NotArmed);

    // After new output arrives, switching between visible threads settles and releases once.
    assert_eq!(policy.step(start + secs(30), reported_signals(&mut reports, start + secs(30), 1, Some(&none))), Settling);
    reports.note(r#"{"visible":["d"],"painting":false,"hidden":false}"#, start + secs(32)).unwrap();
    assert_eq!(policy.step(start + secs(32), reported_signals(&mut reports, start + secs(32), 1, Some(&none))), Settling);
    assert_eq!(policy.step(start + secs(35), reported_signals(&mut reports, start + secs(35), 1, Some(&none))), Settling);
    assert_eq!(policy.step(start + secs(39), reported_signals(&mut reports, start + secs(39), 1, Some(&none))), Release);
    assert_eq!(policy.step(start + secs(42), reported_signals(&mut reports, start + secs(42), 1, Some(&none))), NotArmed);

    // Switching again with output_sequence unchanged after that release stays disarmed.
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start + secs(70)).unwrap();
    assert_eq!(policy.step(start + secs(70), reported_signals(&mut reports, start + secs(70), 1, Some(&none))), NotArmed);
    assert_eq!(policy.step(start + secs(78), reported_signals(&mut reports, start + secs(78), 1, Some(&none))), NotArmed);

    // Covering on "a" after new output, skipping while occluded, and uncovering onto "b" releases once.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(80)).unwrap();
    assert_eq!(policy.tick(start + secs(80), reported_signals(&mut reports, start + secs(80), 2, Some(&none))), Settling);
    assert_eq!(policy.tick(start + secs(85), reported_signals(&mut reports, start + secs(85), 2, Some(&none))), Release);
    assert_eq!(policy.finish(start + secs(85), Release, Outcome::Skipped(Skip::Occluded)), Pace::UntilWoken);
    reports.note(r#"{"visible":["b"],"painting":false,"hidden":false}"#, start + secs(88)).unwrap();
    assert_eq!(policy.step(start + secs(88), reported_signals(&mut reports, start + secs(88), 2, Some(&none))), Settling);
    assert_eq!(policy.step(start + secs(95), reported_signals(&mut reports, start + secs(95), 2, Some(&none))), Release);
}

#[test]
fn occluded_skips_do_not_hide_visible_retries_and_disarm_when_all_views_are_occluded() {
    let occluded = Outcome::Skipped(Skip::Occluded);
    let typing = Outcome::Skipped(Skip::Typing);
    let no_spi = Outcome::Skipped(Skip::NoSpi);
    let ran = Outcome::Ran { method: "suspend", rearmed: true };
    assert_eq!(combine(&[("tray".into(), occluded), ("main".into(), typing)]), typing);
    assert_eq!(combine(&[("tray".into(), occluded), ("main".into(), ran)]), ran);
    assert_eq!(combine(&[("browser".into(), no_spi), ("main".into(), occluded)]), occluded);

    let mut policy = Policy::default();
    let start = Instant::now();
    policy.tick(start, Signals { output_sequence: 1, ..shown(false, Foreground::Idle, true) });
    assert_eq!(policy.tick(start + QUIET, Signals { output_sequence: 1, ..shown(false, Foreground::Idle, false) }), Release);
    assert_eq!(policy.finish(start + QUIET, Release, occluded), Pace::UntilWoken);
    assert_eq!(policy.tick(start + secs(30), Signals { output_sequence: 1, ..shown(false, Foreground::Idle, false) }), NotArmed);
}

#[test]
fn occluded_background_stream_never_attempts_or_sheds_then_releases_when_visible() {
    let bg: HashSet<String> = ["bg".to_owned()].into();
    let mut reports = Reported::default();
    let mut policy = Policy::default();
    let start = Instant::now();
    let mut seq = 0_u64;
    let mut released_seq = 0_u64;
    let mut attempts = 0_usize;
    let mut sheds = 0_usize;
    let mut releases = 0_usize;

    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, start).unwrap();
    assert_eq!(policy.tick(start, reported_signals(&mut reports, start, seq, Some(&HashSet::new()))), NotArmed);

    // Cover/minimize the window, then stream continuously in a non-visible thread for 40 ticks.
    reports.note(r#"{"visible":[],"painting":false,"hidden":true}"#, start + secs(1)).unwrap();
    for step in 0..40 {
        let now = start + secs(2) + TICK * step;
        seq += 1;
        let signals = reported_signals(&mut reports, now, seq, Some(&bg));
        assert!(signals.occluded && signals.streaming);
        assert_eq!(view_can_release(true, true, seq, released_seq), Err(Skip::Occluded));
        let decision = policy.tick(now, signals);
        assert_eq!(decision, Occluded);
        assert_eq!(pace(decision, true), Pace::Occluded);
        if matches!(decision, Release | ReleaseBackground) {
            attempts += 1;
            let _ = run_attempt(
                decision == ReleaseBackground,
                || false,
                || sheds += 1,
                || {},
                |bg_scope| release_scope(false, bg_scope, Some(true), reports.foreground(now, Some(&bg)), IDLE, IDLE),
                |_| unreachable!("no main-only attempt may run while occluded"),
            );
        }
    }
    assert_eq!(attempts, 0, "occluded background streaming must never start a release attempt");
    assert_eq!(sheds, 0, "occluded background streaming must never emit shed");
    assert_eq!(releases, 0);
    assert_eq!(policy.failed_attempts, 0, "the Occluded decision never counts against MAX_ATTEMPTS");

    // If the window became occluded during SHED_GRACE (native view_can_release skip), the attempt
    // stays armed and counts as one failed attempt: the retry backs off rather than shedding every
    // few seconds for as long as the stream lasts.
    assert_eq!(policy.finish(start + secs(85), ReleaseBackground, Outcome::Skipped(Skip::Occluded)), Pace::Tick);
    assert!(policy.armed && matches!(policy.background_release, BackgroundRelease::First));
    assert_eq!(policy.failed_attempts, 1);
    assert_eq!(policy.retry_at, Some(start + secs(85) + TICK));

    // Uncover the window back onto idle thread "a" while the background stream keeps producing output.
    let visible_at = start + secs(90);
    reports.note(r#"{"visible":["a"],"painting":false,"hidden":false}"#, visible_at).unwrap();
    for step in 0..30 {
        let now = visible_at + TICK * step;
        seq += 1;
        let signals = reported_signals(&mut reports, now, seq, Some(&bg));
        assert!(!signals.occluded && signals.streaming);
        let decision = policy.tick(now, signals);
        if matches!(decision, Release | ReleaseBackground) {
            attempts += 1;
            let (bg_scope, outcomes) = run_attempt(
                decision == ReleaseBackground,
                || false,
                || sheds += 1,
                || {},
                |bg_scope| release_scope(false, bg_scope, Some(true), reports.foreground(now, Some(&bg)), IDLE, IDLE),
                |bg_scope| {
                    let outcome = match view_can_release(reports.is_hidden(), bg_scope, seq, released_seq) {
                        Err(skip) => Outcome::Skipped(skip),
                        Ok(()) => match release_method(false, !reports.is_hidden(), true, true, bg_scope) {
                            Ok(ReleaseMethod::Suspend) => {
                                releases += 1;
                                released_seq = seq;
                                Outcome::Ran { method: "suspend", rearmed: true }
                            }
                            Ok(ReleaseMethod::Gc) => {
                                releases += 1;
                                released_seq = seq;
                                Outcome::Ran { method: "gc", rearmed: false }
                            }
                            Err(skip) => Outcome::Skipped(skip),
                        },
                    };
                    vec![("main".into(), outcome)]
                },
            );
            let actual = if bg_scope { ReleaseBackground } else { Release };
            policy.finish(now, actual, combine(&outcomes));
        } else if now.saturating_duration_since(visible_at) < BACKGROUND_QUIET {
            assert_eq!(decision, Settling);
        } else if releases < 3 {
            assert_eq!(decision, TooSoon);
        } else {
            assert_eq!(decision, Background);
        }
    }
    assert_eq!(attempts, 3, "after becoming visible, the first release and two follow-ups are attempted");
    assert_eq!(sheds, 3, "each visible attempt emits one shed");
    assert_eq!(releases, 3, "the first release and two follow-ups run");
}
