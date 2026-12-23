//! Content-addressed cold sidecar. SQLite remains authoritative. The caller
//! keeps the ordered frame IDs for a payload (including repeated chunks).
//! Only a durable root publishes frames. Orphans after a crash are safe to
//! reuse after verification. Each committed frame belongs to exactly one
//! sealed stripe, so dedup never puts the same failure twice in a stripe.

use crate::memory_release::governor::{MemoryClass, MemoryGovernor, MemoryLease, GOVERNOR};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Error, ErrorKind, Read, Result, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

pub(crate) type Id = [u8; 32];
const FRAME: usize = 64 * 1024;
const HEADER: usize = 13;
const WIRE_LIMIT: usize = HEADER + FRAME + 4;
const WIDTH: usize = 8;
pub(crate) const MAX_FRAMES: usize = 8192;
pub(crate) const MAX_PAYLOAD: usize = MAX_FRAMES * FRAME;
const ROOT_LIMIT: usize = 16 + MAX_FRAMES * 65; // worst case, all singleton stripes
const MIB: usize = 1024 * 1024;

fn budget(governor: &MemoryGovernor, bytes: usize) -> Result<MemoryLease<'_>> {
    governor
        .try_acquire(MemoryClass::StrataBuffers, bytes)
        .ok_or_else(|| Error::new(ErrorKind::WouldBlock, "Strata buffer budget exhausted"))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

fn hash(bytes: &[u8]) -> Id {
    Sha256::digest(bytes).into()
}

pub(crate) fn frame_ids(data: &[u8]) -> impl Iterator<Item = Id> + '_ {
    data.chunks(FRAME).map(hash)
}

fn portable_crc(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut v = i as u32;
            let mut bit = 0;
            while bit < 8 {
                v = (v >> 1) ^ if v & 1 != 0 { 0x82f63b78 } else { 0 };
                bit += 1;
            }
            table[i] = v;
            i += 1;
        }
        table
    };
    !bytes.iter().fold(!0u32, |crc, b| {
        TABLE[((crc as u8) ^ b) as usize] ^ (crc >> 8)
    })
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
unsafe fn accelerated_crc(bytes: &[u8]) -> u32 {
    use std::arch::aarch64::{__crc32cb, __crc32cd};
    let (words, tail) = bytes.as_chunks::<8>();
    let mut crc = !0u32;
    for &word in words {
        crc = __crc32cd(crc, u64::from_le_bytes(word));
    }
    for &byte in tail {
        crc = __crc32cb(crc, byte);
    }
    !crc
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
unsafe fn accelerated_crc(bytes: &[u8]) -> u32 {
    use std::arch::x86_64::{_mm_crc32_u64, _mm_crc32_u8};
    let (words, tail) = bytes.as_chunks::<8>();
    let mut crc = !0u32;
    for &word in words {
        crc = _mm_crc32_u64(crc.into(), u64::from_le_bytes(word)) as u32;
    }
    for &byte in tail {
        crc = _mm_crc32_u8(crc, byte);
    }
    !crc
}

fn crc32c(bytes: &[u8]) -> u32 {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("crc") {
        // SAFETY: runtime detection covers both Castagnoli instructions.
        return unsafe { accelerated_crc(bytes) };
    }
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("sse4.2") {
        // SAFETY: the CRC intrinsics require SSE4.2.
        return unsafe { accelerated_crc(bytes) };
    }
    portable_crc(bytes)
}

fn seal_crc(bytes: &mut Vec<u8>) {
    bytes.extend_from_slice(&crc32c(bytes).to_le_bytes());
}

fn checked(bytes: &[u8]) -> Result<&[u8]> {
    let (data, crc) = bytes
        .split_last_chunk::<4>()
        .ok_or_else(|| invalid("truncated checksum"))?;
    if crc32c(data) != u32::from_le_bytes(*crc) {
        return Err(invalid("CRC32C mismatch"));
    }
    Ok(data)
}

#[repr(u8)]
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    ToolJson = 1,
    UnifiedDiff = 2,
    Markdown = 3,
    TeamEvent = 4,
}

// STR1 pins these exact bytes and IDs. Add a version before changing them.
fn dictionary(id: u8) -> Result<&'static [u8]> {
    match id {
        x if x == Kind::ToolJson as u8 => Ok(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"pandacode_","arguments":{"command":"","path":"","description":"","content":"","type":"text","text":"","result":{"isError":false}}}}"#),
        x if x == Kind::UnifiedDiff as u8 => Ok(b"diff --git a/src/ b/src/\nindex 100644\n--- a/src/\n+++ b/src/\n@@ -1,10 +1,10 @@\n-    return \n+    return \n     }\n"),
        x if x == Kind::Markdown as u8 => Ok(b"## Summary\n\n- The changes in `src/\n\n### Implementation\n\n```typescript\nexport function \n```\n\n## Verification\n\n- `npm test`\n"),
        x if x == Kind::TeamEvent as u8 => Ok(br#"{"sessionId":"","teamId":"","workerId":"","taskId":"","kind":"status","status":"running","message":"","timestamp":0,"progress":"","summary":"","nextSteps":"","blocker":null}"#),
        _ => Err(invalid("unknown STR1 dictionary")),
    }
}

