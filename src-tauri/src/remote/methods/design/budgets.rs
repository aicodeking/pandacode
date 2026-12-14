//! Per-device budgets for phone comment writes: pins, status changes and replies each have
//! their own bucket. A token is spent per attempt that started checkout lock acquisition
//! ([`Attempt`]); failures before that boundary give it back.
use super::device_budget::{retry_seconds, with_device_budget, DeviceBudget};
pub(super) use super::device_budget::Attempt;
use crate::Result;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Comment pins one device may save back to back.
pub(super) const PIN_BURST: u32 = 10;
/// Comment pins one device may save per minute once its burst is spent, so no phone fills
/// `comments.json` to its cap in a minute.
pub(super) const PINS_PER_MINUTE: u32 = 10;

/// Per-device token buckets for saved comment pins.
pub(super) type PinBudget = DeviceBudget<PIN_BURST, PINS_PER_MINUTE>;

/// The process-wide pin budget of every phone.
pub(super) static PIN_BUDGET: LazyLock<Mutex<PinBudget>> = LazyLock::new(Default::default);

/// The refusal for a device whose pin budget is spent, naming when to retry.
fn pins_rate_limited(retry: Duration) -> String {
    let seconds = retry_seconds(retry);
    format!("Adding comments too quickly from this device. Try again in {seconds} s.")
}

/// Runs `save` for `device` when its pin budget has a token at `now`. A save that fails
/// before attempting the checkout lock gives its token back ([`Attempt`]).
pub(super) fn with_pin_budget<T>(
    budget: &Mutex<PinBudget>,
    device: &str,
    now: Instant,
    save: impl FnOnce(&Attempt) -> Result<T>,
) -> Result<T> {
    with_device_budget(budget, device, now, pins_rate_limited, save)
}

/// Comment status changes (resolve or reopen) one device may save back to back.
pub(super) const RESOLVE_BURST: u32 = 20;
/// Status changes one device may save per minute once its burst is spent.
pub(super) const RESOLVES_PER_MINUTE: u32 = 20;

/// Per-device token buckets for saved comment status changes, apart from pins.
pub(super) type ResolveBudget = DeviceBudget<RESOLVE_BURST, RESOLVES_PER_MINUTE>;

/// The process-wide status-change budget of every phone.
pub(super) static RESOLVE_BUDGET: LazyLock<Mutex<ResolveBudget>> =
    LazyLock::new(Default::default);

/// The refusal for a device whose status-change budget is spent, naming when to retry.
fn resolves_rate_limited(retry: Duration) -> String {
    let seconds = retry_seconds(retry);
    format!("Changing comments too quickly from this device. Try again in {seconds} s.")
}

/// [`with_pin_budget`] for status changes, with their own [`RESOLVE_BUDGET`] bucket.
pub(super) fn with_resolve_budget<T>(
    budget: &Mutex<ResolveBudget>,
    device: &str,
    now: Instant,
    save: impl FnOnce(&Attempt) -> Result<T>,
) -> Result<T> {
    with_device_budget(budget, device, now, resolves_rate_limited, save)
}

/// Comment replies one device may save back to back. Replies add free text, so they are
/// held to the pin rate rather than the status-change rate.
pub(super) const REPLY_BURST: u32 = 10;
/// Replies one device may save per minute once its burst is spent.
pub(super) const REPLIES_PER_MINUTE: u32 = 10;

/// Per-device token buckets for saved comment replies, apart from pins and status changes.
pub(super) type ReplyBudget = DeviceBudget<REPLY_BURST, REPLIES_PER_MINUTE>;

/// The process-wide reply budget of every phone.
pub(super) static REPLY_BUDGET: LazyLock<Mutex<ReplyBudget>> = LazyLock::new(Default::default);

/// The refusal for a device whose reply budget is spent, naming when to retry.
fn replies_rate_limited(retry: Duration) -> String {
    let seconds = retry_seconds(retry);
    format!("Replying too quickly from this device. Try again in {seconds} s.")
}

/// [`with_pin_budget`] for replies, with their own [`REPLY_BUDGET`] bucket.
pub(super) fn with_reply_budget<T>(
    budget: &Mutex<ReplyBudget>,
    device: &str,
    now: Instant,
    save: impl FnOnce(&Attempt) -> Result<T>,
) -> Result<T> {
    with_device_budget(budget, device, now, replies_rate_limited, save)
}

/// View reads share a generous bucket, separate from writes and preview rendering.
pub(super) type ReadBudget = DeviceBudget<60, 60>;
pub(super) static READ_BUDGET: LazyLock<Mutex<ReadBudget>> = LazyLock::new(Default::default);

fn reads_rate_limited(retry: Duration) -> String {
    let seconds = retry_seconds(retry);
    format!("Reading designs too quickly from this device. Try again in {seconds} s.")
}

/// Successful reads and failures after acquiring the checkout lock spend a token.
pub(super) fn with_read_budget<T>(
    budget: &Mutex<ReadBudget>,
    device: &str,
    now: Instant,
    read: impl FnOnce(&Attempt) -> Result<T>,
) -> Result<T> {
    with_device_budget(budget, device, now, reads_rate_limited, read)
}
