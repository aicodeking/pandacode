//! Unit tests for watcher pacing/wakes, release scope & SPI selection, native helper slots, shutdown and retry backoff.

use super::super::pace::Wake;
use super::*;
use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

#[test]
fn hold_reasons_name_what_held_the_release_off() {
    use Foreground::*;
    let short = Duration::from_millis(500);
    assert_eq!(hold_reason(false, true, Idle, IDLE, IDLE), None);
    assert_eq!(hold_reason(true, true, Idle, IDLE, IDLE), Some(Skip::Shutdown));
    assert_eq!(hold_reason(true, false, Idle, short, short), Some(Skip::Shutdown));
    assert_eq!(hold_reason(false, true, Idle, short, IDLE), Some(Skip::Typing));
    assert_eq!(hold_reason(false, true, Idle, IDLE, short), Some(Skip::Pointer));
    assert_eq!(hold_reason(false, true, Active, IDLE, IDLE), Some(Skip::Visible));
    assert_eq!(hold_reason(false, true, Unknown, IDLE, IDLE), Some(Skip::Visible));
    // A key wins over a click, a click over visible activity.
    assert_eq!(hold_reason(false, true, Active, short, short), Some(Skip::Typing));
    assert_eq!(hold_reason(false, true, Active, IDLE, short), Some(Skip::Pointer));
    // The quiet path still works when the page has not reported its visible threads.
    assert_eq!(hold_reason(false, false, Active, IDLE, short), Some(Skip::Pointer));
    assert_eq!(hold_reason(false, false, Unknown, short, IDLE), Some(Skip::Typing));
    assert_eq!(hold_reason(false, false, Unknown, IDLE, TYPING_WITHIN), None);
}

#[test]
fn quiet_release_is_held_off_if_output_resumes_while_the_helper_attaches() {
    assert_eq!(hold_reason(false, false, Foreground::Idle, IDLE, IDLE), None);
    assert_eq!(hold_reason(false, false, Foreground::Active, IDLE, IDLE), Some(Skip::Visible));
}

#[test]
fn hidden_output_during_the_shed_grace_narrows_a_quiet_release_to_main() {
    use Foreground::*;
    assert_eq!(release_scope(false, false, Some(false), Idle, IDLE, IDLE), Ok(false));
    assert_eq!(release_scope(false, false, Some(false), Unknown, IDLE, IDLE), Ok(false));
    assert_eq!(release_scope(false, false, Some(true), Idle, IDLE, IDLE), Ok(true));
    // A background release stays main-only even if the hidden output already ended.
    assert_eq!(release_scope(false, true, Some(false), Idle, IDLE, IDLE), Ok(true));
}

#[test]
fn grace_time_narrowing_still_waits_for_input_visible_output_and_known_state() {
    use Foreground::*;
    let short = Duration::from_millis(300);
    for background in [false, true] {
        assert_eq!(release_scope(true, background, Some(false), Idle, IDLE, IDLE), Err(Skip::Shutdown));
        assert_eq!(release_scope(false, background, Some(true), Idle, short, IDLE), Err(Skip::Typing));
        assert_eq!(release_scope(false, background, Some(true), Idle, IDLE, short), Err(Skip::Pointer));
        assert_eq!(release_scope(false, background, Some(true), Active, IDLE, IDLE), Err(Skip::Visible));
        assert_eq!(release_scope(false, background, Some(true), Unknown, IDLE, IDLE), Err(Skip::Visible));
        assert_eq!(release_scope(false, background, None, Idle, IDLE, IDLE), Err(Skip::Visible));
        assert_eq!(release_scope(false, background, Some(false), Active, IDLE, IDLE), Err(Skip::Visible));
    }
}

