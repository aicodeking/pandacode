//! Durable per-run cursors and PCDN v1 attach. The daemon owns the journal;
//! callers supply an already authorized local stream. No listener, socket path,
//! command text, output, approval payload or credentials are stored here.
//!
//! The single writer acknowledges only synced frames. A bounded deque retains
//! recent transitions plus the exact snapshot preceding them. Disk is append-only
//! between atomic rotations, with at most twice the retention plus one snapshot.
//! Across rotation, older readers must refresh their backing stores at the
//! returned snapshot watermark before applying the contiguous suffix.
use super::files;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const CAPACITY: usize = 1024;
const PCDN1: &[u8; 5] = b"PCDN\x01";
const SIZE: usize = 68;
const REQUEST: u8 = 1;
const SNAPSHOT: u8 = 2;
const TRANSCRIPT: u8 = 3;
const TERMINAL: u8 = 4;
const APPROVAL: u8 = 5;
const END: u8 = 6;
const TOOL: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunId {
    pub session: [u8; 16],
    pub generation: u64,
}

/// Store revisions, never their contents. The approval revision addresses the
/// full set of pending approvals, including the empty set after resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Snapshot {
    pub tools: u16,
    pub sequence: u64,
    pub transcript: u64,
    pub terminal: u64,
    pub approvals: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transition {
    Transcript(u64),
    Tool(u16),
    Terminal(u64),
    Approvals(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    kind: u8,
    state: Snapshot,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid PCDN v1 frame, run or sequence",
    )
}

fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0x82f63b78 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

impl Snapshot {
    fn next(mut self, event: Transition) -> io::Result<Frame> {
        self.sequence = self.sequence.checked_add(1).ok_or_else(invalid)?;
        let kind = match event {
            Transition::Transcript(value) => {
                self.transcript = value;
                TRANSCRIPT
            }
            Transition::Tool(value) if value > self.tools => {
                self.tools = value;
                TOOL
            }
            Transition::Tool(_) => return Err(invalid()),
            Transition::Terminal(value) => {
                self.terminal = value;
                TERMINAL
            }
            Transition::Approvals(value) => {
                self.approvals = value;
                APPROVAL
            }
        };
        Ok(Frame { kind, state: self })
    }
}

impl Frame {
    // Fixed width, little endian: magic/version, kind, tool count,
    // session UUID, generation, sequence, three store revisions, CRC32C.
    fn encode(self, id: RunId) -> [u8; SIZE] {
        let mut bytes = [0; SIZE];
        bytes[..5].copy_from_slice(PCDN1);
        bytes[5] = self.kind;
        // The previously reserved word is zero on legacy journals. Live
        // writers admit at most 128 transitions, including tool snapshots.
        bytes[6..8].copy_from_slice(&self.state.tools.to_le_bytes());
        bytes[8..24].copy_from_slice(&id.session);
        let s = self.state;
        for (slot, value) in bytes[24..64].as_chunks_mut::<8>().0.iter_mut().zip([
            id.generation,
            s.sequence,
            s.transcript,
            s.terminal,
            s.approvals,
        ]) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        let crc = crc32c(&bytes[..64]);
        bytes[64..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8; SIZE], id: RunId) -> io::Result<Self> {
        let word = |i| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        if &bytes[..5] != PCDN1
            || bytes[8..24] != id.session
            || word(24) != id.generation
            || bytes[64..] != crc32c(&bytes[..64]).to_le_bytes()
        {
            return Err(invalid());
        }
        Ok(Self {
            kind: bytes[5],
            state: Snapshot {
                tools: u16::from_le_bytes([bytes[6], bytes[7]]),
                sequence: word(32),
                transcript: word(40),
                terminal: word(48),
                approvals: word(56),
            },
        })
    }

    fn after(self, prior: Snapshot) -> io::Result<Transition> {
        let transition = match self.kind {
            TRANSCRIPT => Transition::Transcript(self.state.transcript),
            TOOL => Transition::Tool(self.state.tools),
            TERMINAL => Transition::Terminal(self.state.terminal),
            APPROVAL => Transition::Approvals(self.state.approvals),
            _ => return Err(invalid()),
        };
        if prior.next(transition)? != self {
            return Err(invalid());
        }
        Ok(transition)
    }
}

