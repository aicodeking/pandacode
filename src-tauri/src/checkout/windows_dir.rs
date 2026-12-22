//! Windows directory pins: handles that deny delete sharing on every ancestor.
use super::*;
use std::fs;

/// Windows directory handles deny delete sharing, so pinned ancestors cannot be
/// renamed between final-path verification and a path-based rename/unlink.
#[cfg(windows)]
pub(crate) struct WindowsDir {
    pub(crate) file: fs::File,
    pub(crate) canonical: PathBuf,
    pub(crate) identity: (u32, u32, u32),
    pub(crate) _ancestors: Vec<fs::File>,
}
#[cfg(windows)]
impl WindowsDir {
    pub(crate) fn file_identity(file: &fs::File) -> Result<(u32, u32, u32)> {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
        };

        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(|e| e.to_string())?;
        Ok((
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ))
    }

    pub(crate) fn final_path(file: &fs::File) -> Result<PathBuf> {
        use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFinalPathNameByHandleW(
                handle: *mut std::ffi::c_void,
                path: *mut u16,
                size: u32,
                flags: u32,
            ) -> u32;
        }
        let mut path = vec![0u16; 32768];
        let size = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                0,
            )
        };
        if size == 0 || size as usize >= path.len() {
            return Err("Cannot resolve pinned design path.".into());
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &path[..size as usize],
        )))
    }
    pub(crate) fn open_one(path: &Path) -> std::io::Result<fs::File> {
        Self::open_one_with_delete(path, is_removal_root(path))
    }
    fn open_one_with_delete(path: &Path, removable: bool) -> std::io::Result<fs::File> {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt, io::FromRawHandle};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateFileW(
                path: *const u16,
                access: u32,
                share: u32,
                security: *mut std::ffi::c_void,
                disposition: u32,
                flags: u32,
                template: *mut std::ffi::c_void,
            ) -> *mut std::ffi::c_void;
        }
        let path: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                0x80000000 | if removable { 0x10000 } else { 0 },
                if removable { 7 } else { 3 },
                std::ptr::null_mut(),
                3,
                0x02000000 | 0x00200000,
                std::ptr::null_mut(),
            )
        };
        if handle as isize == -1 {
            return Err(std::io::Error::last_os_error());
        }
        let file = unsafe { fs::File::from_raw_handle(handle) };
        let meta = file.metadata()?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::other(NOT_REGULAR));
        }
        Ok(file)
    }
    pub(crate) fn open_if_present(path: &Path) -> Result<Option<Self>> {
        validate_checkout_path(path)?;
        let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
        let mut chain: Vec<_> = absolute.ancestors().collect();
        chain.reverse();
        let mut pins = Vec::new();
        let mut parent: Option<PathBuf> = None;
        for path in chain {
            let removable = is_removal_root(path);
            let file = match Self::open_one_with_delete(path, removable) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.to_string()),
            };
            let canonical = Self::final_path(&file)?;
            if let Some(parent) = &parent {
                if canonical.parent() != Some(parent.as_path()) {
                    return Err(NOT_REGULAR.into());
                }
            }
            parent = Some(canonical);
            pins.push(file);
        }
        let file = pins.pop().ok_or(NOT_REGULAR)?;
        Ok(Some(Self {
            identity: Self::file_identity(&file)?,
            file,
            canonical: parent.ok_or(NOT_REGULAR)?,
            _ancestors: pins,
        }))
    }
    pub(crate) fn open_child(&self, path: &Path) -> Result<Self> {
        let file = Self::open_one(path).map_err(|e| e.to_string())?;
        self.verify(&file)?;
        let canonical = Self::final_path(&file)?;
        let mut ancestors = self
            ._ancestors
            .iter()
            .map(fs::File::try_clone)
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        ancestors.push(self.file.try_clone().map_err(|e| e.to_string())?);
        Ok(Self {
            identity: Self::file_identity(&file)?,
            file,
            canonical,
            _ancestors: ancestors,
        })
    }
    pub(crate) fn verify(&self, file: &fs::File) -> Result<()> {
        use std::os::windows::fs::MetadataExt;
        if Self::final_path(&self.file)? != self.canonical
            || Self::final_path(file)?.parent() != Some(self.canonical.as_path())
            || file
                .metadata()
                .map_err(|e| e.to_string())?
                .file_attributes()
                & 0x400
                != 0
        {
            return Err(NOT_REGULAR.into());
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(crate) fn set_file_information(
    file: &fs::File,
    class: i32,
    data: *const std::ffi::c_void,
    size: u32,
) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(
            handle: *mut std::ffi::c_void,
            class: i32,
            data: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    if unsafe { SetFileInformationByHandle(file.as_raw_handle(), class, data, size) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn open_file_for_delete_or_rename(pin: &WindowsDir, name: &str) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{
        DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    };

    let file = fs::OpenOptions::new()
        .access_mode(DELETE.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(pin.canonical.join(name))
        .map_err(|e| e.to_string())?;
    pin.verify(&file)?;
    let info = windows_file_info(&file)?;
    if info.attributes & (FILE_ATTRIBUTE_REPARSE_POINT.0 | FILE_ATTRIBUTE_DIRECTORY.0) != 0 {
        return Err(NOT_REGULAR.into());
    }
    if info.links != 1 {
        return Err(HARD_LINKED.into());
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn rename_by_handle(
    file: &fs::File,
    pin: &WindowsDir,
    name: &str,
    replace_if_exists: bool,
) -> Result<()> {
    use std::{
        mem::{offset_of, size_of},
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
    };
    const FILE_RENAME_INFO: i32 = 3;
    #[repr(C)]
    struct RenameInfo {
        replace_if_exists: u32,
        root_directory: *mut std::ffi::c_void,
        name_length: u32,
        name: [u16; 32768],
    }

    filename_component(name)?;
    let mut info = Box::new(RenameInfo {
        replace_if_exists: u32::from(replace_if_exists),
        root_directory: pin.file.as_raw_handle(),
        name_length: 0,
        name: [0; 32768],
    });
    let mut length = 0;
    for unit in std::ffi::OsStr::new(name).encode_wide() {
        if length == info.name.len() - 1 {
            return Err("Design publication path is too long.".into());
        }
        info.name[length] = unit;
        length += 1;
    }
    info.name_length = (length * size_of::<u16>()) as u32;
    let size = offset_of!(RenameInfo, name) + (length + 1) * size_of::<u16>();
    set_file_information(
        file,
        FILE_RENAME_INFO,
        (&*info as *const RenameInfo).cast(),
        size as u32,
    )
}

/// Check ownership on the same file handle used for deletion.
pub(crate) fn owned_by_current_windows_user(file: &fs::File) -> bool {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::{LocalFree, HANDLE, HLOCAL},
        Security::{
            EqualSid, GetTokenInformation, TokenOwner, TokenUser, PSID, TOKEN_INFORMATION_CLASS,
            TOKEN_OWNER, TOKEN_QUERY, TOKEN_USER,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetSecurityInfo(
            handle: HANDLE,
            object_type: i32,
            flags: u32,
            owner: *mut PSID,
            group: *mut PSID,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
    }
    const SE_FILE_OBJECT: i32 = 1;
    const OWNER_SECURITY_INFORMATION: u32 = 1;

    // TokenUser and TokenOwner each hold one SID. Align the buffer for their structs.
    #[repr(align(8))]
    struct Buffer([u8; 1024]);

    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let query = |class: TOKEN_INFORMATION_CLASS, buffer: &mut Buffer| {
        let mut written = 0;
        unsafe {
            GetTokenInformation(
                HANDLE(token.as_raw_handle()),
                class,
                Some(buffer.0.as_mut_ptr().cast()),
                buffer.0.len() as u32,
                &mut written,
            )
        }
        .is_ok()
    };
    let mut user = Buffer([0; 1024]);
    let mut default_owner = Buffer([0; 1024]);
    if !query(TokenUser, &mut user) || !query(TokenOwner, &mut default_owner) {
        return false;
    }
    let mut owner = PSID::default();
    let mut descriptor = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(file.as_raw_handle()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    let matches = status == 0
        && !owner.0.is_null()
        && unsafe {
            // An elevated token (or an Administrator with UAC off, as on CI runners)
            // stamps new files with its TokenOwner, BUILTIN\Administrators, not the
            // user SID. Accept exactly those two SIDs from our own token; any other
            // account's SID is still refused.
            let user = &*user.0.as_ptr().cast::<TOKEN_USER>();
            let default_owner = &*default_owner.0.as_ptr().cast::<TOKEN_OWNER>();
            EqualSid(owner, user.User.Sid).is_ok() || EqualSid(owner, default_owner.Owner).is_ok()
        };
    if !descriptor.is_null() {
        let _ = unsafe { LocalFree(Some(HLOCAL(descriptor))) };
    }
    matches
}

pub(crate) fn delete_by_handle(file: &fs::File) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, FILE_DISPOSITION_INFO};

    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    set_file_information(
        file,
        FileDispositionInfo.0,
        (&disposition as *const FILE_DISPOSITION_INFO).cast(),
        std::mem::size_of_val(&disposition) as u32,
    )
}

/// Open exactly one child relative to a live directory handle, never through a pathname.
#[cfg(windows)]
fn open_relative(parent: &fs::File, name: &std::ffi::OsStr, delete: bool) -> Result<fs::File> {
    open_relative_io(parent, name, delete).map_err(|error| error.to_string())
}

/// [`open_relative`] keeping the OS error, so a caller can tell a missing child apart.
#[cfg(windows)]
fn open_relative_io(
    parent: &fs::File,
    name: &std::ffi::OsStr,
    delete: bool,
) -> std::io::Result<fs::File> {
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle},
    };
    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }
    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root: *mut std::ffi::c_void,
        name: *mut UnicodeString,
        attributes: u32,
        security: *mut std::ffi::c_void,
        qos: *mut std::ffi::c_void,
    }
    #[repr(C)]
    struct IoStatus {
        status: usize,
        information: usize,
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtCreateFile(
            handle: *mut *mut std::ffi::c_void,
            access: u32,
            attributes: *mut ObjectAttributes,
            status: *mut IoStatus,
            allocation: *mut i64,
            file_attributes: u32,
            share: u32,
            disposition: u32,
            options: u32,
            ea: *mut std::ffi::c_void,
            ea_length: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }
    let mut wide: Vec<u16> = name.encode_wide().collect();
    if wide.is_empty()
        || wide.iter().any(|c| matches!(*c, 0 | 47 | 58 | 92))
        || name == "."
        || name == ".."
    {
        return Err(std::io::Error::other(CHECKOUT_CHANGED));
    }
    let bytes = u16::try_from(wide.len() * 2).map_err(|_| std::io::Error::other(CHECKOUT_CHANGED))?;
    let mut name = UnicodeString {
        length: bytes,
        maximum_length: bytes,
        buffer: wide.as_mut_ptr(),
    };
    let mut attributes = ObjectAttributes {
        length: std::mem::size_of::<ObjectAttributes>() as u32,
        root: parent.as_raw_handle(),
        name: &mut name,
        attributes: 0x40,
        security: std::ptr::null_mut(),
        qos: std::ptr::null_mut(),
    };
    let mut status = IoStatus {
        status: 0,
        information: 0,
    };
    let mut handle = std::ptr::null_mut();
    // FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT; FILE_OPEN.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            0x80100000 | if delete { 0x10000 } else { 0 },
            &mut attributes,
            &mut status,
            std::ptr::null_mut(),
            0,
            7,
            1,
            0x00200020,
            std::ptr::null_mut(),
            0,
        )
    };
    if result < 0 {
        return Err(std::io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32
        ));
    }
    Ok(unsafe { fs::File::from_raw_handle(handle) })
}