#[test]
fn a_narrowed_quiet_release_preserves_the_release_after_hidden_output_finishes() {
    use Foreground::*;
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.step(start, shown(true, Active, false));
    policy.step(start + secs(2), shown(false, Idle, false));
    assert_eq!(policy.sample(start + secs(8), shown(false, Idle, false)), Release);
    assert_eq!(release_scope(false, false, Some(true), Idle, IDLE, IDLE), Ok(true));
    // Commit the main-only release that actually ran, rather than the original quiet decision.
    let hidden = Signals { output_sequence: 2, ..shown(true, Idle, false) };
    policy.ran(start + secs(8), ReleaseBackground, hidden.output_sequence);
    assert_eq!(policy.step(start + secs(10), hidden), Background);
    assert_eq!(policy.step(start + secs(12), shown(false, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(16), shown(false, Idle, false)), Settling);
    assert_eq!(policy.step(start + secs(18), shown(false, Idle, false)), TooSoon);
    assert_eq!(policy.step(start + secs(28), shown(false, Idle, false)), Release);
    assert_eq!(policy.step(start + secs(200), shown(false, Idle, false)), NotArmed);
}

#[test]
fn a_release_over_several_views_ran_when_any_ran() {
    let ran = Outcome::Ran { method: "suspend", rearmed: true };
    let busy = Outcome::Skipped(Skip::HelperBusy);
    assert_eq!(combine(&[]), Outcome::Skipped(Skip::NoView));
    assert_eq!(combine(&[("a".into(), busy), ("main".into(), ran)]), ran);
    assert_eq!(combine(&[("a".into(), busy), ("b".into(), Outcome::Skipped(Skip::Expired))]), busy);
    assert_eq!(ran.to_string(), "ran(suspend, rearmed=true)");
    assert_eq!(busy.to_string(), "skipped(HelperBusy)");
}

#[test]
fn the_idle_watcher_waits_for_a_wake_instead_of_ticking() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    // Nothing armed: the watcher blocks; occluded backs off; anything else keeps the two-second cadence.
    assert_eq!(pace(NotArmed, false), Pace::UntilWoken);
    assert_eq!(pace(NotArmed, true), Pace::UntilWoken);
    assert_eq!(pace(RetryExhausted, false), Pace::UntilWoken);
    // Exhausted while a stream runs: its tokens must not re-tick the watcher, so it waits for the settle.
    assert_eq!(pace(RetryExhausted, true), Pace::UntilSettled);
    assert_eq!(pace(Occluded, true), Pace::Occluded);
    for decision in [Streaming, Background, Settling, Typing, Pointer, TooSoon, RetryBackoff, Release, ReleaseBackground] {
        assert_eq!(pace(decision, true), Pace::Tick, "{decision:?}");
    }
    let wake = Arc::new(Wake::new());
    let ticks = Arc::new(AtomicUsize::new(0));
    let watcher = {
        let (wake, ticks) = (wake.clone(), ticks.clone());
        std::thread::spawn(move || {
            for _ in 0..2 {
                wake.wait();
                ticks.fetch_add(1, Ordering::SeqCst);
            }
        })
    };
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(ticks.load(Ordering::SeqCst), 0, "the idle path does not tick");
    wake.wake();
    let deadline = Instant::now() + secs(5);
    while ticks.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "a wake starts a tick");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(ticks.load(Ordering::SeqCst), 1, "one wake, one tick");
    // A wake after `clear` is kept for the next wait; one before it is dropped.
    wake.wake();
    wake.wake();
    watcher.join().unwrap();
    assert_eq!(ticks.load(Ordering::SeqCst), 2);
    wake.wake();
    wake.clear();
    let waited = Arc::new(AtomicBool::new(false));
    let late = {
        let (wake, waited) = (wake.clone(), waited.clone());
        std::thread::spawn(move || {
            wake.wait();
            waited.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(100));
    assert!(!waited.load(Ordering::SeqCst), "a cleared wake does not start a tick");
    wake.wake();
    late.join().unwrap();
}

#[test]
fn occluded_pace_uses_bounded_sleep_ignoring_output_and_waking_on_visibility() {
    use std::sync::Arc;
    assert_eq!(OCCLUDED_TICK, secs(30));
    assert!(OCCLUDED_TICK > TICK);
    assert_eq!(pace(Occluded, true), Pace::Occluded);

    // Output wakes (`wake_output`) still wake `UntilWoken` immediately.
    let wake = Arc::new(Wake::new());
    wake.wake_output();
    wake.wait();

    // During `wait_occluded`, continuous output wakes do not break the wait early, while the
    // bounded timeout guarantees wakeup if a stream settles or occlusion clears without a report.
    let finished = Arc::new(AtomicBool::new(false));
    let bounded = {
        let (wake, finished) = (wake.clone(), finished.clone());
        std::thread::spawn(move || {
            wake.wait_occluded(Duration::from_millis(120));
            finished.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(20));
    wake.wake_output();
    wake.wake_output();
    std::thread::sleep(Duration::from_millis(30));
    assert!(!finished.load(Ordering::SeqCst), "output tokens must not wake an occluded wait early");
    bounded.join().unwrap();
    assert!(finished.load(Ordering::SeqCst), "bounded timeout wakes when stream settles");

    // Urgent wakes (page unhide report or shutdown) wake `wait_occluded` immediately.
    let woke_early = Arc::new(AtomicBool::new(false));
    let urgent = {
        let (wake, woke_early) = (wake.clone(), woke_early.clone());
        std::thread::spawn(move || {
            wake.wait_occluded(secs(30));
            woke_early.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(20));
    wake.wake();
    let deadline = Instant::now() + secs(2);
    while !woke_early.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "visibility/shutdown wake breaks occluded sleep immediately");
        std::thread::sleep(Duration::from_millis(5));
    }
    urgent.join().unwrap();
}

#[test]
fn output_wakes_the_watcher_only_when_a_burst_opens() {
    let within = ACTIVE_WITHIN.as_millis() as i64;
    // A run's first output, and its first after `ACTIVE_WITHIN` of silence, open a burst.
    assert!(opens_burst(None, 0));
    assert!(opens_burst(Some(0), within));
    assert!(opens_burst(Some(0), 10_000));
    // The tokens inside a burst do not: the watcher is already ticking or waiting the stream out.
    assert!(!opens_burst(Some(0), within - 1));
    assert!(!opens_burst(Some(1_000), 2_500));
    // A wall clock that stepped backwards reads as recent output, exactly as `silent_for` does.
    assert!(!opens_burst(Some(10_000), 5));
    // Every token still arms the release and stamps the clock, burst or not.
    let clock = OutputClock::new(0);
    let before = output_sequence();
    clock.observe("text", 1);
    clock.observe("text", 2);
    // The sequence is process-wide, so parallel tests may bump it too.
    assert!(output_sequence() >= before + 2);
    assert_eq!(clock.silent_for(3), 1);
}

#[test]
fn muted_output_wakes_never_reach_the_watcher_but_page_reports_still_do() {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;
    let wake = Arc::new(Wake::new());
    assert!(!wake.output_muted());
    wake.mute_output();
    assert!(wake.output_muted());
    let ticks = Arc::new(AtomicUsize::new(0));
    let watcher = {
        let (wake, ticks) = (wake.clone(), ticks.clone());
        std::thread::spawn(move || {
            wake.wait();
            ticks.fetch_add(1, Ordering::SeqCst);
        })
    };
    for _ in 0..5 {
        wake.wake_output();
    }
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(ticks.load(Ordering::SeqCst), 0, "tokens must not wake a watcher that can no longer release");
    wake.wake();
    watcher.join().unwrap();
    assert_eq!(ticks.load(Ordering::SeqCst), 1, "a page report or shutdown still wakes it");
}

#[test]
fn a_settle_wait_ignores_tokens_and_ends_once_the_stream_settles() {
    use std::sync::Arc;
    let wake = Arc::new(Wake::new());
    let finished = Arc::new(AtomicBool::new(false));
    let quiet = Duration::from_millis(300);
    let settled = {
        let (wake, finished) = (wake.clone(), finished.clone());
        std::thread::spawn(move || {
            wake.wait_settle(quiet);
            finished.store(true, Ordering::SeqCst);
        })
    };
    // Tokens every 60 ms each start the quiet period over, so the wait outlives its first deadline.
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(60));
        wake.wake_output();
    }
    assert!(!finished.load(Ordering::SeqCst), "output extends the settle wait");
    // Once they stop, it ends one quiet period after the last token.
    settled.join().unwrap();
    assert!(finished.load(Ordering::SeqCst));

    // An urgent wake (page report or shutdown) ends it at once.
    let woke_early = Arc::new(AtomicBool::new(false));
    let urgent = {
        let (wake, woke_early) = (wake.clone(), woke_early.clone());
        std::thread::spawn(move || {
            wake.wait_settle(secs(30));
            woke_early.store(true, Ordering::SeqCst);
        })
    };
    std::thread::sleep(Duration::from_millis(20));
    wake.wake();
    let deadline = Instant::now() + secs(2);
    while !woke_early.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "an urgent wake ends the settle wait immediately");
        std::thread::sleep(Duration::from_millis(5));
    }
    urgent.join().unwrap();
}

