//! A separate database, one searchable document per sealed session. A single
//! indexed DELETE removes its FTS row and cascades to its contiguous slabs.
use super::ir::{Fence, FenceKind};
use flate2::{write::ZlibEncoder, Compression};
#[cfg(test)]
use flate2::{Decompress, FlushDecompress, Status};
use rusqlite::{params, Connection};
use std::{error::Error, io::Write, path::Path};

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

pub struct ColdStrata(Connection);

impl ColdStrata {
    pub fn open(root: &Path) -> Result<Self> {
        let db = Connection::open(root.join("kingcode-cold.sqlite3"))?;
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
            CREATE VIRTUAL TABLE IF NOT EXISTS cold_fts USING fts5(
                summary, content='', contentless_delete=1, tokenize='unicode61', prefix='2 3'
            );
            CREATE TRIGGER IF NOT EXISTS cold_delete AFTER DELETE ON cold_sessions BEGIN
                DELETE FROM cold_fts WHERE rowid=old.id;
            END;
            COMMIT;",
        )?;
        Ok(Self(db))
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
        let session = &fence.world.0;
        let tx = self.0.transaction()?;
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
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn load(&self, session: &str) -> Result<Vec<u8>> {
        let tx = self.0.unchecked_transaction()?;
        let len: i64 = tx.query_row(
            "SELECT byte_len FROM cold_sessions WHERE session_id=?1",
            [session],
            |r| r.get(0),
        )?;
        let len = usize::try_from(len)?;
        if len > MAX_SESSION_BYTES {
            return Err("cold session too large".into());
        }
        let mut result = Vec::new();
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
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute("DELETE FROM cold_sessions WHERE session_id=?1", [session])?;
        if changed != 0 {
            tx.execute("INSERT INTO cold_fts(cold_fts) VALUES('optimize')", [])?;
        }
        tx.commit()?;
        Ok(changed != 0)
    }
}
