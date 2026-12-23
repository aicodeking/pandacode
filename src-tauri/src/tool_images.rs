//! Images an agent looked at during a task (a Read of `/tmp/shot.png`, Codex
//! `imageView`, Kimi `Reading media: <path>`, a progress snapshot under
//! `.pandacode/progress-shots/`), shown inline on the tool row.
//!
//! Absolute paths usually live outside the task checkout, so `workspace_image`
//! cannot serve them; relative paths are resolved against the task's checkout and
//! must stay inside it. Either way a path is served only when one of the session's
//! own tool records names it in an image-bearing place (`tool_images_auth`), it is a
//! PNG/JPEG/GIF/WebP whose bytes really are that image, and it is at most 25 MB.
//! Network paths (`\\host\share`, `//host/share`, the `/net` and `/Network`
//! automounts) are never opened.
//!
//! Thumbnails ask with a longest edge (`load_sized`): once the path is authorized
//! the image is decoded under `image::Limits` and returned downscaled, so rows and
//! cards never hold the full bytes; only the viewer asks for the whole image, whose
//! header is read first so an image too large to decode is refused there too, and
//! whose frames (GIF, animated WebP, APNG) are counted from the container so an
//! animation with too many canvas pixels in all is refused as well.

use crate::memory_release::governor::{MemoryClass, MemoryGovernor, MemoryLease, GOVERNOR, TOOL_IMAGES_LIMIT};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Largest viewed image returned to the webview.
pub const TOOL_IMAGE_LIMIT: u64 = 25 * 1024 * 1024;

pub const ERR_BAD_PATH: &str = "This image path cannot be shown";
pub const ERR_NETWORK: &str = "Network image paths are not shown";
pub const ERR_OUTSIDE: &str = "The image is outside this task's folder";
pub const ERR_EXTENSION: &str = "Only PNG, JPEG, GIF and WebP images can be shown";
pub const ERR_NOT_VIEWED: &str = "This image was not viewed in this task";
pub const ERR_MISSING: &str = "The image is missing or not a regular file";
pub const ERR_TOO_LARGE: &str = "The image is larger than 25 MB";
pub const ERR_HARD_LINKED: &str = "The image is hard-linked elsewhere, so it is not shown";
pub const ERR_NOT_IMAGE: &str = "The file is not a PNG, JPEG, GIF or WebP image";
pub const ERR_UNDECODABLE: &str = "The image could not be read";
const ERR_IMAGE_BUDGET: &str = "There isn't enough memory to show this image. Try again later.";
pub const ERR_ELSEWHERE: &str = "This image is on another machine";
pub const ERR_DIMENSIONS: &str = "The image is too large to show (over 16384 pixels on a side or 64 megapixels)";
pub const ERR_ANIMATION: &str = "The animation is too large to show (over 256 megapixels across its frames)";

/// The longest edge a downscaled request may ask for, clamped to this range.
pub const MIN_EDGE: u32 = 16;
pub const MAX_EDGE: u32 = 2048;
/// Decompression-bomb guard: images wider or taller than this, or needing more
/// memory than `MAX_DECODE_ALLOC` to decode, are never decoded.
const MAX_DECODE_SIDE: u32 = 16_384;
const MAX_DECODE_ALLOC: u64 = TOOL_IMAGES_LIMIT as u64;
/// The most pixels an image the viewer shows whole may have (4 bytes each fills
/// `MAX_DECODE_ALLOC`), so the webview never decodes a bomb either.
const MAX_DECODE_PIXELS: u64 = MAX_DECODE_ALLOC / 4;
/// The most canvas pixels summed over an animation's frames (GIF, animated WebP,
/// APNG) the viewer shows whole: the webview keeps decoded frames around.
const MAX_ANIMATION_PIXELS: u64 = 4 * MAX_DECODE_PIXELS;
/// Sources over this many pixels are thumbnailed at no more than `LARGE_SOURCE_EDGE`.
const LARGE_SOURCE_PIXELS: u64 = 40_000_000;
const LARGE_SOURCE_EDGE: u32 = 1024;
/// macOS `MNT_LOCAL` (`sys/mount.h`): set on every mount that is not remote.
#[cfg(any(test, target_os = "macos"))]
const MNT_LOCAL: u32 = 0x0000_1000;
/// Linux network filesystem magics (`linux/magic.h`, `fs/ceph`, `fs/coda`).
#[cfg(any(test, target_os = "linux"))]
const NETWORK_MAGICS: [u32; 7] = [0x6969, 0x517B, 0xFF53_4D42, 0xFE53_4D42, 0x5346_414F, 0x00C3_6400, 0x7375_7245];
/// macOS automount roots for network shares (`/net/host/share`, `/Network/Servers/…`).
const AUTOFS_ROOTS: [&str; 2] = ["net", "Network"];
/// Symlinks followed while checking a path before it counts as a loop (as `SYMLOOP_MAX`).
#[cfg(unix)]
const MAX_LINK_HOPS: usize = 40;
/// JPEG quality of downscaled images without transparency.
const THUMB_JPEG_QUALITY: u8 = 82;
/// A sized request for an image that already fits but whose file is larger than
/// this is re-encoded at its own size (JPEG at `REENCODE_JPEG_QUALITY`, PNG with
/// transparency), so a heavy small image never reaches a thumbnail whole.
pub const REENCODE_ABOVE: usize = 512 * 1024;
const REENCODE_JPEG_QUALITY: u8 = 85;

/// A validated image request: absolute, or relative to the task's checkout.
#[derive(Debug, PartialEq, Eq)]
pub enum Requested {
    Absolute(PathBuf),
    Relative(PathBuf),
}

/// True for UNC and other network spellings: two leading separators of either kind.
pub fn is_network_path(path: &str) -> bool {
    let mut chars = path.chars();
    matches!((chars.next(), chars.next()), (Some('/' | '\\'), Some('/' | '\\')))
}

/// True for paths under a macOS network automount (`/net/…`, `/Network/…`, any
/// case, as the default volume is case-insensitive): touching them mounts a share.
pub fn is_autofs_path(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::RootDir))
        && components.next().is_some_and(|first| AUTOFS_ROOTS.iter().any(|root| first.as_os_str().eq_ignore_ascii_case(root)))
}

/// Normalizes the requested path: strips `file://` (local files only), refuses
/// network paths and `..`, and requires an image extension. A relative path may
/// hold only plain components (no `~`, drive or root prefix).
pub fn requested_path(raw: &str) -> Result<Requested, String> {
    let trimmed = raw.trim();
    let stripped = match trimmed.strip_prefix("file://") {
        // `file://host/share/x.png` names another computer.
        Some(rest) if !rest.starts_with('/') => return Err(ERR_NETWORK.into()),
        Some(rest) => rest,
        None => trimmed,
    };
    if stripped.is_empty() || stripped.contains('\0') {
        return Err(ERR_BAD_PATH.into());
    }
    let path = Path::new(stripped);
    if is_network_path(stripped) || is_autofs_path(path) {
        return Err(ERR_NETWORK.into());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(ERR_BAD_PATH.into());
    }
    if image_extension(path).is_none() {
        return Err(ERR_EXTENSION.into());
    }
    if path.is_absolute() {
        return Ok(Requested::Absolute(path.to_path_buf()));
    }
    let plain = path.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !plain || stripped.starts_with('~') {
        return Err(ERR_BAD_PATH.into());
    }
    Ok(Requested::Relative(path.to_path_buf()))
}

