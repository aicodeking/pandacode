// libc's mode and device field widths vary by target (u16/i32 on macOS, u32/u64 on Linux).
#![allow(clippy::unnecessary_cast)]

use super::{message, normalize_components, unix_files, GitMountKind};
use crate::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{CStr, CString},
    fs,
    io,
    os::{fd::{AsRawFd, FromRawFd}, unix::{ffi::OsStrExt, fs::MetadataExt}},
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};

fn active_workspaces() -> &'static Mutex<BTreeSet<PathBuf>> {
    static WORKSPACES: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    WORKSPACES.get_or_init(Mutex::default)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Stamp {
    device: u64,
    inode: u64,
    kind: u32,
}

impl Stamp {
    fn directory(self) -> bool {
        self.kind == libc::S_IFDIR as u32
    }
}

fn stamp_at(parent: &fs::File, name: &CStr) -> io::Result<Option<Stamp>> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // The descriptor and name are live, and fstatat leaves the link itself unresolved.
    if unsafe { libc::fstatat(parent.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(error) };
    }
    let stat = unsafe { stat.assume_init() };
    Ok(Some(Stamp {
        device: stat.st_dev as u64,
        inode: stat.st_ino,
        kind: stat.st_mode as u32 & libc::S_IFMT as u32,
    }))
}