#[test]
fn a_helper_that_never_updates_times_out_and_scheduling_goes_on() {
    assert!(HELPER_WAIT < crate::memory_release::MAIN_WAIT, "the helper gives up before the watcher withdraws the release");
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.sample(start + secs(8), plain(false, IDLE)), Release);
    // The helper timed out: a real GC runs without the re-arm, which counts as ran.
    assert_eq!(release_method(false, false, true, true, false), Ok(ReleaseMethod::Gc));
    let timed_out = Outcome::Ran { method: "gc", rearmed: false };
    assert!(combine(&[("main".into(), timed_out)]).ran());
    policy.ran(start + secs(8), Release, policy.output_sequence);
    assert_eq!(policy.at(start + secs(10), false, IDLE), NotArmed, "disarmed, not retried every tick");
    assert_eq!(pace(NotArmed, false), Pace::UntilWoken);
    // The next burst schedules normally, after MIN_INTERVAL.
    policy.at(start + secs(12), true, IDLE);
    policy.at(start + secs(14), false, IDLE);
    assert_eq!(policy.at(start + secs(20), false, IDLE), TooSoon);
    assert_eq!(policy.at(start + secs(8) + MIN_INTERVAL, false, IDLE), Release);
}

#[test]
fn suspension_requires_rearming_and_gc_covers_missing_suspend_spi() {
    assert_eq!(release_method(false, true, true, true, false), Ok(ReleaseMethod::Suspend));
    assert_eq!(release_method(false, true, true, false, false), Ok(ReleaseMethod::Suspend));
    assert_eq!(release_method(false, false, true, true, false), Ok(ReleaseMethod::Gc));
    assert_eq!(release_method(false, true, false, true, false), Ok(ReleaseMethod::Gc));
    assert_eq!(release_method(false, false, false, true, false), Ok(ReleaseMethod::Gc));
    assert_eq!(release_method(false, false, true, false, false), Err(Skip::HelperTimeout));
    assert_eq!(release_method(false, false, false, false, false), Err(Skip::NoSpi));
    assert_eq!(release_method(false, true, false, false, false), Err(Skip::NoSpi));
    assert_eq!(release_method(true, true, true, true, false), Err(Skip::Shutdown));
}