/// The spellings a tool record may use for a relative path: as given, with and
/// without a leading `./`, and joined to the checkout root (with its macOS
/// `/private` twin).
pub fn relative_spellings(relative: &Path, root: &Path) -> Vec<String> {
    let given = relative.to_string_lossy();
    let bare = given.trim_start_matches("./").to_owned();
    let mut spellings = vec![given.clone().into_owned()];
    for spelling in [bare.clone(), format!("./{bare}")] {
        if !spellings.contains(&spelling) {
            spellings.push(spelling);
        }
    }
    spellings.extend(path_spellings(&root.join(&bare).to_string_lossy()));
    spellings
}

/// The canonical file a relative request names, refused when it (or a symlink
/// along the way) leads outside the checkout or into a network mount.
pub fn resolve_relative(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    let root = root.canonicalize().map_err(|_| ERR_MISSING.to_string())?;
    // A recorded name that links into a network mount is refused before resolving.
    refuse_network_hops(&root.join(relative))?;
    let target = root.join(relative).canonicalize().map_err(|_| ERR_MISSING.to_string())?;
    if target.starts_with(&root) {
        Ok(target)
    } else {
        Err(ERR_OUTSIDE.into())
    }
}

/// The spellings a tool record may use for the same file: macOS links `/tmp`
/// and `/var` into `/private`, and agents print either form.
pub fn path_spellings(path: &str) -> Vec<String> {
    let mut spellings = vec![path.to_owned()];
    for root in ["/tmp", "/var"] {
        if let Some(rest) = path.strip_prefix("/private").filter(|rest| starts_under(rest, root)) {
            spellings.push(rest.to_owned());
        } else if starts_under(path, root) {
            spellings.push(format!("/private{path}"));
        }
    }
    spellings
}

fn starts_under(path: &str, root: &str) -> bool {
    path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'))
}

fn image_extension(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// The image type the leading bytes declare.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Reads an already-authorized path and encodes it as a `data:` URL. The
/// canonical target must still carry an image extension (a symlink to a text
/// file is refused) and its bytes must be an image.
#[cfg(test)]
pub fn encode(path: &Path, limit: u64) -> Result<String, String> {
    encode_within(path, None, limit, None)
}

/// As `encode`; with `within`, the canonical target must also still lie under
/// that (canonical) folder, so a link swapped in after `resolve_relative` is refused.
/// With `max_edge`, the image comes back no larger than that on its longest side.
fn encode_within(path: &Path, within: Option<&Path>, limit: u64, max_edge: Option<u32>) -> Result<String, String> {
    let file = open_checked(path, within, limit)?;
    let size = file.metadata().map_err(|_| ERR_MISSING)?.len();
    if size > limit {
        return Err(ERR_TOO_LARGE.into());
    }
    // Keep a growth sentinel inside the reservation even if the file changes.
    let capacity = usize::try_from(size).ok().and_then(|n| n.checked_add(1)).ok_or(ERR_TOO_LARGE)?;
    let _source = GOVERNOR.try_acquire(MemoryClass::ToolImages, capacity).ok_or(ERR_IMAGE_BUDGET)?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(capacity as u64).read_to_end(&mut bytes).map_err(|_| ERR_MISSING.to_string())?;
    if bytes.len() as u64 != size {
        return Err(ERR_MISSING.into());
    }
    let mime = sniff_image(&bytes).ok_or_else(|| ERR_NOT_IMAGE.to_string())?;
    match max_edge {
        Some(edge) => downscaled(&bytes, mime, edge),
        None => {
            // The viewer decodes the whole image, so its size is checked from the header first.
            let (width, height) = header_dimensions(&bytes, mime)?;
            checked_dimensions(width, height)?;
            checked_gif_frame(&bytes, mime)?;
            checked_animation(width, height, animation_frames(&bytes, mime))?;
            admitted_data_url(&GOVERNOR, mime, &bytes)
        }
    }
}

/// Resolves and opens an authorized path: no hop may lead into a network mount
/// (checked before anything is resolved), the canonical target must be an image
/// file (under `within`, when given) and is opened without following a link
/// swapped in for it; the open handle is checked again for kind, size and place.
fn open_checked(path: &Path, within: Option<&Path>, limit: u64) -> Result<File, String> {
    refuse_network_hops(path)?;
    let target = path.canonicalize().map_err(|_| ERR_MISSING.to_string())?;
    // A link into an automounted share is refused before the file is opened.
    if is_autofs_path(&target) {
        return Err(ERR_NETWORK.into());
    }
    if within.is_some_and(|root| !target.starts_with(root)) {
        return Err(ERR_OUTSIDE.into());
    }
    if image_extension(&target).is_none() {
        return Err(ERR_EXTENSION.into());
    }
    // Checked before opening: opening a FIFO named `x.png` blocks until a writer
    // appears. `target` is canonical, so this is the file itself, not a link.
    if !std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_file()) {
        return Err(ERR_MISSING.into());
    }
    let file = open_no_follow(&target).map_err(|_| ERR_MISSING.to_string())?;
    // Checked again on the open handle, in case the path was swapped in between.
    let metadata = file.metadata().map_err(|_| ERR_MISSING.to_string())?;
    if !metadata.is_file() {
        return Err(ERR_MISSING.into());
    }
    // Another name may be a file outside every authorized place: refused on the
    // open handle, before any byte is read.
    if !single_link(&file, &metadata) {
        return Err(ERR_HARD_LINKED.into());
    }
    if metadata.len() > limit {
        return Err(ERR_TOO_LARGE.into());
    }
    check_opened(&file, within)?;
    Ok(file)
}

/// Whether the open regular file has exactly one name, read from the handle
/// (`st_nlink`; on Windows `nNumberOfLinks`). Unknown elsewhere: refused.
#[cfg(unix)]
fn single_link(_file: &File, metadata: &std::fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(metadata) == 1
}

#[cfg(windows)]
fn single_link(file: &File, _metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open for the call and `info` is a valid out pointer.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.is_ok()
        && info.nNumberOfLinks == 1
}

#[cfg(not(any(unix, windows)))]
fn single_link(_file: &File, _metadata: &std::fs::Metadata) -> bool {
    false
}

/// Opens for reading without following a final symlink (`O_NOFOLLOW`) or
/// waiting on a FIFO or device swapped in after the metadata check
/// (`O_NONBLOCK`; harmless for a regular file). On Windows the open uses
/// `FILE_FLAG_OPEN_REPARSE_POINT` so a final-component reparse swap is
/// opened as the link itself and then refused by the handle checks.
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options.open(path)
}

/// Where the open handle really is, from the descriptor itself.
#[cfg(target_os = "macos")]
fn opened_path(file: &File) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::AsRawFd;
    let mut buffer = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes, NUL-terminated, into the buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buffer.as_mut_ptr()) } == -1 {
        return None;
    }
    let len = buffer.iter().position(|byte| *byte == 0)?;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer[..len])))
}

