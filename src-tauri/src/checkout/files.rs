//! Neutral no-follow file primitives shared by the checkout layer and Design: the
//! [`FileKey`] that identifies one version of a file, [`open_no_follow`] and the Windows
//! file-information call. Nothing here knows about Design state.
use super::Result;
#[cfg(any(test, not(unix)))]
use std::path::Path;
use serde::{Deserialize, Serialize};
use std::fs;

/// Refused for a symlinked, hard-linked or non-regular file (worded for Design, its main
/// caller).
pub(crate) const NOT_REGULAR: &str = "Design files must be regular files, not links.";
pub(crate) const HARD_LINKED: &str =
    "This design file is hard-linked elsewhere, so PandaCode won't open it.";

/// A single file name for descriptor-relative operations.
pub(crate) fn filename_component(name: &str) -> Result<std::ffi::CString> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
        return Err(NOT_REGULAR.into());
    }
    std::ffi::CString::new(name).map_err(|e| e.to_string())
}

/// Opens `path` without following a final symlink (`O_NOFOLLOW`; `O_NONBLOCK` so a FIFO never
/// blocks the open). Off unix it falls back to a `symlink_metadata` check before opening.
/// Unix design I/O opens relative to pinned descriptors instead, so there only tests and
/// the Git binding use it.
#[cfg(any(test, not(unix)))]
pub(crate) fn open_no_follow(path: &Path) -> std::io::Result<fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }
    #[cfg(not(unix))]
    {
        if fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(std::io::Error::other(NOT_REGULAR));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ
                .custom_flags(0x00200000)
                .open(path)
        }
        #[cfg(not(windows))]
        {
            fs::File::open(path)
        }
    }
}

#[cfg(windows)]
#[repr(C)]
pub(crate) struct WindowsFileInfo {
    pub(crate) attributes: u32,
    pub(crate) creation: [u32; 2],
    pub(crate) access: [u32; 2],
    pub(crate) write: [u32; 2],
    pub(crate) volume: u32,
    pub(crate) size_high: u32,
    pub(crate) size_low: u32,
    pub(crate) links: u32,
    pub(crate) index_high: u32,
    pub(crate) index_low: u32,
}

#[cfg(windows)]
pub(crate) fn windows_file_info(file: &fs::File) -> Result<WindowsFileInfo> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            info: *mut WindowsFileInfo,
        ) -> i32;
    }
    let mut info = std::mem::MaybeUninit::<WindowsFileInfo>::uninit();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { info.assume_init() })
}

/// What identifies one version of a file without reading it: device and inode (volume
/// serial and file index on Windows), length, and modification and status-change times.
///
/// On unix every write PandaCode makes publishes a new inode, and changing a file in place
/// or resetting its mtime also moves its ctime, so equal keys mean the same bytes; the
/// revision cache ([`cached_revision`]) relies on that. Windows uses the status-change
/// time from `FileBasicInfo` for metadata-only revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct FileKey {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    pub(crate) len: u64,
    pub(crate) mtime: (i64, i64),
    pub(crate) ctime: (i64, i64),
}
impl FileKey {
    /// The key of an opened file, from the metadata a read checked; `None` off unix and
    /// Windows.
    pub(crate) fn of(file: &fs::File, metadata: &fs::Metadata) -> Result<Option<Self>> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = file;
            Ok(Some(Self {
                dev: metadata.dev(),
                ino: metadata.ino(),
                len: metadata.len(),
                mtime: (metadata.mtime(), metadata.mtime_nsec()),
                ctime: (metadata.ctime(), metadata.ctime_nsec()),
            }))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::{
                Foundation::HANDLE,
                Storage::FileSystem::{
                    FileBasicInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO,
                },
            };
            let info = windows_file_info(file)?;
            let mut basic = FILE_BASIC_INFO::default();
            unsafe {
                GetFileInformationByHandleEx(
                    HANDLE(file.as_raw_handle()),
                    FileBasicInfo,
                    (&mut basic as *mut FILE_BASIC_INFO).cast(),
                    std::mem::size_of::<FILE_BASIC_INFO>() as u32,
                )
            }
            .map_err(|error| error.to_string())?;
            Ok(Some(Self {
                dev: u64::from(info.volume),
                ino: (u64::from(info.index_high) << 32) | u64::from(info.index_low),
                len: metadata.len(),
                mtime: (i64::from(info.write[1]), i64::from(info.write[0])),
                ctime: (basic.ChangeTime, 0),
            }))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (file, metadata);
            Ok(None)
        }
    }

}
