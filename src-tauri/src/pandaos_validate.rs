//! Validation for PandaOS targets (`pandaos.json`) and the boat API address `cloud_connect` uses.
//! The settings form applies the same rules (`src/pandaos-model.ts`); both are checked against
//! `tests/fixtures/pandaos-validation.json`.
use super::{ensure_plain_file, is_plain_file, now_ms, open_regular, Target, TargetInput, LOCK_POLL, LOCK_TIMEOUT_ERROR};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use crate::Result;
use reqwest::Url;

#[derive(Debug)]
pub(crate) enum WriteLock {
    Advisory { _file: File },
    Dot { _file: Box<DotLock> },
}

#[derive(Debug)]
pub(crate) struct DotLock {
    path: PathBuf,
    token: String,
    meta: fs::Metadata,
}

impl DotLock {
    pub(super) fn acquire(path: &Path, timeout: Duration) -> Result<Self> {
        let path = path.with_added_extension("dotlock");
        let deadline = Instant::now() + timeout;
        loop {
            match Self::create(&path) {
                Ok(lock) => return Ok(lock),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(LOCK_TIMEOUT_ERROR.into());
                    }
                    if !try_remove_stale_dotlock(&path, false).map_err(|error| format!("Could not inspect lock owner: {error}"))? {
                        std::thread::sleep(LOCK_POLL.min(remaining));
                    }
                }
                Err(error) => return Err(format!("Could not lock PandaOS targets: {error}")),
            }
        }
    }

    fn create(path: &Path) -> std::io::Result<Self> {
        if path.symlink_metadata().is_ok() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        Self::publish(path, |from, to| fs::hard_link(from, to))
    }

    pub(super) fn publish(path: &Path, link: impl FnOnce(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<Self> {
        let token = uuid::Uuid::new_v4().to_string();
        let tmp = path.with_added_extension(format!("{token}.tmp"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&tmp)?;
        let published = (|| {
            let pid = std::process::id();
            writeln!(file, "pid={pid}\nts={}\ntoken={token}\nhost={}", now_ms(), current_host())?;
            if let Some(start) = process_start_time(pid) {
                writeln!(file, "start={start}")?;
            }
            file.sync_all()?;
            drop(file);
            let meta = fs::symlink_metadata(&tmp)?;
            match link(&tmp, path) {
                Err(error) if error.kind() == ErrorKind::Unsupported => rename_lock_exclusive(&tmp, path)?,
                result => result?,
            }
            Ok(Self { path: path.into(), token, meta })
        })();
        let _ = fs::remove_file(&tmp);
        published
    }

    fn remove_owned(&self) -> std::io::Result<()> {
        let file = open_regular(&self.path)?;
        if same_lock(&self.meta, &file.metadata()?) {
            let mut owner = String::new();
            file.take(512).read_to_string(&mut owner)?;
            if owner.lines().any(|line| line.strip_prefix("token=") == Some(self.token.as_str()))
                && same_lock(&self.meta, &fs::symlink_metadata(&self.path)?)
            {
                fs::remove_file(&self.path)?;
            }
        }
        Ok(())
    }
}

impl Drop for DotLock {
    fn drop(&mut self) {
        // A reclaimer checks that the owner died. A live owner can unlink directly.
        #[cfg(not(windows))]
        let _ = self.remove_owned();
        #[cfg(windows)]
        {
            let deadline = Instant::now() + Duration::from_secs(1);
            while let Err(error) = self.remove_owned() {
                let sharing_error = error.kind() == ErrorKind::PermissionDenied || error.raw_os_error() == Some(32);
                if !sharing_error || Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(LOCK_POLL);
            }
        }
    }
}

/// The alternate publication must also be atomic and refuse an occupied path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_lock_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both paths are valid NUL-terminated strings that live across the call.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

#[cfg(windows)]
fn rename_lock_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS}};
    let wide = |path: &Path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: The strings are NUL-terminated. Zero flags disallow overwriting the destination.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|error| std::io::Error::from_raw_os_error(error.code().0 & 0xffff))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn rename_lock_exclusive(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(ErrorKind::Unsupported.into())
}

fn try_remove_stale_dotlock(path: &Path, require_age: bool) -> std::io::Result<bool> {
    match reclaim_dotlock(path, require_age) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
        result => result,
    }
}