#[cfg(target_os = "linux")]
fn opened_path(file: &File) -> Option<PathBuf> {
    use std::os::unix::io::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn opened_path(_file: &File) -> Option<PathBuf> {
    None
}

/// The opened file must lie under `within` (as given, or as its own descriptor
/// spells it, so firmlinks and case agree) and never in a network mount.
/// Platforms without descriptor paths rely on the checks before the open.
fn check_opened(file: &File, within: Option<&Path>) -> Result<(), String> {
    let Some(opened) = opened_path(file) else {
        if on_network_filesystem(file) {
            return Err(ERR_NETWORK.into());
        }
        let known = cfg!(any(target_os = "macos", target_os = "linux"));
        return if known && within.is_some() { Err(ERR_MISSING.into()) } else { Ok(()) };
    };
    if is_autofs_path(&opened) || on_network_filesystem(file) {
        return Err(ERR_NETWORK.into());
    }
    let Some(root) = within else { return Ok(()) };
    let root_opened = File::open(root).ok().and_then(|dir| opened_path(&dir));
    if opened.starts_with(root) || root_opened.is_some_and(|spelled| opened.starts_with(spelled)) {
        Ok(())
    } else {
        Err(ERR_OUTSIDE.into())
    }
}

/// True when the open file lives on a network filesystem already mounted
/// somewhere ordinary (an SMB share under `/Volumes`): macOS reads the mount's
/// `MNT_LOCAL` flag, Linux its filesystem magic. Unknown elsewhere (false).
#[cfg(target_os = "macos")]
fn on_network_filesystem(file: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    filesystem_stat(file.as_raw_fd()).is_ok_and(|stat| !is_local_mount(stat.f_flags))
}

#[cfg(target_os = "linux")]
fn on_network_filesystem(file: &File) -> bool {
    use std::os::unix::io::AsRawFd;
    filesystem_stat(file.as_raw_fd()).is_ok_and(|stat| is_network_magic(linux_magic(&stat)))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn on_network_filesystem(_file: &File) -> bool {
    false
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn filesystem_stat(fd: std::os::fd::RawFd) -> std::io::Result<libc::statfs> {
    let mut stat = std::mem::MaybeUninit::uninit();
    // SAFETY: fstatfs initializes the struct on success.
    if unsafe { libc::fstatfs(fd, stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { stat.assume_init() })
}

#[cfg(target_os = "linux")]
fn linux_magic(stat: &libc::statfs) -> u32 {
    // The ABI can use a signed or unsigned field. Compare the low 32 bits.
    #[allow(clippy::unnecessary_cast)]
    stat_magic(stat.f_type as i64)
}

/// Which mounts a checkout open accepts. Design writes and their recovery need local
/// filesystem semantics ([`MountPolicy::Local`]); Search, Git and Connect reads only
/// need the same confinement (a pinned root, no-follow component opens) and so also
/// accept NFS, SMB, 9p, FUSE and other network mounts ([`MountPolicy::Any`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MountPolicy {
    Local,
    Any,
}

thread_local! {
    static MOUNT_POLICY: std::cell::Cell<MountPolicy> =
        const { std::cell::Cell::new(MountPolicy::Local) };
}

#[cfg(test)]
thread_local! {
    static SIMULATED_REMOTE_MOUNTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The policy checkout opens on this thread follow (Local unless a caller widened it).
pub(crate) fn mount_policy() -> MountPolicy {
    MOUNT_POLICY.with(std::cell::Cell::get)
}

/// Runs `action` with checkout opens on this thread following `policy`, restoring the
/// previous policy afterwards (also on unwind).
pub(crate) fn with_mount_policy<T>(policy: MountPolicy, action: impl FnOnce() -> T) -> T {
    struct Restore(MountPolicy);
    impl Drop for Restore {
        fn drop(&mut self) {
            MOUNT_POLICY.with(|current| current.set(self.0));
        }
    }
    let _restore = Restore(MOUNT_POLICY.with(|current| current.replace(policy)));
    action()
}

/// Tests: every mount on this thread reads as remote (as an NFS or FUSE checkout would).
#[cfg(test)]
pub(crate) fn with_simulated_remote_mounts<T>(action: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SIMULATED_REMOTE_MOUNTS.with(|current| current.set(self.0));
        }
    }
    let _restore = Restore(SIMULATED_REMOTE_MOUNTS.with(|current| current.replace(true)));
    action()
}

#[cfg(test)]
pub(crate) fn remote_mounts_simulated() -> bool {
    SIMULATED_REMOTE_MOUNTS.with(std::cell::Cell::get)
}

/// [`require_local_directory`] under [`MountPolicy::Local`]; any mount under `Any`.
#[cfg(unix)]
pub(crate) fn require_directory_mount(
    fd: std::os::fd::RawFd,
    policy: MountPolicy,
) -> std::io::Result<()> {
    match policy {
        MountPolicy::Local => require_local_directory(fd),
        MountPolicy::Any => Ok(()),
    }
}

/// A directory whose physical identity is private to the host. The literal home path may
/// be an ancestor of a checkout. A child of that checkout with the same identity is an alias.
#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) struct ProtectedDirectory {
    pub(crate) identity: std::fs::Metadata,
    pub(crate) allowed_ancestor: Option<PathBuf>,
    pub(crate) refusal: &'static str,
}

#[cfg(any(target_os = "linux", all(unix, test)))]
thread_local! {
    static PROTECTED_DIRECTORIES: std::cell::RefCell<Vec<ProtectedDirectory>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Applies Connect's protected identities to this thread's confined directory walks.
#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn with_protected_directories<T>(
    directories: Vec<ProtectedDirectory>,
    action: impl FnOnce() -> T,
) -> T {
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            PROTECTED_DIRECTORIES.with_borrow_mut(|current| current.truncate(self.0));
        }
    }
    let _restore = Restore(PROTECTED_DIRECTORIES.with_borrow_mut(|current| {
        let previous = current.len();
        current.extend(directories);
        previous
    }));
    action()
}

#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn same_directory_identity(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn check_protected_directory(
    directory: &File,
    named_ancestor: Option<&Path>,
) -> std::io::Result<()> {
    PROTECTED_DIRECTORIES.with_borrow(|protected| {
        if !protected.is_empty() {
            let opened = directory.metadata()?;
            for entry in protected {
                let literal_ancestor = named_ancestor.is_some() && named_ancestor == entry.allowed_ancestor.as_deref();
                if !literal_ancestor && same_directory_identity(&opened, &entry.identity) {
                    return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, entry.refusal));
                }
            }
        }
        Ok(())
    })
}

/// Opens directory `name` under `parent` without following a link. `Local` also refuses
/// network mounts (and on Linux probes without activating autofs); `Any` accepts them.
#[cfg(unix)]
pub(crate) fn open_directory_at(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    policy: MountPolicy,
) -> std::io::Result<std::os::fd::OwnedFd> {
    open_directory_at_impl(parent, name, policy, None)
}

/// Names a checkout ancestor so an ordinary traversal through the literal home path can
/// proceed under the same policy that refuses a mounted alias of it.
#[cfg(any(target_os = "linux", all(unix, test)))]
pub(crate) fn open_checkout_directory_at(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    policy: MountPolicy,
    ancestor: Option<&Path>,
) -> std::io::Result<std::os::fd::OwnedFd> {
    open_directory_at_impl(parent, name, policy, ancestor)
}

#[cfg(unix)]
fn open_directory_at_impl(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
    policy: MountPolicy,
    _ancestor: Option<&Path>,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let directory = if policy == MountPolicy::Local {
        open_local_directory_at(parent, name)?
    } else {
        let raw = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        unsafe { OwnedFd::from_raw_fd(raw) }
    };
    #[cfg(any(target_os = "linux", all(unix, test)))]
    let directory = {
        let file = File::from(directory);
        check_protected_directory(&file, _ancestor)?;
        file.into()
    };
    Ok(directory)
}

