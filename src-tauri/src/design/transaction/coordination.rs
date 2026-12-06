//! Where design recovery state lives: the shared per-user folder, its private
//! fallbacks (a checkout holding the home folder, an unusable or network home), and the
//! owner, mode and no-symlink checks every folder passes (Windows: a private ACL).
use crate::checkout::open_checkout_dir;
use crate::design::Result;
use std::{fs, io};
use std::path::{Path, PathBuf};
use super::{RECOVERY_ERROR, RECOVERY_UNAVAILABLE};
#[cfg(all(test, unix))]
use super::{TEST_RECOVERY_PRIVATE_BASE, TEST_RECOVERY_TEMP_BASE};
#[cfg(any(unix, windows))]
use std::fs::File;
#[cfg(not(test))]
use std::sync::LazyLock;
#[cfg(test)]
use super::TEST_RECOVERY_DIR;
#[cfg(unix)]
use crate::checkout::CheckoutDir;
#[cfg(windows)]
use crate::checkout::WindowsDir;
#[cfg(windows)]
use sha2::{Digest, Sha256};

// This location is shared by all instances of the same OS user, regardless
// of PandaCode's app-data override. The private leaf holds durable journals.
#[cfg(all(unix, not(test)))]
pub(super) fn coordination_base() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut result = std::ptr::null_mut();
    let mut buffer = vec![0_u8; 64 * 1024];
    let status = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            record.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return None;
    }
    let home = unsafe { record.assume_init().pw_dir };
    if home.is_null() {
        return None;
    }
    let home = unsafe { std::ffi::CStr::from_ptr(home) };
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes())))
}

#[cfg(all(not(unix), not(test)))]
pub(super) fn coordination_base() -> Option<PathBuf> {
    dirs::data_local_dir()
}

/// The shared recovery folder (`~/.pandacode-design-txns` outside tests), before any
/// per-checkout redirect ([`coordination_path`]).
pub(in crate::design) fn default_recovery_dir() -> Result<PathBuf> {
    #[cfg(test)]
    let default = {
        use std::sync::OnceLock;
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        TEST_RECOVERY_DIR
            .with(|dir| dir.borrow().clone())
            .unwrap_or_else(|| {
                DIR.get_or_init(|| {
                    std::env::temp_dir().join(format!("pandacode-design-{}", uuid::Uuid::new_v4()))
                })
                .clone()
            })
    };
    #[cfg(not(test))]
    let default = {
        static BASE: LazyLock<Option<PathBuf>> = LazyLock::new(coordination_base);
        let base = BASE.as_deref().ok_or(RECOVERY_ERROR)?;
        let base = open_checkout_dir(base).map_err(|_| RECOVERY_ERROR)?;
        base.canonical.join(".pandacode-design-txns")
    };
    Ok(default)
}

/// The recovery folder of `checkout`: the shared default ([`default_recovery_dir`]) when
/// it is usable, otherwise (its base does not open as a local folder, as with a network
/// home, or it is not a private folder of this user) the first usable app-private local
/// fallback, with the same owner and no-symlink checks.
pub(super) fn recovery_dir(checkout: &Path, create: bool) -> Result<PathBuf> {
    let path = match default_recovery_dir().ok().filter(|dir| usable_private_dir(dir)) {
        Some(default) => coordination_path(checkout, default)?,
        None => unusable_default_fallback(checkout)?,
    };
    if create {
        create_private_dir(&path)?;
    } else if let Err(error) = repair_private_dir(&path) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(RECOVERY_ERROR.into());
        }
    }
    Ok(path)
}

/// The recovery folder lock sweeps look in, without a checkout: the default when usable,
/// else the first existing private fallback. `None` when there is none yet.
pub(in crate::design) fn sweep_recovery_dir() -> Option<PathBuf> {
    if let Some(default) = default_recovery_dir().ok().filter(|dir| usable_private_dir(dir)) {
        return Some(default);
    }
    #[cfg(any(unix, windows))]
    return unusable_default_candidates()
        .into_iter()
        .find(|path| verify_private_dir(path).is_ok());
    #[cfg(not(any(unix, windows)))]
    None
}