/// A recursive reclaim must meet this age threshold as well as prove the owner died.
const STALE_LOCK_AGE: Duration = Duration::from_secs(30);

/// Recheck the file and its owner under the reclaim lock so concurrent waiters can't unlink
/// a replacement. An abandoned reclaim lock itself needs the same protection before unlink.
fn reclaim_dotlock(path: &Path, require_age: bool) -> std::io::Result<bool> {
    // Only proven-dead owners need reclaim arbitration. Keep the file open so its
    // identity cannot be reused while we wait to check it again.
    let Some((_file, before)) = stale_dotlock(path, require_age)? else { return Ok(false) };
    let reclaim = path.with_added_extension("reclaim");
    let _guard = match DotLock::create(&reclaim) {
        Ok(guard) => guard,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            try_remove_stale_dotlock(&reclaim, true)?;
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    let Some((_current, after)) = stale_dotlock(path, require_age)? else { return Ok(false) };
    if same_lock(&before, &after) && same_lock(&before, &fs::symlink_metadata(path)?) {
        fs::remove_file(path)?;
        return Ok(true);
    }
    Ok(false)
}

pub(super) fn stale_dotlock(path: &Path, require_age: bool) -> std::io::Result<Option<(File, fs::Metadata)>> {
    let file = open_regular(path).and_then(ensure_plain_file)?;
    let meta = file.metadata()?;
    let old = meta.modified().ok().and_then(|mtime| mtime.elapsed().ok()).is_some_and(|age| age > STALE_LOCK_AGE);
    if require_age && !old {
        return Ok(None);
    }
    let mut owner = String::new();
    (&file).take(512).read_to_string(&mut owner).or_else(|error| {
        if error.kind() == ErrorKind::InvalidData { Ok(0) } else { Err(error) }
    })?;
    // Age alone cannot distinguish a dead owner from a writer on another host.
    Ok((owner_is_gone(&owner) == Some(true)).then_some((file, meta)))
}

fn same_lock(before: &fs::Metadata, after: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return false;
        }
    }
    is_plain_file(after) && before.len() == after.len() && before.modified().ok() == after.modified().ok()
}

pub(super) fn current_host() -> String {
    #[cfg(unix)]
    let host = {
        let mut buf = [0u8; 256];
        // SAFETY: The buffer is writable for the supplied length.
        let result = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
        (result == 0).then(|| std::ffi::CStr::from_bytes_until_nul(&buf).ok()?.to_str().ok().map(str::to_owned)).flatten()
    };
    #[cfg(windows)]
    let host = std::env::var("COMPUTERNAME").ok();
    #[cfg(not(any(unix, windows)))]
    let host: Option<String> = None;
    host.filter(|host| !host.is_empty() && host.len() <= 255 && host.bytes().all(|byte| byte.is_ascii_graphic()))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(target_os = "macos")]
pub(super) fn process_start_time(pid: u32) -> Option<u64> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: proc_pidinfo may write up to size bytes into the supplied buffer.
    let written = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    if written != size {
        return None;
    }
    // SAFETY: A complete PROC_PIDTBSDINFO response initialized the buffer.
    let info = unsafe { info.assume_init() };
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(target_os = "linux")]
pub(super) fn process_start_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The process name can contain spaces and parentheses. The suffix starts at field 3.
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(windows)]
fn windows_start_time(pid: u32) -> windows::core::Result<Option<u64>> {
    use windows::Win32::{Foundation::{CloseHandle, FILETIME}, System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION}};
    let (mut creation, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: No handle is inherited and GetProcessTimes receives writable FILETIMEs.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    let result = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    let _ = unsafe { CloseHandle(handle) };
    Ok(result.ok().map(|()| (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)))
}

