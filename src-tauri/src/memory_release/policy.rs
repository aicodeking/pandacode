//! The idle memory release's pure policy: the output clock, the page's reports, when to
//! release and what holds a release off. No platform calls; everything here is unit tested.
// macOS builds still enforce dead_code and unused_imports on every item here; other
// platforms compile this module only to run the cross-platform `policy_tests`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

mod attempt;
mod pace;

pub(super) use attempt::{
    combine, evict_label, page_release_method, pool_gc_allowed, release_scope, reserve_helper, run_attempt, view_can_release, Outcome,
    ReleaseMethod, Skip,
};
#[cfg(test)]
use attempt::{hold_reason, release_method};
pub(super) use pace::{pace, pointer_idle_with, typing_idle_with, Handoff, Pace, OCCLUDED_TICK, WAKE};
#[cfg(test)]
use pace::POINTER_EVENTS;

use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long agent streams must be quiet before memory is released.
const QUIET: Duration = Duration::from_secs(5);
/// How long visible activity must be quiet while hidden streams keep running.
const BACKGROUND_QUIET: Duration = Duration::from_secs(3);
/// A completed turn has already left the registry. Give its final UI updates time to settle.
const FINISHED_TURN_QUIET: Duration = Duration::from_secs(3);
/// How often the idle watcher looks: cheap (one registry lock), and coarse enough to stay asleep.
pub(super) const TICK: Duration = Duration::from_secs(2);
/// A stream counts as active when it sent anything this recently (about one tick).
pub(crate) const ACTIVE_WITHIN: Duration = TICK;
/// Cooldown for full releases and the first background release in a burst.
const MIN_INTERVAL: Duration = Duration::from_secs(20);
/// Cooldown for a follow-up to background output, including after the last turn finishes.
pub(super) const BACKGROUND_FOLLOWUP_INTERVAL: Duration = Duration::from_secs(6);
/// Maximum number of background follow-up releases in a single hidden streaming burst.
const BACKGROUND_FOLLOWUPS: u8 = 2;
/// Bound failed releases per idle episode; retries wait 1, 2, 4, 8, 8 ticks.
const MAX_ATTEMPTS: u32 = 6;
const MAX_BACKOFF_SHIFT: u32 = 3;
/// A key press, mouse-button press or scroll-wheel event this recent means the user is at the
/// window: the release (a synchronous GC) waits. Two clocks count, and either holds it off: the
/// HID clocks (hardware keys, clicks and scrolls, wherever focus is) and the page's own last
/// trusted keydown, input, pointerdown or wheel (`Reported::input_idle`), which also sees typing
/// that never passes the HID system (Screen Sharing, text expanders, Switch Control). Pointer
/// moves count in neither.
const TYPING_WITHIN: Duration = Duration::from_secs(2);
/// How long a release waits for the helper web view's activity-state update after attaching it.
/// A minimised or occluded window may never deliver it; the helper is then detached and the
/// all-views release falls back to JavaScript GC. Main-only releases stay armed for a retry.
/// Shorter than `MAIN_WAIT`, so the watcher never withdraws it first.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) const HELPER_WAIT: Duration = Duration::from_secs(1);
/// The longest page input age a report may carry; older input is as good as none.
const MAX_INPUT_AGE_MS: f64 = 86_400_000.0;
/// Bounds on a report: more ids than any window shows, or longer ids than PandaCode makes, are refused.
const MAX_VISIBLE: usize = 64;
const MAX_ID_LEN: usize = 256;

/// Agent event kinds that are not output: the subagent heartbeat (only the team watchdog's
/// silence clock reads it) and run metadata. They never mark a stream as active, so a run that
/// keeps sending them while its output has ended still lets the release land.
const NOT_OUTPUT: [&str; 4] = [crate::providers::HEARTBEAT, "usage", "session", "commands_changed"];

// A generation survives run removal, and also distinguishes output in the same millisecond.
static OUTPUT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn output_sequence() -> u64 {
    OUTPUT_SEQUENCE.load(Ordering::SeqCst)
}