/// Whether `path` is (after a mode repair) a private folder of this user, or absent.
pub(super) fn usable_private_dir(path: &Path) -> bool {
    match repair_private_dir(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

/// [`verify_private_dir`], first restoring mode 0700 on a real directory this user owns
/// whose mode drifted (a umask, a backup restore, a manual `chmod`). Anything else (a
/// symlink, another owner, not a directory) is left alone and refused.
pub(in crate::design) fn repair_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Err(error) = verify_private_dir(path) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if error.kind() == io::ErrorKind::NotFound {
            return Err(error);
        }
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(error);
        }
        // Through the opened directory, so a swap after the check cannot redirect it.
        let dir = open_checkout_dir(path).map_err(|_| error)?;
        let file = File::from(dir.fd);
        let opened = file.metadata()?;
        if opened.ino() != metadata.ino() || opened.dev() != metadata.dev() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, RECOVERY_ERROR));
        }
        file.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    verify_private_dir(path)
}

/// The fallback used when the default folder is unusable, skipping any inside `checkout`.
pub(super) fn unusable_default_fallback(checkout: &Path) -> Result<PathBuf> {
    #[cfg(any(unix, windows))]
    {
        let checkout = open_checkout_dir(checkout).map_err(|_| RECOVERY_ERROR)?;
        let candidates: Vec<PathBuf> = unusable_default_candidates()
            .into_iter()
            .filter(|path| !path.starts_with(&checkout.canonical))
            .collect();
        choose_coordination_fallback(&candidates).map_err(|_| RECOVERY_UNAVAILABLE.into())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = checkout;
        Err(RECOVERY_UNAVAILABLE.into())
    }
}

/// [`coordination_fallbacks`]; tests use only the folders they configure.
#[cfg(any(unix, windows))]
pub(super) fn unusable_default_candidates() -> Vec<PathBuf> {
    #[cfg(all(unix, test))]
    if TEST_RECOVERY_TEMP_BASE.with_borrow(Option::is_none) {
        return private_coordination_fallback().into_iter().collect();
    }
    coordination_fallbacks()
}

pub(super) fn coordination_path(checkout: &Path, default: PathBuf) -> Result<PathBuf> {
    let checkout = open_checkout_dir(checkout).map_err(|_| RECOVERY_ERROR)?;
    let identity = checkout.identity();
    let contains = |path: &Path| {
        path.starts_with(&checkout.canonical)
            || path.ancestors().any(|ancestor| {
                open_checkout_dir(ancestor)
                    .is_ok_and(|ancestor| ancestor.identity().same_directory(&identity))
            })
    };
    if !contains(&default) {
        return Ok(default);
    }
    #[cfg(any(unix, windows))]
    {
        let candidates: Vec<PathBuf> = coordination_fallbacks()
            .into_iter()
            .filter(|path| !contains(path))
            .collect();
        choose_coordination_fallback(&candidates)
    }
    #[cfg(not(any(unix, windows)))]
    Err(RECOVERY_ERROR.into())
}

/// Picks the first fallback that is already a private folder of this user, so journals left
/// by an interrupted write are found again, and otherwise the first one not yet created.
/// A folder someone else created first (wrong owner, or open to others) is skipped: on a
/// shared machine another local user can create `/var/tmp/pandacode-design-<euid>` before
/// us, and refusing every Design write because of it would be a denial of service.
#[cfg(any(unix, windows))]
pub(super) fn choose_coordination_fallback(candidates: &[PathBuf]) -> Result<PathBuf> {
    let mut absent = None;
    let mut rejected = Vec::new();
    for path in candidates {
        match verify_private_dir(path) {
            Ok(()) => return Ok(path.clone()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                absent.get_or_insert_with(|| path.clone());
            }
            Err(_) => rejected.push(path.display().to_string()),
        }
    }
    if let Some(path) = absent {
        return Ok(path);
    }
    Err(if rejected.is_empty() {
        format!(
            "{RECOVERY_ERROR} The design journal cannot live in this checkout, which contains \
             your home folder, and no private folder outside it is available."
        )
    } else {
        format!(
            "{RECOVERY_ERROR} The design journal cannot live in this checkout, which contains \
             your home folder, and {} belongs to another user or is open to others.",
            rejected.join(" and ")
        )
    })
}