#[cfg(windows)]
pub(super) fn process_start_time(pid: u32) -> Option<u64> {
    windows_start_time(pid).ok().flatten()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn process_start_time(_: u32) -> Option<u64> { None }

pub(super) fn owner_is_gone(owner: &str) -> Option<bool> {
    let field = |prefix| owner.lines().find_map(|line| line.strip_prefix(prefix));
    let host = field("host=")?;
    if host == "unknown" || host != current_host() {
        return None;
    }
    let pid = field("pid=")?.parse::<u32>().ok().filter(|&pid| pid != 0)?;
    #[cfg(unix)]
    let actual = {
        let local_pid = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: Signal zero queries the positive PID without signaling it.
        if unsafe { libc::kill(local_pid, 0) } != 0 {
            return (std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)).then_some(true);
        }
        process_start_time(pid)?
    };
    #[cfg(windows)]
    let actual = match windows_start_time(pid) {
        Ok(start) => start?,
        Err(error) => return (error.code() == windows::core::HRESULT::from_win32(windows::Win32::Foundation::ERROR_INVALID_PARAMETER.0)).then_some(true),
    };
    #[cfg(not(any(unix, windows)))]
    let actual = process_start_time(pid)?;
    Some(actual != field("start=")?.parse::<u64>().ok()?)
}

pub(super) fn open_lock_file(path: &Path) -> Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    super::windows_no_follow(&mut options);
    options.open(path).and_then(ensure_plain_file).map_err(|e| format!("Could not lock PandaOS targets: {e}"))
}

/// Polls a non-blocking advisory lock (exclusive for a save or delete, shared for a load) until
/// `timeout` (`Ok(false)`), so a stuck window never hangs this one while it holds the store mutex.
pub(super) fn poll_lock(file: &std::fs::File, exclusive: bool, timeout: Duration) -> std::io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        match if exclusive { file.try_lock() } else { file.try_lock_shared() } {
            Ok(()) => return Ok(true),
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(LOCK_POLL),
            Err(std::fs::TryLockError::WouldBlock) => return Ok(false),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

/// True when the file system cannot do advisory locks at all (some network or FUSE mounts).
pub(super) fn is_lock_unsupported(error: &std::io::Error) -> bool {
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(c) if c == libc::ENOLCK || c == libc::ENOSYS || c == libc::ENOTSUP || c == libc::EOPNOTSUPP) {
        return true;
    }
    error.kind() == std::io::ErrorKind::Unsupported
}

/// Whether the lock is held: `Ok(false)` only when `allow_unsupported` and the file system cannot
/// lock at all. A timeout or any other lock error fails.
pub(super) fn acquire_lock_or_unsupported(polled: std::io::Result<bool>, allow_unsupported: bool) -> Result<bool> {
    match polled {
        Ok(true) => Ok(true),
        Ok(false) => Err(LOCK_TIMEOUT_ERROR.into()),
        Err(error) if allow_unsupported && is_lock_unsupported(&error) => Ok(false),
        Err(error) => Err(format!("Could not lock PandaOS targets: {error}")),
    }
}