// STR1 | dictionary (0 = raw) | decoded length | stored length | data | CRC32C.
// All integers little endian. flate2 1.1.10 exposes the preset via set_dictionary.
fn encode(kind: Kind, raw: &[u8]) -> Result<Vec<u8>> {
    if raw.is_empty() || raw.len() > FRAME {
        return Err(invalid("invalid frame size"));
    }
    let mut codec = Compress::new(Compression::default(), false);
    codec.set_dictionary(dictionary(kind as u8)?)?;
    // Stop as soon as the candidate cannot beat the uncompressed payload.
    let mut wire = vec![0; HEADER + raw.len()];
    let status = codec.compress(raw, &mut wire[HEADER..], FlushCompress::Finish)?;
    let compressed = status == Status::StreamEnd && codec.total_out() < raw.len() as u64;
    if compressed {
        wire.truncate(HEADER + codec.total_out() as usize);
        wire[4] = kind as u8;
    } else {
        wire[HEADER..].copy_from_slice(raw);
    }
    let stored = wire.len() - HEADER;
    wire[..4].copy_from_slice(b"STR1");
    wire[5..9].copy_from_slice(&(raw.len() as u32).to_le_bytes());
    wire[9..HEADER].copy_from_slice(&(stored as u32).to_le_bytes());
    seal_crc(&mut wire);
    Ok(wire)
}

fn wire_size(bytes: &[u8]) -> Result<usize> {
    if bytes.len() < HEADER || &bytes[..4] != b"STR1" {
        return Err(invalid("invalid STR1 header"));
    }
    let stored = u32::from_le_bytes(bytes[9..HEADER].try_into().unwrap()) as usize;
    if !(1..=FRAME).contains(&stored) {
        return Err(invalid("invalid stored size"));
    }
    Ok(HEADER + stored + 4)
}

fn decode(wire: &[u8], expected: Id) -> Result<Vec<u8>> {
    if wire_size(wire)? != wire.len() {
        return Err(invalid("frame length mismatch"));
    }
    let bytes = checked(wire)?;
    let size = u32::from_le_bytes(bytes[5..9].try_into().unwrap()) as usize;
    if !(1..=FRAME).contains(&size) {
        return Err(invalid("invalid decoded size"));
    }
    let payload = &bytes[HEADER..];
    let raw = if bytes[4] == 0 {
        if payload.len() != size {
            return Err(invalid("raw frame length mismatch"));
        }
        payload.to_vec()
    } else {
        let mut codec = Decompress::new(false);
        codec.set_dictionary(dictionary(bytes[4])?)?;
        // One extra byte distinguishes overflow from exact completion.
        let mut raw = vec![0; size + 1];
        let status = codec
            .decompress(payload, &mut raw, FlushDecompress::Finish)
            .map_err(|_| invalid("invalid deflate stream"))?;
        if status != Status::StreamEnd
            || codec.total_in() != payload.len() as u64
            || codec.total_out() != size as u64
        {
            return Err(invalid("deflate frame length mismatch"));
        }
        raw.truncate(size);
        raw
    };
    if hash(&raw) != expected {
        return Err(invalid("content SHA-256 mismatch"));
    }
    Ok(raw)
}

fn file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options
}

// Windows reports links only through a handle (check_file).
fn single_file(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    let linked = std::os::unix::fs::MetadataExt::nlink(meta) != 1;
    #[cfg(not(unix))]
    let linked = false;
    meta.is_file() && !crate::workspace::is_symlink_or_reparse(meta) && !linked
}

fn check_private(meta: &fs::Metadata, directory: bool) -> Result<()> {
    let valid = if directory {
        meta.is_dir() && !crate::workspace::is_symlink_or_reparse(meta)
    } else {
        single_file(meta)
    };
    #[cfg(unix)]
    let valid = {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or preconditions.
        valid && meta.uid() == unsafe { libc::geteuid() }
            && meta.mode() & 0o077 == 0
    };
    if !valid {
        // Never classify an unsafe inode as corrupt data eligible for replacement.
        return Err(Error::new(ErrorKind::PermissionDenied, "unsafe Strata path"));
    }
    Ok(())
}

fn check_file(file: &File) -> Result<fs::Metadata> {
    let meta = file.metadata()?;
    check_private(&meta, false)?;
    #[cfg(windows)]
    if crate::checkout::windows_file_info(file).map_err(Error::other)?.links != 1
        || !crate::checkout::owned_by_current_windows_user(file)
    {
        return Err(Error::new(ErrorKind::PermissionDenied, "linked or foreign Strata file"));
    }
    Ok(meta)
}

// A cold database is private like every Strata file. On Unix check the path
// without opening the inode: closing any descriptor to it would release this
// process's SQLite locks.
pub(crate) fn cold_database_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        meta => check_private(&meta?, false)?,
    }
    #[cfg(windows)]
    check_file(&file_options().open(path)?)?;
    Ok(true)
}

// The parent must be ours and not world-writable, so nobody else can swap the
// database name between these checks and SQLite's open.
pub(crate) fn check_cold_dir(dir: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    let valid = meta.is_dir() && !crate::workspace::is_symlink_or_reparse(&meta);
    #[cfg(unix)]
    let valid = {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no arguments or preconditions.
        valid && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o002 == 0
    };
    #[cfg(windows)]
    let valid = valid && {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        OpenOptions::new().read(true).custom_flags(0x0220_0000).open(dir)
            .is_ok_and(|handle| crate::checkout::owned_by_current_windows_user(&handle))
    };
    if !valid {
        return Err(Error::new(ErrorKind::PermissionDenied, "unsafe cold database directory"));
    }
    Ok(())
}