/// Journal folders outside the home folder, most persistent first: the shared `/var/tmp`
/// (kept across restarts), then a per-user folder no other user can create.
#[cfg(unix)]
pub(super) fn coordination_fallbacks() -> Vec<PathBuf> {
    [
        shared_coordination_fallback(),
        private_coordination_fallback(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(windows)]
pub(super) fn coordination_fallbacks() -> Vec<PathBuf> {
    persistent_coordination_fallback().into_iter().collect()
}

#[cfg(unix)]
pub(super) fn shared_coordination_fallback() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = Path::new("/private/var/tmp");
    #[cfg(not(target_os = "macos"))]
    let base = Path::new("/var/tmp");
    #[cfg(test)]
    let test_base = TEST_RECOVERY_TEMP_BASE.with_borrow(Clone::clone);
    #[cfg(test)]
    let base = test_base.as_deref().unwrap_or(base);
    let base = open_checkout_dir(base).ok()?;
    let leaf = format!("pandacode-design-{}", unsafe { libc::geteuid() });
    Some(base.canonical.join(leaf))
}

/// A folder inside a directory that this user owns and nobody else can write to, so no one
/// else can create the journal folder first.
#[cfg(unix)]
pub(super) fn private_coordination_fallback() -> Option<PathBuf> {
    // Tests never touch the real per-user folder.
    #[cfg(test)]
    let base = TEST_RECOVERY_PRIVATE_BASE.with_borrow(Clone::clone)?;
    #[cfg(not(test))]
    let base = private_user_base()?;
    let base = open_checkout_dir(&base).ok()?;
    owned_by_user_alone(&base).then(|| base.canonical.join("pandacode-design-coord"))
}

/// Whether only this user can create entries in `dir`.
#[cfg(unix)]
pub(super) fn owned_by_user_alone(dir: &CheckoutDir) -> bool {
    use std::os::{fd::AsFd, unix::fs::MetadataExt};
    let Ok(fd) = dir.fd.as_fd().try_clone_to_owned() else {
        return false;
    };
    File::from(fd).metadata().is_ok_and(|metadata| {
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o022 == 0
    })
}

/// macOS: the per-user cache folder under `/var/folders` (0700, kept across restarts).
#[cfg(target_os = "macos")]
pub(super) fn private_user_base() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0_u8; 1024];
    let len = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_CACHE_DIR,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if len == 0 || len > buffer.len() {
        return None;
    }
    buffer.truncate(len - 1);
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buffer)))
}

/// Elsewhere: `$XDG_RUNTIME_DIR`, which the login manager creates as 0700 for this user.
#[cfg(all(unix, not(target_os = "macos"), not(test)))]
pub(super) fn private_user_base() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[cfg(windows)]
pub(super) fn persistent_coordination_fallback() -> Result<PathBuf> {
    let base = windows_acl::program_data().map_err(|_| RECOVERY_ERROR)?;
    if !crate::checkout::local_git_path(&base) {
        return Err(RECOVERY_ERROR.into());
    }
    let base = open_checkout_dir(&base).map_err(|_| RECOVERY_ERROR)?;
    let user = windows_acl::user_sid_digest().map_err(|_| RECOVERY_ERROR)?;
    // A single private leaf avoids a shared, user-created intermediate directory.
    Ok(base
        .canonical
        .join(format!("PandaCode-design-coord-{user}")))
}

#[cfg(all(unix, test))]
#[test]
pub(super) fn design_coordination_fallback_prefers_persistent_var_tmp() {
    #[cfg(target_os = "macos")]
    let expected = Path::new("/private/var/tmp");
    #[cfg(not(target_os = "macos"))]
    let expected = Path::new("/var/tmp");
    let fallback = shared_coordination_fallback().unwrap();
    assert_eq!(fallback.parent(), Some(expected));
    assert_eq!(coordination_fallbacks().first(), Some(&fallback));
    // A checkout that contains every fallback has nowhere private to keep its journal.
    let root = coordination_path(Path::new("/"), fallback).unwrap_err();
    assert!(root.starts_with(RECOVERY_ERROR), "{root}");
}