/// When a run last produced output (model text, tools, turn events) and its kind, for the idle
/// watcher. Separate from the run's `last_event`, which heartbeats, answered approvals and
/// wake-from-sleep also refresh so the team watchdog keeps a live turn.
#[derive(Debug)]
pub(crate) struct OutputClock {
    at_ms: AtomicI64,
    kind: Mutex<String>,
}

impl OutputClock {
    /// A clock started at `now_ms` by the run's start.
    pub(crate) fn new(now_ms: i64) -> Self {
        Self { at_ms: AtomicI64::new(now_ms), kind: Mutex::new("start".into()) }
    }

    /// Stamps `now_ms` when `kind` is output; non-output kinds leave the clock alone.
    pub(crate) fn observe(&self, kind: &str, now_ms: i64) {
        if NOT_OUTPUT.contains(&kind) {
            return;
        }
        let previous = self.at_ms.swap(now_ms, Ordering::SeqCst);
        let mut last = self.kind.lock().unwrap_or_else(|poison| poison.into_inner());
        let first_output = *last == "start";
        if *last != kind {
            last.clear();
            last.push_str(kind);
        }
        drop(last);
        OUTPUT_SEQUENCE.fetch_add(1, Ordering::SeqCst);
        // Output arms the release, but only a burst's first output wakes an idle watcher: while a
        // burst continues the watcher is already ticking, or waiting the stream out, so a wake per
        // token would only cost it a registry lock and HID queries.
        if opens_burst(if first_output { None } else { Some(previous) }, now_ms) {
            WAKE.wake_output();
        }
    }

    pub(crate) fn silent_for(&self, now_ms: i64) -> i64 {
        now_ms.saturating_sub(self.at_ms.load(Ordering::SeqCst))
    }

    /// The kind of the last event that stamped the clock.
    pub(crate) fn last_kind(&self) -> String {
        self.kind.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }
}

/// Whether an output event opens a burst, so it should wake an idle watcher: it is the run's
/// first output (`previous_at_ms` is None), or its first since `ACTIVE_WITHIN`. A token inside a
/// burst does not: the watcher only sleeps with nothing armed, which means its last look saw no
/// stream, so any later token is a burst's first for its run.
fn opens_burst(previous_at_ms: Option<i64>, now_ms: i64) -> bool {
    previous_at_ms.is_none_or(|previous| now_ms.saturating_sub(previous) >= ACTIVE_WITHIN.as_millis() as i64)
}

/// What the watcher sees on one tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Activity {
    /// An agent stream sent output within `ACTIVE_WITHIN`; the kind of its latest output event.
    Streaming(String),
    /// No stream event within `ACTIVE_WITHIN` (or no agent at all).
    Quiet,
    /// The app is shutting down: the watcher stops.
    Stopped,
}

/// The main-thread recheck must never wait for send preparation's registry/database work.
/// Busy or poisoned registries are unknown, so `release_scope` defers the release.
pub(super) fn registry_snapshot<T, R>(registry: &Mutex<T>, read: impl FnOnce(&T) -> R) -> Option<R> {
    let agents = registry.try_lock().ok()?;
    Some(read(&agents))
}

/// What is on screen in the main window, from the page's last report and the agent registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Foreground {
    /// The page never reported (or the registry could not be read): only the quiet path runs.
    Unknown,
    /// A visible thread streams, or the page reported a switch or a streaming paint within `ACTIVE_WITHIN`.
    Active,
    /// Nothing on screen streams or changed within `ACTIVE_WITHIN`.
    Idle,
}

