//! Pinned-folder lookups: entry stats, opens, bounded reads and link checks.
use crate::checkout::{filename_component, FileKey, HARD_LINKED, NOT_REGULAR};
use crate::design::Result;
use crate::design::file_io::{checked_read_metadata, read_file_bytes};
#[cfg(not(unix))]
use crate::design::file_io::hard_linked_file;
use std::fs;
use super::{DesignDir, DesignStat};
#[cfg(not(unix))]
use crate::checkout::open_no_follow;
#[cfg(not(unix))]
use std::path::Path;
#[cfg(unix)]
use std::time::UNIX_EPOCH;

impl DesignDir {
    #[cfg(not(unix))]
    pub(super) fn dir_path(&self) -> &Path {
        #[cfg(windows)]
        {
            &self.pin.canonical
        }
        #[cfg(not(windows))]
        {
            &self.path
        }
    }
    pub(in super::super) fn name(name: &str) -> Result<std::ffi::CString> {
        filename_component(name)
    }
    pub(in super::super) fn stat_file(&self, name: &str) -> Result<Option<DesignStat>> {
        let stat = self.stat_entry(name)?;
        self.observe_metadata(name, || Ok(stat.as_ref().and_then(|stat| stat.key)))?;
        Ok(stat)
    }

    pub(in super::super) fn stat_entry(&self, name: &str) -> Result<Option<DesignStat>> {
        let component = Self::name(name)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe {
                libc::fstatat(
                    self.fd.as_raw_fd(),
                    component.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } < 0
            {
                let e = std::io::Error::last_os_error();
                return if e.kind() == std::io::ErrorKind::NotFound {
                    Ok(None)
                } else {
                    Err(e.to_string())
                };
            }
            let st = unsafe { stat.assume_init() };
            if st.st_mode & libc::S_IFMT != libc::S_IFREG {
                return Err(NOT_REGULAR.into());
            }
            if st.st_nlink != 1 {
                return Err(HARD_LINKED.into());
            }
            let nanos = st.st_mtime_nsec;
            let modified = UNIX_EPOCH
                .checked_add(std::time::Duration::new(
                    u64::try_from(st.st_mtime).map_err(|e| e.to_string())?,
                    nanos as u32,
                ))
                .ok_or("Invalid design timestamp.")?;
            // `dev_t`, `ino_t`, `time_t` and `c_long` widths differ across unix targets.
            #[allow(clippy::unnecessary_cast)]
            let key = FileKey {
                dev: st.st_dev as u64,
                ino: st.st_ino as u64,
                len: st.st_size as u64,
                mtime: (st.st_mtime as i64, st.st_mtime_nsec as i64),
                ctime: (st.st_ctime as i64, st.st_ctime_nsec as i64),
            };
            Ok(Some(DesignStat {
                len: st.st_size as u64,
                modified,
                key: Some(key),
            }))
        }
        #[cfg(not(unix))]
        {
            let _ = component;
            let path = self.dir_path().join(name);
            #[cfg(windows)]
            let opened = {
                use std::os::windows::fs::OpenOptionsExt;
                fs::OpenOptions::new()
                    .access_mode(0x0080) // FILE_READ_ATTRIBUTES
                    .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
                    .open(&path)
            };
            #[cfg(not(windows))]
            let opened = open_no_follow(&path);
            let file = match opened {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.to_string()),
            };
            #[cfg(windows)]
            self.pin.verify(&file)?;
            let m = file.metadata().map_err(|e| e.to_string())?;
            if !m.is_file() {
                return Err(NOT_REGULAR.into());
            }
            if hard_linked_file(&file)? {
                return Err(HARD_LINKED.into());
            }
            Ok(Some(DesignStat {
                len: m.len(),
                modified: m.modified().map_err(|e| e.to_string())?,
                key: FileKey::of(&file, &m)?,
            }))
        }
    }
    pub(in super::super) fn open_file(&self, name: &str) -> Result<Option<fs::File>> {
        self.open_file_with_io_error(name)?
            .map_err(|e| e.to_string())
    }

    pub(in super::super) fn open_file_with_io_error(
        &self,
        name: &str,
    ) -> Result<std::io::Result<Option<fs::File>>> {
        let opened = self.open_entry(name)?;
        if let Ok(file) = &opened {
            self.observe_metadata(name, || {
                file.as_ref()
                    .map(|file| {
                        let metadata = checked_read_metadata(file)?;
                        FileKey::of(file, &metadata)
                    })
                    .transpose()
                    .map(Option::flatten)
            })?;
        }
        Ok(opened)
    }

    pub(in super::super) fn open_entry(&self, name: &str) -> Result<std::io::Result<Option<fs::File>>> {
        let component = Self::name(name)?;
        #[cfg(unix)]
        let opened = {
            use std::os::fd::{AsRawFd, FromRawFd};
            let raw = unsafe {
                libc::openat(
                    self.fd.as_raw_fd(),
                    component.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(unsafe { fs::File::from_raw_fd(raw) })
            }
        };
        #[cfg(not(unix))]
        let opened = {
            let _ = component;
            open_no_follow(&self.dir_path().join(name))
        };
        let file = match opened {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ok(None)),
            #[cfg(unix)]
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(NOT_REGULAR.into()),
            Err(e) => return Ok(Err(e)),
        };
        #[cfg(windows)]
        self.pin.verify(&file)?;
        Ok(Ok(Some(file)))
    }
    pub(in super::super) fn read_bytes_bounded(&self, name: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        self.open_file(name)?
            .map(|file| read_file_bytes(file, name, limit))
            .transpose()
    }
    pub(in super::super) fn read_bounded(&self, name: &str, limit: u64) -> Result<Option<String>> {
        self.read_bytes_bounded(name, limit)?
            .map(|b| String::from_utf8(b).map_err(|_| "Design files must be UTF-8 text.".into()))
            .transpose()
    }
    #[cfg(unix)]
    pub(in super::super) fn verify_entry(
        dir: &impl std::os::fd::AsRawFd,
        name: &std::ffi::CStr,
        file: &fs::File,
    ) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        let mut entry = std::mem::MaybeUninit::<libc::stat>::uninit();
        let status = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                entry.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if status == 0 {
            let entry = unsafe { entry.assume_init() };
            if entry.st_dev == meta.dev() as libc::dev_t
                && entry.st_ino == meta.ino() as libc::ino_t
                && entry.st_nlink == 1
                && meta.nlink() == 1
            {
                return Ok(());
            }
        }
        Err("Design publication failed: the file entry was replaced or linked.".into())
    }
}