/// Use the same exclusive lock for every participant in a data transaction.
pub(crate) fn lock_file(path: &Path, data_path: &Path, timeout: Duration) -> Result<WriteLock> {
    let file = open_lock_file(path)?;
    if !force_dot_lock() && acquire_lock_or_unsupported(poll_lock(&file, true, timeout), true)? {
        Ok(WriteLock::Advisory { _file: file })
    } else {
        Ok(WriteLock::Dot { _file: Box::new(DotLock::acquire(data_path, timeout)?) })
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: makes `lock_file` on this thread behave as on a file system without advisory locks.
    pub(crate) static FORCE_DOT_LOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn force_dot_lock() -> bool {
    FORCE_DOT_LOCK.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn force_dot_lock() -> bool {
    false
}

pub(super) const MAX_NAME: usize = 60;
pub(super) const MAX_HOST: usize = 253;
pub(super) const MAX_USER: usize = 32;
pub(super) const MAX_LABEL: usize = 63;
pub(super) const MAX_EMAIL: usize = 254;
pub(super) const MAX_URL: usize = 2048;
pub(super) const MAX_ID: usize = 64;
pub(super) const MAX_STEPS: usize = 32;
pub(super) const MAX_STEP: usize = 64;
/// Raw (pre-dedup) cap: a huge array of repeated CLIs is refused before any per-item work.
pub(super) const MAX_CLIS_RAW: usize = 16;
pub(super) const MODES: &[&str] = &["connect", "install-remote", "install-usb", "boat-server"];
pub(super) const PROFILES: &[&str] = &["headless", "desktop", "server"];
pub(super) const INSTALL_METHODS: &[&str] = &["kexec", "iso"];
pub(super) const AGENT_CLIS: &[&str] = &["claude-code", "codex", "gemini-cli", "opencode"];

/// `^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$`, so an id can never carry markup or quotes into the settings.
pub(super) fn validate_id(id: &str) -> Result<String> {
    let safe = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    if !(1..=MAX_ID).contains(&id.len()) || !id.starts_with(|c: char| c.is_ascii_alphanumeric()) || !id.bytes().all(safe) {
        return Err("This PandaOS target id is not valid.".into());
    }
    Ok(id.to_owned())
}

/// Control characters are refused before trimming, so `"box\n"` never passes as `"box"`. Only ASCII
/// spaces are trimmed: a leading or trailing NBSP, U+3000 or U+2028 stays and is refused by the field.
pub(super) fn trimmed<'a>(raw: &'a str, error: &str) -> Result<&'a str> {
    (!raw.chars().any(char::is_control)).then(|| raw.trim_matches(' ')).ok_or_else(|| error.to_owned())
}

/// `"connect\n"` or a NBSP-padded value is refused: only ASCII spaces are trimmed (see `trimmed`).
pub(super) fn one_of(value: &str, allowed: &[&str], what: &str) -> Result<String> {
    let error = format!("Choose a valid {what}: {}.", allowed.join(", "));
    let value = trimmed(value, &error)?;
    allowed.contains(&value).then(|| value.to_owned()).ok_or(error)
}

/// Every `Cf` format control (bidi, zero-width…), non-ASCII `Zs` space, line separator or blank filler could
/// disguise a label in lists; quotes and angle brackets never belong in one.
pub(super) fn is_unsafe_label_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00A0}' | '\u{00AD}' | '\u{034F}' | '\u{0600}'..='\u{0605}' | '\u{061C}' | '\u{06DD}' | '\u{070F}' | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{115F}'..='\u{1160}' | '\u{1680}' | '\u{17B4}'..='\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{2000}'..='\u{200F}' | '\u{2028}'..='\u{202F}' | '\u{205F}'..='\u{206F}')
        || matches!(c, '\u{2800}' | '\u{3000}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFF}' | '\u{110BD}' | '\u{110CD}' | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E01EF}' | '<' | '>' | '"' | '\'')
}

/// `^[A-Za-z0-9][A-Za-z0-9-]{0,59}$`, the same rule as the settings form's device name.
pub(super) fn is_device_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len()) && name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A boat server keeps a free-form label; every other mode names a device, which reaches shell commands.
pub(super) fn validate_name(name: &str, mode: &str) -> Result<String> {
    let label_error = format!("Give the target a name of up to {MAX_NAME} characters, without quotes, < or >.");
    // Checked on the raw input, so an edge NBSP or U+2028 is refused rather than trimmed away.
    if mode == "boat-server" && name.chars().any(is_unsafe_label_char) {
        return Err(label_error);
    }
    let name = trimmed(name, &label_error)?;
    if mode == "boat-server" {
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(label_error);
        }
    } else if !is_device_name(name) {
        return Err(format!("Use a device name of up to {MAX_NAME} letters, digits and dashes, starting with a letter or digit."));
    }
    Ok(name.to_owned())
}

/// A host name or IPv4 address (dotted labels, no trailing dot) or an IPv6 literal, optionally in [brackets].
pub(super) const HOST_ERROR: &str = "Enter a host name, IPv4 or IPv6 address (letters, digits, dots and dashes; IPv6 may use [brackets]).";