/// Design directories must support local filesystem semantics. Treat FUSE as
/// unverified because remote FUSE filesystems share the kernel's FUSE magic.
#[cfg(unix)]
pub(crate) fn require_local_directory(fd: std::os::fd::RawFd) -> std::io::Result<()> {
    #[cfg(test)]
    if remote_mounts_simulated() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            ERR_NETWORK,
        ));
    }
    #[cfg(target_os = "macos")]
    let local = is_local_mount(filesystem_stat(fd)?.f_flags);
    #[cfg(target_os = "linux")]
    let local = is_local_design_magic(linux_magic(&filesystem_stat(fd)?));
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let local = {
        let _ = fd;
        true
    };
    if !local {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            ERR_NETWORK,
        ));
    }
    Ok(())
}

#[cfg(any(test, target_os = "linux"))]
fn is_local_design_magic(magic: u32) -> bool {
    !is_network_magic(magic)
        && !matches!(
            magic,
            0x564c       // NCP
                | 0x6b41_4653 // kAFS
                | 0x0102_1997 // 9P
                | 0x6573_5546 // FUSE, including SSHFS
                | 0x0187 // autofs
        )
}

#[cfg(test)]
#[test]
fn design_directory_mount_validation_refuses_network_and_automount_types() {
    for magic in
        NETWORK_MAGICS
            .into_iter()
            .chain([0x564c, 0x6b41_4653, 0x0102_1997, 0x6573_5546, 0x0187])
    {
        assert!(!is_local_design_magic(magic), "{magic:#x}");
    }
    for magic in [0xef53, 0x9123_683e, 0x0102_1994, 0x794c_7630] {
        assert!(is_local_design_magic(magic), "{magic:#x}");
    }
    assert!(!is_local_mount(0));
    assert!(is_local_mount(MNT_LOCAL));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::fd::AsRawFd;
        assert!(require_local_directory(-1).is_err());
        let local = File::open(std::env::temp_dir()).unwrap();
        require_local_directory(local.as_raw_fd()).unwrap();
    }
}

/// macOS `statfs.f_flags`: a mount without `MNT_LOCAL` is remote.
#[cfg(any(test, target_os = "macos"))]
fn is_local_mount(flags: u32) -> bool {
    flags & MNT_LOCAL != 0
}

/// Linux `statfs.f_type` magics of network filesystems: NFS, SMB, CIFS, SMB2,
/// AFS, Ceph and Coda. FUSE is left alone (sshfs and local FUSE share a magic).
#[cfg(any(test, target_os = "linux"))]
fn is_network_magic(magic: u32) -> bool {
    NETWORK_MAGICS.contains(&magic)
}

#[cfg(any(test, target_os = "linux"))]
fn stat_magic(f_type: i64) -> u32 {
    (f_type as u64 & u64::from(u32::MAX)) as u32
}

/// Walks `path` one component at a time, following symlinks by reading them
/// (never resolving through them), and refuses any hop into a network path: a
/// link text spelled `//host` or `\\host`, or a lexically resolved prefix under
/// `/net` or `/Network`. Nothing under an automount root is ever looked up, so
/// no share is mounted. A missing component ends the walk (the later
/// `canonicalize` reports it); a link loop is refused as missing.
#[cfg(unix)]
pub fn refuse_network_hops(path: &Path) -> Result<(), String> {
    use std::ffi::OsString;
    let absolute = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().map_err(|_| ERR_MISSING.to_string())?.join(path) };
    let mut pending: Vec<OsString> = Vec::new();
    push_components(&absolute, &mut pending);
    let (mut resolved, mut hops) = (PathBuf::from("/"), 0usize);
    while let Some(part) = pending.pop() {
        if part == ".." {
            resolved.pop();
            continue;
        }
        let next = resolved.join(&part);
        if is_autofs_path(&next) {
            return Err(ERR_NETWORK.into());
        }
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                hops += 1;
                let target = std::fs::read_link(&next).map_err(|_| ERR_MISSING.to_string())?;
                if hops > MAX_LINK_HOPS {
                    return Err(ERR_MISSING.into());
                }
                if is_network_path(&target.to_string_lossy()) {
                    return Err(ERR_NETWORK.into());
                }
                if target.is_absolute() {
                    resolved = PathBuf::from("/");
                }
                push_components(&target, &mut pending);
            }
            Ok(_) => resolved = next,
            Err(_) => return Ok(()),
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn refuse_network_hops(path: &Path) -> Result<(), String> {
    if is_network_path(&path.to_string_lossy()) {
        Err(ERR_NETWORK.into())
    } else {
        Ok(())
    }
}

/// Pushes `path`'s components onto a stack (last first, so they pop in order);
/// `..` stays as `..`, roots and `.` are dropped.
#[cfg(unix)]
fn push_components(path: &Path, pending: &mut Vec<std::ffi::OsString>) {
    let parts: Vec<std::ffi::OsString> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_os_string()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect();
    pending.extend(parts.into_iter().rev());
}

fn admitted_data_url(governor: &MemoryGovernor, mime: &str, bytes: &[u8]) -> Result<String, String> {
    let _encoded = governor.try_acquire(MemoryClass::ToolImages, bytes.len().div_ceil(3) * 4 + 32)
        .ok_or(ERR_IMAGE_BUDGET)?;
    Ok(data_url(mime, bytes))
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    let mut url = format!("data:{mime};base64,");
    url.reserve_exact(bytes.len().div_ceil(3) * 4);
    base64::engine::general_purpose::STANDARD.encode_string(bytes, &mut url);
    url
}

fn image_format(mime: &str) -> Result<image::ImageFormat, String> {
    use image::ImageFormat;
    match mime {
        "image/png" => Ok(ImageFormat::Png),
        "image/jpeg" => Ok(ImageFormat::Jpeg),
        "image/gif" => Ok(ImageFormat::Gif),
        "image/webp" => Ok(ImageFormat::WebP),
        _ => Err(ERR_NOT_IMAGE.into()),
    }
}

/// Validates raster image bytes before returning them to a webview: checks magic bytes
/// against PNG/JPEG/GIF/WebP (and `expected_mime` when provided), header dimensions
/// (`MAX_DECODE_SIDE` / `MAX_DECODE_PIXELS`), and total animation canvas pixels
/// (`MAX_ANIMATION_PIXELS`).
pub(crate) fn validate_raster_bytes(
    bytes: &[u8],
    expected_mime: Option<&str>,
) -> Result<&'static str, String> {
    let mime = sniff_image(bytes).ok_or_else(|| ERR_NOT_IMAGE.to_string())?;
    if expected_mime.is_some_and(|expected| expected != mime) {
        return Err(ERR_NOT_IMAGE.into());
    }
    let (width, height) = header_dimensions(bytes, mime)?;
    checked_dimensions(width, height)?;
    checked_gif_frame(bytes, mime)?;
    checked_animation(width, height, animation_frames(bytes, mime))?;
    Ok(mime)
}

/// The image's size from its header alone (nothing is decoded).
fn header_dimensions(bytes: &[u8], mime: &str) -> Result<(u32, u32), String> {
    probe_dimensions(&GOVERNOR, bytes, image_format(mime)?, image::Limits::default())
}

fn probe_dimensions(
    governor: &MemoryGovernor,
    bytes: &[u8],
    format: image::ImageFormat,
    limits: image::Limits,
) -> Result<(u32, u32), String> {
    // into_dimensions constructs a decoder too. JPEG copies the entire
    // input, even though this decoder is discarded before pixel decode.
    let _input = governor.try_acquire(MemoryClass::ToolImages, bytes.len()).ok_or(ERR_IMAGE_BUDGET)?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(limits);
    reader.into_dimensions().map_err(|_| ERR_UNDECODABLE.to_string())
}