/// The child directory `name` of `parent`, opened relative to the handle without following
/// a reparse point; `None` when nothing (or a file) is there. A reparse point is an error.
#[cfg(windows)]
pub(crate) fn open_relative_dir_if_present(
    parent: &fs::File,
    name: &std::ffi::OsStr,
) -> std::io::Result<Option<fs::File>> {
    use std::os::windows::fs::MetadataExt;
    let child = match open_relative_io(parent, name, false) {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let meta = child.metadata()?;
    if meta.file_attributes() & 0x400 != 0 {
        return Err(std::io::Error::other(NOT_REGULAR));
    }
    Ok(meta.is_dir().then_some(child))
}

#[cfg(windows)]
fn child_names(file: &fs::File) -> Result<Vec<std::ffi::OsString>> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::{ERROR_NO_MORE_FILES, HANDLE},
        Storage::FileSystem::{
            FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandleEx,
            FILE_ID_BOTH_DIR_INFO,
        },
    };
    let mut buffer = vec![0u64; 8192];
    let mut names = Vec::new();
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        if let Err(error) = unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                class,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
            )
        } {
            if error.code() == windows::core::HRESULT::from_win32(ERROR_NO_MORE_FILES.0) {
                break;
            }
            return Err(error.to_string());
        }
        class = FileIdBothDirectoryInfo;
        let mut offset = 0;
        loop {
            let header = std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
            if offset + std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>() > buffer.len() * 8 {
                return Err(CHECKOUT_CHANGED.into());
            }
            let entry = unsafe {
                (buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset)
                    .cast::<FILE_ID_BOTH_DIR_INFO>())
                .read_unaligned()
            };
            let bytes = entry.FileNameLength as usize;
            if !bytes.is_multiple_of(2) || offset + header + bytes > buffer.len() * 8 {
                return Err(CHECKOUT_CHANGED.into());
            }
            let name = unsafe {
                std::slice::from_raw_parts(
                    buffer
                        .as_ptr()
                        .cast::<u8>()
                        .add(offset + header)
                        .cast::<u16>(),
                    bytes / 2,
                )
            };
            let name = std::ffi::OsString::from_wide(name);
            if name != "." && name != ".." {
                names.push(name);
            }
            if entry.NextEntryOffset == 0 {
                break;
            }
            let next = entry.NextEntryOffset as usize;
            if next < header + bytes || !next.is_multiple_of(8) {
                return Err(CHECKOUT_CHANGED.into());
            }
            offset += next;
        }
    }
    Ok(names)
}