/// 1..=63 ASCII letters, digits or inner dashes.
pub(super) fn is_label(label: &str) -> bool {
    (1..=MAX_LABEL).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-') && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Never an SSH option (`-o…`), a port suffix or anything a shell interprets. All-numeric names must
/// be a real IPv4 address (so `999.999.999.999` and `1.2.3` fail), the same rule as the settings form.
pub(super) fn is_strict_host(host: &str) -> bool {
    if host.contains([':', '[', ']']) {
        // A bracket on one side only stays in `inner`, which IPv6 parsing refuses.
        let inner = host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')).unwrap_or(host);
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    if host.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return host.parse::<std::net::Ipv4Addr>().is_ok();
    }
    host.len() <= MAX_HOST && host.split('.').all(is_label)
}

pub(crate) fn validate_host(host: &str) -> Result<String> {
    let host = trimmed(host, HOST_ERROR)?;
    if host.is_empty() || is_strict_host(host) {
        Ok(host.to_owned())
    } else {
        Err(HOST_ERROR.into())
    }
}

pub(crate) fn validate_ssh_user(user: &str) -> Result<String> {
    let user = trimmed(user, "Enter an SSH user without control characters.")?;
    if user.is_empty() {
        return Ok(String::new());
    }
    let safe = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    let first_ok = user.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
    if user.len() > MAX_USER || !first_ok || !user.bytes().all(safe) {
        return Err(format!("Enter an SSH user of up to {MAX_USER} letters, digits, dots, dashes or underscores, starting with a letter or underscore."));
    }
    Ok(user.to_owned())
}

pub(crate) fn validate_port(port: u16) -> Result<u16> {
    if port == 0 {
        return Err("Enter an SSH port between 1 and 65535.".into());
    }
    Ok(port)
}

pub(super) const DOMAIN_ERROR: &str = "Enter a lowercase domain such as boat.example.com (letters, digits, dots and dashes).";

/// Lowercase dotted labels ending in a 2..=63 letter TLD, the same rule as `panda-install.sh`.
pub(super) fn is_domain(domain: &str) -> bool {
    let tld = domain.rsplit('.').next().unwrap_or_default();
    (4..=MAX_HOST).contains(&domain.len())
        && domain.contains('.')
        && !domain.bytes().any(|b| b.is_ascii_uppercase())
        && domain.split('.').all(is_label)
        && (2..=MAX_LABEL).contains(&tld.len())
        && tld.bytes().all(|b| b.is_ascii_lowercase())
}

pub(super) fn validate_domain(domain: &str) -> Result<String> {
    let domain = trimmed(domain, DOMAIN_ERROR)?;
    if domain.is_empty() || is_domain(domain) {
        Ok(domain.to_owned())
    } else {
        Err(DOMAIN_ERROR.into())
    }
}

pub(super) const EMAIL_ERROR: &str = "Enter a valid email address for certificate notices.";

/// `local@domain.tld`: one `@`, a local part of `[A-Za-z0-9._%+-]` not starting with `-` (so it can
/// never read as an option such as `--acme-email -x@…`) and a lowercase domain.
pub(super) fn validate_email(email: &str) -> Result<String> {
    let email = trimmed(email, EMAIL_ERROR)?;
    if email.is_empty() {
        return Ok(String::new());
    }
    let (local, domain) = email.split_once('@').ok_or(EMAIL_ERROR)?;
    let local_ok = !local.is_empty() && !local.starts_with('-') && local.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'));
    if email.len() > MAX_EMAIL || !local_ok || !is_domain(domain) {
        return Err(EMAIL_ERROR.into());
    }
    Ok(email.to_owned())
}

/// `panda-install --acme-email` is optional (Caddy then registers without a contact), so an empty
/// address is stored as `""` for every profile, `server` included; control characters are refused
/// first and anything else non-empty must be a valid address.
pub(super) fn validate_acme_email(raw: &str) -> Result<String> {
    let email = trimmed(raw, EMAIL_ERROR)?;
    if email.is_empty() { Ok(String::new()) } else { validate_email(email) }
}

/// Each listed once, in the order given, from a fixed vocabulary.
pub(super) fn dedup<T: PartialEq + Clone>(items: &[T]) -> Vec<T> {
    items.iter().enumerate().filter(|(i, item)| !items[..*i].contains(item)).map(|(_, item)| item.clone()).collect()
}

pub(super) fn validate_agent_clis(clis: &[String]) -> Result<Vec<String>> {
    if clis.len() > MAX_CLIS_RAW {
        return Err(format!("Choose up to {MAX_CLIS_RAW} agent CLIs."));
    }
    // A control character is kept (not trimmed), so `"claude-code\r"` is refused as unknown below.
    let clis: Vec<String> = dedup(&clis.iter().map(|c| if c.chars().any(char::is_control) { c.clone() } else { c.trim_matches(' ').to_owned() }).collect::<Vec<_>>());
    if let Some(unknown) = clis.iter().find(|c| !AGENT_CLIS.contains(&c.as_str())) {
        let shown: String = unknown.chars().filter(|c| !c.is_control()).take(40).collect();
        return Err(format!("“{shown}” is not a supported agent CLI. Choose from {}.", AGENT_CLIS.join(", ")));
    }
    Ok(clis)
}

pub(super) fn validate_steps(steps: &[String]) -> Result<Vec<String>> {
    // Capped before dedup, so 10,000 repeats of one id are refused rather than collapsed.
    if steps.len() > MAX_STEPS {
        return Err(format!("Track up to {MAX_STEPS} checklist steps."));
    }
    let steps = dedup(steps);
    let safe = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_');
    if steps.iter().any(|s| s.is_empty() || s.len() > MAX_STEP || !s.chars().all(safe)) {
        return Err(format!("Checklist step ids use up to {MAX_STEP} lowercase letters, digits, dashes or underscores."));
    }
    Ok(steps)
}

/// `Url` normalizes hosts (`127.1` → `127.0.0.1`, IPv6 in brackets), so names compare exactly.
pub(super) fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]")
}