/// Refuses images wider or taller than `MAX_DECODE_SIDE` or with more than `MAX_DECODE_PIXELS`.
fn checked_dimensions(width: u32, height: u32) -> Result<(), String> {
    let too_big = width > MAX_DECODE_SIDE || height > MAX_DECODE_SIDE || u64::from(width) * u64::from(height) > MAX_DECODE_PIXELS;
    if too_big {
        Err(ERR_DIMENSIONS.into())
    } else {
        Ok(())
    }
}

/// Refuses an animation whose frames hold more than `MAX_ANIMATION_PIXELS` canvas pixels in all.
fn checked_animation(width: u32, height: u32, frames: u64) -> Result<(), String> {
    let total = (u64::from(width) * u64::from(height)).saturating_mul(frames);
    if total > MAX_ANIMATION_PIXELS {
        Err(ERR_ANIMATION.into())
    } else {
        Ok(())
    }
}

/// How many frames the image holds, read from its container without decoding
/// anything (a truncated file counts the frames it has; a still image is 1).
fn animation_frames(bytes: &[u8], mime: &str) -> u64 {
    let frames = match mime {
        "image/gif" => {
            let mut frames = 0;
            let _ = gif_frames(bytes, &mut frames);
            frames
        }
        "image/webp" => webp_frames(bytes),
        "image/png" => apng_frames(bytes),
        _ => 1,
    };
    frames.max(1)
}

/// The size of a GIF color table whose flags byte is `flags` (none without its high bit).
fn gif_color_table(flags: u8) -> usize {
    if flags & 0x80 == 0 {
        0
    } else {
        3 << ((flags & 7) + 1)
    }
}

/// Counts GIF image descriptors into `frames`, walking the blocks after the
/// header; `None` where the data ends early.
fn gif_frames(bytes: &[u8], frames: &mut u64) -> Option<()> {
    let mut at = 13 + gif_color_table(*bytes.get(10)?);
    loop {
        match *bytes.get(at)? {
            // Image descriptor: 9 bytes, a local color table, the LZW code size, data.
            0x2C => {
                let flags = *bytes.get(at + 9)?;
                *frames += 1;
                at = gif_sub_blocks(bytes, at + 10 + gif_color_table(flags) + 1)?;
            }
            // Extension: a label, then data sub-blocks.
            0x21 => at = gif_sub_blocks(bytes, at + 2)?,
            _ => return Some(()),
        }
    }
}

/// The offset after a run of GIF data sub-blocks starting at `at`.
fn gif_sub_blocks(bytes: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = usize::from(*bytes.get(at)?);
        at += 1;
        if len == 0 {
            return Some(at);
        }
        at = at.checked_add(len)?;
    }
}

/// The first GIF image descriptor's frame size, found by the same bounded block
/// walk as `gif_frames`; `None` where the data ends before one.
fn gif_first_frame(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 13 + gif_color_table(*bytes.get(10)?);
    loop {
        match *bytes.get(at)? {
            // Left, top, width, height: little-endian u16s after the separator.
            0x2C => {
                let size = bytes.get(at + 5..at + 9)?;
                return Some((u16::from_le_bytes([size[0], size[1]]).into(), u16::from_le_bytes([size[2], size[3]]).into()));
            }
            0x21 => at = gif_sub_blocks(bytes, at + 2)?,
            _ => return None,
        }
    }
}

/// A GIF's first frame may claim more than its logical screen: image 0.25.10
/// decodes such a frame into its own RGBA buffer and browsers grow the canvas to
/// it, so its size is held to the same limits. `None` for other formats or when
/// no descriptor is present.
fn checked_gif_frame(bytes: &[u8], mime: &str) -> Result<Option<(u32, u32)>, String> {
    let frame = if mime == "image/gif" { gif_first_frame(bytes) } else { None };
    if let Some((width, height)) = frame {
        checked_dimensions(width, height)?;
    }
    Ok(frame)
}

/// Buffers pinned image-webp 0.2.4 keeps beside the decoded output: an
/// animation's first frame plus its full canvas (`decoder.rs:816,870`); an
/// opaque lossless still decodes to RGBA before dropping alpha (`decoder.rs:681-691`);
/// a lossy still holds macroblock-aligned YUV planes plus any alpha plane. Only a
/// lossless still with alpha decodes straight into the output. Unreadable
/// headers count as the worst still or animated case.
fn webp_scratch(bytes: &[u8], width: u32, height: u32) -> usize {
    let (w, h) = (width as usize, height as usize);
    let canvas = w * h * 4;
    let lossy = |alpha: bool| w.div_ceil(16) * 16 * h.div_ceil(16) * 16 * 3 / 2 + if alpha { w * h } else { 0 };
    match bytes.get(12..16) {
        Some(b"VP8 ") => lossy(false),
        // The VP8L header's `alpha_is_used` bit (bit 28 of the u32 after the 0x2f signature).
        Some(b"VP8L") => match bytes.get(24) {
            Some(byte) if byte & 0x10 != 0 => 0,
            _ => canvas,
        },
        Some(b"VP8X") => {
            let Some(&flags) = bytes.get(20) else { return 2 * canvas };
            let alpha = flags & 0x10 != 0;
            if flags & 0x02 != 0 {
                2 * canvas
            } else {
                match webp_image_chunk(bytes) {
                    Some(b"VP8L") if alpha => 0,
                    Some(b"VP8L") => canvas,
                    Some(b"VP8 ") => lossy(alpha),
                    _ => canvas.max(lossy(true)),
                }
            }
        }
        _ => 2 * canvas,
    }
}

/// The first `VP8 ` or `VP8L` chunk after an extended header, walked like `webp_frames`.
fn webp_image_chunk(bytes: &[u8]) -> Option<&[u8]> {
    let mut at = 12usize;
    while let Some(header) = bytes.get(at..at.saturating_add(8)) {
        if matches!(&header[..4], b"VP8 " | b"VP8L") {
            return Some(&header[..4]);
        }
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        at = at.saturating_add(8).saturating_add(size).saturating_add(size & 1);
    }
    None
}

/// The `ANMF` chunks of a WebP RIFF.
fn webp_frames(bytes: &[u8]) -> u64 {
    let (mut at, mut frames) = (12usize, 0);
    while let Some(header) = bytes.get(at..at.saturating_add(8)) {
        if &header[..4] == b"ANMF" {
            frames += 1;
        }
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        at = at.saturating_add(8).saturating_add(size).saturating_add(size & 1);
    }
    frames
}

/// The frames of an APNG: its `fcTL` chunks, counted by walking every chunk to
/// `IEND` (each takes at least 12 bytes, so the walk is bounded by the file),
/// never the count its `acTL` declares. A PNG without `acTL` is one still frame.
fn apng_frames(bytes: &[u8]) -> u64 {
    let (mut at, mut animated, mut controls) = (8usize, false, 0u64);
    while let Some(header) = bytes.get(at..at.saturating_add(8)) {
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        match &header[4..8] {
            b"acTL" => animated = true,
            b"fcTL" => controls += 1,
            b"IEND" => break,
            _ => {}
        }
        at = at.saturating_add(12).saturating_add(size);
    }
    if animated {
        controls
    } else {
        1
    }
}

/// At most this many images are decoded and re-encoded at once: each decode may
/// take up to `MAX_DECODE_ALLOC`, and a transcript full of thumbnails asks for many.
const MAX_CONCURRENT_DECODES: usize = 2;
static DECODE_SLOTS: DecodeSlots = DecodeSlots::new(MAX_CONCURRENT_DECODES);