// A concurrent fork can keep an inherited descriptor alive until exec.
// Explicit unlock makes a retired writer immediately reopenable even then.
// Recovery holds it only while reading and verifying one orphan journal; it is
// released at the end of that iteration, before `cleanup_recovered` runs.
struct JournalLock(File);

impl Drop for JournalLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

// A run's own sidecar cannot protect the interval between mkdir and its
// first lock. Coordinate just that interval across desktop and serve. Keep
// this lock file in place so both processes always lock the same inode.
fn creation_lock(dir: &Path, wait: Duration) -> io::Result<JournalLock> {
    files::lock_exclusive(&dir.join("loom-journal-start"), wait).map(JournalLock)
}

pub(crate) fn create_run_dir(root: &Path) -> io::Result<impl Drop> {
    let guard = creation_lock(root.parent().ok_or_else(invalid)?, Duration::from_secs(2))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(root)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(root)?;
    Ok(guard)
}

pub(crate) struct RunJournal {
    id: RunId,
    path: PathBuf,
    file: Option<File>,
    _lock: Arc<JournalLock>,
    disk_events: usize,
    base: Snapshot,
    events: VecDeque<Frame>,
}

fn open_file(path: &Path, new: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    // Windows append-only handles lack the write-data right needed to
    // truncate torn tails. The exclusive writer reads to the last complete
    // frame before appending, leaving its cursor at the recovered EOF.
    options
        .read(true)
        .write(true)
        .append(!cfg!(windows))
        .create_new(new);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || crate::workspace::is_symlink_or_reparse(&meta) {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0
        {
            return Err(invalid());
        }
    }
    #[cfg(windows)]
    if crate::checkout::windows_file_info(&file)
        .map_err(io::Error::other)?
        .links
        != 1
        || !crate::checkout::owned_by_current_windows_user(&file)
    {
        return Err(invalid());
    }
    Ok(file)
}

/// Windows refuses to replace a file that has an open handle; callers close
/// both first. `MOVEFILE_WRITE_THROUGH` returns only once the move is on disk.
#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    };
    let wide = |p: &Path| p.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both nul-terminated buffers live until MoveFileExW returns.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(io::Error::other)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    let dir = path.parent().ok_or_else(invalid)?;
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Some Windows filesystems do not support flushing directory handles.
        let _ = OpenOptions::new()
            .read(true)
            .custom_flags(0x0200_0000)
            .open(dir)
            .and_then(|file| file.sync_all());
    }
    Ok(())
}

impl RunJournal {
    /// A private, application-owned directory and a separate path per run.
    pub(crate) fn open(path: &Path, id: RunId) -> io::Result<Self> {
        let lock = files::lock_exclusive(path, Duration::ZERO)?;
        Self::open_locked(path, id, Arc::new(JournalLock(lock)))
    }

    fn open_locked(path: &Path, id: RunId, lock: Arc<JournalLock>) -> io::Result<Self> {
        let mut file = match open_file(path, false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => open_file(path, true)?,
            Err(error) => return Err(error),
        };
        let length = file.metadata()?.len();
        if length > ((2 * CAPACITY + 1) * SIZE) as u64 {
            return Err(invalid());
        }
        let mut journal = Self {
            id,
            path: path.to_owned(),
            _lock: lock,
            file: None,
            disk_events: 0,
            base: Snapshot::default(),
            events: VecDeque::new(),
        };
        let mut bytes = [0; SIZE];
        let count = length as usize / SIZE;
        for index in 0..count {
            file.read_exact(&mut bytes)?;
            // Never truncate a complete but corrupt, foreign or out-of-order
            // record: it could already have been acknowledged.
            let frame = Frame::decode(&bytes, id)?;
            if index == 0 {
                if frame.kind != SNAPSHOT {
                    return Err(invalid());
                }
                journal.base = frame.state;
            } else {
                frame.after(journal.current())?;
                journal.push(frame);
            }
        }
        if length as usize != count * SIZE {
            file.set_len((count * SIZE) as u64)?;
            file.sync_data()?;
        }
        if count == 0 {
            file.write_all(
                &Frame {
                    kind: SNAPSHOT,
                    state: journal.base,
                }
                .encode(id),
            )?;
            file.sync_all()?;
            sync_dir(path)?;
        }
        journal.file = Some(file);
        Ok(journal)
    }