/// Resolve the directory once, so SQLITE_OPEN_NOFOLLOW refuses only a link at
/// the database itself and not a symlinked ancestor such as /var or home.
/// A missing database is created 0600 without following links.
pub(crate) fn prepare_cold_database(dir: &Path, name: &str) -> Result<PathBuf> {
    // Hold every opener until the creating descriptor is closed: closing it
    // would drop POSIX locks a racing SQLite connection already took.
    static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = CREATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Windows SQLite reports no symlinks, and canonical paths there are \\?\ verbatim.
    #[cfg(unix)]
    let dir = &fs::canonicalize(dir)?;
    check_cold_dir(dir)?;
    let path = dir.join(name);
    if !cold_database_exists(&path)? {
        match file_options().write(true).create_new(true).open(&path) {
            Ok(file) => {
                check_file(&file)?;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        if !cold_database_exists(&path)? {
            return Err(Error::new(ErrorKind::NotFound, "cold database vanished"));
        }
    }
    Ok(path)
}

// Recheck existing objects before replacing, moving, or unlinking them.
fn check_path(path: &Path) -> Result<()> {
    check_private(&fs::symlink_metadata(path)?, false)?;
    #[cfg(windows)]
    check_file(&file_options().open(path)?)?;
    Ok(())
}

fn create_private_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    match builder.create(dir) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    #[cfg(unix)]
    let file = file_options().open(path)?;
    #[cfg(not(unix))]
    let file = crate::checkout::open_no_follow(path)?;
    let meta = check_file(&file)?;
    if meta.len() > limit as u64 {
        return Err(invalid("invalid Strata file size"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid("Strata file changed during read"));
    }
    Ok(bytes)
}

fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        },
    };
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both nul-terminated buffers live until MoveFileExW returns.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(Error::other)
}

#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to)
}

// A sibling temporary keeps publication on one filesystem. All writers hold
// the directory's lock. Sync the directory after publishing a batch.
fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    match check_path(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| {
        check_file(&file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn object(dir: &Path, id: Id, ext: &str) -> PathBuf {
    let mut name = String::with_capacity(64);
    for byte in id {
        use std::fmt::Write;
        write!(name, "{byte:02x}").unwrap();
    }
    dir.join(name).with_extension(ext)
}

fn xor(sum: &mut Vec<u8>, bytes: &[u8]) {
    sum.resize(sum.len().max(bytes.len()), 0);
    for (dst, src) in sum.iter_mut().zip(bytes) {
        *dst ^= src;
    }
}

struct Stripe {
    ids: Vec<Id>,
    parity: Id,
}

#[derive(Default)]
struct Root {
    generation: u64,
    stripes: Vec<Stripe>,
    index: HashSet<Id>,
}

impl Root {
    fn serialize(&self, generation: u64, added: &[Stripe]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(ROOT_LIMIT);
        bytes.extend_from_slice(b"SGR1");
        bytes.extend_from_slice(&generation.to_le_bytes());
        for stripe in self.stripes.iter().chain(added) {
            bytes.push(stripe.ids.len() as u8);
            for id in &stripe.ids {
                bytes.extend_from_slice(id);
            }
            bytes.extend_from_slice(&stripe.parity);
        }
        seal_crc(&mut bytes);
        bytes
    }

    fn load(path: &Path, slot: u64) -> Result<Self> {
        let wire = read_bounded(path, ROOT_LIMIT)?;
        let bytes = checked(&wire)?;
        if bytes.len() < 12 || &bytes[..4] != b"SGR1" {
            return Err(invalid("bad generation root"));
        }
        let generation = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
        if generation % 2 != slot {
            return Err(invalid("generation in wrong slot"));
        }
        let mut root = Root {
            generation,
            ..Self::default()
        };
        let mut tail = &bytes[12..];
        while let Some((&count, rest)) = tail.split_first() {
            let count = count as usize;
            if !(1..=WIDTH).contains(&count)
                || root.index.len() + count > MAX_FRAMES
                || rest.len() < (count + 1) * 32
            {
                return Err(invalid("bad stripe size"));
            }
            let mut ids = Vec::with_capacity(count);
            for &id in rest[..count * 32].as_chunks::<32>().0 {
                if !root.index.insert(id) {
                    return Err(invalid("duplicate frame in root"));
                }
                ids.push(id);
            }
            let parity = rest[count * 32..(count + 1) * 32].try_into().unwrap();
            root.stripes.push(Stripe { ids, parity });
            tail = &rest[(count + 1) * 32..];
        }
        Ok(root)
    }
}

fn recover_root(dir: &Path) -> Result<Root> {
    let mut best: Option<Root> = None;
    let mut damaged = false;
    for (slot, name) in [(0, "root.a"), (1, "root.b")] {
        match Root::load(&dir.join(name), slot) {
            Ok(root)
                if best
                    .as_ref()
                    .is_none_or(|old| root.generation > old.generation) =>
            {
                best = Some(root)
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                damaged = true;
                eprintln!("Strata: damaged {name}: {e}");
            }
            Err(e) => return Err(e),
        }
    }
    if let Some(root) = best {
        return Ok(root);
    }
    // Never reset a populated store after losing both copies.
    if damaged {
        return Err(invalid("no valid Strata generation"));
    }
    // A first publish may have died anywhere between create_new and rename.
    // Only discard publish's own temporary names, never promote their contents.
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "writer.lock" {
            continue;
        }
        let orphan = name.to_str()
            .and_then(|s| s.strip_prefix("root."))
            .and_then(|s| s.strip_suffix(".tmp"))
            .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s));
        if !orphan || !entry.file_type()?.is_file() {
            return Err(invalid("no valid Strata generation"));
        }
        check_path(&entry.path())?;
        fs::remove_file(entry.path())?;
    }
    let root = Root::default();
    publish(&dir.join("root.a"), &root.serialize(0, &[]))?;
    sync_dir(dir)?;
    Ok(root)
}

