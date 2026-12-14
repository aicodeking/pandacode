//! Per-device token buckets: `BURST` actions back to back, then `PER_MINUTE` a minute.
//! Phone previews spend one per uncached render ([`super::preview`]), phone comment
//! pins, status changes (resolve and reopen) and replies one per attempt that started
//! checkout lock acquisition (`super::budgets`).
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Devices whose buckets are remembered; full (refilled) buckets are dropped first.
const MAX_TRACKED_DEVICES: usize = 256;

/// One device's tokens at `updated`.
#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    updated: Instant,
}

/// Token buckets keyed by device id.
#[derive(Default)]
pub(super) struct DeviceBudget<const BURST: u32, const PER_MINUTE: u32> {
    buckets: HashMap<String, Bucket>,
}

impl<const BURST: u32, const PER_MINUTE: u32> DeviceBudget<BURST, PER_MINUTE> {
    fn refill_interval() -> Duration {
        Duration::from_secs(60) / PER_MINUTE
    }

    /// `bucket` refilled up to `now`.
    fn refilled(bucket: Bucket, now: Instant) -> Bucket {
        let elapsed = now.saturating_duration_since(bucket.updated);
        let gained = elapsed.as_secs_f64() / Self::refill_interval().as_secs_f64();
        Bucket {
            tokens: (bucket.tokens + gained).min(f64::from(BURST)),
            updated: now.max(bucket.updated),
        }
    }

    /// Takes one token for `device` at `now`, or says how long until one is free.
    pub(super) fn take(&mut self, device: &str, now: Instant) -> Result<(), Duration> {
        let full = Bucket {
            tokens: f64::from(BURST),
            updated: now,
        };
        let bucket = self
            .buckets
            .get(device)
            .map_or(full, |bucket| Self::refilled(*bucket, now));
        if bucket.tokens < 1.0 {
            let missing = 1.0 - bucket.tokens;
            return Err(Self::refill_interval().mul_f64(missing));
        }
        self.forget_full(now);
        self.buckets.insert(
            device.to_owned(),
            Bucket {
                tokens: bucket.tokens - 1.0,
                ..bucket
            },
        );
        Ok(())
    }

    /// Gives back the token of an action that never happened (refused or failed).
    pub(super) fn refund(&mut self, device: &str) {
        if let Some(bucket) = self.buckets.get_mut(device) {
            bucket.tokens = (bucket.tokens + 1.0).min(f64::from(BURST));
        }
    }

    /// Keeps the map bounded: buckets that have refilled are the same as no bucket.
    fn forget_full(&mut self, now: Instant) {
        if self.buckets.len() < MAX_TRACKED_DEVICES {
            return;
        }
        self.buckets
            .retain(|_, bucket| Self::refilled(*bucket, now).tokens < f64::from(BURST));
    }
}

/// One budgeted attempt. Writes [`Attempt::charge`] before attempting the checkout lock;
/// reads mark [`Attempt::lock_taken`] once the in-process lock is held, before waiting on
/// the cross-process lock. From that point the token stays spent even
/// on failure; only failures before it are refunded.
#[derive(Default)]
pub(super) struct Attempt {
    charged: std::cell::Cell<bool>,
}

impl Attempt {
    /// Commit the token before costly work that must remain charged even on failure.
    pub(super) fn charge(&self) {
        self.charged.set(true);
    }

    /// The save now holds the checkout lock; a later failure keeps the token spent.
    pub(super) fn lock_taken(&self) {
        self.charge();
    }
}

/// Runs `save` for `device` when `budget` has a token at `now`, else refuses with
/// `refused(retry)`. A failure before the charge boundary ([`Attempt`]) gives its token
/// back; a charged failure keeps it spent, so a device cannot loop failing requests that
/// lock and probe checkouts for free.
pub(super) fn with_device_budget<const BURST: u32, const PER_MINUTE: u32, T>(
    budget: &Mutex<DeviceBudget<BURST, PER_MINUTE>>,
    device: &str,
    now: Instant,
    refused: fn(Duration) -> String,
    save: impl FnOnce(&Attempt) -> Result<T, String>,
) -> Result<T, String> {
    budget
        .lock()
        .map_err(|error| error.to_string())?
        .take(device, now)
        .map_err(refused)?;
    let attempt = Attempt::default();
    let saved = save(&attempt);
    if saved.is_err() && !attempt.charged.get() {
        budget
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .refund(device);
    }
    saved
}

/// A retry delay in whole seconds, rounded up (ignoring float noise below a microsecond).
pub(super) fn retry_seconds(retry: Duration) -> u64 {
    (retry.as_secs_f64() - 1e-6).ceil().max(1.0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_refill_per_device_and_stay_bounded() {
        let mut budget = DeviceBudget::<2, 6>::default();
        let start = Instant::now();
        assert!(budget.take("a", start).is_ok());
        assert!(budget.take("a", start).is_ok());
        assert_eq!(budget.take("a", start), Err(Duration::from_secs(10)));
        assert!(budget.take("b", start).is_ok());
        budget.refund("a");
        assert!(budget.take("a", start).is_ok());
        let later = start + Duration::from_secs(5);
        assert_eq!(retry_seconds(budget.take("a", later).unwrap_err()), 5);
        // Buckets that have refilled are forgotten once many devices are tracked.
        for device in 0..MAX_TRACKED_DEVICES * 2 {
            let now = later + Duration::from_secs(60 * device as u64);
            assert!(budget.take(&device.to_string(), now).is_ok());
        }
        assert!(budget.buckets.len() <= MAX_TRACKED_DEVICES);
    }
}
