//! Per-thread scheduling. Only dedicated workers should use the permanent setter.
use std::{
    io,
    marker::PhantomData,
    process::{Child, ExitStatus},
    rc::Rc,
};

/// Reap an exited child without waiting, consuming output or closing a live child's stdin.
pub(crate) fn try_child_exit(child: &mut Child) -> io::Result<Option<ExitStatus>> {
    child.try_wait()
}

pub(crate) fn set_background_qos() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    linux::lower_nice()?;
    let _previous = platform::enter()?;
    #[cfg(target_os = "macos")]
    platform::throttle_disk()?;
    Ok(())
}

/// Must restore on the same native thread. Never hold this guard across an await.
#[must_use]
pub(crate) struct ScopedBackgroundQoS {
    previous: platform::Previous,
    _thread: PhantomData<Rc<()>>,
}

impl ScopedBackgroundQoS {
    pub(crate) fn enter() -> io::Result<Self> {
        Ok(Self {
            previous: platform::enter()?,
            _thread: PhantomData,
        })
    }
}

impl Drop for ScopedBackgroundQoS {
    fn drop(&mut self) {
        platform::restore(&self.previous);
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use libc::qos_class_t::{QOS_CLASS_BACKGROUND, QOS_CLASS_UNSPECIFIED};
    use std::io;

    // Darwin sys/resource.h. libc exposes the pthread API but not these I/O calls.
    const IOPOL_TYPE_DISK: i32 = 0;
    const IOPOL_SCOPE_THREAD: i32 = 1;
    const IOPOL_THROTTLE: i32 = 3;
    unsafe extern "C" {
        fn getiopolicy_np(kind: i32, scope: i32) -> i32;
        fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    }

    pub(super) struct Previous {
        pub class: libc::qos_class_t,
        priority: i32,
        pub disk: i32,
    }

    pub(super) fn current() -> io::Result<Previous> {
        let mut class = QOS_CLASS_UNSPECIFIED;
        let mut priority = 0;
        // SAFETY: valid output pointers and this thread's own live pthread handle.
        let code = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority)
        };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        let disk = unsafe { getiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD) };
        if disk < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Previous {
            class,
            priority,
            disk,
        })
    }

    pub(super) fn enter() -> io::Result<Previous> {
        let previous = current()?;
        if matches!(previous.class, QOS_CLASS_UNSPECIFIED) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        // The system derives I/O priority from the requested pthread QoS.
        // Explicit setiopolicy_np here would permanently opt the thread out
        // of pthread QoS, making restoration impossible.
        // SAFETY: the policy applies only to the caller.
        let code = unsafe { libc::pthread_set_qos_class_self_np(QOS_CLASS_BACKGROUND, 0) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(previous)
    }

    // Dedicated workers only. Darwin may clear the pthread class after the
    // explicit disk override. Retain low CPU priority via thread background mode.
    pub(super) fn throttle_disk() -> io::Result<()> {
        if unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, IOPOL_THROTTLE) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let now = current()?;
        if now.disk != IOPOL_THROTTLE {
            return Err(io::Error::other("Could not throttle background disk I/O"));
        }
        if matches!(now.class, QOS_CLASS_UNSPECIFIED)
            && unsafe { libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, libc::PRIO_DARWIN_BG) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn restore(previous: &Previous) {
        // SAFETY: values came from the same thread's getters above.
        unsafe {
            libc::pthread_set_qos_class_self_np(previous.class, previous.priority);
        }
    }
}

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "linux")]
mod linux {
    use std::io;

    // Linux PRIO_PROCESS with id zero applies to the calling thread. Unprivileged
    // callers can't undo nice increases, so only dedicated workers take this path.
    pub(super) fn lower_nice() -> io::Result<()> {
        unsafe {
            if libc::getpriority(libc::PRIO_PROCESS, 0) < 10
                && libc::setpriority(libc::PRIO_PROCESS, 0, 10) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) struct Previous {
        policy: i32,
        io: i32,
    }
    const IOPRIO_WHO_PROCESS: i32 = 1;
    const IOPRIO_CLASS_IDLE: i32 = 3 << 13;

    fn scheduler(policy: i32) -> io::Result<()> {
        let mut param: libc::sched_param = unsafe { std::mem::zeroed() };
        param.sched_priority = 0;
        if unsafe { libc::sched_setscheduler(0, policy, &param) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn disk(priority: i32) -> io::Result<()> {
        if unsafe { libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, priority) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn enter() -> io::Result<Previous> {
        // Scoped workers use reversible batch scheduling, never change RT or idle tasks.
        let policy = unsafe { libc::sched_getscheduler(0) };
        if !matches!(policy, libc::SCHED_OTHER | libc::SCHED_BATCH) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let io = unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, 0) } as i32;
        if io < 0 {
            return Err(io::Error::last_os_error());
        }
        scheduler(libc::SCHED_BATCH)?;
        if let Err(error) = disk(IOPRIO_CLASS_IDLE) {
            let _ = scheduler(policy);
            return Err(error);
        }
        Ok(Previous { policy, io })
    }

    pub(super) fn restore(previous: &Previous) {
        let _ = disk(previous.io);
        let _ = scheduler(previous.policy);
    }
}

#[cfg(windows)]
mod platform {
    use std::io;
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };
    pub(super) struct Previous;
    pub(super) fn enter() -> io::Result<Previous> {
        // SAFETY: the pseudo-handle is for this thread, never closed or shared.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
            .map_err(io::Error::other)?;
        Ok(Previous)
    }
    pub(super) fn restore(_: &Previous) {
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod platform {
    pub(super) struct Previous;
    pub(super) fn enter() -> std::io::Result<Previous> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    pub(super) fn restore(_: &Previous) {}
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_background_throttles_current_thread_and_restores_it() {
        std::thread::spawn(|| {
            let before = platform::current().unwrap();
            {
                let _scope = ScopedBackgroundQoS::enter().unwrap();
                let now = platform::current().unwrap();
                assert!(matches!(now.class, libc::qos_class_t::QOS_CLASS_BACKGROUND));
                assert_eq!(now.disk, before.disk);
            }
            let after = platform::current().unwrap();
            assert_eq!(before.disk, after.disk);
            assert_eq!(before.class as u32, after.class as u32);
            set_background_qos().unwrap();
            assert_eq!(platform::current().unwrap().disk, 3);
        })
        .join()
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn exit_probe_leaves_a_live_child_running_and_reaps_it_after_exit() {
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "read line; exit 7"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        assert!(try_child_exit(&mut child).unwrap().is_none());
        drop(child.stdin.take());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(status) = try_child_exit(&mut child).unwrap() {
                assert_eq!(status.code(), Some(7));
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
    }
}