    fn current(&self) -> Snapshot {
        self.events.back().map_or(self.base, |frame| frame.state)
    }

    fn push(&mut self, frame: Frame) {
        if self.events.len() == CAPACITY {
            self.base = self.events.pop_front().unwrap().state;
        }
        self.events.push_back(frame);
        self.disk_events += 1;
    }

    fn rotate(&mut self) -> io::Result<()> {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".next");
        let next = PathBuf::from(name);
        // The sidecar lock excludes another writer. A stale temporary is
        // uncommitted and the old log remains authoritative until rename.
        if let Err(e) = fs::remove_file(&next) {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e);
            }
        }
        let mut file = open_file(&next, true)?;
        file.write_all(
            &Frame {
                kind: SNAPSHOT,
                state: self.base,
            }
            .encode(self.id),
        )?;
        for frame in &self.events {
            file.write_all(&frame.encode(self.id))?;
        }
        file.sync_all()?;
        // Close the live handle first: on any error below the writer stays
        // poisoned, never appending to the replaced (unlinked) old file.
        self.file = None;
        #[cfg(not(windows))]
        fs::rename(&next, &self.path)?;
        #[cfg(windows)]
        let file = {
            use std::io::Seek;
            drop(file);
            replace(&next, &self.path)?;
            // Not append mode on Windows: continue at the end of the new log.
            let mut file = open_file(&self.path, false)?;
            file.seek(io::SeekFrom::End(0))?;
            file
        };
        sync_dir(&self.path)?;
        self.file = Some(file);
        self.disk_events = self.events.len();
        Ok(())
    }

    pub(crate) fn append(&mut self, transition: Transition) -> io::Result<u64> {
        self.append_batch(&[transition])
    }

    /// Every transition keeps its own frame. Publish the batch only after
    /// all frames have reached disk, including when a rotation is necessary.
    pub(crate) fn append_batch(&mut self, transitions: &[Transition]) -> io::Result<u64> {
        if transitions.is_empty() || transitions.len() > CAPACITY || self.file.is_none() {
            return Err(invalid());
        }
        let mut state = self.current();
        let mut frames = Vec::with_capacity(transitions.len());
        let mut bytes = Vec::with_capacity(transitions.len() * SIZE);
        for &transition in transitions {
            let frame = state.next(transition)?;
            bytes.extend_from_slice(&frame.encode(self.id));
            frames.push(frame);
            state = frame.state;
        }
        if self.disk_events + frames.len() > 2 * CAPACITY {
            self.rotate()?;
        }
        // Leave the handle poisoned on write/sync failure. Reopen and validate
        // the tail before another sequence can be assigned.
        let mut file = self.file.take().ok_or_else(invalid)?;
        file.write_all(&bytes)?;
        file.sync_data()?;
        self.file = Some(file);
        for frame in frames {
            self.push(frame);
        }
        Ok(state.sequence)
    }

    fn response(&self, request: &[u8; SIZE]) -> io::Result<Vec<u8>> {
        let frame = Frame::decode(request, self.id)?;
        let ack = frame.state.sequence;
        if frame.kind != REQUEST
            || frame.state
                != (Snapshot {
                    sequence: ack,
                    ..Snapshot::default()
                })
            || ack > self.current().sequence
        {
            return Err(invalid());
        }
        let skip = ack.saturating_sub(self.base.sequence) as usize;
        let state = if skip == 0 {
            self.base
        } else {
            self.events[skip - 1].state
        };
        let mut out = Vec::with_capacity((self.events.len() - skip + 2) * SIZE);
        out.extend_from_slice(
            &Frame {
                kind: SNAPSHOT,
                state,
            }
            .encode(self.id),
        );
        for event in self.events.iter().skip(skip) {
            out.extend_from_slice(&event.encode(self.id));
        }
        out.extend_from_slice(
            &Frame {
                kind: END,
                state: self.current(),
            }
            .encode(self.id),
        );
        Ok(out)
    }
}