pub(crate) struct Strata<'a> {
    dir: PathBuf,
    root: Root,
    cursor: usize,
    _lock: File,
    governor: &'a MemoryGovernor,
    _index_budget: MemoryLease<'a>,
}

impl Drop for Strata<'_> {
    fn drop(&mut self) {
        // A concurrent fork can keep the same open file description alive
        // beyond close. Release the writer even on a failed root recovery.
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // SAFETY: the lock descriptor remains open through this call.
            unsafe { libc::flock(self._lock.as_raw_fd(), libc::LOCK_UN) };
        }
    }
}

impl Strata<'static> {
    /// One writer per dedicated directory. No implicit migration or startup IO.
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        create_private_dir(dir)?;
        Self::open_existing(dir)
    }

    pub(crate) fn open_existing(dir: &Path) -> Result<Self> {
        Self::open_with_governor(dir, &GOVERNOR)
    }
}

impl<'a> Strata<'a> {
    #[cfg(test)]
    pub(crate) fn check_roots(&self, expected: &HashSet<Id>) {
        for (slot, name) in [(0, "root.a"), (1, "root.b")] {
            assert_eq!(&Root::load(&self.dir.join(name), slot).unwrap().index, expected);
        }
    }

    fn open_with_governor(dir: &Path, governor: &'a MemoryGovernor) -> Result<Self> {
        check_private(&fs::symlink_metadata(dir)?, true)?;
        // Two bounded manifests, their indexes, and one serialized copy.
        let lease = budget(governor, 5 * MIB)?;
        let lock = file_options().write(true).create(true).truncate(false)
            .open(dir.join("writer.lock"))?;
        check_file(&lock)?;
        lock.try_lock()?;
        let mut writer = Self {
            dir: dir.to_owned(),
            root: Root::default(),
            cursor: 0,
            _lock: lock,
            governor,
            _index_budget: lease,
        };
        writer.root = recover_root(dir)?;
        writer._index_budget.shrink(2 * MIB);
        Ok(writer)
    }

    /// Append up to MAX_FRAMES chunks atomically. Reading an uncommitted
    /// orphan by hash is forbidden, even when its bytes happen to be valid.
    pub(crate) fn put(&mut self, kind: Kind, data: &[u8]) -> Result<Vec<Id>> {
        if data.len() > MAX_PAYLOAD {
            return Err(invalid("payload too large"));
        }
        let _work = budget(self.governor, 4 * MIB)?;
        // Admit the entire deduplicated batch before publishing any object.
        let ids: Vec<_> = frame_ids(data).collect();
        let mut fresh: HashSet<_> = ids.iter().copied()
            .filter(|id| !self.root.index.contains(id))
            .collect();
        if self.root.index.len() + fresh.len() > MAX_FRAMES {
            return Err(invalid("Strata segment store full"));
        }
        let mut added = Vec::new();
        let mut group = Vec::new();
        let mut sum = Vec::new();
        for (&id, chunk) in ids.iter().zip(data.chunks(FRAME)) {
            if self.root.index.contains(&id) {
                self.get(id)?;
                continue;
            }
            if !fresh.remove(&id) {
                continue;
            }
            let path = object(&self.dir, id, "frame");
            let wire = match read_bounded(&path, WIRE_LIMIT) {
                Ok(wire) => {
                    decode(&wire, id)?;
                    wire
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    let wire = encode(kind, chunk)?;
                    publish(&path, &wire)?;
                    wire
                }
                Err(e) => return Err(e),
            };
            xor(&mut sum, &wire);
            group.push(id);
            if group.len() == WIDTH {
                added.push(self.seal(std::mem::take(&mut group), &sum)?);
                sum.clear();
            }
        }
        if !group.is_empty() {
            added.push(self.seal(group, &sum)?);
        }
        if !added.is_empty() {
            let generation = self
                .root
                .generation
                .checked_add(1)
                .ok_or_else(|| invalid("generation exhausted"))?;
            let slot = if generation % 2 == 0 {
                "root.a"
            } else {
                "root.b"
            };
            sync_dir(&self.dir)?;
            publish(
                &self.dir.join(slot),
                &self.root.serialize(generation, &added),
            )?;
            // Rename succeeded. Even on a final fsync error do not reuse the
            // old generation in this live writer.
            self.root.generation = generation;
            self.root.index.extend(added.iter().flat_map(|stripe| stripe.ids.iter().copied()));
            self.root.stripes.extend(added);
            sync_dir(&self.dir)?;
        }
        Ok(ids)
    }

    pub(crate) fn has_frame(&self, id: Id) -> bool {
        self.root.index.contains(&id)
    }