pub(crate) const PROBE_ADDRESS_ERROR: &str = "The boat probe refused an unsafe destination address. Plain HTTP requires loopback. HTTPS cannot use link-local, unspecified, broadcast or multicast addresses, or cloud metadata endpoints (IMDS).";

#[derive(Debug)]
struct ProbeAddressRefused;

impl std::fmt::Display for ProbeAddressRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PROBE_ADDRESS_ERROR)
    }
}

impl std::error::Error for ProbeAddressRefused {}

pub(crate) fn probe_address_refused(error: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(error), |error| error.source()).any(|error| {
        error.is::<ProbeAddressRefused>() || error.downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref).is_some_and(|inner| inner.is::<ProbeAddressRefused>())
    })
}

/// Validate every resolved candidate. RFC1918, ULA and Tailscale CGNAT are intentionally
/// allowed for self-hosted HTTPS. IMDS, link-local, unspecified, broadcast and multicast are
/// blocked. HTTPS loopback requires an explicit loopback host; HTTP uses loopback only.
pub(crate) fn validate_probe_addrs(url: &Url, addrs: Vec<SocketAddr>) -> std::io::Result<Vec<SocketAddr>> {
    let loopback_host = is_loopback(url) || probe_literal_ip(url).is_some_and(|ip| ip.to_canonical().is_loopback());
    let allowed = |addr: &SocketAddr| match url.scheme() {
        "http" => is_loopback(url) && addr.ip().is_loopback(),
        "https" => !is_unsafe_destination_ip(addr.ip()) && (loopback_host || !addr.ip().to_canonical().is_loopback()),
        _ => false,
    };
    if !addrs.iter().all(allowed) {
        return Err(std::io::Error::new(ErrorKind::PermissionDenied, ProbeAddressRefused));
    }
    Ok(addrs)
}

fn is_unsafe_destination_ip(ip: IpAddr) -> bool {
    const EC2_IPV6_IMDS: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254);
    let ip = ip.to_canonical();
    ip.is_unspecified() || ip.is_multicast() || match ip {
        IpAddr::V4(ip) => ip.is_link_local() || ip.is_broadcast(),
        IpAddr::V6(ip) => ip.is_unicast_link_local() || ip == EC2_IPV6_IMDS,
    }
}

pub(super) const SSH_PROBE_ADDRESS_ERROR: &str = "The SSH probe refused an unsafe destination address. SSH probes cannot use link-local, unspecified, broadcast or multicast addresses, or cloud metadata endpoints (IMDS).";

pub(super) fn validate_ssh_probe_addrs(addrs: Vec<SocketAddr>) -> std::io::Result<Vec<SocketAddr>> {
    if addrs.iter().any(|addr| is_unsafe_destination_ip(addr.ip())) {
        return Err(std::io::Error::new(ErrorKind::PermissionDenied, SSH_PROBE_ADDRESS_ERROR));
    }
    Ok(addrs)
}

pub(super) fn validate_ssh_probe_literal(host: &str) -> std::io::Result<()> {
    if host.parse::<IpAddr>().ok().is_some_and(is_unsafe_destination_ip) {
        return Err(std::io::Error::new(ErrorKind::PermissionDenied, SSH_PROBE_ADDRESS_ERROR));
    }
    Ok(())
}

fn probe_literal_ip(url: &Url) -> Option<IpAddr> {
    url.host_str().and_then(|host| host.trim_matches(['[', ']']).parse().ok())
}