/// One request per batch. Never hold the writer's lock across transport I/O.
/// UnixStream and in-memory DuplexStream both use this exact wire path.
pub(crate) async fn serve_attach<S: AsyncRead + AsyncWrite + Unpin>(
    journal: &Mutex<RunJournal>,
    stream: &mut S,
) -> io::Result<()> {
    let mut bytes = [0; SIZE];
    stream.read_exact(&mut bytes).await?;
    let response = journal.lock().map_err(|_| invalid())?.response(&bytes)?;
    stream.write_all(&response).await?;
    stream.flush().await
}

#[derive(Debug)]
pub(crate) struct Attachment {
    pub watermark: Snapshot,
    pub deltas: Vec<(u64, Transition)>,
    pub through: Snapshot,
}

/// The client advances its durable ACK only after applying a complete attachment.
/// A dropped stream never publishes a partial batch.
pub(crate) async fn attach<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    id: RunId,
    ack: u64,
) -> io::Result<Attachment> {
    let request = Frame {
        kind: REQUEST,
        state: Snapshot {
            sequence: ack,
            ..Snapshot::default()
        },
    };
    stream.write_all(&request.encode(id)).await?;
    stream.flush().await?;
    let mut bytes = [0; SIZE];
    stream.read_exact(&mut bytes).await?;
    let first = Frame::decode(&bytes, id)?;
    if first.kind != SNAPSHOT || first.state.sequence < ack {
        return Err(invalid());
    }
    let mut through = first.state;
    let mut deltas = Vec::new();
    loop {
        stream.read_exact(&mut bytes).await?;
        let frame = Frame::decode(&bytes, id)?;
        if frame.kind == END && frame.state == through {
            return Ok(Attachment {
                watermark: first.state,
                deltas,
                through,
            });
        }
        if deltas.len() == CAPACITY {
            return Err(invalid());
        }
        deltas.push((frame.state.sequence, frame.after(through)?));
        through = frame.state;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recovered {
    pub id: RunId,
    pub snapshot: Snapshot,
    pub modified: std::time::SystemTime,
    /// The `loom-run-*` directory, left intact by `recover_orphans` until
    /// `cleanup_recovered` removes it after `remember_journals` succeeds.
    pub path: PathBuf,
}

/// The session lives in the first frame. The independently named directory
/// supplies the generation. Reopen under the same lock and validate every
/// record (including the first one's CRC) before publishing a watermark.
async fn orphan_snapshot(
    path: &Path,
    run: uuid::Uuid,
    lock: &Arc<JournalLock>,
) -> io::Result<Recovered> {
    // Recovery may truncate a torn suffix and change the file's mtime.
    let mut file = open_file(path, false)?;
    let modified = file.metadata()?.modified()?;
    let mut header = [0; SIZE];
    file.read_exact(&mut header)?;
    drop(file);
    let id = RunId {
        session: header[8..24].try_into().unwrap(),
        generation: run.as_u128() as u64,
    };
    let journal = Mutex::new(RunJournal::open_locked(path, id, Arc::clone(lock))?);
    let snapshot = verified_snapshot(&journal, id, 0).await?;
    Ok(Recovered { id, snapshot, modified, path: path.parent().ok_or_else(invalid)?.to_owned() })
}

/// Verify the complete suffix before moving the reader's acknowledged cursor.
pub(crate) async fn verified_snapshot(
    journal: &Mutex<RunJournal>,
    id: RunId,
    ack: u64,
) -> io::Result<Snapshot> {
    let (mut server, mut client) = tokio::io::duplex(4096);
    let (_, batch) = tokio::try_join!(
        serve_attach(journal, &mut server),
        attach(&mut client, id, ack)
    )?;
    if batch
        .watermark
        .sequence
        .checked_add(batch.deltas.len() as u64)
        != Some(batch.through.sequence)
    {
        return Err(invalid());
    }
    Ok(batch.through)
}

/// At most 256 candidates per launch. Never recurse, follow directory links,
/// or delete another desktop/serve process's live log. A crash can also leave
/// an empty directory, a partial first frame or an uncommitted rotation.
pub(crate) async fn recover_orphans(dir: &Path) -> Vec<Recovered> {
    let mut recovered = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return recovered;
    };
    let candidates = entries.take(4096).flatten().filter_map(|entry| {
        let name = entry.file_name();
        let suffix = name.to_str()?.strip_prefix("loom-run-")?;
        let run = uuid::Uuid::parse_str(suffix).ok()?;
        (suffix == run.to_string()).then_some((entry.path(), run))
    });
    for (root, run) in candidates.take(256) {
        let Ok(meta) = fs::symlink_metadata(&root) else {
            continue;
        };
        if !meta.is_dir() || crate::workspace::is_symlink_or_reparse(&meta) {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
                continue;
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
            let owned = OpenOptions::new()
                .read(true)
                .custom_flags(0x0220_0000)
                .open(&root)
                .is_ok_and(|handle| crate::checkout::owned_by_current_windows_user(&handle));
            if !owned {
                continue;
            }
        }
        let path = root.join("events");
        let sidecar = root.join("events.lock");
        // The writer creates events only after locking the sidecar. For an
        // incomplete directory, exclude a writer still setting up that lock.
        let starting = if fs::symlink_metadata(&path).is_ok() {
            None
        } else {
            let Ok(guard) = creation_lock(dir, Duration::ZERO) else {
                continue;
            };
            Some(guard)
        };
        // Validate existing sidecars before opening them. In particular don't
        // chmod a hard link during recovery or wait on an active writer.
        let lock = match open_file(&sidecar, false) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let Ok(file) = open_file(&sidecar, true) else {
                    continue;
                };
                file
            }
            Err(_) => continue,
        };
        if lock.try_lock().is_err() {
            continue;
        }
        drop(starting);
        let lock = Arc::new(JournalLock(lock));
        match orphan_snapshot(&path, run, &lock).await {
            // A verified journal stays on disk until `cleanup_recovered`, after
            // its watermark has been remembered, so a failed remember never
            // loses the only copy of the cursor.
            Ok(snapshot) => recovered.push(snapshot),
            // These journals contain only revision counters. Discard invalid
            // or incomplete files, but leave transient I/O failures for retry.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidData
                        | io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::NotFound
                ) => {
                let _ = fs::remove_file(root.join("events.next"));
                let _ = fs::remove_file(path);
                let _ = fs::remove_file(sidecar);
                drop(lock);
                let _ = fs::remove_dir(root);
            }
            Err(_) => continue,
        }
    }
    recovered
}