/// A counting semaphore (std has none): `acquire` blocks until a slot is free.
struct DecodeSlots {
    capacity: usize,
    used: std::sync::Mutex<usize>,
    freed: std::sync::Condvar,
}

struct DecodeSlot<'a>(&'a DecodeSlots);

impl DecodeSlots {
    const fn new(capacity: usize) -> Self {
        Self { capacity, used: std::sync::Mutex::new(0), freed: std::sync::Condvar::new() }
    }

    fn acquire(&self) -> DecodeSlot<'_> {
        // A poisoned count is still a count: decoding never panics while holding the lock.
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        while *used >= self.capacity {
            used = self.freed.wait(used).unwrap_or_else(|e| e.into_inner());
        }
        *used += 1;
        DecodeSlot(self)
    }
}

impl Drop for DecodeSlot<'_> {
    fn drop(&mut self) {
        *self.0.used.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.freed.notify_one();
    }
}

/// The thumbnail edge for a `width` × `height` source: a source over
/// `LARGE_SOURCE_PIXELS` is resized to at most `LARGE_SOURCE_EDGE`, so the
/// resize's intermediate buffers stay small next to the decoded image.
fn decode_edge(width: u32, height: u32, edge: u32) -> u32 {
    if u64::from(width) * u64::from(height) > LARGE_SOURCE_PIXELS {
        edge.min(LARGE_SOURCE_EDGE)
    } else {
        edge
    }
}

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    limits
}

/// Dimensions have passed checked_dimensions. Match image's nearest rounding
/// and one-pixel minimum. The vertical pass in image 0.25.10 materializes a
/// source-width × output-height Rgba32F image. Cover either pass order, since
/// rounding can make the two intermediate sizes differ.
fn thumbnail_bytes(width: u32, height: u32, edge: u32, pixel_bytes: usize) -> usize {
    let (w, h) = (width as usize, height as usize);
    if width.max(height) <= edge {
        return 2 * w * h * pixel_bytes;
    }
    let ratio = f64::from(edge) / f64::from(width.max(height));
    let fit = |side: u32| ((f64::from(side) * ratio).round() as usize).max(1);
    let (dst_w, dst_h) = (fit(width), fit(height));
    let scratch = (w * dst_h).max(dst_w * h) * size_of::<[f32; 4]>();
    (w * h + dst_w * dst_h) * pixel_bytes + scratch
}

fn reserve_thumbnail(governor: &MemoryGovernor, width: u32, height: u32, edge: u32, decoder_bytes: usize) -> Result<MemoryLease<'_>, String> {
    let total = decoder_bytes.saturating_add(thumbnail_bytes(width, height, edge, 4));
    governor.try_acquire(MemoryClass::ToolImages, total).ok_or_else(|| ERR_IMAGE_BUDGET.into())
}

/// The image (already sniffed as `mime`) at most `edge` pixels on its longest
/// side: unchanged when it already fits and its file is at most `REENCODE_ABOVE`
/// bytes and is not an animation over `MAX_ANIMATION_PIXELS`, else decoded under
/// `decode_limits` and re-encoded upright (EXIF orientation applied; PNG when it
/// has transparency, JPEG otherwise; an animation's first frame). A heavy image
/// that fits keeps its size and is re-encoded only.
pub fn downscaled(bytes: &[u8], mime: &str, edge: u32) -> Result<String, String> {
    downscaled_with_budget(bytes, mime, edge, &GOVERNOR)
}

fn downscaled_with_budget(bytes: &[u8], mime: &str, edge: u32, governor: &MemoryGovernor) -> Result<String, String> {
    use image::{
        codecs::jpeg::JpegEncoder, imageops::FilterType, metadata::Orientation, DynamicImage, ImageDecoder, ImageFormat, ImageReader,
    };
    let edge = edge.clamp(MIN_EDGE, MAX_EDGE);
    let format = image_format(mime)?;
    let (width, height) = probe_dimensions(governor, bytes, format, decode_limits())?;
    let gif_frame = checked_gif_frame(bytes, mime)?;
    let fits = width <= edge && height <= edge;
    // The original bytes go back only when the webview may decode them whole:
    // an animation over the frame budget, or a GIF whose first frame outgrows
    // the edge, is re-encoded as its first frame.
    let whole_ok = checked_animation(width, height, animation_frames(bytes, mime)).is_ok()
        && gif_frame.is_none_or(|(frame_w, frame_h)| frame_w <= edge && frame_h <= edge);
    if fits && whole_ok && bytes.len() <= REENCODE_ABOVE {
        return admitted_data_url(governor, mime, bytes);
    }
    checked_dimensions(width, height)?;
    let edge = decode_edge(width, height, edge);
    // Held through the decode and re-encode only; header reads above never wait.
    let _slot = DECODE_SLOTS.acquire();
    // JPEG retains a copy of the input. A GIF frame that doesn't span the
    // canvas width is decoded into a separate RGBA buffer, then composited:
    // its descriptor may claim more than the canvas. WebP keeps intermediates.
    let canvas = width as usize * height as usize * 4;
    let scratch = match format {
        ImageFormat::Gif => canvas.max(gif_frame.map_or(0, |(frame_w, frame_h)| frame_w as usize * frame_h as usize * 4)),
        ImageFormat::WebP => webp_scratch(bytes, width, height),
        _ => 0,
    };
    let decoder_bytes = bytes.len().saturating_add(scratch);
    let mut lease = reserve_thumbnail(governor, width, height, edge, decoder_bytes)?;
    let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), format);
    reader.limits(decode_limits());
    let mut decoder = reader.into_decoder().map_err(|_| ERR_UNDECODABLE.to_string())?;
    // A camera JPEG stores its pixels sideways plus an EXIF orientation; the
    // re-encoded thumbnail carries no EXIF, so the rotation is applied here.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Higher bit depths (e.g. RGBA16 PNG) need more than four bytes per pixel.
    let pixel_bytes = usize::from(decoder.color_type().bytes_per_pixel());
    if pixel_bytes > 4 && !lease.resize(decoder_bytes.saturating_add(thumbnail_bytes(width, height, edge, pixel_bytes))) {
        return Err(ERR_IMAGE_BUDGET.into());
    }
    let image = DynamicImage::from_decoder(decoder).map_err(|_| ERR_UNDECODABLE.to_string())?;
    let (mut small, quality) = if fits {
        (image, REENCODE_JPEG_QUALITY)
    } else {
        let small = image.resize(edge, edge, FilterType::Triangle);
        drop(image);
        (small, THUMB_JPEG_QUALITY)
    };
    // The square bounding box is rotation invariant. Rotate only the thumbnail
    // so a sideways photo never needs a second full-resolution raster.
    small.apply_orientation(orientation);
    let mut out = Vec::new();
    let mime_out = if small.color().has_alpha() {
        small.write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png).map_err(|_| ERR_UNDECODABLE.to_string())?;
        "image/png"
    } else {
        JpegEncoder::new_with_quality(&mut out, quality).encode_image(&small.to_rgb8()).map_err(|_| ERR_UNDECODABLE.to_string())?;
        "image/jpeg"
    };
    drop(small);
    // A re-encode that saved nothing (an already tight PNG) keeps the original.
    if fits && whole_ok && out.len() >= bytes.len() {
        drop(out);
        drop(lease);
        return admitted_data_url(governor, mime, bytes);
    }
    if !lease.resize(out.capacity()) {
        return Err(ERR_IMAGE_BUDGET.into());
    }
    admitted_data_url(governor, mime_out, &out)
}

#[cfg(test)]
mod loom_tests {
    use super::*;

