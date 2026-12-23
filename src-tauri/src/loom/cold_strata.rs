//! A separate database, one searchable document per sealed session. A single
//! indexed DELETE removes its FTS row and cascades to its contiguous slabs.
use super::ir::{Fence, FenceKind};
use crate::memory_release::governor::{MemoryClass, MemoryGovernor, MemoryLease, GOVERNOR};
use crate::storage::strata_guardian::{
    check_cold_dir, cold_database_exists, frame_ids, prepare_cold_database, Id, Kind, Strata, MAX_FRAMES,
    MAX_PAYLOAD,
};
use flate2::{write::ZlibEncoder, Compression, Decompress, FlushDecompress, Status};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    collections::HashSet,
    error::Error,
    io::Write,
    path::{Path, PathBuf},
};

pub const MAX_SESSION_BYTES: usize = 64 * 1024 * 1024;
const SLAB: usize = 64 * 1024;
const ZLIB: i64 = 1;
type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone, Copy)]
pub enum Summary<'a> {
    User(&'a str),
    Assistant(&'a str),
    Worker(&'a str),
    #[cfg(test)]
    ToolOutput(&'a str),
}

impl Summary<'_> {
    pub fn append_to(self, summary: &mut String) -> Result<()> {
        let text = match self {
            Self::User(t) | Self::Assistant(t) | Self::Worker(t) => t,
            #[cfg(test)]
            Self::ToolOutput(output) => {
                // Tool bodies are retained in the bounded payload alone.
                if output.len() > MAX_SESSION_BYTES {
                    return Err("cold tool output too large".into());
                }
                return Ok(());
            }
        };
        if text.len() >= MAX_SESSION_BYTES.saturating_sub(summary.len()) {
            return Err("cold summary too large".into());
        }
        summary.push_str(text);
        summary.push('\n');
        Ok(())
    }
}

pub struct ColdStrata(Connection, PathBuf, &'static MemoryGovernor);

// Summaries and decoded payloads are StrataBuffers work. Admit them before
// SQLite or the decoder allocates; a denied reservation fails closed.
fn budget(governor: &MemoryGovernor, bytes: usize) -> Result<MemoryLease<'_>> {
    Ok(governor
        .try_acquire(MemoryClass::StrataBuffers, bytes)
        .ok_or("Strata buffer budget exhausted")?)
}

fn strata_dir(path: &Path) -> PathBuf {
    if path.file_name().is_some_and(|name| name == "kingcode-cold.sqlite3") {
        path.with_file_name("kingcode.sqlite3.strata")
    } else {
        path.with_added_extension("strata")
    }
}

fn read_payload<'g>(
    tx: &Connection,
    session: &str,
    governor: &'g MemoryGovernor,
) -> Result<(Vec<u8>, MemoryLease<'g>)> {
    let len: i64 = tx.query_row(
        "SELECT byte_len FROM cold_sessions WHERE session_id=?1",
        [session],
        |r| r.get(0),
    )?;
    let len = usize::try_from(len)?;
    if len > MAX_SESSION_BYTES {
        return Err("cold session too large".into());
    }
    let lease = budget(governor, len)?;
    // Exactly the leased size: no geometric overshoot beyond the charge.
    let mut result = Vec::with_capacity(len);
    {
        let mut query = tx.prepare(
            "SELECT seq,codec,CASE WHEN octet_length(payload)<=?2 THEN payload END FROM cold_segments WHERE session_id=?1 ORDER BY seq",
        )?;
        let mut rows = query.query(params![session, i64::try_from(SLAB * 2)?])?;
        let mut buffer = vec![0u8; SLAB + 1];
        while let Some(row) = rows.next()? {
            if result.len() >= len
                || usize::try_from(row.get::<_, i64>(0)?)? != result.len() / SLAB
                || row.get::<_, i64>(1)? != ZLIB
            {
                return Err("invalid cold sequence or codec".into());
            }
            let bytes = row.get_ref(2)?.as_blob()?;
            let mut frame = Decompress::new(true);
            let expected = (len - result.len()).min(SLAB);
            if frame.decompress(bytes, &mut buffer, FlushDecompress::Finish)?
                != Status::StreamEnd
                || frame.total_in() != bytes.len() as u64
                || frame.total_out() != expected as u64
            {
                return Err("invalid cold frame".into());
            }
            result.extend_from_slice(&buffer[..expected]);
        }
    }
    if result.len() != len {
        return Err("incomplete cold session".into());
    }
    Ok((result, lease))
}

// Compare (term, column, offset) for every probe term, then the stored token
// count, which rules out stored terms that the probe lacks.
fn same_tokens(tx: &Connection, id: i64) -> Result<bool> {
    let order = "ORDER BY term,col,offset";
    let mut probe = tx.prepare(&format!("SELECT term,col,offset FROM temp.cold_probe_terms {order}"))?;
    let mut stored = tx.prepare(&format!(
        "SELECT term,col,offset FROM temp.cold_terms WHERE doc=?1
         AND term IN (SELECT term FROM temp.cold_probe_terms) {order}"
    ))?;
    let (mut probe, mut stored) = (probe.query([])?, stored.query([id])?);
    let mut tokens = 0u64;
    loop {
        match (probe.next()?, stored.next()?) {
            (None, None) => break,
            (Some(a), Some(b)) if (0..3).try_fold(true, |same, i| {
                Ok::<_, rusqlite::Error>(same && a.get_ref(i)? == b.get_ref(i)?)
            })? => tokens += 1,
            _ => return Ok(false),
        }
    }
    let size: Option<Vec<u8>> = tx.query_row(
        "SELECT sz FROM cold_fts_docsize WHERE id=?1", [id], |r| r.get(0),
    ).optional()?;
    Ok(size.as_deref().and_then(varint) == Some(tokens))
}

// SQLite's big-endian varint, as FTS5 stores one per column in docsize.
fn varint(bytes: &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for (i, &byte) in bytes.iter().enumerate().take(9) {
        if i == 8 {
            return (bytes.len() == 9).then_some(value << 8 | u64::from(byte));
        }
        value = value << 7 | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return (bytes.len() == i + 1).then_some(value);
        }
    }
    None
}