#[test]
fn a_helper_timeout_without_gc_stays_armed_for_retry() {
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.sample(start + secs(8), plain(false, IDLE)), Release);
    // No re-arm and no GC SPI: even a present suspend pair cannot count as a release.
    assert_eq!(release_method(false, false, true, false, false), Err(Skip::HelperTimeout));
    let skipped = Outcome::Skipped(Skip::HelperTimeout);
    assert!(!combine(&[("main".into(), skipped)]).ran());
    assert_eq!(policy.finish(start + secs(8), Release, skipped), Pace::Tick);
    assert!(policy.last_release.is_none());
    assert_eq!(policy.sample(start + secs(10), plain(false, IDLE)), Release);
    policy.ran(start + secs(10), Release, policy.output_sequence);
    assert_eq!(policy.at(start + secs(12), false, IDLE), NotArmed);
}

#[test]
fn a_busy_registry_defers_without_blocking_and_retries_when_readable() {
    let registry = Mutex::new(false);
    let held = registry.lock().unwrap();
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.at(start, true, IDLE);
    policy.at(start + secs(2), false, IDLE);
    assert_eq!(policy.sample(start + secs(8), plain(false, IDLE)), Release);
    // The same thread still holds the mutex: a blocking read could never return here.
    let streaming = registry_snapshot(&registry, |streaming| *streaming);
    assert_eq!(streaming, None);
    let skip = release_scope(false, false, streaming, Foreground::Idle, IDLE, IDLE).unwrap_err();
    assert_eq!(release_scope(false, true, streaming, Foreground::Idle, IDLE, IDLE), Err(skip));
    assert_eq!(policy.finish(start + secs(8), Release, Outcome::Skipped(skip)), Pace::Tick);
    assert!(policy.last_release.is_none());
    drop(held);
    let streaming = registry_snapshot(&registry, |streaming| *streaming);
    assert_eq!(streaming, Some(false));
    assert_eq!(release_scope(false, false, streaming, Foreground::Idle, IDLE, IDLE), Ok(false));
    assert_eq!(policy.sample(start + secs(10), plain(false, IDLE)), Release);
}

