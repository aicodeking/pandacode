//! Unit tests for watcher pacing/wakes, release scope & SPI selection, shutdown and retry backoff.

use super::super::pace::Wake;
use super::*;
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
fn quiet_release_is_held_off_if_output_resumes_before_the_main_thread_check() {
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
    let ran = Outcome::Ran(ReleaseMethod::PoolGc);
    let busy = Outcome::Skipped(Skip::Audible);
    assert_eq!(combine(&[]), Outcome::Skipped(Skip::NoView));
    assert_eq!(combine(&[("a".into(), busy), ("main".into(), ran)]), ran);
    assert_eq!(combine(&[("a".into(), busy), ("b".into(), Outcome::Skipped(Skip::Expired))]), busy);
    assert_eq!(ran.to_string(), "ran(PoolGc)");
    assert_eq!(Outcome::Ran(ReleaseMethod::CacheOnly).to_string(), "ran(CacheOnly)");
    assert_eq!(busy.to_string(), "skipped(Audible)");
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
fn only_all_views_releases_collect_the_pool_and_missing_gc_still_releases() {
    use ReleaseMethod::*;
    // (gc SPI present, main-only) -> method. Shutdown wins over everything.
    for (gc, main_only, method) in [(true, false, PoolGc), (false, false, CacheOnly), (true, true, CacheOnly), (false, true, CacheOnly)] {
        assert_eq!(release_method(false, gc, main_only), Ok(method), "gc={gc} main_only={main_only}");
        assert_eq!(release_method(true, gc, main_only), Err(Skip::Shutdown));
        assert_eq!(pool_gc_allowed(false, main_only), !main_only);
        assert!(!pool_gc_allowed(true, main_only));
        assert!(Outcome::Ran(method).ran());
    }
}

#[test]
fn a_release_without_pool_gc_completes_in_both_scopes_instead_of_retrying() {
    for background in [false, true] {
        let mut policy = Policy::default();
        let start = Instant::now();
        policy.sample(start, shown(true, Foreground::Active, false));
        policy.sample(start + secs(2), shown(background, Foreground::Idle, false));
        let decision = policy.sample(start + secs(8), shown(background, Foreground::Idle, false));
        assert_eq!(decision, if background { ReleaseBackground } else { Release });
        // WebKit without the GC SPI (all views), or a main-only release with it: the shed, cache
        // drop and native cleanup ran.
        let ran = combine(&[("main".into(), Outcome::Ran(release_method(false, background, background).unwrap()))]);
        assert_eq!(ran, Outcome::Ran(ReleaseMethod::CacheOnly));
        assert_eq!(policy.finish(start + secs(8), decision, ran), Pace::Tick);
        assert_eq!(policy.last_release, Some((start + secs(8), decision)), "committed, starting the cooldown");
        assert_eq!(policy.failed_attempts, 0);
        assert!(policy.retry_at.is_none(), "no retry of a completed release");
        let same_output = Signals { output_sequence: policy.output_sequence, ..shown(background, Foreground::Idle, false) };
        let next = policy.sample(start + secs(10), same_output);
        assert_eq!(next, if background { Background } else { NotArmed }, "no second release for the same output");
        // Later output arms the next release as usual: a missing GC never stops the watcher.
        policy.sample(start + secs(40), shown(true, Foreground::Active, false));
        policy.sample(start + secs(42), shown(false, Foreground::Idle, false));
        assert_eq!(policy.sample(start + secs(42) + QUIET, shown(false, Foreground::Idle, false)), Release);
    }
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
fn a_transient_skip_is_not_hidden_by_another_views_occlusion() {
    let occluded = Outcome::Skipped(Skip::Occluded);
    let ran = Outcome::Ran(ReleaseMethod::PoolGc);
    for skip in [Skip::Expired, Skip::NoView, Skip::Webview, Skip::Visible, Skip::Audible] {
        let retry = Outcome::Skipped(skip);
        for outcomes in [
            vec![("a".into(), occluded), ("main".into(), retry)],
            vec![("main".into(), retry), ("a".into(), occluded)],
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
    assert_eq!(combine(&[("a".into(), occluded), ("main".into(), ran)]), ran);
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
fn hidden_output_during_the_grace_keeps_pool_gc_out_of_the_release() {
    let main_only = release_scope(false, false, Some(true), Foreground::Idle, IDLE, IDLE).unwrap();
    assert!(main_only, "hidden output narrows even a quiet release before pre-grace GC");
    assert!(!pool_gc_allowed(false, main_only), "no pool GC during the grace period");
    assert_eq!(release_method(false, true, main_only), Ok(ReleaseMethod::CacheOnly));
    let mut policy = Policy::default();
    let start = Instant::now();
    policy.sample(start, plain(true, IDLE));
    assert_eq!(policy.finish(start, ReleaseBackground, Outcome::Ran(ReleaseMethod::CacheOnly)), Pace::Tick);
    assert_eq!(policy.last_release, Some((start, ReleaseBackground)));
    assert_eq!(policy.failed_attempts, 0);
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
            policy.finish(now, expected, Outcome::Skipped(Skip::Expired));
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
        let next = policy.finish(now, ReleaseBackground, Outcome::Skipped(Skip::Expired));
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
        policy.finish(start + secs(at), Release, Outcome::Skipped(Skip::Expired));
    }
    assert_eq!(policy.tick(start + secs(20), idle), RetryBackoff);
    // New output restarts QUIET and the retry budget, even before the old backoff expires.
    let output = Signals { output_sequence: 2, ..idle };
    assert_eq!(policy.tick(start + secs(20), output), Settling);
    assert_eq!(policy.tick(start + secs(25), output), Release);
    policy.finish(start + secs(25), Release, Outcome::Skipped(Skip::Expired));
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
fn shutdown_before_or_during_attempt_prevents_any_webkit_call() {
    use std::sync::atomic::AtomicU8;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stage {
        BeforeAttempt,
        DuringGrace,
        InScopeCheck,
        OnMainThread,
        BeforeSpi,
    }

    for stage in [
        Stage::BeforeAttempt,
        Stage::DuringGrace,
        Stage::InScopeCheck,
        Stage::OnMainThread,
        Stage::BeforeSpi,
    ] {
        let shutdown = AtomicU8::new(u8::from(stage == Stage::BeforeAttempt));
        let mut shed_ran = false;
        let mut checked = false;
        let mut sent = false;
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
                if stage == Stage::OnMainThread {
                    shutdown.store(1, Ordering::SeqCst);
                }
                if let Some(skip) = hold_reason(is_shutting_down(), bg, Foreground::Idle, IDLE, IDLE) {
                    return vec![("main".into(), Outcome::Skipped(skip))];
                }
                checked = true;
                if stage == Stage::BeforeSpi {
                    shutdown.store(2, Ordering::SeqCst);
                }
                let outcome = match release_method(is_shutting_down(), true, bg) {
                    Ok(method) => {
                        sent = true;
                        Outcome::Ran(method)
                    }
                    Err(skip) => Outcome::Skipped(skip),
                };
                vec![("main".into(), outcome)]
            },
        );
        let combined = combine(&outcomes);
        assert_eq!(combined, Outcome::Skipped(Skip::Shutdown));
        assert!(!sent, "no GC or cache drop is sent once shutdown is set");
        if stage == Stage::BeforeAttempt {
            assert!(!shed_ran, "shutdown before attempt skips shedding too");
        }
        if stage != Stage::BeforeSpi {
            assert!(!checked, "shutdown before the main-thread check stops there");
        }
        let mut policy = Policy::default();
        let now = Instant::now();
        policy.at(now, true, IDLE);
        assert_eq!(policy.finish(now + secs(8), Release, combined), Pace::UntilWoken);
    }
}

#[test]
fn repeated_failures_back_off_monotonically_to_max_attempts_despite_continuous_output() {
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
                let next = policy.finish(now, ReleaseBackground, Outcome::Skipped(Skip::Expired));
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
        recovering.finish(start + secs(at), ReleaseBackground, Outcome::Skipped(Skip::Expired));
    }
    assert_eq!(recovering.failed_attempts, 3);
    assert!(recovering.retry_at.is_some());
    assert_eq!(recovering.sample(start + secs(19), shown(true, Foreground::Idle, false)), ReleaseBackground);
    recovering.finish(start + secs(19), ReleaseBackground, Outcome::Ran(ReleaseMethod::CacheOnly));
    assert_eq!(recovering.failed_attempts, 0);
    assert!(recovering.retry_at.is_none());
}