    #[test]
    fn large_thumbnails_charge_source_and_target_and_refund_under_pressure() {
        let g = MemoryGovernor::standard();
        assert_eq!(g.snapshot().cap, 384 * 1024 * 1024);
        assert_eq!(MAX_DECODE_ALLOC, 256 * 1024 * 1024);
        for (width, height, target_height) in [(4096, 4096, 160), (6000, 4000, 107)] {
            let expected = (width * height + 160 * target_height) as usize * 4
                + (width * target_height).max(160 * height) as usize * 16;
            let reserve = || reserve_thumbnail(&g, width, height, 160, 0);
            let lease = reserve().unwrap();
            assert_eq!(g.snapshot().used, expected);
            drop(lease);
            assert_eq!(g.snapshot().used, 0);
            let held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - expected + 1).unwrap();
            assert_eq!(reserve().err().as_deref(), Some(ERR_IMAGE_BUDGET));
            drop(held);
            assert_eq!(g.snapshot().used, 0);
        }
        assert!(reserve_thumbnail(&g, 8192, 8192, 160, 0).is_err());
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn thumbnail_float_scratch_is_admitted_before_pixel_decode() {
        let g = MemoryGovernor::standard();
        // Valid dimensions but only one pixel of data. Decoding first would
        // give ERR_UNDECODABLE instead of the budget error.
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut png = png.into_inner();
        for (side, edge) in [(6000u32, 2048), (7680, 640)] {
            png[16..20].copy_from_slice(&side.to_be_bytes());
            png[20..24].copy_from_slice(&side.to_be_bytes());
            let mut crc = flate2::Crc::new();
            crc.update(&png[12..29]);
            png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
            assert!(thumbnail_bytes(side, side, edge, 4) > TOOL_IMAGES_LIMIT);
            assert_eq!(downscaled_with_budget(&png, "image/png", edge, &g).unwrap_err(), ERR_IMAGE_BUDGET);
            assert_eq!(g.snapshot().used, 0);
        }
        let lease = reserve_thumbnail(&g, 4096, 4096, 640, 0).unwrap();
        assert_eq!(g.snapshot().used, (4096 * 4096 + 640 * 640) * 4 + 4096 * 640 * 16);
        drop(lease);
        assert_eq!(thumbnail_bytes(480, 320, 640, 8), 2 * 480 * 320 * 8);
        assert_eq!(thumbnail_bytes(320, 480, 160, 8), (320 * 480 + 107 * 160) * 8 + 107 * 480 * 16);
    }

    #[test]
    fn gif_partial_frame_requires_an_extra_canvas_before_pixel_decode() {
        let g = MemoryGovernor::standard();
        // 3072² canvas, 3071 × 3072 first frame, deliberately no pixel data.
        let gif = b"GIF89a\x00\x0c\x00\x0c\x80\0\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\xff\x0b\x00\x0c\0";
        let decode = || downscaled_with_budget(gif, "image/gif", 160, &g);
        let required = thumbnail_bytes(3072, 3072, 160, 4) + 3072 * 3072 * 4 + gif.len();
        assert!(required > 72 * 1024 * 1024);
        let mut held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - 50 * 1024 * 1024).unwrap();
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        held.shrink(TOOL_IMAGES_LIMIT - required + 1);
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        drop(held);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn opaque_lossless_webp_rgba_intermediate_is_admitted_before_pixel_decode() {
        const MIB: usize = 1024 * 1024;
        let g = MemoryGovernor::standard();
        // 1,024² VP8L with `alpha_is_used` clear and the pixel data cut off.
        let mut webp = b"RIFF\0\0\0\0WEBPVP8L".to_vec();
        webp.extend_from_slice(&64u32.to_le_bytes());
        webp.push(0x2f);
        webp.extend_from_slice(&(1023u32 | (1023 << 14)).to_le_bytes());
        webp.extend_from_slice(&[0; 8]);
        let riff = u32::try_from(webp.len() - 8).unwrap();
        webp[4..8].copy_from_slice(&riff.to_le_bytes());
        assert_eq!(webp_scratch(&webp, 1024, 1024), 1024 * 1024 * 4);
        let without = thumbnail_bytes(1024, 1024, 16, 4) + webp.len();
        assert!(without < 5 * MIB && without + 1024 * 1024 * 4 > 5 * MIB);
        let held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - 5 * MIB).unwrap();
        assert_eq!(downscaled_with_budget(&webp, "image/webp", 16, &g).unwrap_err(), ERR_IMAGE_BUDGET);
        assert_eq!(g.snapshot().used, TOOL_IMAGES_LIMIT - 5 * MIB);
        drop(held);
        assert_eq!(g.snapshot().used, 0);
        // With room the same bytes reach the decoder, which finds no pixels.
        assert_eq!(downscaled_with_budget(&webp, "image/webp", 16, &g).unwrap_err(), ERR_UNDECODABLE);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn webp_scratch_covers_each_pinned_decoder_path() {
        let (w, h, canvas) = (100u32, 30u32, 100 * 30 * 4);
        let riff = |chunk: &[u8; 4], data: &[u8]| {
            let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
            bytes.extend_from_slice(chunk);
            bytes.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
            bytes.extend_from_slice(data);
            bytes
        };
        let lossy = 112 * 32 * 3 / 2;
        assert_eq!(webp_scratch(&riff(b"VP8L", &[0x2f, 0, 0, 0, 0x10]), w, h), 0);
        assert_eq!(webp_scratch(&riff(b"VP8L", &[0x2f, 0, 0, 0, 0]), w, h), canvas);
        assert_eq!(webp_scratch(&riff(b"VP8 ", &[0; 10]), w, h), lossy);
        let extended = |flags: u8, image: &[u8; 4]| {
            let mut bytes = riff(b"VP8X", &[flags, 0, 0, 0, 99, 0, 0, 29, 0, 0]);
            bytes.extend_from_slice(image);
            bytes.extend_from_slice(&[0; 4]);
            bytes
        };
        assert_eq!(webp_scratch(&extended(0x02, b"ANIM"), w, h), 2 * canvas);
        assert_eq!(webp_scratch(&extended(0x12, b"ANIM"), w, h), 2 * canvas);
        assert_eq!(webp_scratch(&extended(0x10, b"VP8L"), w, h), 0);
        assert_eq!(webp_scratch(&extended(0x00, b"VP8L"), w, h), canvas);
        assert_eq!(webp_scratch(&extended(0x10, b"VP8 "), w, h), lossy + 100 * 30);
        assert_eq!(webp_scratch(&extended(0x00, b"VP8 "), w, h), lossy);
        // A header cut short counts as the worst case.
        assert_eq!(webp_scratch(&riff(b"VP8X", &[]), w, h), 2 * canvas);
        assert_eq!(webp_scratch(&extended(0x00, b"ALPH")[..30], w, h), canvas.max(lossy + 100 * 30));
    }

