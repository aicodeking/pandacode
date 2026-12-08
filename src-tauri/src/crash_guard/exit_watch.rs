//! The kernel tells the guard when the app exits, so a covered guard sleeps with no timer.
//!
//! A pipe EOF alone is not enough: a child another thread spawned in the moment between std's
//! `pipe()` and its close-on-exec (macOS has no `pipe2`) can keep a write end open after the
//! app died. Instead of polling the app's pid, the guard registers for its exit (kqueue
//! `EVFILT_PROC`/`NOTE_EXIT` on macOS and the BSDs, a pidfd on Linux) and blocks in the kernel
//! until it fires. Where neither is available (Windows, old Linux kernels) `register` returns
//! None and the guard falls back to its slow pid poll.

/// A registered exit watch on one process; `wait` blocks until that process exits.
pub struct ExitWatch {
    /// The kqueue or pidfd; None when the process was already gone at registration.
    fd: Option<std::os::fd::OwnedFd>,
}

/// Whether `error` says the process no longer exists.
fn no_such_process(error: &std::io::Error) -> bool {
    error.raw_os_error() == Some(libc::ESRCH)
}

impl ExitWatch {
    /// None when the OS cannot watch `pid` (the caller polls instead). A process that is
    /// already gone gives a watch whose `wait` returns at once.
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"))]
    pub fn register(pid: u32) -> Option<Self> {
        use std::os::fd::FromRawFd;
        // SAFETY: kqueue returns a new descriptor or -1; it is owned at once.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return None;
        }
        // SAFETY: `raw` is a fresh kqueue nobody else owns.
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
        let change = proc_exit_event(pid);
        // SAFETY: one valid change, no events out, no timeout; `fd` stays open for the call.
        let added = unsafe { libc::kevent(raw, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        if added < 0 {
            return no_such_process(&std::io::Error::last_os_error()).then_some(Self { fd: None });
        }
        Some(Self { fd: Some(fd) })
    }

    /// Linux 5.3+: a pidfd, readable (POLLIN) once the process has exited (a zombie counts).
    #[cfg(target_os = "linux")]
    pub fn register(pid: u32) -> Option<Self> {
        use std::os::fd::FromRawFd;
        let pid = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: pidfd_open takes a pid and flags and returns a new descriptor or -1.
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if raw < 0 {
            return no_such_process(&std::io::Error::last_os_error()).then_some(Self { fd: None });
        }
        let raw = i32::try_from(raw).ok()?;
        // SAFETY: `raw` is a fresh pidfd nobody else owns.
        Some(Self { fd: Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) }) })
    }

    #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly", target_os = "linux")))]
    pub fn register(_pid: u32) -> Option<Self> {
        None
    }

    /// Blocks in the kernel (no timer, no wakeups) until the process exits. False when the
    /// wait failed, so the caller can fall back to polling.
    pub fn wait(&self) -> bool {
        use std::os::fd::AsRawFd;
        let Some(fd) = &self.fd else { return true };
        let raw = fd.as_raw_fd();
        loop {
            match block_once(raw) {
                Ok(fired) => return fired,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
    }
}

/// One blocking wait on the kqueue for its `NOTE_EXIT`.
#[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"))]
fn block_once(kqueue: std::os::fd::RawFd) -> std::io::Result<bool> {
    // SAFETY: kevent is plain data the kernel fills.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    // SAFETY: no changes, room for one event, no timeout: blocks until the exit fires.
    let ready = unsafe { libc::kevent(kqueue, std::ptr::null(), 0, &mut event, 1, std::ptr::null()) };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(ready > 0 && event.filter == libc::EVFILT_PROC && event.fflags & libc::NOTE_EXIT != 0)
}

/// One blocking poll on the pidfd until it turns readable.
#[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")))]
fn block_once(pidfd: std::os::fd::RawFd) -> std::io::Result<bool> {
    let mut pollfd = libc::pollfd { fd: pidfd, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd and an infinite timeout.
    let ready = unsafe { libc::poll(&mut pollfd, 1, -1) };
    if ready < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(ready > 0 && pollfd.revents & (libc::POLLIN | libc::POLLHUP) != 0)
}

/// `NOTE_EXIT` for `pid`, once.
#[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly"))]
fn proc_exit_event(pid: u32) -> libc::kevent {
    // SAFETY: kevent is plain data; every field the kernel reads is set below.
    let mut change: libc::kevent = unsafe { std::mem::zeroed() };
    change.ident = pid as libc::uintptr_t;
    change.filter = libc::EVFILT_PROC;
    change.flags = libc::EV_ADD | libc::EV_ONESHOT;
    change.fflags = libc::NOTE_EXIT;
    change
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn the_wait_returns_when_the_process_exits_and_not_before() {
        let mut child = std::process::Command::new("/bin/sh").args(["-c", "read _"]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let watch = ExitWatch::register(child.id()).expect("this OS watches process exits");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(watch.wait()).unwrap());
        assert!(receiver.recv_timeout(Duration::from_millis(150)).is_err(), "the wait must block while the process lives");
        drop(child.stdin.take());
        let started = Instant::now();
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)), Ok(true));
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = child.wait();
    }

    #[test]
    fn a_process_already_gone_is_reported_at_once() {
        let mut child = std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        // Reaped: the pid names no process now (or, rarely, a reused one; then this proves nothing).
        if let Some(watch) = ExitWatch::register(pid) {
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || sender.send(watch.wait()).unwrap());
            assert_eq!(receiver.recv_timeout(Duration::from_secs(5)), Ok(true));
        }
    }
}