/// The page's reports, kept between ticks.
#[derive(Debug, Default)]
pub(super) struct Reported {
    /// Thread ids on screen in the main window; None until the first report.
    visible: Option<Vec<String>>,
    /// Last non-empty `visible` set; preserved across hides so uncovering the same thread is not a switch.
    last_shown: Option<Vec<String>>,
    /// When the page last reported a visible thread switch or streaming text painting.
    active_at: Option<Instant>,
    /// Visible threads switched to a different non-empty set since the watcher last looked.
    switched: bool,
    /// Visible threads became empty or the document hid since the watcher last looked.
    hid: bool,
    /// Whether the page's last report said `document.hidden` was true.
    hidden: bool,
    /// When the page last saw trusted input (keydown, input, pointerdown, wheel), from its reports.
    input_at: Option<Instant>,
}

#[derive(serde::Deserialize)]
struct Report {
    #[serde(default)]
    visible: Vec<String>,
    #[serde(default)]
    painting: bool,
    #[serde(default)]
    hidden: bool,
    /// Milliseconds since the page's last trusted input; absent or null when it saw none.
    #[serde(default, rename = "inputMs")]
    input_ms: Option<f64>,
}

impl Reported {
    /// Takes one report. The first only says what is shown: launch alone never arms a release.
    pub(super) fn note(&mut self, payload: &str, now: Instant) -> Result<(), String> {
        let report: Report = serde_json::from_str(payload).map_err(|error| format!("unreadable report: {error}"))?;
        if report.visible.len() > MAX_VISIBLE || report.visible.iter().any(|id| id.len() > MAX_ID_LEN) {
            return Err(format!("report refused: {} ids", report.visible.len()));
        }
        if let Some(ms) = report.input_ms {
            if !ms.is_finite() || ms < 0.0 {
                return Err(format!("report refused: input age {ms}"));
            }
            let at = now.checked_sub(Duration::from_secs_f64(ms.min(MAX_INPUT_AGE_MS) / 1_000.0));
            if at.is_some_and(|at| self.input_at.is_none_or(|last| at > last)) {
                self.input_at = at;
            }
        }
        let mut visible = if report.hidden { Vec::new() } else { report.visible };
        visible.sort_unstable();
        visible.dedup();
        let first = self.visible.is_none();
        let was_shown = self.visible.as_ref().is_some_and(|shown| !shown.is_empty());
        let switched = !first && !visible.is_empty() && self.last_shown.as_ref() != Some(&visible);
        let hid = !first && ((was_shown && visible.is_empty()) || (report.hidden && !self.hidden));
        let unhid = !first && self.hidden && !report.hidden;
        if !visible.is_empty() {
            self.last_shown = Some(visible.clone());
        }
        self.hidden = report.hidden;
        if switched {
            self.switched = true;
        }
        if hid {
            self.hid = true;
        }
        let visible_paint = report.painting && !visible.is_empty();
        if switched || visible_paint {
            self.active_at = Some(now);
        }
        if switched || hid || unhid || visible_paint {
            // A switch, visible paint or visibility change after output can arm or release: an idle watcher wakes for it.
            WAKE.wake();
        }
        self.visible = Some(visible);
        Ok(())
    }

    /// Time since the page last saw trusted input; `Duration::MAX` when it never reported any.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn input_idle(&self, now: Instant) -> Duration {
        self.input_at.map_or(Duration::MAX, |at| now.saturating_duration_since(at))
    }

    /// What is on screen at `now`; `streaming` is the set of threads that sent output within
    /// `ACTIVE_WITHIN` (None: the registry could not be read, so nothing counts as idle).
    pub(super) fn foreground(&self, now: Instant, streaming: Option<&HashSet<String>>) -> Foreground {
        let Some(visible) = &self.visible else { return Foreground::Unknown };
        let Some(streaming) = streaming else { return Foreground::Active };
        let recent = self.switched || self.active_at.is_some_and(|at| now.saturating_duration_since(at) < ACTIVE_WITHIN);
        if recent || visible.iter().any(|id| streaming.contains(id)) {
            Foreground::Active
        } else {
            Foreground::Idle
        }
    }

    /// Whether visible threads switched to a different non-empty set since the last call.
    pub(super) fn take_switched(&mut self) -> bool {
        std::mem::take(&mut self.switched)
    }

    /// Whether visible threads became empty or the document hid since the last call.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn take_hid(&mut self) -> bool {
        std::mem::take(&mut self.hid)
    }

    /// Whether the page's latest report marked the document hidden.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn is_hidden(&self) -> bool {
        self.hidden
    }
}

