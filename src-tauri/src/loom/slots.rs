//! A pool owns a fresh private directory. Only materialize while the executor
//! and all its descendants are stopped. Drop without clean release quarantines
//! the slot, including after a failed sync or an interrupted execution.
use crate::workspace::is_symlink_or_reparse;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionKey {
    pub environment: String,
    pub toolchain: String,
}

struct Slot {
    path: PathBuf,
    agent: String,
    key: Option<ExecutionKey>,
    dirty: bool,
}

pub struct SlotPool {
    // Least recently released first. Leased slots leave the list entirely.
    idle: Mutex<Vec<Slot>>,
}

pub struct Lease<'a> {
    pool: &'a SlotPool,
    slot: Option<Slot>,
    pub needs_baseline: bool,
}

pub enum Change<'a> {
    Write(&'a str, &'a [u8]),
    Delete(&'a str),
    /// Final contents come from the target world, never a stale slot file.
    Rename {
        from: &'a str,
        to: &'a str,
        bytes: &'a [u8],
    },
}

impl SlotPool {
    pub fn new(root: &Path, capacity: usize) -> io::Result<Self> {
        fs::create_dir(root)?;
        let root = root.canonicalize()?;
        let mut idle = Vec::new();
        for i in 0..capacity {
            let path = root.join(format!("slot-{i}"));
            fs::create_dir(&path)?;
            idle.push(Slot {
                path,
                agent: String::new(),
                key: None,
                dirty: false,
            });
        }
        Ok(Self {
            idle: Mutex::new(idle),
        })
    }

    pub fn lease(&self, agent: &str, key: ExecutionKey) -> io::Result<Option<Lease<'_>>> {
        let mut idle = self.idle.lock().unwrap();
        if idle.is_empty() {
            return Ok(None);
        }
        let index = idle
            .iter()
            .position(|s| !s.dirty && s.agent == agent && s.key.as_ref() == Some(&key))
            .unwrap_or(0);
        let mut slot = idle.remove(index);
        drop(idle);
        let needs_baseline = slot.dirty || slot.agent != agent || slot.key.as_ref() != Some(&key);
        if needs_baseline && slot.key.is_some() {
            // A failed cleanup must never return a partially cleaned slot.
            let result = reset(&slot.path);
            if let Err(error) = result {
                slot.dirty = true;
                self.idle.lock().unwrap().push(slot);
                return Err(error);
            }
        }
        slot.agent = agent.into();
        slot.key = Some(key);
        slot.dirty = false;
        Ok(Some(Lease {
            pool: self,
            slot: Some(slot),
            needs_baseline,
        }))
    }
}

fn reset(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !is_symlink_or_reparse(&m) => fs::remove_dir_all(path)?,
        Ok(_) => fs::remove_file(path)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    fs::create_dir(path)
}

fn checked_path(root: &Path, name: &str, create: bool) -> io::Result<PathBuf> {
    let mut path = root.to_owned();
    let mut components = name.split('/').peekable();
    for part in name.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.eq_ignore_ascii_case(".git")
            || part.contains(['\\', ':', '\0'])
            || part.ends_with(['.', ' '])
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
    }
    while let Some(part) = components.next() {
        let meta = fs::symlink_metadata(&path)?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        path.push(part);
        if create && components.peek().is_some() {
            match fs::create_dir(&path) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => (),
            }
        }
    }
    Ok(path)
}

fn delete(root: &Path, name: &str) -> io::Result<()> {
    let path = match checked_path(root, name, false).and_then(|p| fs::remove_file(&p).map(|_| p)) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    // Empty directories also affect resolution and file/directory renames.
    for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
        if fs::remove_dir(parent).is_err() {
            break;
        }
    }
    Ok(())
}

impl Lease<'_> {
    pub fn path(&self) -> &Path {
        &self.slot.as_ref().unwrap().path
    }

    pub fn materialize(&mut self, changes: &[Change<'_>]) -> io::Result<()> {
        let slot = self.slot.as_mut().unwrap();
        if slot.dirty {
            return Err(io::Error::other("contaminated slot"));
        }
        slot.dirty = true;
        let root = &slot.path;
        // Two passes support swaps and renames crossing file/directory boundaries.
        for change in changes {
            if let Change::Delete(path) | Change::Rename { from: path, .. } = change {
                delete(root, path)?;
            }
        }
        for change in changes {
            let (name, bytes) = match change {
                Change::Write(name, bytes)
                | Change::Rename {
                    to: name, bytes, ..
                } => (*name, *bytes),
                Change::Delete(_) => continue,
            };
            let path = checked_path(root, name, true)?;
            // Unlink before creating to avoid truncating external hard links.
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => (),
            }
            // New inode and kernel-assigned current mtime, even on rename.
            fs::File::create_new(path)?.write_all(bytes)?;
        }
        slot.dirty = false;
        self.needs_baseline = false;
        Ok(())
    }

    /// Only after the executor has stopped and its output footprint is verified.
    pub fn release_clean(mut self) {
        if !self.needs_baseline {
            self.pool
                .idle
                .lock()
                .unwrap()
                .push(self.slot.take().unwrap());
        }
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(mut slot) = self.slot.take() {
            slot.dirty = true;
            self.pool.idle.lock().unwrap().push(slot);
        }
    }
}