pub(crate) fn validate_probe_literal(url: &Url) -> std::io::Result<()> {
    if let Some(ip) = probe_literal_ip(url) {
        validate_probe_addrs(url, vec![SocketAddr::new(ip, 0)])?;
    }
    Ok(())
}

/// The same text as `ACCESS_REQUIRED_ERROR` in `src/pandaos-core.ts`.
pub(super) const ACCESS_REQUIRED_ERROR: &str = "Pick a way to reach the box to continue.";
pub(super) const URL_ERROR: &str = "Enter the boat API address, such as https://boat.example.com.";
pub(super) const CREDENTIALS_ERROR: &str = "Remove the user name or password from the boat API address; keys are stored separately.";
pub(super) const QUERY_ERROR: &str = "Remove query parameters or fragments from the boat API address; keys are stored separately.";
/// Shell metacharacters and `\\` (which URL parsers read as `/`), refused anywhere in the address.
pub(super) const URL_SHELL_CHARS: &[char] = &['\'', '"', '`', '$', '\\', ';', '|', '&', '<', '>', '(', ')', '{', '}', '*', '!', '^'];

/// HTTPS, or HTTP to this machine only; never credentials, shell characters or non-ASCII in the URL.
pub(crate) fn parse_boat_url(raw: &str) -> Result<Url> {
    let raw = trimmed(raw, "The boat API address cannot contain control characters.")?;
    // Url::parse silently drops tabs and newlines, so they are refused before parsing.
    if raw.is_empty() || raw.len() > MAX_URL || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(URL_ERROR.into());
    }
    // Url::parse turns look-alike letters (Cyrillic `о`) into punycode; only `xn--` names are taken.
    if !raw.is_ascii() {
        return Err("Use only ASCII characters in the boat API address (write international names as xn--…).".into());
    }
    // `https:host` and `https:/host` parse as `https://host`; only the literal `scheme://` form is taken.
    let scheme = |p: &str| raw.get(..p.len()).is_some_and(|head| head.eq_ignore_ascii_case(p)).then(|| &raw[p.len()..]);
    let rest = scheme("https://").or_else(|| scheme("http://")).ok_or("The boat API address must start with https://.")?;
    // `Url` drops an empty user info (`https://:@host`), reads `https:///@host` as `https://host` and decodes `%6d` in hosts.
    let authority = rest.split('/').next().unwrap_or("");
    if rest.starts_with('/') || authority.contains(['@', '%']) {
        return Err(if authority.contains('@') { CREDENTIALS_ERROR } else { URL_ERROR }.into());
    }
    if raw.contains(['?', '#']) {
        return Err(QUERY_ERROR.into());
    }
    if raw.contains(URL_SHELL_CHARS) {
        return Err("The boat API address cannot contain quotes, backslashes or shell characters; the host can only use letters, digits, dots and dashes.".into());
    }
    let url = Url::parse(raw).map_err(|_| URL_ERROR.to_owned())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(CREDENTIALS_ERROR.into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(QUERY_ERROR.into());
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("The boat API address needs a host.".into());
    }
    // `Url` accepts hosts such as `a&reboot&b.example.com`; only plain names and IP addresses pass.
    if !url.host_str().is_some_and(is_strict_host) {
        return Err("The boat API host can only use letters, digits, dots and dashes, or an IP address.".into());
    }
    if canonical_boat_url(&url).len() > MAX_URL {
        return Err(URL_ERROR.into());
    }
    match url.scheme() {
        "https" => Ok(url),
        "http" if is_loopback(&url) => Ok(url),
        "http" => Err("Use https:// for the boat API; plain http:// is only allowed for this computer (localhost).".into()),
        _ => Err("The boat API address must start with https://.".into()),
    }
}

/// The WHATWG/`Url` serialization (lowercase scheme and host, default port dropped, `1.2.3` →
/// `1.2.0.3`, dot segments resolved), the same string as `new URL(raw).href` in the settings form,
/// without the lone `/` of an empty path, so `https://boat.example.com` is stored as typed.
pub(super) fn canonical_boat_url(url: &Url) -> String {
    let text = url.as_str();
    if url.path() == "/" { text.strip_suffix('/').unwrap_or(text).to_owned() } else { text.to_owned() }
}

