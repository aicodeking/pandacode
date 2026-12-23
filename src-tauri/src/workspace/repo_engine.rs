//! Read-only desktop hints. Never used for admission to a mutation. Unknown layouts,
//! config, ref ambiguity and unsafe paths defer to the usual bounded Git invocation.
use super::{GitStatus, Trust, GIT_EXECUTIONS, WORKTREE_DESTINATIONS};
use crate::checkout::{open_checkout_dir, resolve_git_checkout, CheckoutDir};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Repository {
    pub repo_root: PathBuf,
    physical: [String; 3],
    admin_dir: PathBuf,
    pub head_ref: Option<String>,
    pub branch_name: String,
    pub head_oid: String,
    pub common_dir_id: PathBuf,
}

pub(super) fn eligible(trust: Trust) -> bool {
    trust == Trust::Desktop
        && GIT_EXECUTIONS.with_borrow(Vec::is_empty)
        && WORKTREE_DESTINATIONS.with_borrow(Vec::is_empty)
        && !crate::disclaim::scoped_unattended()
        && !crate::disclaim::active()
}

// Walk from a pinned directory, refusing links even in the middle of a ref.
// The caller supplies only literals or a validated refs/heads/... path.
#[cfg(unix)]
fn open(dir: &CheckoutDir, name: &str) -> io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let mut parent: Option<File> = None;
    let mut parts = name.split('/').peekable();
    loop {
        let part = std::ffi::CString::new(parts.next().unwrap())?;
        let fd = parent
            .as_ref()
            .map_or_else(|| dir.child_cwd_fd().as_raw_fd(), AsRawFd::as_raw_fd);
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOFOLLOW;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: the parent is live, part is terminated and no creation flag is used.
        let raw = unsafe { libc::openat(fd, part.as_ptr(), flags) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: ownership of this new descriptor passes to File exactly once.
        let file = unsafe { File::from_raw_fd(raw) };
        if parts.peek().is_none() {
            return Ok(file);
        }
        parent = Some(file);
    }
}

#[cfg(not(unix))]
fn open(dir: &CheckoutDir, name: &str) -> io::Result<File> {
    let path = dir.canonical_path().join(name);
    let Some(parent) = crate::checkout::open_checkout_dir_if_present(path.parent().unwrap())
        .map_err(io::Error::other)?
    else {
        return Err(io::ErrorKind::NotFound.into());
    };
    let file =
        crate::checkout::open_no_follow(&parent.canonical_path().join(path.file_name().unwrap()))?;
    if super::is_symlink_or_reparse(&file.metadata()?) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

fn read(dir: &CheckoutDir, name: &str, limit: u64) -> io::Result<String> {
    let file = open(dir, name)?;
    let len = crate::checkout::checked_git_file_len(&file, limit)
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut value = String::with_capacity(len as usize);
    file.take(limit + 1).read_to_string(&mut value)?;
    if value.len() as u64 != len || value.contains('\0') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(value)
}

fn missing(dir: &CheckoutDir, name: &str) -> bool {
    open(dir, name).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

// Only the ordinary files backend with default worktree discovery. In particular
// never follow include paths or guess what an extension does.
fn ordinary_config(text: &str) -> bool {
    let mut core = false;
    let mut format = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') {
            let Some(section) = line.strip_suffix(']') else {
                return false;
            };
            let section = section[1..].trim().to_ascii_lowercase();
            if section.starts_with("include") || section.starts_with("extensions") {
                return false;
            }
            core = section == "core";
        } else {
            let Some((key, value)) = line.split_once('=') else {
                return false;
            };
            if line.ends_with('\\')
                || !key
                    .trim()
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return false;
            }
            if core {
                match key.trim().to_ascii_lowercase().as_str() {
                    "repositoryformatversion" if value.trim() == "0" => format = true,
                    "bare" if value.trim().eq_ignore_ascii_case("false") => (),
                    "bare" | "worktree" | "repositoryformatversion" | "warnambiguousrefs" => {
                        return false
                    }
                    _ => (),
                }
            }
        }
    }
    format
}

fn oid(value: &str) -> Option<String> {
    (value.len() == 40
        && value.bytes().all(|c| c.is_ascii_hexdigit())
        && value.bytes().any(|c| c != b'0'))
    .then(|| value.to_ascii_lowercase())
}

fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('-')
        && !name.contains("..")
        && name.split('/').all(|s| {
            !s.is_empty()
                && !s.starts_with('.')
                && !s.ends_with('.')
                && !s.ends_with(".lock")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

fn resolve_ref(common: &CheckoutDir, reference: &str, branch: &str) -> Option<String> {
    // symbolic-ref --short disambiguates e.g. a tag with the same name.
    let aliases = [
        format!("refs/tags/{branch}"),
        format!("refs/remotes/{branch}"),
        format!("refs/{branch}"),
    ];
    if !aliases.iter().all(|name| missing(common, name)) {
        return None;
    }
    let loose = match read(common, reference, 128) {
        Ok(value) => Some(oid(value.trim_end())?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let packed = match read(common, "packed-refs", 1024 * 1024) {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return loose,
        Err(_) => return None,
    };
    let remote_head = format!("refs/remotes/{branch}/HEAD");
    let mut found = None;
    for line in packed.lines().filter(|line| !line.starts_with(['#', '^'])) {
        let (hash, name) = line.split_once(' ')?;
        if aliases.iter().any(|alias| alias == name) || name == remote_head {
            return None;
        }
        if name == reference {
            if found.is_some() {
                return None;
            }
            found = Some(oid(hash)?);
        }
    }
    loose.or(found)
}

fn resolve_uncached(root: &Path) -> Option<Repository> {
    // This is also the checkout layer's gitdir:/commondir and worktrees/<id>/gitdir
    // backlink validation. No ancestor discovery: a project must be the root itself.
    let checkout = open_checkout_dir(root).ok()?;
    if checkout.canonical_path() != root {
        return None;
    }
    let git = resolve_git_checkout(&checkout)?;
    let common = git.common();
    // Leave Git's safe.directory decision to Git for a checkout or admin
    // directory owned by anyone else, or one anybody may write to, even
    // with a same-user HEAD file.
    #[cfg(unix)]
    for dir in [&checkout, &git.dir, common] {
        use std::os::unix::fs::MetadataExt;
        let pin = File::from(dir.child_cwd_fd().try_clone_to_owned().ok()?);
        let meta = pin.metadata().ok()?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o002 != 0 {
            return None;
        }
    }
    if !missing(common, "reftable")
        || !missing(&git.dir, "config.worktree")
        || !ordinary_config(&read(common, "config", 65536).ok()?)
    {
        return None;
    }
    for name in ["objects", "refs"] {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = open(common, name).ok()?.metadata().ok()?;
            if !meta.is_dir() || meta.mode() & 0o002 != 0 {
                return None;
            }
        }
        #[cfg(not(unix))]
        open_checkout_dir(&common.canonical_path().join(name)).ok()?;
    }
    let head = read(&git.dir, "HEAD", 4096).ok()?;
    let head = head.trim_end();
    let (head_ref, branch_name, head_oid) = if let Some(reference) = head.strip_prefix("ref: ") {
        let branch = reference.strip_prefix("refs/heads/")?;
        if !valid_branch(branch) {
            return None;
        }
        (
            Some(reference.to_owned()),
            branch.to_owned(),
            resolve_ref(common, reference, branch)?,
        )
    } else {
        (None, String::new(), oid(head)?)
    };
    Some(Repository {
        repo_root: checkout.canonical_path().to_owned(),
        physical: [
            checkout.physical_key(),
            git.dir.physical_key(),
            common.physical_key(),
        ],
        admin_dir: git.dir.canonical_path().to_owned(),
        head_ref,
        branch_name,
        head_oid,
        common_dir_id: common.canonical_path().to_owned(),
    })
}

// Darwin can validate a whole path without following *any* symlink in one
// syscall. Retain the last read per worker, not the directory handles. Every
// dependency (including absent ones) is checked on every hit. Other platforms
// use the descriptor walk above.
#[cfg(target_os = "macos")]
mod warm {
    use super::*;
    use std::{
        cell::RefCell,
        ffi::{CStr, CString},
        os::unix::ffi::OsStrExt,
    };

    #[derive(PartialEq, Eq)]
    struct Stamp {
        dev: i32,
        ino: u64,
        uid: libc::uid_t,
        links: libc::nlink_t,
        changed: (i64, i64),
        modified: (i64, i64),
        size: i64,
    }

    fn stamp(path: &CStr) -> io::Result<Option<Stamp>> {
        // Darwin sys/fcntl.h; older kernels rejecting the flag get no cache.
        const AT_SYMLINK_NOFOLLOW_ANY: i32 = 0x0800;
        let mut buf = std::mem::MaybeUninit::uninit();
        // SAFETY: path is terminated, and the output is read only on success.
        if unsafe {
            libc::fstatat(
                libc::AT_FDCWD,
                path.as_ptr(),
                buf.as_mut_ptr(),
                AT_SYMLINK_NOFOLLOW_ANY,
            )
        } != 0
        {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::NotFound {
                Ok(None)
            } else {
                Err(e)
            };
        }
        let stat = unsafe { buf.assume_init() };
        Ok(Some(Stamp {
            dev: stat.st_dev,
            ino: stat.st_ino,
            uid: stat.st_uid,
            links: stat.st_nlink,
            size: stat.st_size,
            changed: (stat.st_ctime, stat.st_ctime_nsec),
            modified: (stat.st_mtime, stat.st_mtime_nsec),
        }))
    }

    struct Entry {
        repo: Repository,
        stamps: Vec<(CString, Option<Stamp>)>,
    }

    impl Entry {
        fn new(repo: Repository) -> Option<Self> {
            let mut paths = vec![
                repo.repo_root.clone(),
                repo.repo_root.join(".git"),
                repo.admin_dir.clone(),
                repo.common_dir_id.clone(),
                repo.admin_dir.join("HEAD"),
                repo.common_dir_id.join("config"),
                repo.common_dir_id.join("packed-refs"),
            ];
            // Directory change times cover creation/removal of config.worktree,
            // commondir, reftable, refs and objects. Pointer contents may change in place.
            if repo.admin_dir != repo.common_dir_id {
                paths.extend([
                    repo.admin_dir.join("commondir"),
                    repo.admin_dir.join("gitdir"),
                ]);
            }
            if let Some(reference) = repo.head_ref.as_ref() {
                let branch = &repo.branch_name;
                paths.extend([
                    repo.common_dir_id.join(reference),
                    repo.common_dir_id.join("refs/tags").join(branch),
                    repo.common_dir_id.join("refs/remotes").join(branch),
                    repo.common_dir_id.join("refs").join(branch),
                ]);
            }
            paths.sort_unstable();
            paths.dedup();
            let mut stamps = Vec::new();
            for path in paths {
                let name = CString::new(path.as_os_str().as_bytes()).ok()?;
                let value = stamp(&name).ok()?;
                stamps.push((name, value));
            }
            Some(Self { repo, stamps })
        }

        fn valid(&self) -> bool {
            self.stamps
                .iter()
                .all(|(name, saved)| stamp(name).is_ok_and(|value| value == *saved))
        }
    }

    thread_local! { static LAST: RefCell<Option<Entry>> = const { RefCell::new(None) }; }

    pub(super) fn resolve(root: &Path) -> Option<Repository> {
        if let Some(hit) = LAST.with_borrow(|last| {
            last.as_ref()
                .filter(|e| e.repo.repo_root == root && e.valid())
                .map(|e| e.repo.clone())
        }) {
            return Some(hit);
        }
        let repo = resolve_uncached(root)?;
        if let Some(entry) = Entry::new(repo.clone()) {
            // Bracket a fresh read so a concurrent checkout cannot associate
            // an old answer with the stamp of a replacement.
            if resolve_uncached(root).as_ref() == Some(&repo) && entry.valid() {
                LAST.with_borrow_mut(|last| *last = Some(entry));
            }
        }
        Some(repo)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn resolve(root: &Path) -> Option<Repository> {
    warm::resolve(root)
}
#[cfg(not(target_os = "macos"))]
pub(super) fn resolve(root: &Path) -> Option<Repository> {
    resolve_uncached(root)
}

// Only overlap is cached. A completed status/diff is immediately stale (editors and
// external Git processes don't participate in invalidation). OnceLock also lets a
// waiter take over on unwind. Never hold the LRU lock during I/O or while waiting.
type Flight<V> = Arc<OnceLock<V>>;
struct SingleflightCache<K, V> {
    capacity: usize,
    state: Mutex<Flights<K, V>>,
}
struct Flights<K, V> {
    generation: u64,
    lru: VecDeque<(K, Flight<V>)>,
}

impl<K: Eq, V: Clone> SingleflightCache<K, V> {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            state: Mutex::new(Flights {
                generation: 0,
                lru: VecDeque::new(),
            }),
        }
    }

    fn invalidate(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.generation = state.generation.wrapping_add(1);
        state.lru.clear();
    }

    fn run(&self, key: K, load: impl FnOnce() -> V) -> V {
        let (generation, flight) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let lru = &mut state.lru;
            let flight = lru
                .iter()
                .position(|(k, _)| k == &key)
                .and_then(|i| lru.remove(i))
                .filter(|(_, f)| f.get().is_none())
                .map(|(_, f)| f)
                .unwrap_or_default();
            lru.push_back((key, flight.clone()));
            if lru.len() > self.capacity {
                lru.pop_front();
            }
            (state.generation, flight)
        };
        flight.get_or_init(load);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.generation == generation {
                state.lru.retain(|(_, f)| !Arc::ptr_eq(f, &flight));
            }
        }
        Arc::unwrap_or_clone(flight).into_inner().unwrap()
    }
}

type Status = Result<GitStatus, String>;
type Diff = Result<(String, usize), String>;
type DiffKey = (Arc<Repository>, Option<String>, bool);
static STATUS: LazyLock<SingleflightCache<Arc<Repository>, Status>> =
    LazyLock::new(|| SingleflightCache::new(32));
static DIFF: LazyLock<SingleflightCache<DiffKey, Diff>> =
    LazyLock::new(|| SingleflightCache::new(32));

pub(super) fn invalidate() {
    STATUS.invalidate();
    DIFF.invalidate();
}

pub(super) fn status(repo: Option<Arc<Repository>>, load: impl FnOnce() -> Status) -> Status {
    match repo {
        Some(key) => STATUS.run(key, load),
        None => load(),
    }
}

pub(super) fn diff(
    repo: Option<Arc<Repository>>,
    path: Option<String>,
    staged: bool,
    load: impl FnOnce() -> Diff,
) -> Diff {
    match repo {
        Some(key) => DIFF.run((key, path, staged), load),
        None => load(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn hardlinked_worktree_pointers_defer_to_git_even_after_a_cache_hit() {
        use std::fs;
        let base = std::env::temp_dir().join(format!("repo-{}", uuid::Uuid::new_v4()));
        let root = base.join("linked");
        let common = base.join("common");
        let admin = common.join("worktrees/linked");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&admin).unwrap();
        fs::create_dir_all(common.join("objects")).unwrap();
        fs::create_dir_all(common.join("refs/heads")).unwrap();
        fs::write(common.join("config"), "[core]\nrepositoryformatversion = 0\n").unwrap();
        fs::write(common.join("refs/heads/topic"), "1".repeat(40) + "\n").unwrap();
        fs::write(admin.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::write(admin.join("gitdir"), "../../../linked/.git\n").unwrap();
        fs::write(root.join(".git"), "gitdir: ../common/worktrees/linked\n").unwrap();
        let root = fs::canonicalize(root).unwrap();
        for path in [root.join(".git"), admin.join("commondir"), admin.join("gitdir")] {
            assert_eq!(resolve(&root).unwrap().branch_name, "topic");
            let alias = base.join("alias");
            fs::hard_link(&path, &alias).unwrap();
            assert!(resolve(&root).is_none(), "{path:?}");
            assert_eq!(super::super::current_branch(&root, Trust::Desktop).unwrap(), "topic");
            fs::remove_file(alias).unwrap();
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn coalesces_only_overlapping_reads_and_invalidates_in_flight() {
        let cache = SingleflightCache::new(2);
        std::thread::scope(|s| {
            let (started, wait) = mpsc::channel();
            let (finish, resume) = mpsc::channel();
            let leader = s.spawn(|| {
                cache.run("a", move || {
                    started.send(()).unwrap();
                    resume.recv().unwrap();
                    1
                })
            });
            wait.recv().unwrap();
            let follower = s.spawn(|| cache.run("a", || panic!("duplicate")));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while Arc::strong_count(&cache.state.lock().unwrap().lru[0].1) < 3 {
                assert!(
                    std::time::Instant::now() < deadline,
                    "follower did not join"
                );
                std::thread::yield_now();
            }
            cache.invalidate();
            assert_eq!(cache.run("a", || 2), 2);
            finish.send(()).unwrap();
            assert_eq!(leader.join().unwrap(), 1);
            assert_eq!(follower.join().unwrap(), 1);
            assert_eq!(cache.run("a", || 3), 3);
        });
    }

    #[test]
    fn lru_is_bounded_and_handles_nested_distinct_keys() {
        let cache = SingleflightCache::new(2);
        cache.run(1, || {
            cache.run(2, || {
                cache.run(3, || {
                    let state = cache.state.lock().unwrap();
                    assert_eq!(
                        state.lru.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
                        [2, 3]
                    );
                })
            })
        });
    }
}