#[cfg(all(unix, test))]
#[test]
pub(super) fn design_coordination_skips_a_squatted_shared_folder() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let temp = std::env::temp_dir().join(format!("pandacode-coord-squat-{}", uuid::Uuid::new_v4()));
    for leaf in ["home", "var-tmp", "private"] {
        fs::create_dir_all(temp.join(leaf)).unwrap();
    }
    let temp = temp.canonicalize().unwrap();
    let (checkout, shared, private) = (
        temp.join("home"),
        temp.join("var-tmp"),
        temp.join("private"),
    );
    mode(&private, 0o700);
    let default = checkout.join(".pandacode-design-txns");
    TEST_RECOVERY_TEMP_BASE.with_borrow_mut(|dir| *dir = Some(shared.clone()));
    TEST_RECOVERY_PRIVATE_BASE.with_borrow_mut(|dir| *dir = Some(private.clone()));
    let squatted = shared.join(format!("pandacode-design-{}", unsafe { libc::geteuid() }));
    let path = || coordination_path(&checkout, default.clone());

    // Nobody has it yet: the persistent shared folder.
    assert_eq!(path().unwrap(), squatted);
    // Another user got there first (here: a folder open to others).
    fs::create_dir(&squatted).unwrap();
    mode(&squatted, 0o777);
    let fallback = private.join("pandacode-design-coord");
    assert_eq!(path().unwrap(), fallback);
    create_private_dir(&fallback).unwrap();
    // Once made, the private folder stays chosen, so its journals are found again.
    fs::remove_dir(&squatted).unwrap();
    assert_eq!(path().unwrap(), fallback);

    // With the shared folder taken and no private folder to fall back to, say why.
    fs::create_dir(&squatted).unwrap();
    mode(&squatted, 0o777);
    fs::remove_dir(&fallback).unwrap();
    mode(&private, 0o777);
    let error = path().unwrap_err();
    TEST_RECOVERY_TEMP_BASE.with_borrow_mut(|dir| *dir = None);
    TEST_RECOVERY_PRIVATE_BASE.with_borrow_mut(|dir| *dir = None);
    assert!(error.starts_with(RECOVERY_ERROR), "{error}");
    assert!(error.contains(&squatted.display().to_string()), "{error}");
    assert!(
        error.contains("belongs to another user or is open to others"),
        "{error}"
    );
    fs::remove_dir_all(temp).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
pub(super) fn design_coordination_private_base_is_the_user_cache_folder() {
    let base = private_user_base().expect("the user cache folder");
    let base = open_checkout_dir(&base).unwrap();
    assert!(
        base.canonical.starts_with("/private/var/folders"),
        "{:?}",
        base.canonical
    );
    assert!(owned_by_user_alone(&base));
}

pub(super) fn create_private_dir(path: &Path) -> Result<()> {
    #[cfg(not(windows))]
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    #[cfg(not(windows))]
    let created = builder.create(path);
    #[cfg(windows)]
    let created = windows_acl::create(path);
    match created {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                sync_private_dir(parent)?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(RECOVERY_ERROR.into()),
    }
    repair_private_dir(path).map_err(|_| RECOVERY_ERROR.into())
}

pub(in crate::design) fn verify_private_dir(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let invalid = || io::Error::new(io::ErrorKind::PermissionDenied, RECOVERY_ERROR);
    if !metadata.is_dir() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dir = open_checkout_dir(path).map_err(|_| invalid())?;
        let metadata = File::from(dir.fd).metadata()?;
        if metadata.mode() & 0o7777 != 0o700 || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(invalid());
        }
    }
    #[cfg(windows)]
    {
        let dir = WindowsDir::open_if_present(path)
            .map_err(|_| invalid())?
            .ok_or_else(invalid)?;
        windows_acl::verify(&dir.file)?;
    }
    Ok(())
}

#[cfg(windows)]
mod windows_acl {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use windows::{
        core::{GUID, HRESULT, PCWSTR},
        Win32::{
            Foundation::{LocalFree, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL},
            Security::{
                AddAccessAllowedAceEx, EqualSid, GetAce, GetLengthSid,
                GetSecurityDescriptorControl, GetTokenInformation, InitializeAcl,
                InitializeSecurityDescriptor, IsValidAcl, IsValidSid, SetSecurityDescriptorControl,
                SetSecurityDescriptorDacl, SetSecurityDescriptorOwner, TokenUser,
                ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, CONTAINER_INHERIT_ACE,
                DACL_SECURITY_INFORMATION, INHERITED_ACE, OBJECT_INHERIT_ACE,
                OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
                SECURITY_DESCRIPTOR, SE_DACL_PROTECTED, TOKEN_QUERY, TOKEN_USER,
            },
            Storage::FileSystem::{CreateDirectoryW, FILE_ALL_ACCESS},
            System::{
                Com::CoTaskMemFree,
                Threading::{GetCurrentProcess, OpenProcessToken},
            },
        },
    };