fn unlink(parent: &fs::File, name: &CStr, directory: bool) -> io::Result<()> {
    let flags = if directory { libc::AT_REMOVEDIR } else { 0 };
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[derive(Debug)]
struct Stub {
    parent: fs::File,
    name: CString,
    stamp: Stamp,
    _handle: fs::File,
}

impl Stub {
    fn remove(&self) -> io::Result<()> {
        if stamp_at(&self.parent, &self.name)? == Some(self.stamp) {
            unlink(&self.parent, &self.name, self.stamp.directory())?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Entry {
    stamp: Stamp,
    target: bool,
    stub: bool,
    _handle: Option<fs::File>,
}

#[derive(Debug)]
pub(super) struct BubblewrapProtectedGuard {
    root: PathBuf,
    entries: BTreeMap<PathBuf, Entry>,
    stubs: Vec<Stub>,
    armed: bool,
}

impl BubblewrapProtectedGuard {
    pub(super) fn new(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(message)?;
        let mut active = active_workspaces().lock().map_err(|_| "Could not reserve the workspace Git paths.")?;
        if active.iter().any(|other| root.starts_with(other) || other.starts_with(&root)) {
            return Err("Another workspace command is protecting Git paths here. Retry when it exits.".into());
        }
        active.insert(root.clone());
        Ok(Self { root, entries: BTreeMap::new(), stubs: Vec::new(), armed: false })
    }

    pub(super) fn add_mounts(
        &mut self,
        command: &mut tokio::process::Command,
        workspace: &Path,
        app_data: &Path,
        paths: BTreeMap<PathBuf, GitMountKind>,
    ) -> Result<()> {
        let mut paths: BTreeMap<_, _> = paths.into_iter().filter_map(|(path, kind)| {
            let path = normalize_components(&path);
            let relative = path.strip_prefix(workspace).or_else(|_| path.strip_prefix(&self.root)).ok()?;
            let absolute = self.root.join(relative);
            (!absolute.starts_with(app_data) && !path.starts_with(app_data))
                .then_some((relative.to_owned(), kind))
        }).collect();
        if paths.contains_key(Path::new("")) {
            return Err("Workspace shell blocked: the workspace root itself is a protected Git path.".into());
        }
        paths.insert(".git".into(), GitMountKind::Directory);
        let mut paths: Vec<_> = paths.into_iter().collect();
        paths.sort_by_key(|(path, _)| path.components().count());
        for (path, kind) in paths {
            // An empty read-only directory already covers all missing children.
            if path.ancestors().skip(1).any(|ancestor| {
                self.entries.get(ancestor).is_some_and(|entry| {
                    entry.target && entry.stub && entry.stamp.directory()
                })
            }) {
                continue;
            }
            self.prepare_path(&path, kind)?;
        }

        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_by_key(|(path, _)| path.components().count());
        let mut read_only = BTreeSet::new();
        for (path, entry) in entries.iter().rev() {
            let mut protected = entry.target;
            if !protected {
                protected = true;
                for child in fs::read_dir(self.root.join(path)).map_err(message)? {
                    if !read_only.contains(&path.join(child.map_err(message)?.file_name())) {
                        protected = false;
                        break;
                    }
                }
            }
            if protected {
                read_only.insert((*path).clone());
            }
        }
        for (path, entry) in entries {
            let read_only_mount = path.ancestors().any(|ancestor| read_only.contains(ancestor));
            let flags = if read_only_mount { "--ro-bind" } else { "--bind" };
            let source = if entry.target && entry.stub && !entry.stamp.directory() {
                PathBuf::from("/dev/null")
            } else {
                self.root.join(path)
            };
            // Keep mixed parents writable, but make their names mountpoints so a
            // sandboxed rename cannot expose an unprotected replacement subtree.
            command.arg(flags).arg(source).arg(Path::new("/workspace").join(path));
        }
        self.armed = true;
        Ok(())
    }

    fn prepare_path(&mut self, relative: &Path, kind: GitMountKind) -> Result<()> {
        let mut path = PathBuf::new();
        let mut components = relative.components().peekable();
        while let Some(Component::Normal(part)) = components.next() {
            let parent = unix_files::open_root(&self.root.join(&path))?;
            let name = CString::new(part.as_bytes()).map_err(|_| "Invalid protected Git path component.")?;
            path.push(part);
            let target = components.peek().is_none();
            let current = stamp_at(&parent, &name).map_err(message)?;
            let stub = current.is_none();
            let directory = !target || kind == GitMountKind::Directory;
            let stamp = match current {
                Some(stamp) => stamp,
                None => {
                    let stub_parent = parent.try_clone().map_err(message)?;
                    let file = create_stub(&parent, &name, directory, target).map_err(message)?;
                    let stamp = stamp_file(&file).map_err(message)?;
                    self.stubs.push(Stub {
                        parent: stub_parent,
                        name: name.clone(), stamp,
                        _handle: file,
                    });
                    stamp
                }
            };
            if (!target && !stamp.directory()) || !(stamp.directory() || stamp.kind == libc::S_IFREG as u32) {
                return Err("Workspace shell blocked: a protected Git path is a link or an unsupported file type.".into());
            }
            if let Some(entry) = self.entries.get_mut(&path) {
                if entry.stamp != stamp {
                    return Err("A protected Git path changed during sandbox preparation.".into());
                }
                entry.target |= target;
            } else {
                // Keep the inode allocated until verification finishes, even if the
                // pathname is removed and recreated while Bubblewrap is running.
                let handle = if stub {
                    None
                } else {
                    let file = unix_files::open_at(&parent, &name, libc::O_RDONLY | libc::O_NONBLOCK)
                        .map_err(message)?;
                    if stamp_file(&file).map_err(message)? != stamp {
                        return Err("A protected Git path changed during sandbox preparation.".into());
                    }
                    Some(file)
                };
                self.entries.insert(path.clone(), Entry { stamp, target, stub, _handle: handle });
            }
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<()> {
        self.check_and_clean()
    }

    fn check_and_clean(&mut self) -> Result<()> {
        let changed = if std::mem::take(&mut self.armed) { self.check_paths() } else { Ok(()) };
        let mut removed = Ok(());
        for stub in self.stubs.iter().rev() {
            removed = removed.and(stub.remove().map_err(|error| format!("Could not clean up a temporary Git mountpoint: {error}")));
        }
        self.stubs.clear();
        removed.and(changed)
    }

    fn check_paths(&self) -> Result<()> {
        let mut changed = false;
        let mut cleanup = Ok(());
        let originals: BTreeSet<_> = self.entries.values().filter(|entry| !entry.stub)
            .map(|entry| (entry.stamp.device, entry.stamp.inode)).collect();
        for (relative, entry) in &self.entries {
            let Some((parent, name)) = self.open_parent(relative) else {
                changed = true;
                continue;
            };
            let current = match stamp_at(&parent, &name) {
                Ok(current) => current,
                Err(error) => { cleanup = cleanup.and(Err(message(error))); continue; }
            };
            if current == Some(entry.stamp) {
                if !entry.stub || !entry.target {
                    continue;
                }
                let path = self.live_path(relative, &parent);
                let empty = if entry.stamp.directory() {
                    fs::read_dir(path).map(|mut entries| entries.next().is_none())
                } else {
                    path.symlink_metadata().map(|metadata| metadata.len() == 0)
                };
                match empty {
                    Ok(true) => continue,
                    Ok(false) => (),
                    Err(error) => { cleanup = cleanup.and(Err(message(error))); continue; }
                }
            }
            changed = true;
            if let Some(stamp) = current {
                if (entry.target || stamp.kind == libc::S_IFLNK as u32)
                    && !originals.contains(&(stamp.device, stamp.inode))
                {
                    cleanup = cleanup.and(self.remove_replacement(relative, &parent, &name, stamp));
                }
            }
        }
        cleanup?;
        if changed {
            return Err("A protected Git path or its parent was replaced during the workspace command.".into());
        }
        Ok(())
    }

    fn open_parent(&self, relative: &Path) -> Option<(fs::File, CString)> {
        let parent = unix_files::open_root(&self.root.join(relative.parent()?)).ok()?;
        let name = CString::new(relative.file_name()?.as_bytes()).ok()?;
        Some((parent, name))
    }

    fn remove_replacement(&self, relative: &Path, parent: &fs::File, name: &CStr, stamp: Stamp) -> Result<()> {
        if stamp_at(parent, name).map_err(message)? != Some(stamp) {
            return Err("A protected Git replacement changed during cleanup.".into());
        }
        let result = if stamp.directory() {
            fs::remove_dir_all(self.live_path(relative, parent))
        } else {
            unlink(parent, name, false)
        };
        result.map_err(|error| format!("Could not remove a replacement at a protected Git path: {error}"))
    }

    fn live_path(&self, relative: &Path, _parent: &fs::File) -> PathBuf {
        #[cfg(target_os = "linux")]
        return PathBuf::from(format!("/proc/self/fd/{}", _parent.as_raw_fd())).join(relative.file_name().unwrap());
        #[cfg(not(target_os = "linux"))]
        self.root.join(relative)
    }
}

impl Drop for BubblewrapProtectedGuard {
    fn drop(&mut self) {
        if let Err(error) = self.check_and_clean() {
            eprintln!("{error}");
        }
        if let Ok(mut active) = active_workspaces().lock() {
            active.remove(&self.root);
        }
    }
}

fn stamp_file(file: &fs::File) -> io::Result<Stamp> {
    let metadata = file.metadata()?;
    Ok(Stamp { device: metadata.dev(), inode: metadata.ino(), kind: metadata.mode() & libc::S_IFMT as u32 })
}

fn create_stub(parent: &fs::File, name: &CStr, directory: bool, target: bool) -> io::Result<fs::File> {
    if directory {
        let mode = if target { 0o555 } else { 0o700 };
        if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode) } == 0 {
            let stamp = stamp_at(parent, name)?;
            let directory = unix_files::open_at(parent, name, libc::O_RDONLY | libc::O_DIRECTORY);
            if directory.is_err() && stamp.is_some() && stamp_at(parent, name)? == stamp {
                let _ = unlink(parent, name, true);
            }
            return directory;
        }
    } else {
        let flags = libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, 0o400 as libc::c_uint) };
        if fd >= 0 {
            return Ok(unsafe { fs::File::from_raw_fd(fd) });
        }
    }
    Err(io::Error::last_os_error())
}
