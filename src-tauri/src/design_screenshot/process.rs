//! The headless Chrome process: capture slots, launch flags, memory limits and pipes.
use super::*;

/// Phone previews (`design.preview`) are admitted by `remote/methods/design/preview/gate.rs`
/// first, which lets them hold at most one of these slots and a few queue places, so agent
/// screenshots always keep a slot.
pub(super) const MAX_ACTIVE_CAPTURES: usize = 2;
pub(super) const MAX_PENDING_CAPTURES: usize = 8;
pub(super) const CAPTURE_WAIT: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct CaptureCounts {
    pub(super) active: usize,
    pub(super) pending: usize,
}

#[derive(Default)]
pub(super) struct CaptureGate {
    pub(super) counts: std::sync::Mutex<CaptureCounts>,
    pub(super) ready: std::sync::Condvar,
}

impl CaptureGate {
    pub(super) fn acquire_render_slot(&self, timeout: Duration) -> Result<RenderSlot<'_>> {
        let mut counts = self.counts.lock().map_err(|e| e.to_string())?;
        if counts.active >= MAX_ACTIVE_CAPTURES {
            if counts.pending >= MAX_PENDING_CAPTURES {
                return Err("Screenshot capture is busy. Try again shortly.".into());
            }
            counts.pending += 1;
            let (mut next, wait) = self
                .ready
                .wait_timeout_while(counts, timeout, |counts| {
                    counts.active >= MAX_ACTIVE_CAPTURES
                })
                .unwrap_or_else(|e| e.into_inner());
            next.pending -= 1;
            if wait.timed_out() {
                return Err("Timed out waiting for a screenshot capture slot.".into());
            }
            counts = next;
        }
        counts.active += 1;
        Ok(RenderSlot(self))
    }
}

/// A process-wide budget shared by Studio screenshots and phone previews.
pub(super) static CAPTURE_GATE: std::sync::LazyLock<CaptureGate> =
    std::sync::LazyLock::new(CaptureGate::default);
pub(super) struct RenderSlot<'a>(pub(super) &'a CaptureGate);

impl Drop for RenderSlot<'_> {
    fn drop(&mut self) {
        let mut counts = self.0.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.active -= 1;
        self.0.ready.notify_all();
    }
}
pub(crate) fn private_temp_dir(path: &Path) -> Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|e| e.to_string())
}

pub(super) struct TempDir(pub(super) PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

/// Prefer fixed browser installs; every candidate must resolve within trusted browser
/// installation locations, and the PATH fallback only accepts standard install folders.
pub(super) fn chrome() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let candidates = system_chrome_candidates(home.as_deref(), local_app_data.as_deref());
    first_chrome(&candidates, std::env::var_os("PATH").as_deref())
}

/// The first trusted executable of `candidates`, else the first trusted Chrome on `path`.
pub(super) fn first_chrome(
    candidates: &[PathBuf],
    path: Option<&std::ffi::OsStr>,
) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|candidate| is_trusted_chrome_executable(candidate))
        .cloned()
        .or_else(|| chrome_on_path(path?))
}