#[cfg(windows)]
fn clear_directory_by_handle(file: &fs::File, depth: usize) -> Result<()> {
    use std::os::windows::fs::MetadataExt;
    if depth > 256 {
        return Err("Worktree directory nesting exceeds 256 levels.".into());
    }
    for name in child_names(file)? {
        let child = open_relative(file, &name, true)?;
        let metadata = child.metadata().map_err(|e| e.to_string())?;
        if metadata.is_dir() && metadata.file_attributes() & 0x400 == 0 {
            clear_directory_by_handle(&child, depth + 1)?;
        }
        delete_by_handle(&child)?;
    }
    Ok(())
}

#[cfg(windows)]
impl WindowsDir {
    pub(crate) fn unlink_relative(&self, path: &Path) -> Result<()> {
        use std::os::windows::fs::MetadataExt;
        let mut parent = self.file.try_clone().map_err(|e| e.to_string())?;
        let mut parts = path.iter().filter(|part| *part != ".").peekable();
        while let Some(name) = parts.next() {
            let last = parts.peek().is_none();
            let child = open_relative(&parent, name, last)?;
            let meta = child.metadata().map_err(|e| e.to_string())?;
            if last {
                if meta.is_dir() {
                    return Err(NOT_REGULAR.into());
                }
                return delete_by_handle(&child);
            }
            if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
                return Err(NOT_REGULAR.into());
            }
            parent = child;
        }
        Err(NOT_REGULAR.into())
    }

    pub(crate) fn remove_contents_and_self(&self) -> Result<()> {
        clear_directory_by_handle(&self.file, 0)?;
        delete_by_handle(&self.file)
    }
}
