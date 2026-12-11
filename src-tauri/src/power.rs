//! System power state and events: wake from sleep for the schedulers, Low Power Mode for prewarm.

/// Calls `on_wake` on every wake from sleep for the life of the process.
///
/// On macOS, Tokio timers run on `CLOCK_UPTIME_RAW`, which stops while the Mac sleeps, so a
/// scheduler's capped wait armed before sleep would run on for its remaining awake time after
/// wake, firing what came due during sleep up to that cap late. AppKit posts
/// `NSWorkspaceDidWakeNotification` once per wake, so the observer adds no polling.
/// Elsewhere this is a no-op: the schedulers' capped waits bound the delay.
#[cfg(target_os = "macos")]
pub(crate) fn on_wake(on_wake: fn()) {
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        static NSWorkspaceDidWakeNotification: &'static NSString;
    }
    let block = block2::RcBlock::new(move |_notification: *mut AnyObject| on_wake());
    let none: *const AnyObject = std::ptr::null();
    // SAFETY: documented NSNotificationCenter API on the shared workspace's center. A nil queue
    // runs the block on the posting thread; it only signals thread-safe `Notify`s. The observer
    // token lives as long as the process, so it is never removed.
    unsafe {
        let center: Retained<AnyObject> = msg_send![&*NSWorkspace::sharedWorkspace(), notificationCenter];
        let observer: Retained<AnyObject> = msg_send![&*center, addObserverForName: NSWorkspaceDidWakeNotification, object: none, queue: none, usingBlock: &*block];
        std::mem::forget(observer);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn on_wake(_on_wake: fn()) {}

/// Whether macOS Low Power Mode is on (`-[NSProcessInfo isLowPowerModeEnabled]`, macOS 12+):
/// one property read, cheap enough for every prewarm request. False where it does not exist.
#[cfg(target_os = "macos")]
pub(crate) fn low_power_mode() -> bool {
    use objc2::{msg_send, rc::Retained, runtime::{AnyClass, AnyObject}, sel};
    let Some(class) = AnyClass::get(c"NSProcessInfo") else { return false };
    // SAFETY: `+processInfo` returns the shared instance; the selector is checked before the
    // call, and the property takes no arguments and returns a BOOL.
    unsafe {
        let info: Retained<AnyObject> = msg_send![class, processInfo];
        let available: bool = msg_send![&*info, respondsToSelector: sel!(isLowPowerModeEnabled)];
        available && msg_send![&*info, isLowPowerModeEnabled]
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn low_power_mode() -> bool {
    false
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static WAKES: AtomicUsize = AtomicUsize::new(0);

    fn count_wake() {
        WAKES.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn a_workspace_wake_notification_calls_the_hook_once_per_wake() {
        use objc2::{msg_send, rc::Retained, runtime::AnyObject};
        use objc2_app_kit::NSWorkspace;
        use objc2_foundation::NSString;
        super::on_wake(count_wake);
        assert_eq!(WAKES.load(Ordering::SeqCst), 0, "registering does not fire");
        let name = NSString::from_str("NSWorkspaceDidWakeNotification");
        let none: *const AnyObject = std::ptr::null();
        unsafe {
            let center: Retained<AnyObject> = msg_send![&*NSWorkspace::sharedWorkspace(), notificationCenter];
            let () = msg_send![&*center, postNotificationName: &*name, object: none];
            assert_eq!(WAKES.load(Ordering::SeqCst), 1);
            let other = NSString::from_str("NSWorkspaceWillSleepNotification");
            let () = msg_send![&*center, postNotificationName: &*other, object: none];
            assert_eq!(WAKES.load(Ordering::SeqCst), 1, "only wake signals the schedulers");
            let () = msg_send![&*center, postNotificationName: &*name, object: none];
        }
        assert_eq!(WAKES.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn low_power_mode_reads_without_panicking() {
        let first = super::low_power_mode();
        assert_eq!(first, super::low_power_mode(), "a stable read within the test");
    }
}