// A torn newest root falls back to an older generation that can predate live
// sessions. Republish them from SQLite so retain() protects them in both roots.
// ponytail: a payload near MAX_SESSION_BYTES plus the writer's own buffers can
// exceed the StrataBuffers class and fails closed; GC retries on the next pass.
fn republish_missing(
    tx: &Connection,
    archive: &mut Strata<'_>,
    live: &HashSet<Id>,
    governor: &MemoryGovernor,
) -> Result<()> {
    let mut owner = tx.prepare("SELECT session_id FROM cold_frames WHERE frame=?1 LIMIT 1")?;
    let mut frames = tx.prepare("SELECT frame FROM cold_frames WHERE session_id=?1 ORDER BY seq")?;
    for &id in live {
        if archive.has_frame(id) {
            continue;
        }
        let session: String = owner.query_row([id.as_slice()], |r| r.get(0))?;
        let (payload, _lease) = read_payload(tx, &session, governor)?;
        let stored = frames.query_map([&session], |r| r.get::<_, Id>(0))?;
        let mut expected = frame_ids(&payload);
        for frame in stored {
            if expected.next() != Some(frame?) {
                return Err("cold frames do not match their session".into());
            }
        }
        if expected.next().is_some() {
            return Err("cold frames do not match their session".into());
        }
        for chunk in payload.chunks(MAX_PAYLOAD) {
            archive.put(Kind::ToolJson, chunk)?;
        }
    }
    Ok(())
}