pub(super) fn validate_boat_url(raw: &str) -> Result<String> {
    let raw = trimmed(raw, "The boat API address cannot contain control characters.")?;
    if raw.is_empty() {
        return Ok(String::new());
    }
    parse_boat_url(raw).map(|url| canonical_boat_url(&url))
}

/// The same checks as the PandaOS boat address, but `https://` only: what `cloud_connect` sends the key to.
pub(crate) fn validate_https_boat_url(raw: &str) -> Result<String> {
    let raw = trimmed(raw, "The boat API address cannot contain control characters.")?;
    let url = parse_boat_url(raw)?;
    if url.scheme() != "https" {
        return Err("The boat API URL must start with https://.".into());
    }
    Ok(canonical_boat_url(&url))
}

fn validate_remote_device_id(raw: &str) -> Result<String> {
    let id = raw.trim();
    if id.len() > 128 || !id.bytes().all(|byte| (b'!'..=b'~').contains(&byte)) {
        return Err("Remote device ID must be 128 printable ASCII characters or fewer, with no spaces.".into());
    }
    Ok(id.to_owned())
}

pub(super) fn validated(input: TargetInput, id: String, created_at: u64, updated_at: u64) -> Result<Target> {
    if input.connect_t3_code && input.t3_direct {
        return Err("Choose either T3 Code Connect or Direct T3 Code, not both.".into());
    }
    let mode = one_of(&input.mode, MODES, "mode")?;
    let profile = one_of(&input.profile, PROFILES, "profile")?;
    let target = Target {
        id,
        name: validate_name(&input.name, &mode)?,
        mode,
        acme_email: validate_acme_email(&input.acme_email)?,
        profile,
        host: validate_host(&input.host)?,
        ssh_user: validate_ssh_user(&input.ssh_user)?,
        ssh_port: validate_port(input.ssh_port)?,
        install_method: one_of(&input.install_method, INSTALL_METHODS, "install method")?,
        domain: validate_domain(&input.domain)?,
        untrusted_tenants: input.untrusted_tenants,
        connect_panda_code: input.connect_panda_code,
        connect_t3_code: input.connect_t3_code,
        t3_direct: input.t3_direct,
        own_relay: input.own_relay,
        agent_clis: validate_agent_clis(&input.agent_clis)?,
        boat_api_url: validate_boat_url(&input.boat_api_url)?,
        remote_device_id: validate_remote_device_id(&input.remote_device_id)?,
        checked_steps: validate_steps(&input.checked_steps)?,
        created_at,
        updated_at,
    };
    cross_check(&target)?;
    Ok(target)
}

/// The cross-field rules (after every field passed on its own), the same as `crossCheck` in the settings
/// preview: SSH details where the setup uses SSH, a boat URL for a boat server, a domain for a server
/// install, and a way to reach any box but a server install. Applied on save and on load alike.
fn cross_check(target: &Target) -> Result<()> {
    let boat = target.mode == "boat-server";
    let install = matches!(target.mode.as_str(), "install-remote" | "install-usb");
    // Virtual ISO starts in the console. Optional SSH hosts still require a user when supplied.
    let remote = target.mode == "install-remote";
    let ssh_required = (remote && target.install_method != "iso") || (target.mode == "connect" && target.t3_direct);
    if ssh_required && target.host.is_empty() {
        return Err("Enter the SSH host for this setup.".into());
    }
    let optional_ssh = remote || (target.mode == "install-usb" && target.t3_direct);
    if (ssh_required || (optional_ssh && !target.host.is_empty())) && target.ssh_user.is_empty() {
        return Err("Enter the SSH user for this setup.".into());
    }
    if boat && target.boat_api_url.is_empty() {
        return Err(URL_ERROR.into());
    }
    if install && target.profile == "server" && target.domain.is_empty() {
        return Err("Enter the domain for this server install.".into());
    }
    let access = target.connect_panda_code || target.connect_t3_code || target.t3_direct || target.own_relay;
    // A server install may come up with no way in yet; a connect setup needs an access method, and a
    // server it connects to may get by with an agent CLI alone.
    let server_exempt = target.profile == "server" && (install || !target.agent_clis.is_empty());
    if !boat && !access && !server_exempt {
        return Err(ACCESS_REQUIRED_ERROR.into());
    }
    Ok(())
}