    /// Called under the cold DB write transaction. Rebuild only stripes
    /// containing retired members. Both fallback roots must forget them
    /// before unlinking anything, including parity that could recover them.
    /// A retry also sweeps files left after a crash between these steps.
    pub(crate) fn retain(self, live: &HashSet<Id>) -> Result<()> {
        let _work = budget(self.governor, 4 * MIB)?;
        if !live.is_subset(&self.root.index) {
            return Err(invalid("missing committed cold frames"));
        }
        let mut kept = Root::default();
        let mut parity = HashSet::new();
        for stripe in &self.root.stripes {
            let ids: Vec<_> = stripe.ids.iter().copied().filter(|id| live.contains(id)).collect();
            if ids.is_empty() {
                continue;
            }
            let stripe = if ids.len() == stripe.ids.len() {
                Stripe { ids, parity: stripe.parity }
            } else {
                let mut sum = Vec::new();
                for &id in &ids {
                    let wire = read_bounded(&object(&self.dir, id, "frame"), WIRE_LIMIT)?;
                    decode(&wire, id)?;
                    xor(&mut sum, &wire);
                }
                self.seal(ids, &sum)?
            };
            parity.insert(stripe.parity);
            kept.stripes.push(stripe);
        }
        sync_dir(&self.dir)?;
        for step in 1..=2 {
            let generation = self.root.generation.checked_add(step)
                .ok_or_else(|| invalid("generation exhausted"))?;
            let slot = if generation % 2 == 0 { "root.a" } else { "root.b" };
            publish(&self.dir.join(slot), &kept.serialize(generation, &[]))?;
            sync_dir(&self.dir)?;
        }
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some((hex, suffix)) = name.to_str().and_then(|s| s.split_once('.')) else { continue };
            if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
                continue;
            }
            let mut id = [0; 32];
            for (i, byte) in id.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
            }
            let retired = match suffix {
                "frame" => !live.contains(&id),
                "xor" => !parity.contains(&id),
                _ => suffix.strip_suffix(".damaged").or_else(|| suffix.strip_suffix(".tmp"))
                    .is_some_and(|tag| uuid::Uuid::parse_str(tag).is_ok_and(|uuid| uuid.to_string() == tag)
                        && !live.contains(&id) && !parity.contains(&id)),
            };
            if retired {
                check_path(&entry.path())?;
                fs::remove_file(entry.path())?;
            }
        }
        sync_dir(&self.dir)
    }

    fn seal(&self, ids: Vec<Id>, sum: &[u8]) -> Result<Stripe> {
        let parity = hash(sum);
        let path = object(&self.dir, parity, "xor");
        match read_bounded(&path, WIRE_LIMIT) {
            Ok(bytes) if bytes == sum => {}
            Ok(_) => return Err(invalid("damaged existing parity")),
            Err(e) if e.kind() == ErrorKind::NotFound => publish(&path, sum)?,
            Err(e) => return Err(e),
        }
        Ok(Stripe { ids, parity })
    }

    fn read_verified(&self, id: Id) -> Result<Vec<u8>> {
        decode(
            &read_bounded(&object(&self.dir, id, "frame"), WIRE_LIMIT)?,
            id,
        )
    }

    /// A corrupt read always fails explicitly. Only a scrub can publish a repair.
    pub(crate) fn get(&self, id: Id) -> Result<Vec<u8>> {
        if !self.root.index.contains(&id) {
            return Err(Error::new(ErrorKind::NotFound, "uncommitted frame"));
        }
        let _work = budget(self.governor, MIB)?;
        self.read_verified(id)
    }
}

#[derive(Debug)]
pub(crate) struct Repair {
    pub path: PathBuf,
    pub cause: String,
    /// Missing objects have no bytes to preserve.
    pub damaged: Option<PathBuf>,
}

fn damaged(e: &Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData)
}

fn repair(path: PathBuf, cause: Error, wire: &[u8]) -> Result<Repair> {
    let dir = path.parent().unwrap();
    // Keep the entire old inode, even for an oversized corrupt file.
    // If it cannot be preserved, refuse to overwrite it.
    let damaged = if cause.kind() == ErrorKind::NotFound {
        None
    } else {
        let copy = path.with_extension(format!("{}.damaged", uuid::Uuid::new_v4()));
        // Rename keeps the saved inode single-linked. A crash before
        // publication leaves a missing member recoverable on the next tick.
        check_path(&path)?;
        fs::rename(&path, &copy)?;
        sync_dir(dir)?;
        Some(copy)
    };
    publish(&path, wire)?;
    sync_dir(dir)?;
    if read_bounded(&path, WIRE_LIMIT)? != wire {
        return Err(invalid("repair failed readback"));
    }
    Ok(Repair {
        path,
        cause: cause.to_string(),
        damaged,
    })
}