#[test]
fn permanent_missing_spi_allows_one_attempt_then_sleeps_despite_new_activity() {
    for background in [false, true] {
        let mut policy = Policy::default();
        let start = Instant::now();
        policy.sample(start, shown(true, Foreground::Active, false));
        policy.sample(start + secs(2), shown(background, Foreground::Idle, false));
        let decision = policy.sample(start + secs(8), shown(background, Foreground::Idle, false));
        assert_eq!(decision, if background { ReleaseBackground } else { Release });
        // The caller emits the JS cache shed for this first attempt before discovering NoSpi.
        let unavailable = Outcome::Skipped(Skip::NoSpi);
        assert_eq!(policy.finish(start + secs(8), decision, unavailable), Pace::UntilWoken);
        assert!(policy.last_release.is_none(), "a JS shed alone is not a native release");
        // Nothing output could arm is left, so output stops waking the watcher for good.
        assert!(WAKE.output_muted(), "missing SPI mutes output wakes");
        for (step, signals) in [
            shown(false, Foreground::Idle, false),
            shown(true, Foreground::Active, true),
            shown(true, Foreground::Idle, false),
            shown(false, Foreground::Idle, true),
        ]
        .into_iter()
        .enumerate()
        {
            let decision = policy.sample(start + secs(20 + step as u64 * 20), signals);
            assert_eq!(decision, NotArmed);
            assert_eq!(pace(decision, signals.streaming), Pace::UntilWoken);
        }
    }
}

#[test]
fn a_transient_skip_is_not_hidden_by_another_views_missing_spi() {
    let unavailable = Outcome::Skipped(Skip::NoSpi);
    let ran = Outcome::Ran { method: "suspend", rearmed: true };
    for skip in [Skip::HelperTimeout, Skip::Expired, Skip::NoView, Skip::Webview, Skip::Visible] {
        let retry = Outcome::Skipped(skip);
        for outcomes in [
            vec![("a".into(), unavailable), ("main".into(), retry)],
            vec![("main".into(), retry), ("a".into(), unavailable)],
        ] {
            assert_eq!(combine(&outcomes), retry);
            let mut policy = Policy::default();
            let start = Instant::now();
            policy.at(start, true, IDLE);
            policy.at(start + secs(2), false, IDLE);
            assert_eq!(policy.finish(start + secs(8), Release, combine(&outcomes)), Pace::Tick);
            assert_eq!(policy.sample(start + secs(10), plain(false, IDLE)), Release);
        }
    }
    assert_eq!(combine(&[("a".into(), unavailable), ("main".into(), unavailable)]), unavailable);
    assert_eq!(combine(&[("a".into(), unavailable), ("main".into(), ran)]), ran);
}

#[test]
fn the_main_thread_and_the_watcher_never_both_settle_a_release() {
    let late = Handoff::default();
    assert!(late.expire());
    assert!(late.expired());
    assert!(!late.claim(), "a withdrawn release never runs");
    let started = Handoff::default();
    assert!(started.claim());
    assert!(!started.expire(), "a release the main thread started is waited for");
    assert!(!started.expired());
    assert!(!started.claim());
}

#[test]
fn main_only_timeout_never_collects_the_process_pool() {
    let main_only = release_scope(false, false, Some(true), Foreground::Idle, IDLE, IDLE).unwrap();
    assert!(main_only, "hidden output narrows even a quiet release before pre-grace GC");
    assert!(!pool_gc_allowed(false, main_only), "no pool GC during the grace period");
    let skipped = Outcome::Skipped(release_method(false, false, true, true, main_only).unwrap_err());
    assert_eq!(skipped, Outcome::Skipped(Skip::HelperTimeout));
    assert!(!skipped.ran());
    assert_eq!(release_method(false, true, false, true, true), Err(Skip::HelperTimeout));
    assert_eq!(release_method(false, false, false, true, true), Err(Skip::HelperTimeout));
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.sample(start, plain(true, IDLE));
    policy.finish(start, ReleaseBackground, skipped);
    assert!(policy.armed);
    assert!(policy.last_release.is_none());
}