static REPORTED: Mutex<Reported> = Mutex::new(Reported {
    visible: None,
    last_shown: None,
    active_at: None,
    switched: false,
    hid: false,
    hidden: false,
    input_at: None,
});

pub(super) fn reported() -> std::sync::MutexGuard<'static, Reported> {
    REPORTED.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// One tick's inputs.
#[derive(Clone, Copy, Debug)]
pub(super) struct Signals {
    /// Durable output generation, including runs removed since the last sample.
    pub(super) output_sequence: u64,
    pub(super) streaming: bool,
    pub(super) foreground: Foreground,
    /// The page reported a thread opened, created or switched since the last tick.
    pub(super) switched: bool,
    /// The page transitioned to hidden / no visible threads since the last tick.
    pub(super) hid: bool,
    /// The window is currently hidden/occluded (`document.hidden`).
    pub(super) occluded: bool,
    /// Since the last key press (HID) or the page's last trusted input, whichever is more recent
    /// (`typing_idle_with`).
    pub(super) typing_idle: Duration,
    /// Since the last mouse-button press or scroll-wheel event (`POINTER_EVENTS`): a click may
    /// be switching to a streaming thread, and a scroll means the user is reading.
    pub(super) pointer_idle: Duration,
}

/// One tick's outcome, logged with `PANDACODE_MEMORY_RELEASE_LOG=1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Streaming,
    /// Only hidden threads stream, and no background release is due for this burst.
    Background,
    /// Hidden threads stream while the main window is occluded; main-only release waits until it is visible.
    Occluded,
    /// Nothing streamed since the last release (or since launch).
    NotArmed,
    /// Streams or visible activity have been quiet for less than the applicable settle period.
    Settling,
    Typing,
    /// A mouse button was pressed or the wheel scrolled within `TYPING_WITHIN`.
    Pointer,
    /// The last release was within the applicable cooldown. The policy stays armed.
    TooSoon,
    /// A failed native release is waiting out its exponential retry delay.
    RetryBackoff,
    /// Failed too often in this episode; only a genuine state change resets it.
    RetryExhausted,
    Release,
    /// Release only the main window's process while non-visible threads stream.
    ReleaseBackground,
}

#[derive(Clone, Copy, Debug, Default)]
enum BackgroundRelease {
    #[default]
    First,
    FollowUp { remaining: u8, released_sequence: u64 },
    Complete,
}

/// When to release: once per streaming → quiet transition, after `QUIET` of quiet streams,
/// never while the user is typing, clicking or scrolling and never twice within `MIN_INTERVAL`. Agent processes that
/// stay alive but silent count as quiet. Launch alone does not arm it, so a fresh window keeps
/// its warm JIT code for the first thread.
///
/// The background path releases after `BACKGROUND_QUIET` with nothing visible changing or streaming, and
/// allows up to two follow-ups after `BACKGROUND_FOLLOWUP_INTERVAL` if output has arrived since the
/// previous release in the same streaming burst.
/// Visible activity restarts the settle; both releases obey the input and interval gates.
#[derive(Clone, Debug, Default)]
pub(super) struct Policy {
    output_sequence: u64,
    /// Output arrived since launch or since the last completed release (`ran`).
    unreleased_output: bool,
    /// An all-views release could only run the JavaScript GC because the view was occluded, so
    /// WebKit's suspension release is still owed: one more release once the page is visible again.
    suspend_owed: bool,
    unavailable: bool,
    armed: bool,
    quiet_since: Option<Instant>,
    finished_turn: bool,
    last_release: Option<(Instant, Decision)>,
    background_release: BackgroundRelease,
    background_quiet_since: Option<Instant>,
    was_streaming: bool,
    was_occluded: bool,
    foreground_active: bool,
    failed_attempts: u32,
    retry_at: Option<Instant>,
}