    #[test]
    fn gif_first_frame_larger_than_its_canvas_is_limited_and_admitted() {
        let g = MemoryGovernor::standard();
        // 16² logical screen, 4096² first frame descriptor, deliberately no pixel data.
        let gif = b"GIF89a\x10\x00\x10\x00\x00\x00\x00\x2c\0\0\0\0\x00\x10\x00\x10\x00\x02\0";
        assert_eq!(gif_first_frame(gif), Some((4096, 4096)));
        let decode = || downscaled_with_budget(gif, "image/gif", 160, &g);
        // Not handed back whole although the canvas fits: the frame is 64 MiB of RGBA.
        let required = thumbnail_bytes(16, 16, 160, 4) + 4096 * 4096 * 4 + gif.len();
        let mut held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - required + 1).unwrap();
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        assert_eq!(g.snapshot().used, TOOL_IMAGES_LIMIT - required + 1);
        held.shrink(TOOL_IMAGES_LIMIT - required);
        assert_eq!(decode().unwrap_err(), ERR_UNDECODABLE);
        drop(held);
        assert_eq!(g.snapshot().used, 0);
        // A frame over the side limit is refused outright, for thumbnails and the viewer.
        let mut wide = gif.to_vec();
        wide[18..20].copy_from_slice(&16_385u16.to_le_bytes());
        wide[20..22].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(downscaled_with_budget(&wide, "image/gif", 160, &g).unwrap_err(), ERR_DIMENSIONS);
        assert_eq!(validate_raster_bytes(&wide, None).unwrap_err(), ERR_DIMENSIONS);
        // So is one over the pixel limit.
        let mut tall = gif.to_vec();
        tall[18..22].copy_from_slice(&[0x00, 0x40, 0x00, 0x40]);
        assert_eq!(validate_raster_bytes(&tall, None).unwrap_err(), ERR_DIMENSIONS);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn hard_linked_images_are_refused_before_their_bytes_are_read() {
        let base = std::env::temp_dir().join(format!("pandacode-image-links-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (shot, alias) = (base.join("shot.png"), base.join("alias.png"));
        std::fs::write(&shot, png.get_ref()).unwrap();
        assert_eq!(encode(&shot, TOOL_IMAGE_LIMIT).unwrap(), data_url("image/png", png.get_ref()));
        std::fs::hard_link(&shot, &alias).unwrap();
        for path in [&shot, &alias] {
            assert_eq!(encode(path, TOOL_IMAGE_LIMIT).unwrap_err(), ERR_HARD_LINKED);
            assert_eq!(open_checked(path, None, TOOL_IMAGE_LIMIT).unwrap_err(), ERR_HARD_LINKED);
        }
        std::fs::remove_file(&alias).unwrap();
        assert!(encode(&shot, TOOL_IMAGE_LIMIT).is_ok());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn unchanged_image_requires_base64_space_after_header_probe() {
        let g = MemoryGovernor::standard();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        let required = bytes.len().div_ceil(3) * 4 + 32;
        let decode = || downscaled_with_budget(&bytes, "image/png", 160, &g);
        let mut held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - required + 1).unwrap();
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        held.shrink(TOOL_IMAGES_LIMIT - required);
        assert_eq!(decode().unwrap(), data_url("image/png", &bytes));
        drop(held);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn jpeg_input_copy_is_admitted_for_header_and_pixel_decode() {
        let g = MemoryGovernor::standard();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image::DynamicImage::new_rgb8(64, 64)).unwrap();
        let mut held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - jpeg.len() + 1).unwrap();
        // The invalid header would fail differently if the probe ran first.
        assert_eq!(downscaled_with_budget(&vec![0; jpeg.len()], "image/jpeg", 16, &g).unwrap_err(), ERR_IMAGE_BUDGET);
        let required = thumbnail_bytes(64, 64, 16, 4) + jpeg.len();
        let decode = || downscaled_with_budget(&jpeg, "image/jpeg", 16, &g);
        held.shrink(TOOL_IMAGES_LIMIT - required + 1);
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        held.shrink(TOOL_IMAGES_LIMIT - required);
        assert!(decode().is_ok());
        drop(held);
        assert_eq!(g.snapshot().used, 0);
    }

    #[test]
    fn image_decode_refuses_pressure_and_refunds_the_reservation() {
        let g = MemoryGovernor::standard();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(64, 64).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let held = g.try_acquire(MemoryClass::ToolImages, TOOL_IMAGES_LIMIT - 64 * 64 * 4).unwrap();
        let decode = || downscaled_with_budget(bytes.get_ref(), "image/png", 16, &g);
        assert_eq!(decode().unwrap_err(), ERR_IMAGE_BUDGET);
        drop(held);
        assert_eq!(g.snapshot().used, 0);
        assert!(decode().is_ok());
        assert_eq!(g.snapshot().used, 0);
    }
}

/// Validates the request, asks `viewed` whether the session's tool records name
/// any spelling of the path, and returns the image as a `data:` URL. `root` (the
/// task's checkout) is asked for only when the path is relative.
#[cfg(test)]
pub fn load(
    raw: &str,
    root: impl FnOnce() -> Result<PathBuf, String>,
    viewed: impl FnOnce(&[String]) -> Result<bool, String>,
    limit: u64,
) -> Result<String, String> {
    load_sized(raw, root, viewed, limit, None)
}

/// As `load`; with `max_edge` (row thumbnails, cards) the image is decoded only
/// after every check has passed and comes back at most that many pixels on its
/// longest side (see `downscaled`).
pub fn load_sized(
    raw: &str,
    root: impl FnOnce() -> Result<PathBuf, String>,
    viewed: impl FnOnce(&[String]) -> Result<bool, String>,
    limit: u64,
    max_edge: Option<u32>,
) -> Result<String, String> {
    match requested_path(raw)? {
        Requested::Absolute(path) => {
            if !viewed(&path_spellings(&path.to_string_lossy()))? {
                return Err(ERR_NOT_VIEWED.into());
            }
            encode_within(&path, None, limit, max_edge)
        }
        Requested::Relative(relative) => {
            let root = root()?.canonicalize().map_err(|_| ERR_MISSING.to_string())?;
            if !viewed(&relative_spellings(&relative, &root))? {
                return Err(ERR_NOT_VIEWED.into());
            }
            encode_within(&resolve_relative(&root, &relative)?, Some(&root), limit, max_edge)
        }
    }
}

#[cfg(test)]
#[path = "tool_images_tests.rs"]
mod tests;

/// Probe Linux mountpoints without activating autofs, then open the same directory.
#[cfg(unix)]
pub(crate) fn open_local_directory_at(
    parent: std::os::fd::RawFd,
    name: &std::ffi::CStr,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    #[cfg(target_os = "linux")]
    let probe = {
        let raw = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let probe = unsafe { OwnedFd::from_raw_fd(raw) };
        require_local_directory(probe.as_raw_fd())?;
        probe
    };
    #[cfg(target_os = "linux")]
    let (parent, name) = (probe.as_raw_fd(), c".");
    let raw = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let directory = unsafe { OwnedFd::from_raw_fd(raw) };
    require_local_directory(directory.as_raw_fd())?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let probe = std::fs::File::from(probe).metadata()?;
        let opened = std::fs::File::from(directory.try_clone()?).metadata()?;
        if !probe.is_dir() || (probe.dev(), probe.ino()) != (opened.dev(), opened.ino()) {
            return Err(std::io::Error::from_raw_os_error(libc::ESTALE));
        }
    }
    Ok(directory)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_path_probe_opens_local_directory_and_refuses_links() {
    use std::os::fd::AsRawFd;
    let root = std::env::temp_dir().join(format!("panda-opath-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join("dir")).unwrap();
    std::os::unix::fs::symlink("dir", root.join("link")).unwrap();
    let parent = std::fs::File::open(&root).unwrap();
    assert!(open_local_directory_at(parent.as_raw_fd(), c"dir").is_ok());
    assert!(open_local_directory_at(parent.as_raw_fd(), c"link").is_err());
    assert!(open_local_directory_at(parent.as_raw_fd(), c"missing").is_err());
    std::fs::remove_dir_all(root).unwrap();
}