impl Strata<'_> {
    /// Resume across short-lived opens without keeping a writer lock between ticks.
    pub(super) fn scrub_next(&mut self, cursor: &AtomicUsize) -> Result<Option<Repair>> {
        self.cursor = cursor.load(Ordering::Relaxed) % self.root.stripes.len().max(1);
        let result = self.scrub_idle();
        cursor.store(self.cursor, Ordering::Relaxed);
        result
    }

    /// One idle quantum checks at most eight frames and one parity object.
    /// Advance even on an unrecoverable stripe so later stripes get service.
    pub(crate) fn scrub_idle(&mut self) -> Result<Option<Repair>> {
        if self.root.stripes.is_empty() {
            return Ok(None);
        }
        let _work = budget(self.governor, MIB)?;
        let stripe = &self.root.stripes[self.cursor];
        self.cursor = (self.cursor + 1) % self.root.stripes.len();
        let mut bad = None;
        let mut sum = Vec::new();
        for &id in &stripe.ids {
            let path = object(&self.dir, id, "frame");
            let result = read_bounded(&path, WIRE_LIMIT).and_then(|wire| {
                decode(&wire, id)?;
                Ok(wire)
            });
            match result {
                Ok(wire) => xor(&mut sum, &wire),
                Err(e) if damaged(&e) => {
                    if let Some((_, other, reason)) = bad {
                        return Err(invalid(format!(
                            "multiple damaged frames: {other:?} ({reason}), {path:?} ({e})"
                        )));
                    }
                    bad = Some((id, path, e));
                }
                Err(e) => return Err(e),
            }
        }
        let path = object(&self.dir, stripe.parity, "xor");
        let parity = read_bounded(&path, WIRE_LIMIT).and_then(|bytes| {
            if hash(&bytes) != stripe.parity {
                return Err(invalid("parity SHA-256 mismatch"));
            }
            Ok(bytes)
        });
        if let Some((id, frame, reason)) = bad {
            let mut recovered = parity.map_err(|e| {
                invalid(format!(
                    "damaged frame {frame:?} ({reason}) and parity {path:?} ({e})"
                ))
            })?;
            xor(&mut recovered, &sum);
            let len = wire_size(&recovered)?;
            if len > recovered.len() || recovered[len..].iter().any(|&v| v != 0) {
                return Err(invalid("invalid parity padding"));
            }
            recovered.truncate(len);
            decode(&recovered, id)?;
            return repair(frame, reason, &recovered).map(Some);
        }
        if hash(&sum) != stripe.parity {
            return Err(invalid("stripe disagrees with committed parity"));
        }
        match parity {
            Ok(_) => Ok(None),
            Err(e) if damaged(&e) => repair(path, e, &sum).map(Some),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    struct Temp(PathBuf, MemoryGovernor);
    impl Temp {
        fn new() -> Self {
            Self(
                std::env::temp_dir().join(format!("strata-{}", uuid::Uuid::new_v4())),
                MemoryGovernor::standard(),
            )
        }

        fn open(&self) -> Result<Strata<'_>> {
            create_private_dir(&self.0)?;
            Strata::open_with_governor(&self.0, &self.1)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn noise() -> Vec<u8> {
        let mut value = 42u32;
        (0..FRAME)
            .map(|_| {
                value ^= value << 13;
                value ^= value >> 17;
                value ^= value << 5;
                value as u8
            })
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn strata_writer_unlocks_with_inherited_descriptor() {
        let temp = Temp::new();
        let first = temp.open().unwrap();
        let inherited = first._lock.try_clone().unwrap();
        assert!(temp.open().is_err());
        drop(first);
        let second = temp.open().unwrap();
        assert!(temp.open().is_err());
        drop(inherited);
        assert!(temp.open().is_err());
        drop(second);
        assert!(temp.open().is_ok());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn refuses_public_or_linked_files_without_repair_or_chmod() {
        let temp = Temp::new();
        let alias = temp.0.join("alias");
        #[cfg(unix)]
        let mode = |path: &Path| {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        #[cfg(unix)]
        let chmod = |path: &Path, bits| {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
        };
        let mut store = temp.open().unwrap();
        let id = store.put(ToolJson, b"private").unwrap()[0];
        let parity = store.root.stripes[0].parity;
        drop(store);
        #[cfg(unix)]
        {
            assert_eq!(mode(&temp.0), 0o700);
            chmod(&temp.0, 0o750);
            assert!(temp.open().is_err());
            assert_eq!(mode(&temp.0), 0o750);
            chmod(&temp.0, 0o700);
            std::os::unix::fs::symlink(&temp.0, &alias).unwrap();
            assert!(Strata::open(&alias).is_err());
            fs::remove_file(&alias).unwrap();
        }
        for (path, opened_at_start) in [
            (temp.0.join("writer.lock"), true),
            (temp.0.join("root.a"), true),
            (temp.0.join("root.b"), true),
            (object(&temp.0, id, "frame"), false),
            (object(&temp.0, parity, "xor"), false),
        ] {
            let rejected = || {
                let result = temp.open();
                if opened_at_start {
                    assert!(result.is_err());
                } else {
                    assert_eq!(result.unwrap().scrub_idle().unwrap_err().kind(), ErrorKind::PermissionDenied);
                }
            };
            #[cfg(unix)]
            {
                assert_eq!(mode(&path), 0o600);
                chmod(&path, 0o640);
                rejected();
                assert_eq!(mode(&path), 0o640);
                chmod(&path, 0o600);
            }
            fs::hard_link(&path, &alias).unwrap();
            rejected();
            assert_eq!(fs::read(&alias).unwrap(), fs::read(&path).unwrap());
            fs::remove_file(&alias).unwrap();
        }
        assert!(temp.open().unwrap().scrub_idle().unwrap().is_none());
    }

    #[test]
    fn castagnoli_vector_and_all_word_tails() {
        assert_eq!(crc32c(b"123456789"), 0xe3069283);
        let data = noise();
        for n in 0..64 {
            assert_eq!(crc32c(&data[1..1 + n]), portable_crc(&data[1..1 + n]));
        }
    }

    #[test]
    fn dictionaries_beat_unprimed_deflate_and_noise_bypasses_compression() {
        for (kind, text) in [
            (ToolJson, r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pandacode_read","arguments":{"path":"src/lib.rs"}}}"#),
            (UnifiedDiff, "diff --git a/src/lib.rs b/src/lib.rs\nindex 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,10 +1,10 @@\n-    return 1;\n+    return 2;\n"),
            (Markdown, "## Summary\n\n- The changes in `src/lib.rs` improve speed.\n\n## Verification\n\n- `npm test` passed.\n"),
            (TeamEvent, r#"{"sessionId":"abcd","teamId":"x","workerId":"y","taskId":"z","kind":"status","status":"running","message":"ok","timestamp":3}"#),
        ] {
            let raw = text.as_bytes();
            let wire = encode(kind, raw).unwrap();
            let mut plain = Compress::new(Compression::default(), false);
            assert_eq!(plain.compress(raw, &mut [0; 512], FlushCompress::Finish).unwrap(), Status::StreamEnd);
            assert_eq!(wire[4], kind as u8);
            assert!(wire.len() < raw.len());
            assert!((wire.len()-HEADER-4)*4 < plain.total_out() as usize * 3);
            assert_eq!(decode(&wire, hash(raw)).unwrap(), raw);
        }
        let data = noise();
        let wire = encode(TeamEvent, &data).unwrap();
        assert_eq!(wire[4], 0);
        assert_eq!(decode(&wire, hash(&data)).unwrap(), data);
    }

    #[test]
    fn rejects_bad_lengths_dictionary_crc_and_content_hash() {
        let raw = vec![1; FRAME];
        let id = hash(&raw);
        let wire = encode(Markdown, &raw).unwrap();
        assert!(encode(Markdown, &vec![1; FRAME + 1]).is_err());
        assert!(decode(&wire, [0; 32])
            .unwrap_err()
            .to_string()
            .contains("SHA-256"));
        for len in 0..wire.len() {
            assert!(decode(&wire[..len], id).is_err());
        }
        let mut bad = wire.clone();
        bad[HEADER] ^= 1;
        assert_eq!(decode(&bad, id).unwrap_err().to_string(), "CRC32C mismatch");
        for (offset, n) in [(5, u32::MAX), (9, u32::MAX), (5, 0), (5, 1), (9, 0)] {
            let mut bad = wire[..wire.len() - 4].to_vec();
            bad[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
            seal_crc(&mut bad);
            assert!(decode(&bad, id).is_err());
        }
        let mut bad = wire[..wire.len() - 4].to_vec();
        bad[4] = 255;
        seal_crc(&mut bad);
        assert!(decode(&bad, id).is_err());
    }

    #[test]
    fn first_root_orphan_recovers_without_resetting_damaged_stores() {
        let temp = Temp::new();
        create_private_dir(&temp.0).unwrap();
        publish(&temp.0.join("writer.lock"), &[]).unwrap();
        let orphan = temp.0.join(format!("root.{}.tmp", uuid::Uuid::new_v4()));
        publish(&orphan, &Root::default().serialize(0, &[])).unwrap();
        let mut store = temp.open().unwrap();
        assert!(!orphan.exists());
        let id = store.put(Markdown, b"first").unwrap()[0];
        drop(store);
        assert_eq!(temp.open().unwrap().get(id).unwrap(), b"first");

        for name in ["root.a", "root.b", "unexpected.frame", "root.unrelated.tmp"] {
            let other = Temp::new();
            create_private_dir(&other.0).unwrap();
            publish(&other.0.join(name), b"bad").unwrap();
            assert!(other.open().is_err());
            assert_eq!(fs::read(other.0.join(name)).unwrap(), b"bad");
        }
    }

    #[test]
    fn store_idle_scrub_is_opt_in_and_advances_across_reopens() {
        let temp = Temp::new();
        fs::create_dir(&temp.0).unwrap();
        let db = temp.0.join("store.db");
        let dir = db.with_added_extension("strata");
        let store = crate::storage::Store::open(&db).unwrap();
        let scrub = || {
            let (target, cursor) = store.strata_sidecar_target().unwrap();
            crate::storage::scrub_strata_sidecar_at(&target, &cursor);
        };
        scrub();
        assert!(!dir.exists());
        let mut sidecar = Strata::open(&dir).unwrap();
        sidecar.put(Markdown, b"first").unwrap();
        let id = sidecar.put(Markdown, b"second").unwrap()[0];
        drop(sidecar);
        let path = object(&dir, id, "frame");
        fs::remove_file(&path).unwrap();
        store.release_memory().unwrap();
        scrub();
        assert!(!path.exists());
        scrub();
        assert_eq!(Strata::open(&dir).unwrap().get(id).unwrap(), b"second");
    }

    #[test]
    fn torn_newest_root_falls_back_without_adopting_orphans() {
        let temp = Temp::new();
        let mut store = temp.open().unwrap();
        assert!(temp.open().is_err());
        let a = store.put(ToolJson, b"alpha").unwrap()[0];
        let b = store.put(TeamEvent, b"beta").unwrap()[0];
        drop(store);
        let store = temp.open().unwrap();
        assert_eq!(store.root.generation, 2);
        assert_eq!(store.get(b).unwrap(), b"beta");
        drop(store);
        fs::write(temp.0.join("root.a"), b"SGR1").unwrap();
        let mut store = temp.open().unwrap();
        assert_eq!(store.root.generation, 1);
        assert_eq!(store.get(a).unwrap(), b"alpha");
        assert!(store.get(b).is_err());
        assert_eq!(store.put(ToolJson, b"beta").unwrap(), [b]);
        assert_eq!(store.root.generation, 2);
        drop(store);
        for name in ["root.a", "root.b"] {
            let path = temp.0.join(name);
            let mut bytes = fs::read(&path).unwrap();
            bytes[4] ^= 0x40;
            fs::write(path, bytes).unwrap();
        }
        assert!(temp.open().is_err());
    }

    #[test]
    fn over_capacity_batch_leaves_frame_and_parity_inventory_unchanged() {
        let temp = Temp::new();
        let mut store = temp.open().unwrap();
        // Seed real small objects and one manifest, avoiding a 512 MiB input
        // or thousands of incremental rewrites of the growing manifest.
        let mut group = Vec::new();
        let mut sum = Vec::new();
        for n in 0..MAX_FRAMES - 1 {
            let raw = hash(&n.to_le_bytes());
            let id = hash(&raw);
            let wire = encode(ToolJson, &raw).unwrap();
            file_options().write(true).create_new(true)
                .open(object(&temp.0, id, "frame")).unwrap()
                .write_all(&wire).unwrap();
            group.push(id);
            xor(&mut sum, &wire);
            if group.len() == WIDTH || n == MAX_FRAMES - 2 {
                let stripe = store.seal(std::mem::take(&mut group), &sum).unwrap();
                store.root.stripes.push(stripe);
                sum.clear();
            }
        }
        publish(&temp.0.join("root.b"), &store.root.serialize(1, &[])).unwrap();
        drop(store);
        let inventory = || fs::read_dir(&temp.0).unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<HashSet<_>>();
        let before = inventory();
        let mut store = temp.open().unwrap();
        for byte in 1..=3 {
            let data = vec![byte; FRAME + 1];
            let err = store.put(ToolJson, &data).unwrap_err();
            assert_eq!(err.to_string(), "Strata segment store full");
            drop(store);
            store = temp.open().unwrap();
            assert_eq!(store.root.index.len(), MAX_FRAMES - 1);
            assert_eq!(store.root.generation, 1);
            assert_eq!(inventory(), before);
        }
        // Two occurrences of one fresh frame still fit in the last slot.
        let ids = store.put(ToolJson, &vec![7; FRAME * 2]).unwrap();
        assert_eq!(ids[0], ids[1]);
        assert_eq!(store.root.index.len(), MAX_FRAMES);
    }

    #[test]
    fn dedup_retains_payload_order_and_scrub_is_one_stripe_per_tick() {
        let temp = Temp::new();
        let mut store = temp.open().unwrap();
        let mut payload = vec![7; FRAME * 2];
        payload.extend_from_slice(b"short");
        let ids = store.put(Markdown, &payload).unwrap();
        assert_eq!(ids, store.put(ToolJson, &payload).unwrap());
        assert_eq!(ids[0], ids[1]);
        assert_eq!(store.root.index.len(), 2);
        assert_eq!(store.root.generation, 1);
        assert_eq!(
            ids.iter()
                .flat_map(|&id| store.get(id).unwrap())
                .collect::<Vec<_>>(),
            payload
        );
        let other = store.put(UnifiedDiff, b"next").unwrap()[0];
        fs::remove_file(object(&temp.0, other, "frame")).unwrap();
        assert!(store.scrub_idle().unwrap().is_none());
        assert!(store.get(other).is_err());
        assert!(store.scrub_idle().unwrap().unwrap().damaged.is_none());
        assert_eq!(store.get(other).unwrap(), b"next");
    }

    #[test]
    fn reconstructs_each_stripe_position_cut_short_missing_or_bit_flipped() {
        let temp = Temp::new();
        let mut store = temp.open().unwrap();
        let mut payload = noise();
        for i in 1..WIDTH {
            payload.extend(vec![i as u8; if i == WIDTH - 1 { 33 } else { FRAME }]);
        }
        let ids = store.put(TeamEvent, &payload).unwrap();
        drop(store);
        let mut store = temp.open().unwrap();
        for (i, &id) in ids.iter().enumerate() {
            let path = object(&temp.0, id, "frame");
            let good = fs::read(&path).unwrap();
            let mut bad = good.clone();
            match i % 3 {
                0 => bad[HEADER] ^= 0x80,
                1 => bad.truncate(6),
                _ => bad.clear(),
            }
            if bad.is_empty() {
                fs::remove_file(&path).unwrap();
            } else {
                fs::write(&path, &bad).unwrap();
            }
            assert!(store.get(id).is_err());
            let report = store.scrub_idle().unwrap().unwrap();
            assert_eq!(report.path, path);
            assert!(!report.cause.is_empty());
            if bad.is_empty() {
                assert!(report.damaged.is_none());
            } else {
                assert_eq!(fs::read(report.damaged.unwrap()).unwrap(), bad);
            }
            assert_eq!(fs::read(&path).unwrap(), good);
            assert_eq!(
                store.get(id).unwrap(),
                payload.chunks(FRAME).nth(i).unwrap()
            );
        }
        assert!(store.scrub_idle().unwrap().is_none());
    }

    #[test]
    fn parity_repairs_but_two_losses_leave_both_originals_untouched() {
        let temp = Temp::new();
        let mut store = temp.open().unwrap();
        let ids = store.put(ToolJson, &vec![0; FRAME + 1]).unwrap();
        let path = object(&temp.0, store.root.stripes[0].parity, "xor");
        let good = fs::read(&path).unwrap();
        fs::write(&path, b"bad").unwrap();
        assert_eq!(store.scrub_idle().unwrap().unwrap().path, path);
        assert_eq!(fs::read(&path).unwrap(), good);
        let first = object(&temp.0, ids[0], "frame");
        let second = object(&temp.0, ids[1], "frame");
        fs::write(&first, b"first").unwrap();
        fs::write(&second, b"second").unwrap();
        assert!(store.scrub_idle().is_err());
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(second).unwrap(), b"second");
    }
}