#[test]
fn full_pool_and_rearmed_main_view_releases_keep_their_eligible_methods() {
    assert!(pool_gc_allowed(false, false), "full releases can pre-collect without rearming");
    assert!(!pool_gc_allowed(true, false));
    assert_eq!(release_method(false, false, true, true, false), Ok(ReleaseMethod::Gc));
    assert_eq!(release_method(false, true, true, true, false), Ok(ReleaseMethod::Suspend));
    assert_eq!(release_method(false, true, true, true, true), Ok(ReleaseMethod::Suspend));
    assert!(!pool_gc_allowed(false, true), "scoped suspension must not also collect sibling views");
}

#[test]
fn failed_releases_back_off_exponentially_and_cap_the_delay() {
    for background in [false, true] {
        let mut policy = Policy::default();
        let start = Instant::now();
        let signals = Signals { output_sequence: u64::from(!background), ..shown(background, Foreground::Idle, true) };
        policy.sample(start, signals);
        let idle = Signals { switched: false, ..signals };
        let mut now = start + QUIET;
        for multiplier in [1, 2, 4, 8, 8] {
            let expected = if background { ReleaseBackground } else { Release };
            assert_eq!(policy.sample(now, idle), expected);
            policy.finish(now, expected, Outcome::Skipped(Skip::HelperTimeout));
            let next = now + TICK * multiplier;
            assert_ne!(policy.sample(next - Duration::from_millis(1), idle), expected);
            assert_eq!(policy.sample(next, idle), expected);
            now = next;
        }
        if background {
            assert!(policy.output_sequence >= 16);
        }
    }
}

#[test]
fn failed_releases_stop_after_six_attempts_until_real_activity() {
    let mut policy = Policy::default();
    let start = Instant::now();
    let idle = shown(true, Foreground::Idle, false);
    policy.sample(start, idle);
    for attempt in 0..6 {
        let now = start + secs(100 * (attempt + 1));
        assert_eq!(policy.sample(now, idle), ReleaseBackground);
        let next = policy.finish(now, ReleaseBackground, Outcome::Skipped(Skip::HelperTimeout));
        // The sixth failure ends the episode; with the stream still running, the watcher waits it out.
        assert_eq!(next, if attempt == 5 { Pace::UntilSettled } else { Pace::Tick });
    }
    // Ongoing stream output and user input do not reset exhausted retries, and no longer tick the
    // watcher: it waits for the stream to settle (`wait_settle`) instead.
    for signals in [idle, idle, Signals { typing_idle: Duration::ZERO, ..idle }, Signals { pointer_idle: Duration::ZERO, ..idle }] {
        let decision = policy.sample(start + secs(10_000), signals);
        assert_eq!(decision, RetryExhausted);
        assert_eq!(pace(decision, true), Pace::UntilSettled);
    }
    // The stream ending is the state change the settle wait wakes for: it resets the budget and
    // settles for the quiet release.
    let quiet = shown(false, Foreground::Idle, false);
    assert_eq!(policy.sample(start + secs(10_001), quiet), Settling);
    assert_eq!(policy.sample(start + secs(10_001) + QUIET, quiet), Release);
}

#[test]
fn new_output_resets_retry_backoff() {
    let mut policy = Policy::default();
    let start = Instant::now();
    let idle = Signals { output_sequence: 1, ..shown(false, Foreground::Idle, true) };
    policy.tick(start, idle);
    let idle = Signals { switched: false, ..idle };
    for at in [5, 7, 11, 19] {
        assert_eq!(policy.tick(start + secs(at), idle), Release);
        policy.finish(start + secs(at), Release, Outcome::Skipped(Skip::HelperTimeout));
    }
    assert_eq!(policy.tick(start + secs(20), idle), RetryBackoff);
    // New output restarts QUIET and the retry budget, even before the old backoff expires.
    let output = Signals { output_sequence: 2, ..idle };
    assert_eq!(policy.tick(start + secs(20), output), Settling);
    assert_eq!(policy.tick(start + secs(25), output), Release);
    policy.finish(start + secs(25), Release, Outcome::Skipped(Skip::HelperTimeout));
    assert_eq!(policy.tick(start + secs(27), output), Release);
}