/// Where Chrome and Chromium install on this OS, most common first. `home` (macOS `HOME`)
/// and `local_app_data` (Windows `LOCALAPPDATA`) add the per-user installs; either is used
/// only when it is an absolute path.
pub(super) fn system_chrome_candidates(
    home: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Vec<PathBuf> {
    let absolute = |dir: Option<&Path>| dir.filter(|dir| dir.is_absolute()).map(Path::to_path_buf);
    let mut candidates = Vec::new();
    if cfg!(target_os = "macos") {
        const BUNDLES: [&str; 2] = [
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Chromium.app/Contents/MacOS/Chromium",
        ];
        let folders = [Some(PathBuf::from("/Applications")), absolute(home).map(|home| home.join("Applications"))];
        for folder in folders.into_iter().flatten() {
            candidates.extend(BUNDLES.iter().map(|bundle| folder.join(bundle)));
        }
    } else if cfg!(windows) {
        const INSTALL: &str = r"Google\Chrome\Application\chrome.exe";
        for folder in [r"C:\Program Files", r"C:\Program Files (x86)"] {
            candidates.push(Path::new(folder).join(INSTALL));
        }
        if let Some(local) = absolute(local_app_data) {
            candidates.push(local.join(INSTALL));
        }
    } else {
        candidates.extend(
            [
                "/usr/bin/google-chrome-stable",
                "/usr/bin/google-chrome",
                "/opt/google/chrome/chrome",
                "/usr/bin/chromium",
                "/usr/bin/chromium-browser",
                "/snap/bin/chromium",
            ]
            .map(PathBuf::from),
        );
    }
    candidates
}

/// PATH is environment data, not permission to run checkout-local or arbitrary user tools.
fn trusted_chrome_path_folder(folder: &Path) -> bool {
    #[cfg(windows)]
    let folder = dunce::simplified(folder);
    if cfg!(windows) {
        [r"C:\Program Files\Google\Chrome\Application", r"C:\Program Files (x86)\Google\Chrome\Application"]
            .iter().any(|trusted| folder == Path::new(trusted))
    } else {
        ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin", "/snap/bin", "/var/lib/flatpak/exports/bin"]
            .iter().any(|trusted| folder == Path::new(trusted))
    }
}

fn trusted_chrome_destination(path: &Path) -> bool {
    #[cfg(windows)]
    let path = dunce::simplified(path);
    if path.parent().is_some_and(trusted_chrome_path_folder) {
        return true;
    }
    let roots: &[&str] = if cfg!(windows) {
        &[r"C:\Program Files", r"C:\Program Files (x86)"]
    } else {
        &["/Applications", "/opt/google/chrome", "/opt/chromium", "/opt/homebrew/Cellar",
          "/opt/homebrew/Caskroom", "/usr/local/Cellar", "/usr/local/Caskroom",
          "/snap/chromium", "/var/lib/snapd/snap/chromium", "/var/lib/flatpak"]
    };
    if roots.iter().any(|root| path.starts_with(root)) {
        return true;
    }
    // Per-user installs are trusted only at their exact fixed paths, never a linked project.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    system_chrome_candidates(home.as_deref(), local_app_data.as_deref())
        .iter()
        .any(|candidate| {
            #[cfg(windows)]
            let candidate = dunce::simplified(candidate);
            candidate == path
        })
}

fn is_trusted_chrome_executable(candidate: &Path) -> bool {
    is_executable_file(candidate)
        && fs::canonicalize(candidate).is_ok_and(|resolved| trusted_chrome_destination(&resolved))
}

pub(super) fn chrome_on_path(path: &std::ffi::OsStr) -> Option<PathBuf> {
    for folder in std::env::split_paths(path).filter(|folder| trusted_chrome_path_folder(folder)) {
        for name in [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "google-chrome-stable",
            "chrome.exe",
            "org.chromium.Chromium",
        ] {
            let candidate = folder.join(name);
            if is_trusted_chrome_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}
pub(super) const MAX_CHROME_RSS_BYTES: u64 = 1024 * 1024 * 1024;
pub(super) const CHROME_FLAGS: &[&str] = &[
    "--headless=new",
    "--renderer-process-limit=1",
    "--disable-dev-shm-usage",
    "--js-flags=--max-old-space-size=256",
    "--disable-gpu",
    "--blink-settings=scriptEnabled=false",
    "--disable-breakpad",
    "--no-first-run",
    "--disable-extensions",
    "--hide-scrollbars",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "--no-default-browser-check",
    "--metrics-recording-only",
    "--disable-domain-reliability",
    "--disable-client-side-phishing-detection",
    "--safebrowsing-disable-auto-update",
    "--host-resolver-rules=MAP * ~NOTFOUND",
    "--proxy-server=http://127.0.0.1:9",
    "--proxy-bypass-list=<-loopback>",
];
/// Chromium's CLI screenshot driver is itself JavaScript. Use CDP so the required
/// scriptEnabled=false switch disables document scripts without disabling capture.
pub(super) const MAX_CDP_MESSAGE: usize = 12 * 1024 * 1024;

#[cfg(target_os = "linux")]
pub(super) fn process_group_rss_bytes(pgid: i32) -> Option<u64> {
    use std::{io::Read, os::unix::ffi::OsStrExt};
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    if page_size == 0 {
        return None;
    }
    let stats = fs::read_dir("/proc")
        .ok()?
        .enumerate()
        .filter_map(|(count, entry)| {
            if count >= 131072 {
                return Some(Err(std::io::Error::other("Too many /proc entries")));
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => return Some(Err(error)),
            };
            if !entry.file_name().as_bytes().iter().all(u8::is_ascii_digit) {
                return None;
            }
            Some(fs::File::open(entry.path().join("stat")).and_then(|file| {
                let mut stat = Vec::new();
                file.take(4097).read_to_end(&mut stat)?;
                Ok(stat)
            }))
        });
    aggregate_proc_group_rss(stats, pgid, page_size)
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn aggregate_proc_group_rss(
    stats: impl IntoIterator<Item = std::io::Result<Vec<u8>>>,
    pgid: i32,
    page_size: u64,
) -> Option<u64> {
    let mut total = 0u64;
    let mut found_any = false;
    for stat in stats {
        let stat = match stat {
            Ok(stat) => stat,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        if stat.len() > 4096 {
            return None;
        }
        // The process name may contain ')' or non-UTF-8 bytes.
        let end = stat.iter().rposition(|&byte| byte == b')')?;
        let fields = std::str::from_utf8(&stat[end + 1..]).ok()?;
        let mut fields = fields.split_whitespace();
        let state = fields.next()?;
        let group = fields.nth(1)?.parse::<i32>().ok()?;
        if group == pgid && !matches!(state, "Z" | "X" | "x") {
            let pages = fields.nth(18)?.parse::<u64>().ok()?;
            total = total.checked_add(pages.checked_mul(page_size)?)?;
            found_any = true;
        }
    }
    found_any.then_some(total)
}
#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn process_group_rss_bytes(pgid: i32) -> Option<u64> {
    // The bounded runner caps output, execution time, and helper-held pipes.
    let mut command = Command::new("/bin/ps");
    command.args(["-axo", "pgid=,rss=,state="]);
    crate::child_env::system_helper_env(&mut command);
    let output = crate::workspace::run_process(
        command,
        "Renderer memory",
        4 * 1024 * 1024,
        Duration::from_secs(2),
    )
    .ok()?;
    if !output.status.success() || output.stdout.truncated {
        return None;
    }
    let mut total = 0u64;
    let mut found_any = false;
    let stdout = std::str::from_utf8(&output.stdout.bytes).ok()?;
    for line in stdout.lines() {
        let mut columns = line.split_whitespace();
        let group = columns.next()?.parse::<i32>().ok()?;
        let rss = columns.next()?.parse::<u64>().ok()?;
        let state = columns.next()?;
        if group == pgid && !state.starts_with('Z') {
            total = total.checked_add(rss.checked_mul(1024)?)?;
            found_any = true;
        }
    }
    found_any.then_some(total)
}
#[cfg(unix)]
pub(super) fn enforce_process_group_rss(pgid: i32, limit: u64) -> Result<()> {
    enforce_process_group_rss_sample(process_group_rss_bytes(pgid), limit)
}

/// Minimum spacing between periodic memory samples. On macOS a sample spawns `/bin/ps`,
/// so checking on every pipe read would mean hundreds of processes per large capture;
/// at this rate a renderer still cannot outgrow the cap by much between samples.
#[cfg(unix)]
pub(super) const RSS_CHECK_INTERVAL: Duration = Duration::from_millis(75);

/// Enforces the memory cap at most once per [`RSS_CHECK_INTERVAL`]. `last` holds when
/// the previous sample finished; `None` (the first read) always samples.
#[cfg(unix)]
pub(super) fn enforce_process_group_rss_throttled(
    pgid: i32,
    limit: u64,
    last: &mut Option<std::time::Instant>,
) -> Result<()> {
    if !rss_check_due(*last, std::time::Instant::now()) {
        return Ok(());
    }
    enforce_process_group_rss(pgid, limit)?;
    *last = Some(std::time::Instant::now());
    Ok(())
}

#[cfg(unix)]
pub(super) fn rss_check_due(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= RSS_CHECK_INTERVAL)
}

#[cfg(unix)]
pub(super) fn enforce_process_group_rss_sample(sample: Option<u64>, limit: u64) -> Result<()> {
    match sample {
        None => Err("Could not verify screenshot renderer memory usage.".into()),
        Some(rss) if rss > limit => Err("Design screenshot exceeded memory limit.".into()),
        Some(_) => Ok(()),
    }
}

/// Chrome reads commands on child FD 3 and writes responses on FD 4. Both are
/// anonymous pipes: no debugging listener or discoverable endpoint is created.
#[cfg(unix)]
pub(super) struct CaptureChannel {
    pub(super) pgid: Option<i32>,
    /// When this channel last sampled the renderer's memory (see [`RSS_CHECK_INTERVAL`]).
    pub(super) last_rss_check: Option<std::time::Instant>,
    pub(super) read: fs::File,
    pub(super) write: fs::File,
    pub(super) pending: std::collections::VecDeque<u8>,
}
#[cfg(unix)]
impl CaptureChannel {
    pub(super) fn configure(command: &mut Command) -> Result<Self> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;
        // CLOEXEC on every original, and descriptors above 4, avoid collisions
        // with both stdio setup and Chrome's fixed descriptors in pre_exec.
        let high_fd = |fd: &dyn AsRawFd| -> Result<fs::File> {
            let duplicate = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
            if duplicate < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(fs::File::from(unsafe { OwnedFd::from_raw_fd(duplicate) }))
        };
        let (commands_read, commands_write) = std::io::pipe().map_err(|e| e.to_string())?;
        let (responses_read, responses_write) = std::io::pipe().map_err(|e| e.to_string())?;
        let child_read = high_fd(&commands_read)?;
        let write = high_fd(&commands_write)?;
        let read = high_fd(&responses_read)?;
        let child_write = high_fd(&responses_write)?;
        let descriptors = [
            child_read.as_raw_fd(),
            child_write.as_raw_fd(),
            read.as_raw_fd(),
            write.as_raw_fd(),
        ];
        for fd in [read.as_raw_fd(), write.as_raw_fd()] {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
        }
        command.arg("--remote-debugging-pipe");
        // Owning the child ends in this closure keeps them alive through spawn;
        // dropping Command closes them in the parent immediately afterwards.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(child_read.as_raw_fd(), 3) < 0
                    || libc::dup2(child_write.as_raw_fd(), 4) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                for fd in descriptors {
                    libc::close(fd);
                }
                Ok(())
            });
        }
        Ok(Self {
            pgid: None,
            last_rss_check: None,
            read,
            write,
            pending: Default::default(),
        })
    }
    pub(super) fn ready(
        file: &fs::File,
        events: libc::c_short,
        deadline: std::time::Instant,
        pgid: Option<i32>,
        last_rss_check: &mut Option<std::time::Instant>,
    ) -> Result<()> {
        use std::os::fd::AsRawFd;
        loop {
            if let Some(pgid) = pgid {
                enforce_process_group_rss_throttled(pgid, MAX_CHROME_RSS_BYTES, last_rss_check)?;
            }
            let remaining = deadline
                .checked_duration_since(std::time::Instant::now())
                .ok_or("Design screenshot timed out.")?;
            let mut fd = libc::pollfd {
                fd: file.as_raw_fd(),
                events,
                revents: 0,
            };
            let milliseconds = remaining.as_millis().saturating_add(1).min(100) as i32;
            let result = unsafe { libc::poll(&mut fd, 1, milliseconds) };
            if result > 0 {
                return Ok(());
            }
            if result == 0 {
                continue;
            }
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::Interrupted {
                return Err(error.to_string());
            }
        }
    }
    pub(super) fn send(&mut self, value: &Value, deadline: std::time::Instant) -> Result<()> {
        use std::io::Write;
        let mut message = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        if message.len() > MAX_CDP_MESSAGE {
            return Err("Renderer command exceeds the message limit.".into());
        }
        message.push(0);
        let mut remaining = message.as_slice();
        while !remaining.is_empty() {
            Self::ready(
                &self.write,
                libc::POLLOUT,
                deadline,
                self.pgid,
                &mut self.last_rss_check,
            )?;
            match self.write.write(remaining) {
                Ok(0) => return Err("Renderer closed before capture.".into()),
                Ok(n) => remaining = &remaining[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }
    pub(super) fn receive(&mut self, deadline: std::time::Instant) -> Result<Value> {
        use std::io::Read;
        let mut message = Vec::new();
        loop {
            if std::time::Instant::now() >= deadline {
                return Err("Design screenshot timed out.".into());
            }
            while let Some(byte) = self.pending.pop_front() {
                if byte == 0 {
                    return serde_json::from_slice(&message).map_err(|e| e.to_string());
                }
                if message.len() == MAX_CDP_MESSAGE {
                    return Err("Renderer response exceeds the 12 MiB message limit.".into());
                }
                message.push(byte);
            }
            Self::ready(
                &self.read,
                libc::POLLIN,
                deadline,
                self.pgid,
                &mut self.last_rss_check,
            )?;
            let mut buffer = [0; 8192];
            match self.read.read(&mut buffer) {
                Ok(0) => return Err("Renderer closed before capture.".into()),
                Ok(n) => self.pending.extend(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::Interrupted | std::io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}
/// MSVCRT startup descriptor table: flags immediately followed by unaligned handles.
#[cfg(any(windows, test))]
pub(super) fn build_windows_crt_fd_block(read_handle: usize, write_handle: usize) -> Vec<u8> {
    windows_crt_fd_block_for_width(
        read_handle as u64,
        write_handle as u64,
        std::mem::size_of::<usize>(),
    )
}
#[cfg(any(windows, test))]
pub(super) fn windows_crt_fd_block_for_width(
    read_handle: u64,
    write_handle: u64,
    width: usize,
) -> Vec<u8> {
    assert!(matches!(width, 4 | 8));
    let mut block = 5u32.to_le_bytes().to_vec();
    block.extend_from_slice(&[0, 0, 0, 0x09, 0x09]);
    for handle in [0, 0, 0, read_handle, write_handle] {
        block.extend_from_slice(&handle.to_le_bytes()[..width]);
    }
    block
}

/// CDP is a bidirectional process protocol, so this child is owned until the
/// capture completes (or its deadline expires). Logs go to null: helper-held
/// descriptors can never stall cleanup or invalidate already captured pixels.
#[cfg(target_os = "macos")]
pub(super) fn group_has_no_live_members(pgid: libc::pid_t) -> bool {
    let mut members = [0 as libc::pid_t; 256];
    let count = unsafe {
        // libproc returns zero both for an empty group and on failure.
        *libc::__error() = 0;
        libc::proc_listpgrppids(
            pgid,
            members.as_mut_ptr().cast(),
            std::mem::size_of_val(&members) as libc::c_int,
        )
    };
    if count == 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(0);
    }
    if count < 0 || count as usize >= members.len() {
        return false;
    }
    members[..count as usize].iter().all(|&pid| {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let read = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if read == size {
            let info = unsafe { info.assume_init() };
            return info.pbi_pgid == pgid as u32 && info.pbi_status == libc::SZOMB;
        }
        read == 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    })
}

#[cfg(unix)]
pub(super) struct ChromeProcess(pub(super) std::process::Child, pub(super) bool);
#[cfg(unix)]
impl ChromeProcess {
    pub(super) fn spawn(mut command: Command) -> Result<Self> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;

        crate::child_env::screenshot_env(&mut command);
        command
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
            .spawn()
            .map(|child| Self(child, false))
            .map_err(|e| format!("Could not start screenshot renderer: {e}"))
    }

    pub(super) fn signal_group(&self, signal: libc::c_int) -> Result<bool> {
        let pgid = self.0.id() as libc::pid_t;
        if unsafe { libc::kill(-pgid, signal) } == 0 {
            return Ok(true);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        // Darwin also returns EPERM when the group has only zombies. A complete
        // process sample with no live members allows polling to continue, but
        // only ESRCH confirms that the group is gone.
        #[cfg(target_os = "macos")]
        if error.raw_os_error() == Some(libc::EPERM) && group_has_no_live_members(pgid) {
            return Ok(true);
        }
        Err(format!(
            "Screenshot teardown failed for process group {pgid} (signal {signal}): {error}"
        ))
    }

    pub(super) fn wait_for_group(&mut self, timeout: Duration) -> Result<bool> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let child_exited = self
                .0
                .try_wait()
                .map_err(|error| {
                    format!("Could not reap screenshot renderer during teardown: {error}")
                })?
                .is_some();
            if !self.signal_group(0)? && child_exited {
                return Ok(true);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }

    pub(super) fn teardown(&mut self, grace: Duration, kill_timeout: Duration) -> Result<()> {
        self.signal_group(libc::SIGTERM)?;
        if self.wait_for_group(grace)? {
            return Ok(());
        }
        self.signal_group(libc::SIGKILL)?;
        self.require_group_exit(kill_timeout)
    }

    pub(super) fn require_group_exit(&mut self, timeout: Duration) -> Result<()> {
        if self.wait_for_group(timeout)? {
            return Ok(());
        }
        Err(format!(
            "Screenshot teardown timed out waiting for process group {} to exit.",
            self.0.id()
        ))
    }

    pub(super) fn finish<T>(mut self, captured: Result<T>) -> Result<T> {
        let teardown = self.teardown(Duration::from_millis(200), Duration::from_secs(2));
        self.1 = true;
        teardown?;
        captured
    }
}

#[cfg(unix)]
impl Drop for ChromeProcess {
    fn drop(&mut self) {
        if !self.1 {
            let _ = self.signal_group(libc::SIGKILL);
            let _ = self.0.try_wait();
        }
    }
}

#[cfg(test)]
mod chrome_tests {
    use super::*;

    struct Folder(PathBuf);
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn executable(folder: &Path, name: &str) -> PathBuf {
        let binary = folder.join(name);
        fs::write(&binary, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        }
        binary
    }

    #[test]
    fn fixed_chrome_rejects_untrusted_executables() {
        let folder = Folder(std::env::temp_dir().join(format!("pandacode-chrome-{}", uuid::Uuid::new_v4().simple())));
        let (system, on_path) = (folder.0.join("system"), folder.0.join("bin"));
        fs::create_dir_all(&system).unwrap();
        fs::create_dir_all(&on_path).unwrap();
        let installed = executable(&system, "chrome");
        let _planted = executable(&on_path, "google-chrome");
        let path = std::env::join_paths([&on_path]).unwrap();
        let missing = system.join("absent");
        assert_eq!(first_chrome(&[missing.clone(), installed], Some(&path)), None);
        // No system install: an arbitrary absolute PATH folder is still untrusted.
        assert_eq!(first_chrome(std::slice::from_ref(&missing), Some(&path)), None);
        assert_eq!(first_chrome(&[missing], None), None);
    }

    #[cfg(unix)]
    #[test]
    fn fixed_chrome_validates_file_and_directory_symlink_destinations() {
        use std::os::unix::fs::symlink;

        let folder = Folder(std::env::temp_dir().join(format!("pandacode-fixed-chrome-{}", uuid::Uuid::new_v4().simple())));
        let checkout = folder.0.join("checkout");
        let install = folder.0.join("Applications");
        fs::create_dir_all(&checkout).unwrap();
        fs::create_dir(&install).unwrap();
        let planted = executable(&checkout, "chromium");
        let linked = install.join("chromium");
        symlink(&planted, &linked).unwrap();
        assert_eq!(first_chrome(std::slice::from_ref(&linked), None), None);

        let linked_bundle = install.join("Chromium.app");
        symlink(&checkout, &linked_bundle).unwrap();
        assert_eq!(first_chrome(&[linked_bundle.join("chromium")], None), None);

        // A standard install destination is still accepted, and bad candidates are skipped.
        let trusted = PathBuf::from("/usr/bin/true");
        assert!(is_executable_file(&trusted));
        let good_link = install.join("google-chrome");
        symlink(&trusted, &good_link).unwrap();
        assert_eq!(first_chrome(&[linked, good_link.clone()], None), Some(good_link));
    }

    #[test]
    fn chrome_path_trust_is_limited_to_standard_install_locations() {
        if !cfg!(windows) {
            for folder in ["/usr/bin", "/usr/local/bin", "/opt/homebrew/bin", "/snap/bin", "/var/lib/flatpak/exports/bin"] {
                assert!(trusted_chrome_path_folder(Path::new(folder)), "{folder}");
            }
            for folder in ["/tmp/tools", "/home/me/project/tools", "/usr/local/bin/project", "/opt/homebrew/bin/../project", ".", ""] {
                assert!(!trusted_chrome_path_folder(Path::new(folder)), "{folder}");
            }
            assert!(trusted_chrome_destination(Path::new("/opt/google/chrome/chrome")));
            assert!(trusted_chrome_destination(Path::new("/opt/homebrew/Caskroom/chromium/1/Chromium.app/Contents/MacOS/Chromium")));
            assert!(!trusted_chrome_destination(Path::new("/opt/google/chrome-project/chromium")));
        }
        let folder = Folder(std::env::temp_dir().join(format!("pandacode-chrome-link-{}", uuid::Uuid::new_v4().simple())));
        fs::create_dir(&folder.0).unwrap();
        let planted = executable(&folder.0, "chromium");
        assert!(!trusted_chrome_destination(&fs::canonicalize(planted).unwrap()));
    }

    #[test]
    fn fixed_per_user_chrome_destinations_remain_trusted() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        for candidate in system_chrome_candidates(home.as_deref(), local_app_data.as_deref()) {
            assert!(trusted_chrome_destination(&candidate), "{}", candidate.display());
        }
    }

    #[test]
    fn system_chrome_candidates_name_fixed_locations_for_this_os() {
        let home = Path::new(if cfg!(windows) { r"C:\Users\me" } else { "/Users/me" });
        let candidates = system_chrome_candidates(Some(home), Some(home));
        let has = |path: &str| candidates.iter().any(|candidate| candidate == Path::new(path));
        if cfg!(target_os = "macos") {
            assert!(has("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
            assert!(has("/Users/me/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
            assert!(has("/Applications/Chromium.app/Contents/MacOS/Chromium"));
        } else if cfg!(windows) {
            assert!(has(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
            assert!(has(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"));
            assert!(has(r"C:\Users\me\Google\Chrome\Application\chrome.exe"));
        } else {
            for path in [
                "/usr/bin/google-chrome-stable",
                "/usr/bin/google-chrome",
                "/opt/google/chrome/chrome",
                "/usr/bin/chromium",
                "/usr/bin/chromium-browser",
            ] {
                assert!(has(path), "{path}");
            }
        }
        // A relative per-user folder is ignored, so the current directory never counts.
        let relative = system_chrome_candidates(Some(Path::new("me")), Some(Path::new("me")));
        assert!(relative.iter().all(|candidate| candidate.is_absolute()), "{relative:?}");
    }
}