/// Deletes the `loom-run-*` directories recovered by [`recover_orphans`], which
/// deliberately left them intact. Call only after `remember_journals` has
/// persisted their watermarks, so a failed remember keeps the journal on disk.
pub(crate) fn cleanup_recovered(recovered: &[Recovered]) {
    for entry in recovered {
        let root = &entry.path;
        let _ = fs::remove_file(root.join("events.next"));
        let _ = fs::remove_file(root.join("events"));
        let _ = fs::remove_file(root.join("events.lock"));
        let _ = fs::remove_dir(root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: RunId = RunId {
        session: [23; 16],
        generation: 9,
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("journal-{}", uuid::Uuid::new_v4()));
            files::create_dirs(&dir).unwrap();
            Self(dir.join("run"))
        }
        fn open(&self) -> RunJournal {
            RunJournal::open(&self.0, ID).unwrap()
        }
    }

    // Elevated runners stamp new files with TokenOwner (BUILTIN\Administrators),
    // not TokenUser; both must count as ours or every reopen is refused.
    #[cfg(windows)]
    #[test]
    fn windows_files_created_by_this_process_are_owned() {
        let fixture = Fixture::new();
        drop(fixture.open());
        // Reopening runs lock_exclusive and open_file's ownership checks on existing files.
        drop(fixture.open());
        let lock = files::lock_exclusive(&fixture.0, Duration::ZERO).unwrap();
        assert!(crate::checkout::owned_by_current_windows_user(&lock));
        let events = File::open(&fixture.0).unwrap();
        assert!(crate::checkout::owned_by_current_windows_user(&events));
        let other = std::env::temp_dir().join(format!("owned-{}", uuid::Uuid::new_v4()));
        let created = File::create(&other).unwrap();
        assert!(crate::checkout::owned_by_current_windows_user(&created));
        drop(created);
        let _ = fs::remove_file(other);
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recovery_leaves_non_private_orphan_directories_untouched() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let dir = fixture.0.parent().unwrap();
        let run = uuid::Uuid::new_v4();
        let root = dir.join(format!("loom-run-{run}"));
        let starting = create_run_dir(&root).unwrap();
        let id = RunId { generation: run.as_u128() as u64, ..ID };
        let path = root.join("events");
        let mut log = RunJournal::open(&path, id).unwrap();
        drop(starting);
        log.append(Transition::Transcript(1)).unwrap();
        drop(log);
        for mode in [0o755, 0o740, 0o704, 0o701, 0o720] {
            fs::set_permissions(&root, fs::Permissions::from_mode(mode)).unwrap();
            assert!(recover_orphans(dir).await.is_empty());
            assert!(path.exists());
        }
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let recovered = recover_orphans(dir).await;
        assert_eq!(recovered[0].id, id);
        assert!(root.exists());
        cleanup_recovered(&recovered);
        assert!(!root.exists());
    }

    #[tokio::test]
    async fn corrupt_orphan_journal_is_discarded_but_a_locked_live_one_is_kept() {
        let fixture = Fixture::new();
        let dir = fixture.0.parent().unwrap();
        // One complete record that fails its CRC: never a torn tail to truncate.
        let corrupt = |path: &Path| {
            OpenOptions::new().append(true).open(path).unwrap().write_all(&[0xAA; SIZE]).unwrap();
        };
        let journal = |run: uuid::Uuid| {
            let root = dir.join(format!("loom-run-{run}"));
            let starting = create_run_dir(&root).unwrap();
            let id = RunId { generation: run.as_u128() as u64, ..ID };
            let mut log = RunJournal::open(&root.join("events"), id).unwrap();
            drop(starting);
            log.append(Transition::Transcript(1)).unwrap();
            corrupt(&root.join("events"));
            (root, log)
        };
        let (orphan, log) = journal(uuid::Uuid::new_v4());
        drop(log);
        let (live, writer) = journal(uuid::Uuid::new_v4());
        let live_bytes = fs::read(live.join("events")).unwrap();
        assert!(recover_orphans(dir).await.is_empty());
        assert!(!orphan.exists(), "the unlocked corrupt orphan was kept");
        assert_eq!(fs::read(live.join("events")).unwrap(), live_bytes, "a live journal was touched");
        assert!(live.join("events.lock").exists());
        drop(writer);
    }

    #[cfg(unix)]
    #[test]
    fn hardlinked_locks_are_rejected_before_chmod() {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let dir = fixture.0.parent().unwrap();
        let target = dir.join("ordinary");
        fs::write(&target, b"unrelated").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        fs::hard_link(&target, dir.join("loom-journal-start.lock")).unwrap();
        assert!(create_run_dir(&fixture.0).is_err());
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o644);
        fs::remove_file(dir.join("loom-journal-start.lock")).unwrap();
        fs::hard_link(&target, dir.join("run.lock")).unwrap();
        assert!(RunJournal::open(&fixture.0, ID).is_err());
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o644);
    }

    #[cfg(unix)]
    #[test]
    fn retiring_writer_unlocks_even_with_an_inherited_descriptor() {
        let fixture = Fixture::new();
        let journal = fixture.open();
        // dup shares the open file description just like fork before exec.
        let inherited = journal._lock.0.try_clone().unwrap();
        drop(journal);
        let reopened = fixture.open();
        assert!(RunJournal::open(&fixture.0, ID).is_err());
        drop(inherited);
        assert!(RunJournal::open(&fixture.0, ID).is_err());
        drop(reopened);
    }

    #[tokio::test]
    async fn synced_batch_reopens_at_every_individual_revision() {
        let fixture = Fixture::new();
        let mut writer = fixture.open();
        let batch = (1..=128).map(Transition::Transcript).collect::<Vec<_>>();
        assert_eq!(writer.append_batch(&batch).unwrap(), 128);
        drop(writer);
        let reader = Mutex::new(fixture.open());
        let attached = round_trip(&reader, 0).await;
        assert_eq!(attached.through.sequence, 128);
        assert_eq!(attached.deltas.len(), batch.len());
        for (i, transition) in batch.into_iter().enumerate() {
            assert_eq!(attached.deltas[i], (i as u64 + 1, transition));
        }
    }

    #[test]
    fn crc32c_check_vector_and_protocol_rejections() {
        assert_eq!(crc32c(b"123456789"), 0xe3069283);
        let frame = Frame {
            kind: REQUEST,
            state: Snapshot::default(),
        };
        let mut data = frame.encode(ID);
        assert!(Frame::decode(
            &data,
            RunId {
                generation: 10,
                ..ID
            }
        )
        .is_err());
        assert!(Frame::decode(
            &data,
            RunId {
                session: [0; 16],
                ..ID
            }
        )
        .is_err());
        data[4] = 2;
        let crc = crc32c(&data[..64]);
        data[64..].copy_from_slice(&crc.to_le_bytes());
        assert!(Frame::decode(&data, ID).is_err());
    }

    #[test]
    fn rejects_future_ack_and_valid_crc_with_a_sequence_gap() {
        let f = Fixture::new();
        let mut journal = f.open();
        let request = Frame {
            kind: REQUEST,
            state: Snapshot {
                sequence: 2,
                ..Snapshot::default()
            },
        };
        assert!(journal.response(&request.encode(ID)).is_err());
        let mut gap = journal.current().next(Transition::Terminal(12)).unwrap();
        gap.state.sequence += 1;
        journal
            .file
            .as_mut()
            .unwrap()
            .write_all(&gap.encode(ID))
            .unwrap();
        drop(journal);
        assert!(RunJournal::open(&f.0, ID).is_err());
        assert_eq!(fs::metadata(&f.0).unwrap().len(), (2 * SIZE) as u64);
    }

    #[test]
    fn torn_tail_recovers_only_complete_records_and_rejects_corruption() {
        let f = Fixture::new();
        let mut journal = f.open();
        assert!(RunJournal::open(&f.0, ID).is_err());
        journal.append(Transition::Transcript(10)).unwrap();
        let torn = journal
            .current()
            .next(Transition::Terminal(33))
            .unwrap()
            .encode(ID);
        journal
            .file
            .as_mut()
            .unwrap()
            .write_all(&torn[..SIZE - 1])
            .unwrap();
        drop(journal);
        let mut journal = f.open();
        assert_eq!(journal.current().sequence, 1);
        assert_eq!(journal.append(Transition::Approvals(6)).unwrap(), 2);
        drop(journal);
        assert_eq!(f.open().current().approvals, 6);
        let mut bytes = fs::read(&f.0).unwrap();
        bytes[SIZE + 41] ^= 1;
        fs::write(&f.0, &bytes).unwrap();
        assert!(RunJournal::open(&f.0, ID).is_err());
        assert_eq!(fs::read(&f.0).unwrap(), bytes);
    }

    async fn round_trip(journal: &Mutex<RunJournal>, ack: u64) -> Attachment {
        let (mut server, mut client) = tokio::io::duplex(17);
        let (sent, received) = tokio::join!(
            serve_attach(journal, &mut server),
            attach(&mut client, ID, ack)
        );
        sent.unwrap();
        received.unwrap()
    }

    #[tokio::test]
    async fn interrupted_ui_resumes_after_last_ack_without_a_sequence_gap() {
        let f = Fixture::new();
        let journal = Mutex::new(f.open());
        journal
            .lock()
            .unwrap()
            .append(Transition::Transcript(81))
            .unwrap();
        let ack = round_trip(&journal, 0).await.through.sequence;
        journal
            .lock()
            .unwrap()
            .append(Transition::Terminal(22))
            .unwrap();
        let (mut server, mut client) = tokio::io::duplex(SIZE);
        let crash = async move {
            let request = Frame {
                kind: REQUEST,
                state: Snapshot {
                    sequence: ack,
                    ..Snapshot::default()
                },
            };
            client.write_all(&request.encode(ID)).await.unwrap();
            client.read_exact(&mut [0; SIZE + 3]).await.unwrap();
            drop(client);
        };
        let (sent, ()) = tokio::join!(serve_attach(&journal, &mut server), crash);
        assert!(sent.is_err());
        journal
            .lock()
            .unwrap()
            .append(Transition::Approvals(8))
            .unwrap();
        drop(journal);
        let reopened = Mutex::new(f.open());
        let batch = round_trip(&reopened, ack).await;
        assert_eq!(batch.watermark.sequence, ack);
        assert_eq!(
            batch.deltas,
            [(2, Transition::Terminal(22)), (3, Transition::Approvals(8))]
        );
        assert_eq!(
            batch.through,
            Snapshot {
                sequence: 3,
                transcript: 81,
                terminal: 22,
                approvals: 8,
                tools: 0,
            }
        );
        assert!(round_trip(&reopened, 3).await.deltas.is_empty());
    }

    #[tokio::test]
    async fn rotation_supplies_an_exact_watermark_and_a_bounded_contiguous_suffix() {
        let f = Fixture::new();
        // Seed a full segment with a single sync so the test doesn't force
        // thousands of serial disk flushes. Then cross rotation via append.
        let mut initial = f.open();
        let file = initial.file.as_mut().unwrap();
        let mut state = Snapshot::default();
        for seq in 1..=2 * CAPACITY as u64 {
            let frame = state.next(Transition::Transcript(seq)).unwrap();
            file.write_all(&frame.encode(ID)).unwrap();
            state = frame.state;
        }
        file.sync_data().unwrap();
        drop(initial);
        let mut journal = f.open();
        let total = (2 * CAPACITY + 3) as u64;
        for seq in state.sequence + 1..=total {
            journal.append(Transition::Transcript(seq)).unwrap();
        }
        drop(journal);
        assert!(fs::metadata(&f.0).unwrap().len() <= ((2 * CAPACITY + 1) * SIZE) as u64);
        let journal = Mutex::new(f.open());
        let result = round_trip(&journal, 1).await;
        assert_eq!(result.watermark.sequence, total - CAPACITY as u64);
        assert_eq!(result.watermark.transcript, result.watermark.sequence);
        assert_eq!(result.deltas.len(), CAPACITY);
        for (i, event) in result.deltas.iter().enumerate() {
            let seq = result.watermark.sequence + i as u64 + 1;
            assert_eq!(*event, (seq, Transition::Transcript(seq)));
        }
        assert_eq!(result.through.sequence, total);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_domain_socket_uses_the_same_attach_protocol() {
        let f = Fixture::new();
        let journal = Mutex::new(f.open());
        journal
            .lock()
            .unwrap()
            .append(Transition::Terminal(90))
            .unwrap();
        let (mut server, mut client) = tokio::net::UnixStream::pair().unwrap();
        let (sent, received) = tokio::join!(
            serve_attach(&journal, &mut server),
            attach(&mut client, ID, 0)
        );
        sent.unwrap();
        assert_eq!(received.unwrap().deltas, [(1, Transition::Terminal(90))]);
    }
}