#[test]
fn foreground_transitions_reset_exhausted_retries() {
    for switched in [false, true] {
        let mut policy = Policy::default();
        let start = Instant::now();
        let idle = shown(true, Foreground::Idle, false);
        policy.sample(start, idle);
        for attempt in 0..6 {
            let now = start + secs(100 * (attempt + 1));
            assert_eq!(policy.sample(now, idle), ReleaseBackground);
            policy.finish(now, ReleaseBackground, Outcome::Skipped(Skip::Expired));
        }
        let active = shown(true, Foreground::Active, switched);
        let now = start + secs(1_000);
        policy.sample(now, active);
        assert_eq!(policy.sample(now + secs(1), idle), Settling);
        assert_eq!(policy.sample(now + secs(1) + QUIET, idle), ReleaseBackground);
    }
}

#[test]
fn an_in_flight_helper_reserves_its_label_until_the_timer_finishes() {
    use std::cell::Cell;
    use std::rc::Rc;
    let mut pending = HashMap::new();
    let first = Rc::new(Cell::new(Some(1)));
    assert!(reserve_helper(&mut pending, "main", first.clone()));
    assert!(!reserve_helper(&mut pending, "main", Rc::new(Cell::new(Some(2)))));
    assert_eq!(first.take(), Some(1), "the in-flight job was not replaced");
    // Callback completion or eviction takes the job, but the timer still owns the label.
    assert!(!reserve_helper(&mut pending, "main", Rc::new(Cell::new(Some(3)))));
    assert!(reserve_helper(&mut pending, "browser", Rc::new(Cell::new(Some(4)))));
    pending.remove("main"); // The original timeout is serviced on the main thread.
    assert!(reserve_helper(&mut pending, "main", Rc::new(Cell::new(Some(5)))));
    assert_eq!(pending["browser"].take(), Some(4), "a sibling's slot is independent");
}

#[test]
fn eviction_removes_only_the_closed_views_helper_and_disposes_it() {
    let mut helpers = HashMap::from([("main".to_owned(), 1), ("browser".to_owned(), 2)]);
    let mut disposed = Vec::new();
    evict_label(&mut helpers, "browser", |helper| disposed.push(helper));
    assert_eq!(helpers.len(), 1);
    assert_eq!(helpers.get("main"), Some(&1));
    assert!(!helpers.contains_key("browser"));
    assert_eq!(disposed, [2]);
    evict_label(&mut helpers, "browser", |helper| disposed.push(helper));
    assert_eq!(disposed, [2]);
}

#[test]
fn shutdown_before_or_during_attempt_prevents_suspend() {
    use std::sync::atomic::AtomicU8;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stage {
        BeforeAttempt,
        DuringGrace,
        InScopeCheck,
        BeforeHelperAttach,
        BeforeSuspend,
    }

    for stage in [
        Stage::BeforeAttempt,
        Stage::DuringGrace,
        Stage::InScopeCheck,
        Stage::BeforeHelperAttach,
        Stage::BeforeSuspend,
    ] {
        let shutdown = AtomicU8::new(u8::from(stage == Stage::BeforeAttempt));
        let mut shed_ran = false;
        let mut helper_attached = false;
        let mut suspended = false;
        let is_shutting_down = || shutdown.load(Ordering::SeqCst) != 0;

        let (_, outcomes) = run_attempt(
            false,
            is_shutting_down,
            || shed_ran = true,
            || {
                if stage == Stage::DuringGrace {
                    shutdown.store(1, Ordering::SeqCst);
                }
            },
            |bg| {
                if stage == Stage::InScopeCheck {
                    shutdown.store(1, Ordering::SeqCst);
                }
                release_scope(is_shutting_down(), bg, Some(false), Foreground::Idle, IDLE, IDLE)
            },
            |bg| {
                if stage == Stage::BeforeHelperAttach {
                    shutdown.store(1, Ordering::SeqCst);
                }
                if let Some(skip) = hold_reason(is_shutting_down(), bg, Foreground::Idle, IDLE, IDLE) {
                    return vec![("main".into(), Outcome::Skipped(skip))];
                }
                helper_attached = true;
                if stage == Stage::BeforeSuspend {
                    shutdown.store(2, Ordering::SeqCst);
                }
                let outcome = match release_method(is_shutting_down(), true, true, true, bg) {
                    Ok(ReleaseMethod::Suspend) => {
                        suspended = true;
                        Outcome::Ran { method: "suspend", rearmed: true }
                    }
                    Ok(ReleaseMethod::Gc) => Outcome::Ran { method: "gc", rearmed: false },
                    Err(skip) => Outcome::Skipped(skip),
                };
                vec![("main".into(), outcome)]
            },
        );
        let combined = combine(&outcomes);
        assert_eq!(combined, Outcome::Skipped(Skip::Shutdown));
        assert!(!suspended, "suspend never runs once shutdown is set");
        if stage == Stage::BeforeAttempt {
            assert!(!shed_ran, "shutdown before attempt skips shedding too");
        }
        if matches!(stage, Stage::BeforeAttempt | Stage::DuringGrace | Stage::InScopeCheck | Stage::BeforeHelperAttach) {
            assert!(!helper_attached, "shutdown before helper attach never attaches the helper");
        }
        let mut policy = Policy::default();
        let now = Instant::now();
        policy.at(now, true, IDLE);
        assert_eq!(policy.finish(now + secs(8), Release, combined), Pace::UntilWoken);
    }
}