impl ColdStrata {
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_in(root, &GOVERNOR)
    }

    pub fn open_in(root: &Path, governor: &'static MemoryGovernor) -> Result<Self> {
        // Never let SQLite follow a link or write through a second name.
        let path = prepare_cold_database(root, "kingcode-cold.sqlite3")?;
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // Recheck the name SQLite opened, without a descriptor of our own.
        if !cold_database_exists(&path)? {
            return Err("cold database vanished".into());
        }
        db.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            PRAGMA secure_delete = ON;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS cold_sessions(
                id INTEGER PRIMARY KEY, session_id TEXT NOT NULL UNIQUE,
                byte_len INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS cold_segments(
                session_id TEXT NOT NULL REFERENCES cold_sessions(session_id) ON DELETE CASCADE,
                seq INTEGER NOT NULL, codec INTEGER NOT NULL, payload BLOB NOT NULL,
                PRIMARY KEY(session_id,seq)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS cold_frames(
                session_id TEXT NOT NULL REFERENCES cold_sessions(session_id) ON DELETE CASCADE,
                seq INTEGER NOT NULL, frame BLOB NOT NULL CHECK(length(frame)=32),
                PRIMARY KEY(session_id,seq)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS cold_frame_ids ON cold_frames(frame);
            CREATE TABLE IF NOT EXISTS cold_gc(pending INTEGER PRIMARY KEY);
            CREATE TRIGGER IF NOT EXISTS cold_retire AFTER DELETE ON cold_frames BEGIN
                INSERT OR IGNORE INTO cold_gc VALUES(1);
            END;
            CREATE VIRTUAL TABLE IF NOT EXISTS cold_fts USING fts5(
                summary, content='', contentless_delete=1, tokenize='unicode61', prefix='2 3'
            );
            CREATE TRIGGER IF NOT EXISTS cold_delete AFTER DELETE ON cold_sessions BEGIN
                DELETE FROM cold_fts WHERE rowid=old.id;
            END;
            COMMIT;",
        )?;
        Ok(Self(db, strata_dir(&path), governor))
    }

    /// Interactive search: never creates the sidecar, runs DDL, or takes a
    /// write lock, so it cannot contend with a seal or maintenance pass.
    /// `None` when no initialized cold database exists yet.
    pub fn open_read_only(root: &Path) -> Result<Option<Self>> {
        #[cfg(unix)]
        let root = &match std::fs::canonicalize(root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            dir => dir?,
        };
        // Same parent rule as `open_in`: refuse shared or foreign directories.
        match check_cold_dir(root) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            checked => checked?,
        }
        let path = root.join("kingcode-cold.sqlite3");
        if !cold_database_exists(&path)? {
            return Ok(None);
        }
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // Interactive search fails fast instead of waiting out a seal's lock.
        db.busy_timeout(std::time::Duration::from_millis(50))?;
        if !cold_database_exists(&path)? {
            return Err("cold database vanished".into());
        }
        let ready = db
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='cold_fts'",
                [],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        Ok(ready.then(|| Self(db, strata_dir(&path), &GOVERNOR)))
    }

    // Cascades remove all session references in SQLite. Keep a durable retry
    // marker until both manifests and unreferenced files are cleaned up.
    // Never roll back a primary deletion because the writer is busy.
    fn collect_retired(&mut self) {
        if let Err(error) = self.try_collect_retired() {
            eprintln!("Cold Strata cleanup deferred: {error}");
        }
    }

    fn try_collect_retired(&mut self) -> Result<()> {
        if !self.0.query_row("SELECT EXISTS(SELECT 1 FROM cold_gc)", [], |r| r.get::<_, bool>(0))? {
            return Ok(());
        }
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("DELETE FROM cold_gc", [])? == 0 {
            return Ok(());
        }
        let mut live = HashSet::new();
        {
            let mut query = tx.prepare("SELECT DISTINCT frame FROM cold_frames")?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let id: Id = row.get_ref(0)?.as_blob()?.try_into()?;
                if live.len() == MAX_FRAMES {
                    return Err("too many cold frames".into());
                }
                live.insert(id);
            }
        }
        // An interrupted first seal can leave just its intent, before mkdir.
        if !live.is_empty() || self.1.try_exists()? {
            let mut archive = Strata::open_existing(&self.1)?;
            republish_missing(&tx, &mut archive, &live, self.2)?;
            archive.retain(&live)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Startup and idle maintenance: finish deletions and abandoned seal
    /// intents without waiting for another seal. Never creates the sidecar.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn drain_pending_gc(root: &Path) -> Result<bool> {
        if !cold_database_exists(&root.join("kingcode-cold.sqlite3"))? {
            return Ok(false);
        }
        let mut cold = Self::open(root)?;
        if !cold.0.query_row("SELECT EXISTS(SELECT 1 FROM cold_gc)", [], |r| r.get::<_, bool>(0))? {
            return Ok(false);
        }
        cold.try_collect_retired()?;
        Ok(true)
    }

    // The task DB and this sidecar cannot share a commit. Retry missed deletions
    // in bounded batches, even for sessions unrelated to the next search term.
    // A failed main DB lookup must never be interpreted as proof of deletion.
    pub fn reconcile_orphans(&mut self, store: &crate::storage::Store) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut cursor = i64::MIN;
        let mut removed = 0;
        loop {
            let mut ids = Vec::new();
            let mut last = None;
            {
                let mut page = tx.prepare_cached(
                    "SELECT id,session_id FROM cold_sessions WHERE id>=?1 ORDER BY id LIMIT ?2",
                )?;
                let mut rows = page.query(params![
                    cursor,
                    i64::try_from(crate::storage::MAX_MISSING_IDS)?
                ])?;
                while let Some(row) = rows.next()? {
                    last = Some(row.get::<_, i64>(0)?);
                    ids.push(row.get::<_, String>(1)?);
                }
            }
            if ids.is_empty() {
                break;
            }
            let mut missing = store.missing_sessions(&ids)?;
            // Older seals may predate the team ownership guard. Purge those
            // descendants too. UNION terminates even on a cyclic team graph.
            let mut owners = store.db.prepare_cached(
                "WITH RECURSIVE ancestry(leaf,ancestor) AS (
                    SELECT value,value FROM json_each(?1)
                    UNION
                    SELECT a.leaf,w.parent_session_id FROM ancestry a
                    JOIN architect_workers w ON w.session_id=a.ancestor
                 )
                 SELECT DISTINCT leaf FROM ancestry a
                 WHERE EXISTS(SELECT 1 FROM bot_threads WHERE session_id=a.ancestor)
                    OR EXISTS(SELECT 1 FROM bot_detached_threads WHERE session_id=a.ancestor)",
            )?;
            let private =
                owners.query_map([serde_json::to_string(&ids)?], |r| r.get::<_, String>(0))?;
            for id in private {
                missing.push(id?);
            }
            if !missing.is_empty() {
                // The FK and cold_delete trigger remove slabs and FTS rows atomically.
                removed += tx.execute(
                    "DELETE FROM cold_sessions WHERE session_id IN (SELECT value FROM json_each(?1))",
                    [serde_json::to_string(&missing)?],
                )?;
            }
            let Some(next) = last.and_then(|id| id.checked_add(1)) else {
                break;
            };
            cursor = next;
        }
        if removed > 0 {
            // Merge contentless-delete tombstones out of the inverted index.
            tx.execute("INSERT INTO cold_fts(cold_fts) VALUES('optimize')", [])?;
        }
        tx.commit()?;
        self.collect_retired();
        Ok(())
    }

    #[cfg(test)]
    pub fn seal(&mut self, fence: &Fence, payload: &[u8], summaries: &[Summary<'_>]) -> Result<()> {
        let mut summary = String::new();
        for row in summaries {
            row.append_to(&mut summary)?;
        }
        self.seal_document(fence, payload, &summary)
    }

    /// A seal is immutable. A duplicate session fails without clobbering data.
    pub fn seal_document(&mut self, fence: &Fence, payload: &[u8], summary: &str) -> Result<()> {
        if fence.kind != FenceKind::Seal {
            return Err("expected a seal fence".into());
        }
        if payload.len() > MAX_SESSION_BYTES || summary.len() > MAX_SESSION_BYTES {
            return Err("cold session too large".into());
        }
        let result = self.try_seal(&fence.world.0, payload, summary, false);
        if result.is_err() && !payload.is_empty() {
            // The writer and SQL transaction must both be dropped before GC.
            self.collect_retired();
        }
        result
    }

    /// Reseal a session. An identical document is a no-op that touches neither
    /// Strata nor cold_gc. A changed one replaces every row in one transaction.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn replace_document(&mut self, fence: &Fence, payload: &[u8], summary: &str) -> Result<()> {
        if fence.kind != FenceKind::Seal {
            return Err("expected a seal fence".into());
        }
        if payload.len() > MAX_SESSION_BYTES || summary.len() > MAX_SESSION_BYTES {
            return Err("cold session too large".into());
        }
        if self.unchanged(&fence.world.0, payload, summary)? {
            return Ok(());
        }
        let result = self.try_seal(&fence.world.0, payload, summary, true);
        if result.is_ok() || !payload.is_empty() {
            self.collect_retired();
        }
        result
    }

    // Ordered SHA-256 frame IDs identify the payload. The contentless FTS row
    // keeps no text, so compare its token instances with a tokenized probe.
    fn unchanged(&self, session: &str, payload: &[u8], summary: &str) -> Result<bool> {
        let tx = self.0.unchecked_transaction()?;
        let Some((id, len)) = tx.query_row(
            "SELECT id,byte_len FROM cold_sessions WHERE session_id=?1",
            [session],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        ).optional()? else {
            return Ok(false);
        };
        if usize::try_from(len)? != payload.len() {
            return Ok(false);
        }
        {
            let mut expected = frame_ids(payload);
            let mut query = tx.prepare(
                "SELECT seq,frame FROM cold_frames WHERE session_id=?1 ORDER BY seq",
            )?;
            let mut rows = query.query([session])?;
            let mut seq = 0i64;
            while let Some(row) = rows.next()? {
                let frame = row.get_ref(1)?.as_blob()?;
                if row.get::<_, i64>(0)? != seq || expected.next().is_none_or(|id| frame != id) {
                    return Ok(false);
                }
                seq += 1;
            }
            if expected.next().is_some() {
                return Ok(false);
            }
        }
        let _probe = budget(self.2, summary.len())?;
        tx.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS temp.cold_probe USING fts5(
                summary, content='', contentless_delete=1, tokenize='unicode61', prefix='2 3'
            );
            CREATE VIRTUAL TABLE IF NOT EXISTS temp.cold_probe_terms USING fts5vocab(temp, cold_probe, instance);
            CREATE VIRTUAL TABLE IF NOT EXISTS temp.cold_terms USING fts5vocab(main, cold_fts, instance);
            INSERT INTO temp.cold_probe(cold_probe) VALUES('delete-all');",
        )?;
        tx.execute("INSERT INTO temp.cold_probe(rowid,summary) VALUES(1,?1)", [summary])?;
        let same = same_tokens(&tx, id);
        tx.execute("INSERT INTO temp.cold_probe(cold_probe) VALUES('delete-all')", [])?;
        let same = same?;
        tx.commit()?;
        Ok(same)
    }

    fn try_seal(&mut self, session: &str, payload: &[u8], summary: &str, replace: bool) -> Result<()> {
        // Indexing the summary into cold_fts. Admitted before any intent or row.
        let _index = budget(self.2, summary.len())?;
        let tx = if payload.is_empty() {
            self.0.transaction()?
        } else {
            loop {
                // Autocommit a distinct intent before publication. Positive key
                // 1 belongs to deletes. Only the seal's commit retires its key,
                // so rollback or a crash leaves a durable sweep request.
                self.0.execute("INSERT INTO cold_gc VALUES(-abs(random()))", [])?;
                let intent = self.0.last_insert_rowid();
                let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                if tx.execute("DELETE FROM cold_gc WHERE pending=?1", [intent])? == 1 {
                    break tx;
                }
                // A collector swept our intent before BEGIN. Re-arm it before
                // writing anything, now that the previous sweep has finished.
            }
        };
        // Cascades retire old frames (cold_retire) and purge the old FTS terms.
        if replace && tx.execute("DELETE FROM cold_sessions WHERE session_id=?1", [session])? != 0 {
            tx.execute("INSERT INTO cold_fts(cold_fts) VALUES('optimize')", [])?;
        }
        tx.execute(
            "INSERT INTO cold_sessions(session_id,byte_len) VALUES(?1,?2)",
            params![session, i64::try_from(payload.len())?],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut insert = tx.prepare(
                "INSERT INTO cold_segments(session_id,seq,codec,payload) VALUES(?1,?2,?3,?4)",
            )?;
            for (seq, slab) in payload.chunks(SLAB).enumerate() {
                let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(slab)?;
                insert.execute(params![
                    session,
                    i64::try_from(seq)?,
                    ZLIB,
                    encoder.finish()?
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO cold_fts(rowid,summary) VALUES(?1,?2)",
            params![id, summary],
        )?;
        // Publish only after duplicate and SQL validation. Keep ordered
        // references (including repeats) in the same transaction as the seal.
        if !payload.is_empty() {
            let mut archive = Strata::open(&self.1)?;
            let mut insert = tx.prepare(
                "INSERT INTO cold_frames(session_id,seq,frame) VALUES(?1,?2,?3)",
            )?;
            let mut seq = 0i64;
            for chunk in payload.chunks(MAX_PAYLOAD) {
                for frame in archive.put(Kind::ToolJson, chunk)? {
                    insert.execute(params![session, seq, frame.as_slice()])?;
                    seq += 1;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn load(&self, session: &str) -> Result<Vec<u8>> {
        let tx = self.0.unchecked_transaction()?;
        let (result, _lease) = read_payload(&tx, session, self.2)?;
        tx.commit()?;
        Ok(result)
    }

    /// Literal phrase with a prefix match on its last token. Rank ties are stable.
    pub fn search(&self, phrase: &str, limit: u32) -> Result<Vec<String>> {
        if phrase.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let term = format!("\"{}\"*", phrase.replace('"', "\"\""));
        let mut query = self.0.prepare(
            "SELECT session_id FROM cold_fts JOIN cold_sessions s
            ON s.id=cold_fts.rowid WHERE cold_fts MATCH ?1
            ORDER BY bm25(cold_fts), session_id LIMIT ?2",
        )?;
        let hits = query.query_map(params![term, limit], |r| r.get(0))?;
        Ok(hits.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete(&mut self, session: &str) -> Result<bool> {
        Ok(self.delete_many(&[session.to_owned()])? != 0)
    }

    pub fn delete_many(&mut self, sessions: &[String]) -> Result<usize> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "DELETE FROM cold_sessions WHERE session_id IN (SELECT value FROM json_each(?1))",
            [serde_json::to_string(sessions)?],
        )?;
        if changed != 0 {
            tx.execute("INSERT INTO cold_fts(cold_fts) VALUES('optimize')", [])?;
        }
        tx.commit()?;
        self.collect_retired();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loom::ir::WorldId;
    use std::fs;

    fn fence(name: &str) -> Fence {
        Fence {
            world: WorldId(name.into()),
            frontier: Default::default(),
            kind: FenceKind::Seal,
            required_observations: vec![],
        }
    }

    fn scratch() -> PathBuf {
        let root = std::env::temp_dir().join(format!("cold-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        root
    }

    fn objects(dir: &Path) -> HashSet<PathBuf> {
        fs::read_dir(dir).unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "frame" || ext == "xor"))
            .collect()
    }

    fn pending(cold: &ColdStrata) -> i64 {
        cold.0.query_row("SELECT count(*) FROM cold_gc", [], |r| r.get(0)).unwrap()
    }

    fn frames(cold: &ColdStrata, session: &str) -> Vec<Id> {
        let mut query = cold.0.prepare("SELECT frame FROM cold_frames WHERE session_id=?1 ORDER BY seq").unwrap();
        query.query_map([session], |r| r.get(0)).unwrap().map(|id| id.unwrap()).collect()
    }

    #[test]
    fn delete_after_root_fallback_republishes_live_sessions_and_drains_gc() {
        let root = scratch();
        let mut cold = ColdStrata::open(&root).unwrap();
        let dir = cold.1.clone();
        cold.seal_document(&fence("a"), b"alpha transcript", "alpha").unwrap();
        let only_a = objects(&dir);
        cold.seal_document(&fence("b"), b"beta transcript", "beta").unwrap();
        let only_b: HashSet<_> = objects(&dir).difference(&only_a).cloned().collect();
        assert_eq!((only_a.len(), only_b.len()), (2, 2));
        let (a, b) = (frames(&cold, "a")[0], frames(&cold, "b")[0]);
        drop(cold);
        // Generation 2 (B's seal) is the newest root. Tear it so recovery
        // falls back to generation 1, which has never heard of B.
        let newest = fs::OpenOptions::new().write(true).open(dir.join("root.a")).unwrap();
        newest.set_len(10).unwrap();
        drop(newest);
        let archive = Strata::open_existing(&dir).unwrap();
        assert!(archive.has_frame(a) && !archive.has_frame(b));
        drop(archive);

        let mut cold = ColdStrata::open(&root).unwrap();
        assert_eq!(cold.delete_many(&["a".to_owned()]).unwrap(), 1);
        cold.try_collect_retired().unwrap();
        assert!(!ColdStrata::drain_pending_gc(&root).unwrap());
        assert_eq!(pending(&cold), 0);
        assert_eq!(objects(&dir), only_b);
        let archive = Strata::open_existing(&dir).unwrap();
        archive.check_roots(&HashSet::from([b]));
        assert_eq!(archive.get(b).unwrap(), b"beta transcript");
        assert!(archive.get(a).is_err());
        drop(archive);
        assert_eq!(cold.load("b").unwrap(), b"beta transcript");
        assert_eq!(cold.search("beta", 5).unwrap(), ["b"]);
        assert!(cold.search("alpha", 5).unwrap().is_empty());
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replace_document_refreshes_changes_and_skips_identical_reseals() {
        let root = scratch();
        let mut cold = ColdStrata::open(&root).unwrap();
        let dir = cold.1.clone();
        let roots = || ["root.a", "root.b"].map(|name| fs::read(dir.join(name)).ok());
        let old = vec![3; SLAB + 9];
        cold.replace_document(&fence("s"), &old, "first café words").unwrap();
        assert_eq!(cold.load("s").unwrap(), old);
        let state = (roots(), objects(&dir));
        // Identical reseals may not write to cold_gc, Strata or any SQL row.
        cold.0.execute_batch(
            "CREATE TEMP TRIGGER no_gc BEFORE INSERT ON main.cold_gc BEGIN SELECT RAISE(ABORT, 'gc'); END;
             CREATE TEMP TRIGGER no_drop BEFORE DELETE ON main.cold_sessions BEGIN SELECT RAISE(ABORT, 'drop'); END;",
        ).unwrap();
        for _ in 0..2 {
            cold.replace_document(&fence("s"), &old, "first café words").unwrap();
        }
        assert_eq!((roots(), objects(&dir)), state);
        assert_eq!(pending(&cold), 0);
        // The same tokens in another order, a different count or an extra
        // word are all changes, even with an identical payload.
        for summary in ["words café first", "first café", "first café words more"] {
            assert!(cold.unchanged("s", &old, "first café words").unwrap());
            assert!(!cold.unchanged("s", &old, summary).unwrap());
        }
        assert!(!cold.unchanged("s", &old[1..], "first café words").unwrap());
        cold.0.execute_batch("DROP TRIGGER no_gc; DROP TRIGGER no_drop;").unwrap();

        cold.replace_document(&fence("s"), &old, "renamed summary").unwrap();
        assert!(cold.search("first", 5).unwrap().is_empty());
        assert_eq!(cold.search("renamed", 5).unwrap(), ["s"]);
        assert_eq!((roots(), objects(&dir)).1, state.1);
        assert_eq!(pending(&cold), 0);

        let new = b"replacement transcript".to_vec();
        cold.replace_document(&fence("s"), &new, "replacement").unwrap();
        assert_eq!(cold.load("s").unwrap(), new);
        assert!(cold.search("renamed", 5).unwrap().is_empty());
        assert_eq!(cold.search("replace", 5).unwrap(), ["s"]);
        assert_eq!(pending(&cold), 0);
        let live = frames(&cold, "s");
        assert_eq!(live.len(), 1);
        Strata::open_existing(&dir).unwrap().check_roots(&live.iter().copied().collect());
        assert_eq!(objects(&dir).len(), 2);
        let state = (roots(), objects(&dir));
        cold.replace_document(&fence("s"), &new, "replacement").unwrap();
        assert_eq!((roots(), objects(&dir)), state);
        assert_eq!(pending(&cold), 0);
        // seal_document stays immutable.
        assert!(cold.seal_document(&fence("s"), b"other", "other").is_err());
        assert_eq!(cold.load("s").unwrap(), new);
        cold.replace_document(&fence("s"), b"", "").unwrap();
        assert!(cold.load("s").unwrap().is_empty());
        assert!(cold.unchanged("s", b"", "").unwrap());
        assert_eq!(pending(&cold), 0);
        assert_eq!(objects(&dir).len(), 0);
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn drain_pending_gc_reclaims_an_aborted_seal_after_restart() {
        let root = scratch();
        assert!(!ColdStrata::drain_pending_gc(&root).unwrap());
        assert!(!root.join("kingcode-cold.sqlite3").exists());
        let mut cold = ColdStrata::open(&root).unwrap();
        cold.seal_document(&fence("kept"), b"kept", "kept").unwrap();
        let dir = cold.1.clone();
        let before = objects(&dir);
        cold.0.execute_batch(
            "CREATE TEMP TRIGGER fail_seal BEFORE INSERT ON cold_frames WHEN NEW.seq=1
             BEGIN SELECT RAISE(ABORT, 'forced frame abort'); END;",
        ).unwrap();
        // Simulate a crash before the caller can attempt cleanup.
        let err = cold.try_seal("aborted", &vec![9; SLAB + 1], "aborted", false).unwrap_err();
        assert!(err.to_string().contains("forced frame abort"));
        assert_eq!(objects(&dir).len(), before.len() + 3);
        assert_eq!(pending(&cold), 1);
        drop(cold);
        assert!(ColdStrata::drain_pending_gc(&root).unwrap());
        assert_eq!(objects(&dir), before);
        assert!(!ColdStrata::drain_pending_gc(&root).unwrap());
        let cold = ColdStrata::open(&root).unwrap();
        assert_eq!(pending(&cold), 0);
        let kept = frames(&cold, "kept");
        Strata::open_existing(&dir).unwrap().check_roots(&kept.into_iter().collect());
        assert_eq!(cold.load("kept").unwrap(), b"kept");
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cold_database_exists_refuses_symlink_and_hardlink() {
        let root = scratch();
        drop(ColdStrata::open(&root).unwrap());
        let path = root.join("kingcode-cold.sqlite3");
        assert!(cold_database_exists(&path).unwrap());
        let alias = root.join("alias.sqlite3");
        fs::hard_link(&path, &alias).unwrap();
        assert!(cold_database_exists(&path).is_err());
        assert!(ColdStrata::open(&root).is_err());
        fs::remove_file(&alias).unwrap();
        assert!(cold_database_exists(&path).unwrap());
        drop(ColdStrata::open(&root).unwrap());
        #[cfg(unix)]
        {
            let other = scratch();
            fs::rename(&path, other.join("kingcode-cold.sqlite3")).unwrap();
            std::os::unix::fs::symlink(other.join("kingcode-cold.sqlite3"), &path).unwrap();
            assert!(cold_database_exists(&path).is_err());
            assert!(ColdStrata::open(&root).is_err());
            fs::remove_dir_all(other).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn open_rejects_linked_cold_databases() {
        let root = scratch();
        drop(ColdStrata::open(&root).unwrap());
        let path = root.join("kingcode-cold.sqlite3");
        let alias = root.join("alias.sqlite3");
        fs::hard_link(&path, &alias).unwrap();
        assert!(ColdStrata::open(&root).is_err());
        assert!(ColdStrata::drain_pending_gc(&root).is_err());
        fs::remove_file(&alias).unwrap();
        drop(ColdStrata::open(&root).unwrap());
        #[cfg(unix)]
        {
            let other = scratch();
            fs::rename(&path, other.join("kingcode-cold.sqlite3")).unwrap();
            std::os::unix::fs::symlink(other.join("kingcode-cold.sqlite3"), &path).unwrap();
            assert!(ColdStrata::open(&root).is_err());
            fs::remove_dir_all(other).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn open_refuses_shared_modes_and_resolves_symlinked_ancestors() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let chmod = |path: &Path, bits| {
            fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
        };
        let root = scratch();
        let path = root.join("kingcode-cold.sqlite3");
        drop(ColdStrata::open(&root).unwrap());
        assert_eq!(mode(&path), 0o600);
        chmod(&path, 0o660);
        let denied = cold_database_exists(&path).unwrap_err();
        assert_eq!(denied.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(ColdStrata::open(&root).is_err());
        assert!(ColdStrata::drain_pending_gc(&root).is_err());
        // Refused, never repaired.
        assert_eq!(mode(&path), 0o660);
        chmod(&path, 0o600);
        chmod(&root, 0o777);
        assert!(ColdStrata::open(&root).is_err());
        chmod(&root, 0o755);
        // A link above the database is resolved, not refused by NOFOLLOW.
        let alias = std::env::temp_dir().join(format!("cold-alias-{}", uuid::Uuid::new_v4()));
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let mut cold = ColdStrata::open(&alias).unwrap();
        cold.seal_document(&fence("a"), b"alpha", "alpha").unwrap();
        assert_eq!(cold.load("a").unwrap(), b"alpha");
        drop(cold);
        fs::remove_file(alias).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn open_read_only_refuses_linked_shared_and_world_writable_cold_databases() {
        use std::os::unix::fs::PermissionsExt;
        let chmod = |path: &Path, bits| {
            fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
        };
        let root = scratch();
        let path = root.join("kingcode-cold.sqlite3");
        let mut cold = ColdStrata::open(&root).unwrap();
        cold.seal_document(&fence("a"), b"alpha", "alpha").unwrap();
        drop(cold);
        let search = || ColdStrata::open_read_only(&root).map(|cold| cold.map(|c| c.search("alpha", 4).unwrap()));
        assert_eq!(search().unwrap().unwrap(), vec!["a".to_string()]);
        let alias = root.join("alias.sqlite3");
        fs::hard_link(&path, &alias).unwrap();
        assert!(search().is_err());
        fs::remove_file(&alias).unwrap();
        chmod(&path, 0o660);
        assert!(search().is_err());
        chmod(&path, 0o600);
        chmod(&root, 0o777);
        assert!(search().is_err());
        chmod(&root, 0o755);
        assert_eq!(search().unwrap().unwrap(), vec!["a".to_string()]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seal_load_and_republish_fail_closed_when_strata_buffers_are_full() {
        // A private governor, so parallel tests never see this saturation.
        static BUDGET: MemoryGovernor = MemoryGovernor::standard();
        let root = scratch();
        let mut cold = ColdStrata::open(&root).unwrap();
        cold.2 = &BUDGET;
        let dir = cold.1.clone();
        cold.seal_document(&fence("a"), b"alpha transcript", "alpha").unwrap();
        cold.seal_document(&fence("b"), b"beta transcript", "beta").unwrap();
        let b = frames(&cold, "b")[0];
        let full = BUDGET.try_acquire(MemoryClass::StrataBuffers, 64 * 1024 * 1024).unwrap();
        let count = |cold: &ColdStrata| -> i64 {
            cold.0.query_row("SELECT count(*) FROM cold_sessions", [], |r| r.get(0)).unwrap()
        };
        let err = cold.seal_document(&fence("c"), b"gamma", "gamma").unwrap_err();
        assert!(err.to_string().contains("budget"));
        assert_eq!((count(&cold), pending(&cold)), (2, 0));
        assert!(cold.search("gamma", 5).unwrap().is_empty());
        assert!(cold.load("a").is_err());
        // Tear the newest root so b's frame must be republished from SQLite.
        fs::OpenOptions::new().write(true).open(dir.join("root.a")).unwrap().set_len(10).unwrap();
        let live = HashSet::from([b]);
        let tx = cold.0.unchecked_transaction().unwrap();
        let mut archive = Strata::open_existing(&dir).unwrap();
        assert!(!archive.has_frame(b));
        let err = republish_missing(&tx, &mut archive, &live, &BUDGET).unwrap_err();
        assert!(err.to_string().contains("budget"));
        assert!(!archive.has_frame(b));
        drop(full);
        republish_missing(&tx, &mut archive, &live, &BUDGET).unwrap();
        assert!(archive.has_frame(b));
        drop((archive, tx));
        cold.seal_document(&fence("c"), b"gamma", "gamma").unwrap();
        assert_eq!(cold.load("a").unwrap(), b"alpha transcript");
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_seal_after_strata_publish_reclaims_unreferenced_frames() {
        let root = std::env::temp_dir().join(format!("cold-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let store = crate::storage::Store::open(&root.join("tasks.db")).unwrap();
        let project = store.add_project(&root).unwrap();
        let session = || store.create_session(&project.id, "claude", "default", "ask").unwrap().id;
        let (first, second, failed) = (session(), session(), session());
        let mut cold = ColdStrata::open(&root).unwrap();
        let shared = b"shared transcript";
        for id in [&first, &second] {
            cold.seal_document(&fence(id), shared, "shared").unwrap();
        }
        let shared_id: Id = cold.0.query_row(
            "SELECT frame FROM cold_frames WHERE session_id=?1", [&first], |r| r.get(0),
        ).unwrap();
        let dir = cold.1.clone();
        let inventory = || fs::read_dir(&dir).unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "frame" || ext == "xor"))
            .collect::<HashSet<_>>();
        let before = inventory();
        assert_eq!(before.len(), 2);
        cold.0.execute_batch(
            "CREATE TEMP TRIGGER fail_seal BEFORE INSERT ON cold_frames WHEN NEW.seq=1
             BEGIN SELECT RAISE(ABORT, 'forced frame abort'); END;",
        ).unwrap();
        let payload = vec![42; 65_537];
        let err = cold.seal_document(&fence(&failed), &payload, "private").unwrap_err();
        assert!(err.to_string().contains("forced frame abort"));
        assert_eq!(inventory(), before);
        let pending = |cold: &ColdStrata| cold.0.query_row(
            "SELECT count(*) FROM cold_gc", [], |r| r.get::<_, i64>(0),
        ).unwrap();
        assert_eq!(pending(&cold), 0);
        Strata::open_existing(&dir).unwrap().check_roots(&HashSet::from([shared_id]));

        // Repeat, simulating a crash before the caller can attempt cleanup.
        let err = cold.try_seal(&failed, &payload, "private", false).unwrap_err();
        assert!(err.to_string().contains("forced frame abort"));
        assert_eq!(inventory().len(), before.len() + 3);
        drop(cold);
        let mut cold = ColdStrata::open(&root).unwrap();
        assert_eq!(pending(&cold), 1);
        cold.reconcile_orphans(&store).unwrap();
        assert_eq!(pending(&cold), 0);
        for table in ["cold_sessions", "cold_segments", "cold_frames"] {
            let count: i64 = cold.0.query_row(
                &format!("SELECT count(*) FROM {table} WHERE session_id=?1"),
                [&failed], |r| r.get(0),
            ).unwrap();
            assert_eq!(count, 0);
        }
        assert!(cold.search("private", 1).unwrap().is_empty());
        assert_eq!(inventory(), before);
        let mut archive = Strata::open_existing(&dir).unwrap();
        archive.check_roots(&HashSet::from([shared_id]));
        assert_eq!(archive.get(shared_id).unwrap(), shared);
        assert!(archive.scrub_idle().unwrap().is_none());
        assert_eq!(cold.load(&first).unwrap(), shared);
        assert_eq!(cold.load(&second).unwrap(), shared);
        drop((archive, cold, store));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bulk_delete_is_atomic_and_seals_preserve_pending_deletions() {
        let root = std::env::temp_dir().join(format!("cold-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let mut cold = ColdStrata::open(&root).unwrap();
        let ids = ["a", "b", "a", "missing"].map(String::from);
        for name in ["a", "b"] {
            cold.seal_document(&fence(name), name.as_bytes(), "retire").unwrap();
        }
        cold.0.execute_batch(
            "CREATE TEMP TRIGGER fail_delete BEFORE DELETE ON cold_sessions WHEN OLD.session_id='b'
             BEGIN SELECT RAISE(ABORT, 'forced delete abort'); END;",
        ).unwrap();
        assert!(cold.delete_many(&ids).is_err());
        assert_eq!(cold.search("retire", 5).unwrap(), ["a", "b"]);
        cold.0.execute_batch("DROP TRIGGER fail_delete").unwrap();
        let archive = Strata::open_existing(&cold.1).unwrap();
        assert_eq!(cold.delete_many(&ids).unwrap(), 2);
        drop(archive);
        cold.seal_document(&fence("c"), b"c", "keep").unwrap();
        let pending: i64 = cold.0.query_row("SELECT pending FROM cold_gc", [], |r| r.get(0)).unwrap();
        assert_eq!(pending, 1);
        assert_eq!(cold.delete_many(&ids).unwrap(), 0);
        assert!(cold.search("retire", 5).unwrap().is_empty());
        let kept: Id = cold.0.query_row("SELECT frame FROM cold_frames", [], |r| r.get(0)).unwrap();
        Strata::open_existing(&cold.1).unwrap().check_roots(&HashSet::from([kept]));
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn seal_publishes_repairable_stripes_and_delete_preserves_shared_members() {
        let root = std::env::temp_dir().join(format!("cold-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("kingcode.sqlite3.strata");
        assert_eq!(strata_dir(&root.join("other.db")), root.join("other.db.strata"));
        let mut cold = ColdStrata::open(&root).unwrap();
        cold.seal_document(&fence("empty"), b"", "").unwrap();
        assert!(!dir.exists());
        let shared = vec![7; SLAB];
        let mut payload = shared.clone();
        payload.extend_from_slice(b"private");
        cold.seal_document(&fence("first"), &payload, "first").unwrap();
        cold.seal_document(&fence("second"), &shared, "second").unwrap();
        let frame = |seq| cold.0.query_row(
            "SELECT frame FROM cold_frames WHERE session_id='first' AND seq=?1",
            [seq], |row| row.get::<_, Id>(0),
        ).unwrap();
        let (a, b) = (frame(0), frame(1));
        let path = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path())
            .find(|p| p.extension().is_some_and(|s| s == "frame")).unwrap();
        let wire = fs::read(&path).unwrap();
        fs::write(&path, b"broken").unwrap();
        let mut archive = Strata::open_existing(&dir).unwrap();
        assert_eq!(archive.scrub_idle().unwrap().unwrap().path, path);
        assert_eq!(fs::read(&path).unwrap(), wire);
        assert_eq!(archive.get(a).unwrap(), shared);
        assert_eq!(archive.get(b).unwrap(), b"private");
        drop(archive);
        assert!(cold.delete("first").unwrap());
        let mut archive = Strata::open_existing(&dir).unwrap();
        assert!(archive.get(b).is_err());
        assert_eq!(archive.get(a).unwrap(), shared);
        assert!(archive.scrub_idle().unwrap().is_none());
        // A concurrent scrub cannot keep stale references or prevent deletion.
        assert!(cold.delete("second").unwrap());
        let count = |table: &str| cold.0.query_row(
            &format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0),
        ).unwrap();
        assert_eq!(count("cold_frames"), 0);
        assert_eq!(count("cold_gc"), 1);
        drop(archive);
        assert!(!cold.delete("second").unwrap());
        assert!(fs::read_dir(&dir).unwrap().all(|entry| {
            let path = entry.unwrap().path();
            matches!(path.file_name().unwrap().to_str(), Some("root.a" | "root.b" | "writer.lock"))
        }));
        drop(cold);
        fs::remove_dir_all(root).unwrap();
    }
}