impl Policy {
    #[cfg(test)]
    pub(super) fn tick(&mut self, now: Instant, signals: Signals) -> Decision {
        self.tick_with_finish(now, signals, None)
    }

    pub(super) fn tick_with_finish(
        &mut self,
        now: Instant,
        signals: Signals,
        finished_at: Option<Instant>,
    ) -> Decision {
        if self.unavailable {
            return Decision::NotArmed;
        }
        let new_output = signals.output_sequence != self.output_sequence;
        if new_output {
            self.output_sequence = signals.output_sequence;
            self.unreleased_output = true;
            self.armed = true;
            // Start quiet conservatively at observation, even if the entire run already ended.
            self.quiet_since = None;
            self.finished_turn = false;
        }
        if signals.streaming {
            self.unreleased_output = true;
            self.finished_turn = false;
        } else if let Some(finished_at) = finished_at {
            self.armed = true;
            self.finished_turn = true;
            self.quiet_since = Some(finished_at);
        }
        let foreground_active = signals.foreground == Foreground::Active;
        let switched_after_output = signals.switched && self.unreleased_output;
        let hid_after_output = signals.hid && self.unreleased_output;
        let visible_hid = hid_after_output && !signals.occluded;
        let became_visible = self.was_occluded && !signals.occluded;
        let stream_changed = signals.streaming != self.was_streaming;
        let quiet_burst = new_output && !signals.streaming && !self.was_streaming;
        if stream_changed || quiet_burst || finished_at.is_some() || switched_after_output || visible_hid || became_visible || (foreground_active && !self.foreground_active) {
            self.failed_attempts = 0;
            self.retry_at = None;
        }
        self.foreground_active = foreground_active;
        self.was_occluded = signals.occluded;
        if signals.streaming && !self.was_streaming {
            self.background_release = BackgroundRelease::First;
        }
        self.was_streaming = signals.streaming;
        if switched_after_output || hid_after_output || (became_visible && self.unreleased_output) {
            self.armed = true;
        }
        // A suspension owed from a GC-only release on an occluded view is paid once the page is
        // visible again: one all-views release through the normal quiet and input gates.
        if became_visible && self.suspend_owed {
            self.armed = true;
        }
        // Never fire a release on an occluded window when no output arrived since the last release.
        if signals.occluded && !self.unreleased_output {
            self.armed = false;
            self.quiet_since = None;
            self.background_quiet_since = None;
            return Decision::NotArmed;
        }
        if foreground_active {
            if !self.finished_turn {
                self.quiet_since = None;
            }
            self.background_quiet_since = None;
        }
        if signals.streaming {
            self.armed = true;
            self.quiet_since = None;
            if signals.occluded {
                self.background_quiet_since = None;
                return Decision::Occluded;
            }
            if self.failed_attempts >= MAX_ATTEMPTS {
                return Decision::RetryExhausted;
            }
            if signals.foreground != Foreground::Idle {
                self.background_quiet_since = None;
                return Decision::Streaming;
            }
            let min_interval = match self.background_release {
                BackgroundRelease::First => MIN_INTERVAL,
                BackgroundRelease::FollowUp { remaining, released_sequence }
                    if remaining > 0 && signals.output_sequence != released_sequence =>
                {
                    BACKGROUND_FOLLOWUP_INTERVAL
                }
                _ => return Decision::Background,
            };
            let since = *self.background_quiet_since.get_or_insert(now);
            if now.saturating_duration_since(since) < BACKGROUND_QUIET {
                return Decision::Settling;
            }
            if let Some(held) = self.held(now, signals, min_interval) {
                return held;
            }
            // Committed by `ran` once the release really ran; until then it stays armed.
            return Decision::ReleaseBackground;
        }
        self.background_quiet_since = None;
        if self.failed_attempts >= MAX_ATTEMPTS {
            return Decision::RetryExhausted;
        }
        if !self.armed {
            return Decision::NotArmed;
        }
        let quiet_since = *self.quiet_since.get_or_insert(now);
        let settle = if self.finished_turn { FINISHED_TURN_QUIET } else { QUIET };
        if foreground_active || now.saturating_duration_since(quiet_since) < settle {
            return Decision::Settling;
        }
        let min_interval = if self.finished_turn && matches!(self.last_release, Some((_, Decision::ReleaseBackground))) {
            BACKGROUND_FOLLOWUP_INTERVAL
        } else {
            MIN_INTERVAL
        };
        if let Some(held) = self.held(now, signals, min_interval) {
            return held;
        }
        Decision::Release
    }