#[test]
fn repeated_helper_timeouts_back_off_monotonically_to_max_attempts_despite_continuous_output() {
    let mut policy = Policy::default();
    let start = Instant::now();
    let mut attempt_times = Vec::new();

    for second in 0..=140 {
        let now = start + secs(second);
        let signals = Signals { output_sequence: second + 1, ..shown(true, Foreground::Idle, false) };
        let decision = policy.tick(now, signals);
        match decision {
            ReleaseBackground => {
                attempt_times.push(now);
                let next = policy.finish(now, ReleaseBackground, Outcome::Skipped(Skip::HelperTimeout));
                let expected_pace = if attempt_times.len() == MAX_ATTEMPTS as usize { Pace::UntilSettled } else { Pace::Tick };
                assert_eq!(next, expected_pace);
            }
            Settling => assert!(attempt_times.is_empty()),
            RetryBackoff => assert!(attempt_times.len() < MAX_ATTEMPTS as usize),
            RetryExhausted => assert_eq!(attempt_times.len(), MAX_ATTEMPTS as usize),
            other => panic!("unexpected decision {other:?} at {second}s"),
        }
    }

    assert_eq!(attempt_times.len(), MAX_ATTEMPTS as usize);
    let delays: Vec<Duration> = attempt_times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(delays, vec![secs(2), secs(4), secs(8), secs(16), secs(16)]);
    assert!(delays.windows(2).all(|pair| pair[0] <= pair[1]), "backoff delays must be monotonically non-decreasing");

    // A succeeding release mid-episode resets failed_attempts and retry_at.
    let mut recovering = Policy::default();
    recovering.sample(start, shown(true, Foreground::Idle, false));
    for at in [5, 7, 11] {
        assert_eq!(recovering.sample(start + secs(at), shown(true, Foreground::Idle, false)), ReleaseBackground);
        recovering.finish(start + secs(at), ReleaseBackground, Outcome::Skipped(Skip::HelperTimeout));
    }
    assert_eq!(recovering.failed_attempts, 3);
    assert!(recovering.retry_at.is_some());
    assert_eq!(recovering.sample(start + secs(19), shown(true, Foreground::Idle, false)), ReleaseBackground);
    recovering.finish(start + secs(19), ReleaseBackground, Outcome::Ran { method: "suspend", rearmed: true });
    assert_eq!(recovering.failed_attempts, 0);
    assert!(recovering.retry_at.is_none());
}

#[test]
fn a_page_on_screen_never_suspends_so_the_window_does_not_flash_white() {
    // Visible, re-armed, suspend SPI present: GC when the scope allows it, never suspension.
    assert_eq!(page_release_method(true, false, true, true, true, false), Ok(ReleaseMethod::Gc));
    // Visible and main-only (no pool GC): wait until the window is hidden or covered.
    assert_eq!(page_release_method(true, false, true, true, true, true), Err(Skip::Visible));
    assert_eq!(page_release_method(true, false, true, true, false, false), Err(Skip::Visible));
    assert_eq!(page_release_method(true, true, true, true, true, false), Err(Skip::Shutdown));
    // Hidden or covered: unchanged.
    assert_eq!(page_release_method(false, false, true, true, true, false), Ok(ReleaseMethod::Suspend));
    assert_eq!(page_release_method(false, false, true, true, true, true), Ok(ReleaseMethod::Suspend));
    assert_eq!(page_release_method(false, false, false, true, true, false), Ok(ReleaseMethod::Gc));
}