    // The windows crate's GetSecurityInfo binding requires its Authorization feature.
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

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHGetKnownFolderPath(
            id: *const GUID,
            flags: u32,
            token: HANDLE,
            path: *mut *mut u16,
        ) -> HRESULT;
    }

    pub(in crate::design) fn program_data() -> io::Result<PathBuf> {
        const PROGRAM_DATA: GUID = GUID::from_u128(0x62AB5D82_FDC1_4DC3_A9DD_070D1D495D97);
        let mut path = std::ptr::null_mut();
        let result =
            unsafe { SHGetKnownFolderPath(&PROGRAM_DATA, 0, HANDLE::default(), &mut path) };
        let copy = result.ok().map_err(io::Error::other).and_then(|()| {
            if path.is_null() {
                return Err(io::Error::other(RECOVERY_ERROR));
            }
            let length = (0..32768)
                .find(|&index| unsafe { *path.add(index) == 0 })
                .ok_or_else(|| io::Error::other(RECOVERY_ERROR))?;
            let wide = unsafe { std::slice::from_raw_parts(path, length) };
            Ok(PathBuf::from(std::ffi::OsString::from_wide(wide)))
        });
        unsafe { CoTaskMemFree(Some(path.cast())) };
        copy
    }

    pub(in crate::design) fn user_sid_digest() -> io::Result<String> {
        let mut user = TokenBuffer([0; 1024]);
        user.read_current()?;
        let sid = user.sid();
        let bytes =
            unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize) };
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    const SE_FILE_OBJECT: i32 = 1;
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

    #[repr(align(8))]
    struct TokenBuffer([u8; 1024]);

    impl TokenBuffer {
        fn read_current(&mut self) -> io::Result<()> {
            let mut token = HANDLE::default();
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
                .map_err(io::Error::other)?;
            let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
            let mut written = 0;
            unsafe {
                GetTokenInformation(
                    HANDLE(token.as_raw_handle()),
                    TokenUser,
                    Some(self.0.as_mut_ptr().cast()),
                    self.0.len() as u32,
                    &mut written,
                )
            }
            .map_err(io::Error::other)
        }

        fn sid(&self) -> PSID {
            // The API filled this aligned TokenUser buffer. Its SID points
            // within the buffer, so read the pointer only while it is pinned.
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
    }

    pub(in crate::design) fn create(path: &Path) -> io::Result<()> {
        let mut user = TokenBuffer([0; 1024]);
        user.read_current()?;
        let sid = user.sid();
        let mut acl_buffer = [0u32; 32];
        let acl = acl_buffer.as_mut_ptr().cast::<ACL>();
        let mut storage = SECURITY_DESCRIPTOR::default();
        let descriptor = PSECURITY_DESCRIPTOR((&mut storage as *mut SECURITY_DESCRIPTOR).cast());
        (|| unsafe {
            InitializeAcl(acl, std::mem::size_of_val(&acl_buffer) as u32, ACL_REVISION)?;
            AddAccessAllowedAceEx(
                acl,
                ACL_REVISION,
                OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
                FILE_ALL_ACCESS.0,
                sid,
            )?;
            InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION)?;
            SetSecurityDescriptorOwner(descriptor, Some(sid), false)?;
            SetSecurityDescriptorDacl(descriptor, true, Some(acl), false)?;
            SetSecurityDescriptorControl(descriptor, SE_DACL_PROTECTED, SE_DACL_PROTECTED)
        })()
        .map_err(io::Error::other)?;
        create_directory(path, descriptor)
    }

    pub(super) fn create_directory(path: &Path, descriptor: PSECURITY_DESCRIPTOR) -> io::Result<()> {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let wide: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe { CreateDirectoryW(PCWSTR(wide.as_ptr()), Some(&attributes)) }.map_err(|error| {
            if error.code() == windows::core::HRESULT::from_win32(ERROR_ALREADY_EXISTS.0) {
                io::ErrorKind::AlreadyExists.into()
            } else {
                io::Error::other(error)
            }
        })
    }

    struct Descriptor(PSECURITY_DESCRIPTOR);

    impl Drop for Descriptor {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                let _ = unsafe { LocalFree(Some(HLOCAL(self.0 .0))) };
            }
        }
    }

    pub(in crate::design) fn verify(file: &File) -> io::Result<()> {
        let invalid = || io::Error::new(io::ErrorKind::PermissionDenied, RECOVERY_ERROR);
        let mut user = TokenBuffer([0; 1024]);
        user.read_current()?;
        let sid = user.sid();
        let mut owner = PSID::default();
        let mut dacl = std::ptr::null_mut();
        let mut descriptor = Descriptor(PSECURITY_DESCRIPTOR::default());
        let result = unsafe {
            GetSecurityInfo(
                HANDLE(file.as_raw_handle()),
                SE_FILE_OBJECT,
                (OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION).0,
                &mut owner,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut descriptor.0 .0,
            )
        };
        let dacl = dacl.cast::<ACL>();
        if result != 0 || owner.0.is_null() || dacl.is_null() || descriptor.0 .0.is_null() {
            return Err(invalid());
        }
        let mut control = 0;
        let mut revision = 0;
        unsafe {
            if EqualSid(owner, sid).is_err()
                || GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision).is_err()
                || control & SE_DACL_PROTECTED.0 == 0
                || !IsValidAcl(dacl).as_bool()
                || (*dacl).AceCount == 0
            {
                return Err(invalid());
            }
            for index in 0..u32::from((*dacl).AceCount) {
                let mut entry = std::ptr::null_mut();
                GetAce(dacl, index, &mut entry).map_err(io::Error::other)?;
                let header = &*entry.cast::<ACE_HEADER>();
                let sid_offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
                let sid_len = GetLengthSid(sid) as usize;
                if header.AceType != ACCESS_ALLOWED_ACE_TYPE
                    || u32::from(header.AceFlags) & INHERITED_ACE.0 != 0
                    || usize::from(header.AceSize) != sid_offset + sid_len
                {
                    return Err(invalid());
                }
                let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
                let trustee = PSID(std::ptr::addr_of_mut!((*entry).SidStart).cast());
                // A SID's second byte counts its 32-bit subauthorities.
                let subauthorities = usize::from(*trustee.0.cast::<u8>().add(1));
                if 8 + subauthorities * 4 != sid_len
                    || !IsValidSid(trustee).as_bool()
                    || EqualSid(trustee, sid).is_err()
                {
                    return Err(invalid());
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[test]
    pub(super) fn design_recovery_windows_fallback_uses_program_data_and_the_user_sid() {
        let program_data = program_data().unwrap();
        let base = open_checkout_dir(&program_data).unwrap();
        let fallback = persistent_coordination_fallback().unwrap();
        assert_eq!(fallback.parent(), Some(base.canonical.as_path()));
        assert_eq!(
            fallback.file_name().unwrap().to_string_lossy(),
            format!("PandaCode-design-coord-{}", user_sid_digest().unwrap())
        );
        assert!(coordination_path(&program_data, fallback).is_err());
    }

    #[cfg(test)]
    #[test]
    pub(super) fn design_recovery_windows_private_acl_rejects_a_null_dacl() {
        let temp =
            std::env::temp_dir().join(format!("pandacode-recovery-acl-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&temp).unwrap();
        let temp = temp.canonicalize().unwrap();
        let private = temp.join("private");
        create_private_dir(&private).unwrap();
        create_private_dir(&private).unwrap();
        verify_private_dir(&private).unwrap();

        let mut user = TokenBuffer([0; 1024]);
        user.read_current().unwrap();
        let mut storage = SECURITY_DESCRIPTOR::default();
        let descriptor = PSECURITY_DESCRIPTOR((&mut storage as *mut SECURITY_DESCRIPTOR).cast());
        unsafe {
            InitializeSecurityDescriptor(descriptor, SECURITY_DESCRIPTOR_REVISION).unwrap();
            SetSecurityDescriptorOwner(descriptor, Some(user.sid()), false).unwrap();
            SetSecurityDescriptorDacl(descriptor, true, None, false).unwrap();
            SetSecurityDescriptorControl(descriptor, SE_DACL_PROTECTED, SE_DACL_PROTECTED).unwrap();
        }
        let public = temp.join("public");
        create_directory(&public, descriptor).unwrap();
        assert_eq!(
            verify_private_dir(&public).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        fs::remove_dir_all(temp).unwrap();
    }
}

pub(super) fn sync_private_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| RECOVERY_ERROR)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(windows)]
pub(super) fn retire_journal_windows(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH},
    };

    // Windows cannot fsync the directory. Retire this name with a write-through
    // rename before any caller can remove the board's only backup.
    let retired = path.with_extension("retired");
    let wide =
        |path: &Path| -> Vec<u16> { path.as_os_str().encode_wide().chain(Some(0)).collect() };
    let source = wide(path);
    let destination = wide(&retired);
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVEFILE_WRITE_THROUGH | windows::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING,
        )
    }
    .map_err(|_| RECOVERY_ERROR)?;
    let _ = fs::remove_file(retired);
    Ok(())
}