    /// Records that the release actually ran and starts the cooldown. A skipped release leaves
    /// the background allowance intact and goes through the bounded retry path instead.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn ran(&mut self, now: Instant, decision: Decision, released_sequence: u64) {
        match decision {
            Decision::Release => self.armed = false,
            Decision::ReleaseBackground => {
                self.background_release = match (self.was_streaming, self.background_release) {
                    // A quiet release narrowed during the shed grace starts a new streaming burst.
                    (false, _) | (_, BackgroundRelease::First) => {
                        BackgroundRelease::FollowUp { remaining: BACKGROUND_FOLLOWUPS, released_sequence }
                    }
                    (true, BackgroundRelease::FollowUp { remaining, .. }) if remaining > 1 => {
                        BackgroundRelease::FollowUp { remaining: remaining - 1, released_sequence }
                    }
                    (true, _) => BackgroundRelease::Complete,
                };
                self.quiet_since = None;
                self.was_streaming = true;
            }
            _ => return,
        }
        self.unreleased_output = false;
        self.finished_turn = false;
        self.failed_attempts = 0;
        self.retry_at = None;
        self.last_release = Some((now, decision));
    }

    /// Missing SPI is permanent: nothing output could arm is left, so output stops waking the
    /// watcher too. Shutdown and an all-views release that found nothing new on an occluded view
    /// disarm without retrying; a suspension still owed survives that, to be paid once visible.
    /// Every other skip, including a main-only release that found its view occluded, counts as a
    /// failed attempt and retries with capped backoff until a genuine state change starts another
    /// episode: a covered window must not cost a shed and a main-thread round trip every few
    /// seconds for as long as the stream lasts.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn finish_attempt(&mut self, now: Instant, decision: Decision, outcome: Outcome, released_sequence: u64) -> Pace {
        match outcome {
            Outcome::Skipped(Skip::NoSpi) => {
                self.unavailable = true;
                WAKE.mute_output();
                return Pace::UntilWoken;
            }
            Outcome::Skipped(Skip::Shutdown) => return Pace::UntilWoken,
            Outcome::Skipped(Skip::Occluded) if decision != Decision::ReleaseBackground => {
                self.armed = false;
                self.quiet_since = None;
                self.background_quiet_since = None;
                self.failed_attempts = 0;
                self.retry_at = None;
                return Pace::UntilWoken;
            }
            _ => {}
        }
        if outcome.ran() {
            // The GC released what the output added, but only a visible view can run the suspension.
            self.suspend_owed = outcome == Outcome::RanGcOccluded;
            self.ran(now, decision, released_sequence);
        } else {
            self.failed_attempts = (self.failed_attempts + 1).min(MAX_ATTEMPTS);
            if self.failed_attempts == MAX_ATTEMPTS {
                // Exhausted: a running stream is waited out, otherwise only a wake can change this.
                return pace(Decision::RetryExhausted, self.was_streaming || decision == Decision::ReleaseBackground);
            }
            let delay = TICK * (1 << (self.failed_attempts - 1).min(MAX_BACKOFF_SHIFT));
            self.retry_at = Some(now + delay);
        }
        Pace::Tick
    }

    /// Both paths wait for keys, clicks and scrolls; a release mid-scroll would stall it.
    fn held(&self, now: Instant, signals: Signals, min_interval: Duration) -> Option<Decision> {
        if signals.typing_idle < TYPING_WITHIN {
            Some(Decision::Typing)
        } else if signals.pointer_idle < TYPING_WITHIN {
            Some(Decision::Pointer)
        } else if self.last_release.is_some_and(|(last, _)| now.saturating_duration_since(last) < min_interval) {
            Some(Decision::TooSoon)
        } else if self.retry_at.is_some_and(|retry_at| now < retry_at) {
            Some(Decision::RetryBackoff)
        } else {
            None
        }
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;

#[cfg(test)]
mod post_turn_tests {
    use super::*;

    fn idle() -> Signals {
        Signals {
            output_sequence: 1,
            streaming: false,
            foreground: Foreground::Idle,
            switched: false,
            hid: false,
            occluded: false,
            typing_idle: Duration::MAX,
            pointer_idle: Duration::MAX,
        }
    }

    #[test]
    fn completed_turn_settles_from_teardown_even_when_window_shows_no_thread() {
        let mut policy = Policy::default();
        let finished = Instant::now();
        let signals = idle();
        assert_eq!(
            policy.tick_with_finish(finished + Duration::from_millis(2999), signals, Some(finished)),
            Decision::Settling
        );
        let due = finished + Duration::from_secs(3);
        assert_eq!(policy.tick(due, signals), Decision::Release);
        policy.ran(due, Decision::Release, signals.output_sequence);
        assert_eq!(policy.tick(due + MIN_INTERVAL, signals), Decision::NotArmed);
    }

    #[test]
    fn completed_turn_uses_the_followup_cooldown_after_a_background_release() {
        let mut policy = Policy::default();
        let previous = Instant::now();
        policy.ran(previous, Decision::ReleaseBackground, 0);
        let finished = previous + Duration::from_secs(1);
        let signals = idle();
        policy.tick_with_finish(finished, signals, Some(finished));
        let ready = finished + Duration::from_secs(3);
        assert_eq!(
            policy.tick(ready, Signals { foreground: Foreground::Active, ..signals }),
            Decision::Settling
        );
        assert_eq!(policy.tick(ready, signals), Decision::TooSoon);
        let due = previous + BACKGROUND_FOLLOWUP_INTERVAL;
        assert_eq!(
            policy.tick(due, Signals { typing_idle: Duration::ZERO, ..signals }),
            Decision::Typing
        );
        assert_eq!(
            policy.tick(due, Signals { pointer_idle: Duration::ZERO, ..signals }),
            Decision::Pointer
        );
        assert_eq!(policy.tick(due, signals), Decision::Release);
    }

    #[test]
    fn completed_turn_keeps_the_full_cooldown_after_an_all_views_release() {
        let mut policy = Policy::default();
        let previous = Instant::now();
        policy.ran(previous, Decision::Release, 0);
        let finished = previous + Duration::from_secs(1);
        let signals = idle();
        assert_eq!(
            policy.tick_with_finish(previous + BACKGROUND_FOLLOWUP_INTERVAL, signals, Some(finished)),
            Decision::TooSoon
        );
        assert_eq!(policy.tick(previous + MIN_INTERVAL, signals), Decision::Release);
    }

    #[test]
    fn completed_turn_cannot_shorten_the_quiet_period_after_new_output() {
        let mut policy = Policy::default();
        let finished = Instant::now();
        let signals = idle();
        policy.tick_with_finish(finished, signals, Some(finished));
        let resumed = finished + Duration::from_secs(2);
        let signals = Signals { output_sequence: 2, foreground: Foreground::Active, streaming: true, ..signals };
        assert_eq!(policy.tick(resumed, signals), Decision::Streaming);
        let quiet = resumed + Duration::from_secs(2);
        let signals = Signals { output_sequence: 2, ..idle() };
        assert_eq!(policy.tick(quiet, signals), Decision::Settling);
        assert_eq!(policy.tick(quiet + Duration::from_millis(4999), signals), Decision::Settling);
        assert_eq!(policy.tick(quiet + Duration::from_secs(5), signals), Decision::Release);
    }
}
