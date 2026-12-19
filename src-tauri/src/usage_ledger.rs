//! Estimated API cost from the agents' own local session logs (Claude Code
//! project logs, Codex rollouts and Pi session logs) and OpenCode's local
//! database. Files are read only when Agent usage is
//! opened; token counts are cached per file so later opens only read what was
//! appended. Nothing leaves the machine except the public price-list request.
//!
//! The parsed cache is saved at most once a minute and dropped from memory after
//! ten idle minutes (reloaded from its file on demand). It is derived from the logs
//! alone: a change not yet saved at quit is simply read again from the saved
//! offsets at the next scan, so no exit hook is needed.

mod opencode;
mod parse;
mod pricing;
#[cfg(test)]
mod tests;

use flate2::{bufread::DeflateDecoder, write::DeflateEncoder, Compression};
use parse::{CodexState, Record};
pub(crate) use parse::unix_seconds;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};
use tauri::Manager;

const HISTORY_DAYS: i64 = 366;
const RESULT_TTL_MS: i64 = 60_000;
const CACHE_VERSION: u32 = 1;
const MAX_ENTRY_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_CACHE_BYTES: usize = 256 * 1024 * 1024;
/// Cache saves are coalesced to at most one per this interval.
const SAVE_EVERY_MS: i64 = 60_000;
/// An unused cache is dropped from memory after this long.
const IDLE_DROP_MS: i64 = 600_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Agent {
    Claude,
    Codex,
    Pi,
    Opencode,
}

/// Parsed token counts for one log file, with where to resume once it grows.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct FileEntry {
    agent: Option<Agent>,
    length: u64,
    modified: i64,
    offset: u64,
    session: bool,
    #[serde(default)]
    codex: CodexState,
    records: Vec<Record>,
}

/// The legacy JSON snapshot, also the input to both aggregation paths.
#[derive(Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    files: HashMap<String, FileEntry>,
}

/// Track changes since the last committed transaction independently of the
/// snapshot. A path can move between sets as logs disappear and reappear.
#[derive(Default)]
struct LedgerCache {
    snapshot: Cache,
    dirty_paths: HashSet<String>,
    removed_paths: HashSet<String>,
    prune_unseen: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelInfo {
    provider: Agent,
    name: String,
    priced: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionSpan {
    provider: Agent,
    first: i64,
    last: i64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pricing {
    source: pricing::Source,
    fetched_at: Option<i64>,
}

/// `[unixHour, modelIndex, input, cacheRead, cacheWrite, output, costUsd, savingsUsd]`
type Row = (i64, usize, u64, u64, u64, u64, Option<f64>, f64);
/// Token and dollar sums for one hour of one model, grouped by whether OpenCode logged a cost.
type Sums = (u64, u64, u64, u64, f64, f64);

/// Rows are `[unixHour, modelIndex, input, cacheRead, cacheWrite, output, costUsd, savingsUsd]`;
/// the UI groups hours into local calendar days.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ledger {
    scanned_at: i64,
    pricing: Pricing,
    sources: Vec<Agent>,
    models: Vec<ModelInfo>,
    rows: Vec<Row>,
    sessions: Vec<SessionSpan>,
}

/// Claude Code `projects` folders across every configuration location.
pub(crate) fn claude_roots() -> Vec<PathBuf> {
    roots(Agent::Claude)
}

/// Log roots per agent, in scan order.
type Roots = Vec<(Agent, Vec<PathBuf>)>;

fn agent_roots() -> Roots {
    [Agent::Claude, Agent::Codex, Agent::Pi].into_iter().map(|agent| (agent, roots(agent))).collect()
}

fn roots(agent: Agent) -> Vec<PathBuf> {
    let home = crate::agent_usage_providers::home();
    let mut roots: Vec<PathBuf> = match agent {
        Agent::Claude => {
            let mut dirs: Vec<PathBuf> = crate::agent_usage::claude_config_dir().into_iter().collect();
            dirs.extend(home.map(|home| home.join(".config").join("claude")));
            dirs.into_iter().map(|dir| dir.join("projects")).collect()
        }
        Agent::Codex => {
            let base = std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .or_else(|| home.map(|home| home.join(".codex")));
            base.into_iter().flat_map(|base| [base.join("sessions"), base.join("archived_sessions")]).collect()
        }
        Agent::Pi => {
            pi_root(home.as_deref(), |name| std::env::var_os(name)).into_iter().collect()
        }
        // OpenCode's usage comes from its database, not from log files.
        Agent::Opencode => Vec::new(),
    };
    roots.dedup();
    roots
}

fn pi_root(home: Option<&Path>, read: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let absolute = |name: &str| {
        let path = PathBuf::from(read(name)?);
        let path = match path.strip_prefix("~") {
            Ok(suffix) => home?.join(suffix),
            Err(_) => path,
        };
        path.is_absolute().then_some(path)
    };
    absolute("PI_CODING_AGENT_SESSION_DIR")
        .or_else(|| absolute("PI_CODING_AGENT_DIR").map(|dir| dir.join("sessions")))
        .or_else(|| home.map(|home| home.join(".pi").join("agent").join("sessions")))
}

fn modified_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// `.jsonl` files changed within the history window whose path passes `keep`, without
/// following links. Names are filtered before the stat, so a narrow `keep` stays cheap.
fn log_files(root: &Path, since_ms: i64, keep: &dyn Fn(&Path) -> bool, output: &mut Vec<(PathBuf, std::fs::Metadata)>) -> bool {
    let mut complete = true;
    let mut pending = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = pending.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else { complete = false; continue };
            let Ok(kind) = entry.file_type() else { complete = false; continue };
            let path = entry.path();
            if kind.is_dir() && depth < 8 {
                pending.push((path, depth + 1));
            } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") && keep(&path) {
                let Ok(metadata) = entry.metadata() else { complete = false; continue };
                if modified_ms(&metadata) >= since_ms {
                    output.push((path, metadata));
                }
            }
        }
    }
    complete
}

/// Reads complete lines from `entry.offset`, so an appended log resumes where it
/// stopped and a line still being written is read next time.
fn read_file(path: &Path, agent: Agent, entry: &mut FileEntry) -> std::io::Result<()> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(entry.offset))?;
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            break;
        }
        entry.offset += read as u64;
        let Ok(text) = std::str::from_utf8(&line) else { continue };
        match agent {
            Agent::Claude => entry.records.extend(parse::claude_line(text)),
            Agent::Codex => {
                if let Some(record) = parse::codex_line(text, &mut entry.codex) {
                    parse::merge_hourly(&mut entry.records, record);
                }
            }
            Agent::Pi => entry.records.extend(parse::pi_line(text)),
            // OpenCode's rows come from its database, so no log file names it.
            Agent::Opencode => {}
        }
    }
    Ok(())
}

/// Brings one log file's entry up to date; returns whether it changed.
fn refresh_entry(cache: &mut LedgerCache, key: &str, path: &Path, metadata: &std::fs::Metadata, agent: Agent) -> bool {
    let (length, modified) = (metadata.len(), modified_ms(metadata));
    let files = &mut cache.snapshot.files;
    if files.get(key).is_some_and(|entry| entry.agent == Some(agent) && entry.length == length && entry.modified == modified) {
        return false;
    }
    let entry = files.entry(key.to_owned()).or_default();
    cache.removed_paths.remove(key);
    cache.dirty_paths.insert(key.to_owned());
    // Logs are append-only; anything else (truncated, replaced, first sight) is read from the start.
    if entry.agent != Some(agent) || length < entry.offset {
        *entry = FileEntry {
            agent: Some(agent),
            session: !matches!(agent, Agent::Claude)
                || !path.components().any(|part| part.as_os_str() == "subagents"),
            ..FileEntry::default()
        };
    }
    if read_file(path, agent, entry).is_err() {
        *entry = FileEntry::default();
        return true;
    }
    entry.length = length;
    entry.modified = modified;
    true
}

/// Brings the cache entries of every log file passing `keep` up to date with the
/// logs on disk and forgets those whose files are gone; returns whether it changed.
fn refresh_matching(cache: &mut LedgerCache, roots: &Roots, since_ms: i64, full: bool, keep: &dyn Fn(Agent, &Path) -> bool) -> bool {
    let mut complete = true;
    let mut changed = false;
    let mut seen = HashSet::new();
    for (agent, dirs) in roots {
        let mut files = Vec::new();
        for root in dirs {
            complete &= log_files(root, since_ms, &|path| keep(*agent, path), &mut files);
        }
        for (path, metadata) in files {
            let key = path.to_string_lossy().into_owned();
            changed |= refresh_entry(cache, &key, &path, &metadata, *agent);
            seen.insert(key);
        }
    }
    if !complete {
        return changed;
    }
    cache.prune_unseen |= full;
    cache.snapshot.files.retain(|path, entry| {
        if seen.contains(path) || entry.agent.is_some_and(|agent| !keep(agent, Path::new(path))) {
            return true;
        }
        cache.dirty_paths.remove(path);
        cache.removed_paths.insert(path.clone());
        changed = true;
        false
    });
    changed
}

impl LedgerCache {
    fn refresh_cache(&mut self, roots: &Roots, since_ms: i64) -> bool {
        refresh_matching(self, roots, since_ms, true, &|_, _| true)
    }

    /// Read and forget only the log files of `links`. Walk every root so a rollout
    /// moved to `archived_sessions` or a second log of the same session is never missed.
    fn refresh_linked(&mut self, roots: &Roots, links: &[String], since_ms: i64) -> bool {
        refresh_matching(self, roots, since_ms, false, &|agent, path| links.iter().any(|link| file_belongs_to(link, agent, path)))
    }
}

/// Adds one record to its hour's row and cost, registering its model once.
fn add_record(
    models: &mut Vec<ModelInfo>,
    model_index: &mut HashMap<(Agent, String), usize>,
    rows: &mut HashMap<(i64, usize, bool), Sums>,
    book: &pricing::PriceBook,
    agent: Agent,
    record: &Record,
) {
    let name = record.model.as_str();
    let index = *model_index.entry((agent, name.to_string())).or_insert_with(|| {
        let priced = agent != Agent::Opencode && book.find(name).is_some();
        models.push(ModelInfo { provider: agent, name: name.to_string(), priced });
        models.len() - 1
    });
    // A logged price, including zero, is evidence of cost. OpenCode supplies its own prices.
    models[index].priced |= record.logged_cost.is_some();
    let (cost, savings) = match record.logged_cost {
        Some(cost) => (cost, 0.0),
        None if agent == Agent::Opencode => (0.0, 0.0),
        None => book.cost(record).unwrap_or((0.0, 0.0)),
    };
    let cost_unknown = agent == Agent::Opencode && record.logged_cost.is_none();
    let row = rows.entry((record.hour, index, cost_unknown)).or_default();
    row.0 += record.input;
    row.1 += record.cache_read;
    row.2 += record.cache_write + record.cache_write_1h;
    row.3 += record.output;
    row.4 += cost;
    row.5 += savings;
}

fn aggregate(cache: &Cache, book: &pricing::PriceBook, since_hour: i64, scanned_at: i64, local: Option<opencode::Scan>) -> Ledger {
    let mut models: Vec<ModelInfo> = Vec::new();
    let mut model_index: HashMap<(Agent, String), usize> = HashMap::new();
    let mut rows: HashMap<(i64, usize, bool), Sums> = HashMap::new();
    let mut replies = HashSet::new();
    let mut sessions = Vec::new();
    let mut sources: HashSet<Agent> = HashSet::new();
    let mut paths: Vec<&String> = cache.files.keys().collect();
    paths.sort();
    for path in paths {
        let entry = &cache.files[path];
        let Some(agent) = entry.agent else { continue };
        sources.insert(agent);
        let mut span: Option<(i64, i64)> = None;
        for record in entry.records.iter().filter(|record| record.hour >= since_hour) {
            if record.key.is_some_and(|key| !replies.insert(key)) {
                continue;
            }
            add_record(&mut models, &mut model_index, &mut rows, book, agent, record);
            span = Some(span.map_or((record.hour, record.hour), |(first, last)| (first.min(record.hour), last.max(record.hour))));
        }
        if let (true, Some((first, last))) = (entry.session, span) {
            sessions.push(SessionSpan { provider: agent, first, last });
        }
    }
    // OpenCode's rows already cover only the history window.
    if let Some(scan) = local {
        sources.insert(Agent::Opencode);
        for record in &scan.records {
            add_record(&mut models, &mut model_index, &mut rows, book, Agent::Opencode, record);
        }
        sessions.extend(scan.spans.into_iter().map(|(first, last)| SessionSpan { provider: Agent::Opencode, first, last }));
    }
    let mut rows: Vec<_> = rows
        .into_iter()
        .map(|((hour, model, cost_unknown), (input, read, write, output, cost, savings))| {
            (hour, model, input, read, write, output, (!cost_unknown).then_some(cost), savings)
        })
        .collect();
    rows.sort_by_key(|row| (row.0, row.1, row.6.is_none()));
    let mut sources: Vec<Agent> = sources.into_iter().collect();
    sources.sort_by_key(|agent| *agent as u8);
    Ledger {
        scanned_at,
        pricing: Pricing { source: book.source, fetched_at: book.fetched_at },
        sources,
        models,
        rows,
        sessions,
    }
}

type CacheResult<T> = Result<T, Box<dyn std::error::Error>>;

fn open_cache(path: &Path) -> CacheResult<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_millis(2000))?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         CREATE TABLE IF NOT EXISTS ledger_meta(key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE IF NOT EXISTS ledger_files(
             path TEXT PRIMARY KEY, modified INTEGER NOT NULL, length INTEGER NOT NULL,
             offset INTEGER NOT NULL, records_z BLOB NOT NULL
         );",
    )?;
    Ok(db)
}

fn current_version(db: &Connection) -> rusqlite::Result<bool> {
    let version: Option<String> = db.query_row(
        "SELECT value FROM ledger_meta WHERE key='cache_version' AND value IS NOT NULL", [], |row| row.get(0),
    ).optional()?;
    Ok(version.and_then(|s| s.parse::<u32>().ok()) == Some(CACHE_VERSION))
}

fn read_snapshot(path: &Path) -> CacheResult<Option<Cache>> {
    read_snapshot_with_budget(path, MAX_TOTAL_CACHE_BYTES)
}

fn read_snapshot_with_budget(path: &Path, mut remaining: usize) -> CacheResult<Option<Cache>> {
    let mut db = open_cache(path)?;
    let tx = db.transaction()?;
    if !current_version(&tx)? {
        return Ok(None);
    }
    let mut snapshot = Cache { version: CACHE_VERSION, files: HashMap::new() };
    // Skip oversized compressed rows before SQLite materializes their payload.
    // Missing entries are rebuilt from their source logs.
    let mut query = tx.prepare(
        "SELECT path, modified, length, offset, records_z FROM ledger_files
         WHERE octet_length(path) <= ?2 AND octet_length(records_z) <= ?1",
    )?;
    let mut rows = query.query([MAX_ENTRY_BYTES as i64, remaining.min(MAX_ENTRY_BYTES) as i64])?;
    let mut bytes = Vec::new();
    while let Some(row) = rows.next()? {
        let key = row.get_ref(0)?.as_str()?;
        let Some(available) = remaining.checked_sub(key.len()) else { break };
        bytes.clear();
        let blob = row.get_ref(4)?.as_blob()?;
        let metadata = (row.get::<_, i64>(1)?, u64::try_from(row.get::<_, i64>(2)?)?, u64::try_from(row.get::<_, i64>(3)?)?);
        let limit = available.min(MAX_ENTRY_BYTES);
        DeflateDecoder::new(blob)
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        if bytes.len() > MAX_ENTRY_BYTES {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData).into());
        }
        // A full cache is healthy. Leave the unread rows on disk and let
        // refresh_matching rebuild any entries it needs from the source logs.
        let Some(left) = available.checked_sub(bytes.len()) else { break };
        remaining = left;
        let entry = serde_json::from_slice::<FileEntry>(&bytes).ok()
            .filter(|entry| (entry.modified, entry.length, entry.offset) == metadata)
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?;
        snapshot.files.insert(key.to_owned(), entry);
    }
    Ok(Some(snapshot))
}

/// Stop serialization as soon as the entry exceeds the reader's limit.
#[derive(Default)]
struct EntryBuffer(Vec<u8>);

impl Write for EntryBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > MAX_ENTRY_BYTES - self.0.len() {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn legacy_snapshot(path: &Path, limit: usize) -> Option<Cache> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > limit as u64 {
        return None;
    }
    // Bound the read even if another process appends after the metadata check.
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

impl LedgerCache {
    fn load_cache(path: &Path) -> Self {
        let empty = || Cache { version: CACHE_VERSION, files: HashMap::new() };
        match read_snapshot(path) {
            Ok(Some(snapshot)) => Self { snapshot, ..Self::default() },
            Ok(None) => {
                // Import only before the first successful commit of this version.
                // Keep the JSON intact for older builds and failed imports.
                let snapshot = legacy_snapshot(&path.with_extension("json"), MAX_TOTAL_CACHE_BYTES)
                    .filter(|cache| cache.version == CACHE_VERSION)
                    .unwrap_or_else(empty);
                let mut cache = Self { snapshot, ..Self::default() };
                cache.dirty_paths.extend(cache.snapshot.files.keys().cloned());
                cache.save_cache(path);
                cache
            }
            Err(error) => {
                // Never replace a locked or temporarily inaccessible database.
                // Preserve a malformed SQLite file for diagnosis, and let the
                // next scan rebuild from the logs without replaying stale JSON.
                let code = error.downcast_ref::<rusqlite::Error>().and_then(|e| e.sqlite_error_code());
                let corrupt = matches!(code, Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt))
                    || error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::InvalidData);
                if corrupt && !path.with_extension("sqlite3-wal").exists() && !path.with_extension("sqlite3-shm").exists()
                {
                    let _ = std::fs::rename(path, path.with_extension(format!("corrupt-{}", uuid::Uuid::new_v4())));
                }
                Self { snapshot: empty(), ..Self::default() }
            }
        }
    }

    fn write_changes(&self, path: &Path) -> CacheResult<()> {
        let mut db = open_cache(path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !current_version(&tx)? {
            // Replace obsolete rows and install the new version atomically.
            tx.execute("DELETE FROM ledger_files", [])?;
            tx.execute("INSERT OR REPLACE INTO ledger_meta(key,value) VALUES ('cache_version',?1)", [CACHE_VERSION])?;
        }
        if self.prune_unseen {
            // A complete walk also covers logs outside the bounded snapshot.
            // Finish the scan before mutating the table its cursor reads.
            let mut stale = Vec::new();
            let mut query = tx.prepare(
                "SELECT rowid, CASE WHEN octet_length(path) <= ?1 THEN path END FROM ledger_files",
            )?;
            let mut rows = query.query([MAX_ENTRY_BYTES as i64])?;
            while let Some(row) = rows.next()? {
                let key = row.get_ref(1)?.as_str().ok();
                if !key.is_some_and(|key| self.snapshot.files.contains_key(key)) {
                    stale.push(row.get::<_, i64>(0)?);
                }
            }
            let mut delete = tx.prepare("DELETE FROM ledger_files WHERE rowid=?1")?;
            for id in stale {
                delete.execute([id])?;
            }
        }
        {
            let mut delete = tx.prepare("DELETE FROM ledger_files WHERE path=?1")?;
            for key in &self.removed_paths {
                delete.execute([key])?;
            }
            let mut upsert = tx.prepare(
                "INSERT INTO ledger_files(path,modified,length,offset,records_z) VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(path) DO UPDATE SET modified=excluded.modified, length=excluded.length,
                     offset=excluded.offset, records_z=excluded.records_z",
            )?;
            let mut bytes = EntryBuffer::default();
            for key in &self.dirty_paths {
                let entry = &self.snapshot.files[key];
                // Keep the complete entry, including agent, session, Codex resume
                // state and every reply in log order. Only aggregation deduplicates.
                bytes.0.clear();
                if let Err(error) = serde_json::to_writer(&mut bytes, entry) {
                    if error.io_error_kind() != Some(std::io::ErrorKind::FileTooLarge) {
                        return Err(error.into());
                    }
                    // Keep it in memory for aggregation, but never resume from an older row.
                    delete.execute([key])?;
                    continue;
                }
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(&bytes.0)?;
                upsert.execute(params![key, entry.modified, i64::try_from(entry.length)?, i64::try_from(entry.offset)?, encoder.finish()?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn save_cache(&mut self, path: &Path) -> bool {
        if let Err(error) = self.write_changes(path) {
            eprintln!("usage ledger: could not save the log cache: {error}");
            return false;
        }
        self.dirty_paths.clear();
        self.removed_paths.clear();
        self.prune_unseen = false;
        true
    }
}

// Standalone snapshot helpers for the original parser and aggregation fixtures.
#[cfg(test)]
fn refresh_cache(cache: &mut Cache, roots: &Roots, since_ms: i64) -> bool {
    let mut tracked = LedgerCache { snapshot: std::mem::take(cache), ..Default::default() };
    let changed = tracked.refresh_cache(roots, since_ms);
    *cache = tracked.snapshot;
    changed
}

#[cfg(test)]
fn refresh_linked(cache: &mut Cache, roots: &Roots, links: &[String], since_ms: i64) -> bool {
    let mut tracked = LedgerCache { snapshot: std::mem::take(cache), ..Default::default() };
    let changed = tracked.refresh_linked(roots, links, since_ms);
    *cache = tracked.snapshot;
    changed
}

#[cfg(test)]
fn save_cache(path: &Path, cache: &Cache) -> bool {
    let snapshot = Cache { version: cache.version, files: cache.files.clone() };
    let dirty_paths = snapshot.files.keys().cloned().collect();
    LedgerCache { snapshot, dirty_paths, ..Default::default() }.save_cache(&path.with_extension("sqlite3"))
}

#[cfg(test)]
fn load_cache(path: &Path) -> Cache {
    LedgerCache::load_cache(&path.with_extension("sqlite3")).snapshot
}

#[derive(Default)]
struct State {
    cache: Option<LedgerCache>,
    last: Option<(i64, std::sync::Arc<Ledger>)>,
    /// The cache has changes not yet saved.
    dirty: bool,
    saved_at: i64,
    used_at: i64,
    janitor: bool,
}

fn state() -> &'static tokio::sync::Mutex<State> {
    static STATE: std::sync::OnceLock<tokio::sync::Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default)
}

fn cache_path(dir: &Path) -> PathBuf {
    dir.join("usage-ledger-cache.sqlite3")
}

/// Runs `work` on the cache (loaded on demand) off the async runtime. `work` returns
/// whether it changed the cache; changes are saved now only if the last save is a
/// minute old, otherwise by the janitor.
async fn with_cache<T: Send + 'static>(
    state: &mut State,
    dir: &Path,
    work: impl FnOnce(&mut LedgerCache) -> (bool, T) + Send + 'static,
) -> crate::Result<T> {
    let now = crate::storage::now();
    let path = cache_path(dir);
    let (cache, dirty) = (state.cache.take(), state.dirty);
    let due = now - state.saved_at >= SAVE_EVERY_MS;
    state.dirty = false;
    state.used_at = now;
    let (cache, output, dirty, saved) = tokio::time::timeout(
        Duration::from_secs(300),
        tauri::async_runtime::spawn_blocking(move || {
            let mut cache = cache.unwrap_or_else(|| LedgerCache::load_cache(&path));
            let (changed, output) = work(&mut cache);
            let dirty = dirty || changed || cache.prune_unseen || !cache.dirty_paths.is_empty() || !cache.removed_paths.is_empty();
            let saved = dirty && due && cache.save_cache(&path);
            (cache, output, dirty && !saved, saved)
        }),
    )
    .await
    .map_err(|_| "Reading agent logs took too long. Try again later.".to_string())?
    .map_err(|e| e.to_string())?;
    state.cache = Some(cache);
    state.dirty = dirty;
    if saved {
        state.saved_at = now;
    }
    start_janitor(state, dir.to_path_buf());
    Ok(output)
}

/// Once a minute, saves unsaved changes; after `IDLE_DROP_MS` unused, saves and
/// drops the cache and the last ledger, then stops until the next use.
fn start_janitor(current: &mut State, dir: PathBuf) {
    if current.janitor {
        return;
    }
    current.janitor = true;
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(SAVE_EVERY_MS as u64)).await;
            let mut state = state().lock().await;
            let now = crate::storage::now();
            let idle = now - state.used_at >= IDLE_DROP_MS;
            if state.dirty {
                if let Some(mut cache) = state.cache.take() {
                    let path = cache_path(&dir);
                    let result = tauri::async_runtime::spawn_blocking(move || {
                        let saved = cache.save_cache(&path);
                        (cache, saved)
                    })
                    .await;
                    if let Ok((cache, saved)) = result {
                        state.cache = Some(cache);
                        state.dirty = !saved;
                        state.saved_at = now;
                    }
                }
                state.dirty &= state.cache.is_some();
            }
            // A failed save is retried each minute while in use; idle, the cache goes regardless
            // (it is rebuilt from the logs).
            if idle {
                state.dirty = false;
                state.cache = None;
                state.last = None;
                state.janitor = false;
                break;
            }
        }
    });
}

async fn build(dir: PathBuf, refresh: bool) -> crate::Result<std::sync::Arc<Ledger>> {
    // One scan at a time; a second window or a quick reopen shares the result.
    let mut state = state().lock().await;
    let now = crate::storage::now();
    if let Some((_, ledger)) = state.last.as_ref().filter(|(at, _)| !refresh && now - at < RESULT_TTL_MS) {
        return Ok(ledger.clone());
    }
    let book = pricing::load(&dir.join("usage-prices.json"), now).await;
    let since_ms = now - HISTORY_DAYS * 86_400_000;
    let ledger = with_cache(&mut state, &dir, move |cache| {
        let changed = cache.refresh_cache(&agent_roots(), since_ms);
        let local = opencode::scan_window(since_ms);
        (changed, aggregate(&cache.snapshot, &book, since_ms.div_euclid(3_600_000), now, local))
    })
    .await?;
    let ledger = std::sync::Arc::new(ledger);
    state.last = Some((now, ledger.clone()));
    Ok(ledger)
}

#[tauri::command]
pub(crate) async fn usage_ledger(app: tauri::AppHandle, webview: tauri::Webview, refresh: Option<bool>) -> crate::Result<Ledger> {
    if !crate::is_main_webview(webview.label()) {
        return Err("Usage estimates are available only in the main application window.".into());
    }
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(Ledger::clone(&*build(dir, refresh.unwrap_or(false)).await?))
}

/// Token totals for the harness sessions one task has run under, summed from the
/// cached log records.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskUsage {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub first_used: Option<i64>,
    pub last_used: Option<i64>,
}

/// Whether one cached log file belongs to the harness session: Claude names the file
/// after the session, Codex ends the rollout file name with the session id, and Pi
/// names it `<timestamp>_<session-id>` (including for custom session ids).
fn file_belongs_to(link: &str, agent: Agent, path: &Path) -> bool {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else { return false };
    match agent {
        Agent::Claude => stem == link,
        Agent::Codex => stem.len() > link.len() && stem.ends_with(link),
        Agent::Pi => stem.split_once('_').is_some_and(|(_, id)| id == link),
        Agent::Opencode => false,
    }
}

/// Sums the cached records of every log file belonging to one of `links`, keeping
/// only records from `since_hour` on. Pure so tests can build the cache by hand.
fn task_usage_from_cache(cache: &Cache, links: &[String], since_hour: i64) -> TaskUsage {
    let mut usage = TaskUsage::default();
    let mut replies = HashSet::new();
    for (path, entry) in &cache.files {
        let Some(agent) = entry.agent else { continue };
        if !links.iter().any(|link| file_belongs_to(link, agent, Path::new(path))) {
            continue;
        }
        for record in &entry.records {
            if record.hour < since_hour {
                continue;
            }
            // Streaming rewrites a reply and resumed sessions copy earlier ones; count each reply once.
            if let Some(key) = record.key {
                if !replies.insert(key) {
                    continue;
                }
            }
            usage.input += record.input;
            usage.cache_read += record.cache_read;
            usage.cache_write += record.cache_write + record.cache_write_1h;
            usage.output += record.output;
            let started = record.hour * 3_600_000;
            usage.first_used = Some(usage.first_used.map_or(started, |first| first.min(started)));
            usage.last_used = Some(usage.last_used.map_or(started, |last| last.max(started)));
        }
    }
    usage
}

/// Task totals sharing the ledger's log cache; `since_ms` trims older records.
/// Only the task's own log files are refreshed, so a run end reads just what it appended.
pub(crate) async fn task_usage(dir: PathBuf, links: Vec<String>, since_ms: Option<i64>) -> crate::Result<TaskUsage> {
    let mut state = state().lock().await;
    let since_scan = crate::storage::now() - HISTORY_DAYS * 86_400_000;
    with_cache(&mut state, &dir, move |cache| {
        let changed = cache.refresh_linked(&agent_roots(), &links, since_scan);
        let since_hour = since_ms.map_or(0, |ms| ms.div_euclid(3_600_000));
        (changed, task_usage_from_cache(&cache.snapshot, &links, since_hour))
    })
    .await
}

#[cfg(test)]
mod sqlite_tests {
    use super::*;

    struct Fixture {
        root: PathBuf,
        path: PathBuf,
        roots: Roots,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("pandacode-ledger-db-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            Self { path: cache_path(&root), roots: vec![(Agent::Claude, vec![root.clone()])], root }
        }

        fn seed(&self) -> LedgerCache {
            for name in ["a", "b", "c"] {
                std::fs::write(self.root.join(format!("{name}.jsonl")), "{}\n").unwrap();
            }
            let mut cache = LedgerCache::load_cache(&self.path);
            assert!(cache.refresh_cache(&self.roots, 0));
            assert!(cache.save_cache(&self.path));
            cache
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn incremental_save_writes_only_the_changed_path() {
        let fixture = Fixture::new();
        let mut cache = fixture.seed();
        let db = open_cache(&fixture.path).unwrap();
        assert_eq!(db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0)).unwrap(), "wal");
        assert_eq!(db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(db.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0)).unwrap(), 2000);
        db.execute_batch(
            "CREATE TABLE writes(path TEXT);
             CREATE TRIGGER updated AFTER UPDATE ON ledger_files BEGIN INSERT INTO writes VALUES(new.path); END;
             CREATE TRIGGER inserted AFTER INSERT ON ledger_files BEGIN INSERT INTO writes VALUES(new.path); END;
             CREATE TRIGGER deleted AFTER DELETE ON ledger_files BEGIN INSERT INTO writes VALUES(old.path); END;",
        ).unwrap();
        let path = fixture.root.join("b.jsonl");
        std::fs::write(&path, "{}\n{}\n").unwrap();
        assert!(cache.refresh_cache(&fixture.roots, 0));
        assert!(!cache.refresh_cache(&fixture.roots, 0));
        assert!(cache.save_cache(&fixture.path));
        assert!(cache.dirty_paths.is_empty());
        let written: Vec<String> = db.prepare("SELECT path FROM writes").unwrap()
            .query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        let key = path.to_string_lossy().into_owned();
        assert_eq!(written, [key.as_str()]);
        let loaded = LedgerCache::load_cache(&fixture.path);
        assert_eq!(loaded.snapshot.files.len(), 3);
        assert_eq!(loaded.snapshot.files[&key].offset, 6);
    }

    #[test]
    fn linked_removal_and_reappearance_coalesce_before_save() {
        let fixture = Fixture::new();
        let mut cache = fixture.seed();
        let path = fixture.root.join("a.jsonl");
        let key = path.to_string_lossy().into_owned();
        let links = ["a".to_string()];
        std::fs::remove_file(&path).unwrap();
        assert!(cache.refresh_linked(&fixture.roots, &links, 0));
        assert!(cache.removed_paths.contains(&key));
        std::fs::write(&path, "{}\n{}\n").unwrap();
        assert!(cache.refresh_linked(&fixture.roots, &links, 0));
        assert!(cache.removed_paths.is_empty());
        assert!(cache.dirty_paths.contains(&key));
        std::fs::remove_file(&path).unwrap();
        assert!(cache.refresh_linked(&fixture.roots, &links, 0));
        assert!(cache.dirty_paths.is_empty());
        assert!(cache.save_cache(&fixture.path));
        assert!(cache.removed_paths.is_empty());
        let loaded = LedgerCache::load_cache(&fixture.path);
        assert_eq!(loaded.snapshot.files.len(), 2);
        assert!(!loaded.snapshot.files.contains_key(&key));
    }

    #[test]
    fn failed_transaction_keeps_both_sets_for_retry() {
        let fixture = Fixture::new();
        let mut cache = fixture.seed();
        std::fs::remove_file(fixture.root.join("a.jsonl")).unwrap();
        std::fs::write(fixture.root.join("c.jsonl"), "{}\n{}\n").unwrap();
        assert!(cache.refresh_cache(&fixture.roots, 0));
        let db = open_cache(&fixture.path).unwrap();
        db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON ledger_files BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        assert!(!cache.save_cache(&fixture.path));
        assert_eq!((cache.dirty_paths.len(), cache.removed_paths.len()), (1, 1));
        assert_eq!(LedgerCache::load_cache(&fixture.path).snapshot.files.len(), 3);
        db.execute_batch("DROP TRIGGER fail").unwrap();
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(LedgerCache::load_cache(&fixture.path).snapshot.files.len(), 2);
    }

    #[test]
    fn legacy_import_preserves_ledger_and_resume_state_once_per_version() {
        let fixture = Fixture::new();
        let entry = FileEntry {
            agent: Some(Agent::Codex), length: 101, modified: 501, offset: 99, session: true,
            codex: CodexState { model: Some("model".into()), total: Some(777) },
            records: vec![Record { hour: 42, model: "model".into(), input: 777, ..Default::default() }],
        };
        let mut snapshot = Cache { version: CACHE_VERSION, files: HashMap::from([("a".into(), entry)]) };
        let legacy = fixture.root.join("usage-ledger-cache.json");
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        std::fs::write(&legacy, &bytes).unwrap();
        let book = pricing::PriceBook::bundled();
        let ledger = |cache: &Cache| serde_json::to_value(aggregate(cache, &book, 0, 1, None)).unwrap();
        let loaded = LedgerCache::load_cache(&fixture.path);
        assert_eq!(ledger(&loaded.snapshot), ledger(&snapshot));
        assert_eq!(std::fs::read(&legacy).unwrap(), bytes);
        assert_eq!(serde_json::to_vec(&read_snapshot(&fixture.path).unwrap().unwrap()).unwrap(), bytes);
        snapshot.files.clear();
        std::fs::write(&legacy, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(LedgerCache::load_cache(&fixture.path).snapshot.files.len(), 1);
        open_cache(&fixture.path).unwrap().execute("UPDATE ledger_meta SET value='0'", []).unwrap();
        assert!(LedgerCache::load_cache(&fixture.path).snapshot.files.is_empty());
        assert!(read_snapshot(&fixture.path).unwrap().unwrap().files.is_empty());
    }

    #[test]
    fn failed_import_leaves_json_and_previous_version_intact() {
        let fixture = Fixture::new();
        let seeded = fixture.seed();
        let legacy = fixture.path.with_extension("json");
        let bytes = serde_json::to_vec(&seeded.snapshot).unwrap();
        std::fs::write(&legacy, &bytes).unwrap();
        let db = open_cache(&fixture.path).unwrap();
        db.execute_batch(
            "UPDATE ledger_meta SET value='0';
             CREATE TRIGGER fail BEFORE INSERT ON ledger_files BEGIN SELECT RAISE(ABORT,'test'); END;",
        ).unwrap();
        let mut imported = LedgerCache::load_cache(&fixture.path);
        assert_eq!(std::fs::read(&legacy).unwrap(), bytes);
        assert_eq!(imported.dirty_paths.len(), 3);
        assert!(!current_version(&db).unwrap());
        assert_eq!(db.query_row("SELECT COUNT(*) FROM ledger_files", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        db.execute_batch("DROP TRIGGER fail").unwrap();
        assert!(imported.save_cache(&fixture.path));
        assert!(current_version(&db).unwrap());
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files.len(), 3);
    }

    #[test]
    fn duplicate_and_divergent_replies_survive_until_aggregation() {
        let fixture = Fixture::new();
        let reply = Record { key: Some(u64::MAX), hour: 7, model: "model".into(), input: 12, ..Default::default() };
        let other = Record { input: 99, ..reply.clone() };
        let mut snapshot = Cache { version: CACHE_VERSION, files: HashMap::new() };
        for (name, records) in [("a", vec![reply.clone(), reply]), ("b", vec![other])] {
            snapshot.files.insert(name.into(), FileEntry { agent: Some(Agent::Claude), session: true, records, ..Default::default() });
        }
        std::fs::write(fixture.path.with_extension("json"), serde_json::to_vec(&snapshot).unwrap()).unwrap();
        LedgerCache::load_cache(&fixture.path);
        let mut loaded = read_snapshot(&fixture.path).unwrap().unwrap();
        for name in ["a", "b"] {
            assert_eq!(loaded.files[name].records, snapshot.files[name].records);
        }
        let book = pricing::PriceBook::bundled();
        assert_eq!(aggregate(&loaded, &book, 0, 1, None).rows[0].2, 12);
        loaded.files.remove("a");
        assert_eq!(aggregate(&loaded, &book, 0, 1, None).rows[0].2, 99);
    }

    #[test]
    fn oversized_save_removes_only_the_stale_row_across_two_reopens() {
        let fixture = Fixture::new();
        let mut cache = LedgerCache::load_cache(&fixture.path);
        let small = FileEntry {
            agent: Some(Agent::Claude), length: 42, offset: 42, session: true,
            records: vec![Record { input: 123, model: "model".into(), ..Default::default() }],
            ..Default::default()
        };
        // Share a repeated ASCII model so the fixture itself stays small. Each
        // added character increases the serialized size by exactly one byte.
        let mut large = FileEntry { records: vec![Record::default(); 1024], ..small.clone() };
        let padding = MAX_ENTRY_BYTES - serde_json::to_vec(&large).unwrap().len();
        let model = "x".repeat(padding / large.records.len());
        let remainder = padding % large.records.len();
        for record in &mut large.records {
            record.model = model.as_str().into();
        }
        large.records[0].model = "x".repeat(model.len() + remainder).as_str().into();
        cache.snapshot.files.insert("large".into(), large);
        cache.dirty_paths.insert("large".into());
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files["large"].records.len(), 1024);

        let large = cache.snapshot.files.get_mut("large").unwrap();
        large.records[0].model = "x".repeat(model.len() + remainder + 1).as_str().into();
        assert_eq!(serde_json::to_vec(large).unwrap().len(), MAX_ENTRY_BYTES + 1);
        cache.snapshot.files.insert("small".into(), small.clone());
        cache.dirty_paths.extend(["small".into(), "large".into()]);
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(cache.snapshot.files.len(), 2);
        drop(cache);

        for _ in 0..2 {
            let loaded = LedgerCache::load_cache(&fixture.path);
            assert_eq!(loaded.snapshot.files.len(), 1);
            assert_eq!(loaded.snapshot.files["small"].records, small.records);
            assert_eq!(loaded.snapshot.files["small"].offset, small.offset);
            assert!(std::fs::read_dir(&fixture.root).unwrap().all(|file| {
                !file.unwrap().file_name().to_string_lossy().contains(".corrupt-")
            }));
        }
    }

    #[test]
    fn snapshot_budget_stops_between_entries_without_losing_rows() {
        let fixture = Fixture::new();
        let cache = fixture.seed();
        let total: usize = cache.snapshot.files.iter()
            .map(|(path, entry)| path.len() + serde_json::to_vec(entry).unwrap().len())
            .sum();
        let load = |budget| read_snapshot_with_budget(&fixture.path, budget).unwrap().unwrap();
        assert!(load(0).files.is_empty());
        assert_eq!(load(total - 1).files.len(), 2);
        assert_eq!(load(total).files.len(), 3);
    }

    #[test]
    fn oversized_path_is_filtered_before_text_decoding() {
        let fixture = Fixture::new();
        fixture.seed();
        let db = open_cache(&fixture.path).unwrap();
        // A materialized invalid UTF-8 key would fail as_str() before the budget check.
        db.execute(
            "UPDATE ledger_files SET path=CAST(zeroblob(4096) || x'ff' AS TEXT)
             WHERE path=(SELECT min(path) FROM ledger_files)", [],
        ).unwrap();
        assert_eq!(read_snapshot_with_budget(&fixture.path, 4096).unwrap().unwrap().files.len(), 2);
    }

    #[test]
    fn full_refresh_prunes_deleted_log_outside_loaded_prefix() {
        let fixture = Fixture::new();
        let seeded = fixture.seed();
        let total: usize = seeded.snapshot.files.iter()
            .map(|(path, entry)| path.len() + serde_json::to_vec(entry).unwrap().len()).sum();
        let snapshot = read_snapshot_with_budget(&fixture.path, total - 1).unwrap().unwrap();
        assert_eq!(snapshot.files.len(), 2);
        let missing = seeded.snapshot.files.keys().find(|key| !snapshot.files.contains_key(*key)).unwrap();
        std::fs::remove_file(missing).unwrap();
        let mut cache = LedgerCache { snapshot, ..Default::default() };
        cache.refresh_linked(&fixture.roots, &[], 0);
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files.len(), 3);
        cache.refresh_cache(&fixture.roots, 0);
        assert!(cache.prune_unseen);
        assert!(cache.save_cache(&fixture.path));
        let db = open_cache(&fixture.path).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM ledger_files WHERE path=?1", [missing],
            |row| row.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files.len(), 2);
    }

    #[test]
    fn raw_cache_reads_skip_oversized_blobs_and_legacy_files() {
        let fixture = Fixture::new();
        let cache = fixture.seed();
        let legacy = fixture.path.with_extension("json");
        let bytes = serde_json::to_vec(&cache.snapshot).unwrap();
        std::fs::write(&legacy, &bytes).unwrap();
        assert!(legacy_snapshot(&legacy, bytes.len() - 1).is_none());
        assert_eq!(legacy_snapshot(&legacy, bytes.len()).unwrap().files.len(), 3);

        let db = open_cache(&fixture.path).unwrap();
        db.execute(
            "UPDATE ledger_files SET records_z=zeroblob(?1) WHERE path=(SELECT min(path) FROM ledger_files)",
            [MAX_ENTRY_BYTES as i64 + 1],
        ).unwrap();
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files.len(), 2);
    }

    #[test]
    fn oversized_compressed_row_is_rejected_even_with_valid_json() {
        let fixture = Fixture::new();
        let cache = fixture.seed();
        let (path, entry) = cache.snapshot.files.iter().next().unwrap();
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
        let json = serde_json::to_vec(entry).unwrap();
        encoder.write_all(&json).unwrap();
        // A truncated read at the limit would still parse as a valid entry.
        let padding = (MAX_ENTRY_BYTES + 1 - json.len()) as u64;
        std::io::copy(&mut std::io::repeat(b' ').take(padding), &mut encoder).unwrap();
        open_cache(&fixture.path).unwrap().execute(
            "UPDATE ledger_files SET records_z=?1 WHERE path=?2", params![encoder.finish().unwrap(), path],
        ).unwrap();
        let error = read_snapshot(&fixture.path).err().expect("oversized entry accepted");
        assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn broken_compressed_row_discards_the_snapshot_and_allows_a_rescan() {
        let fixture = Fixture::new();
        fixture.seed();
        open_cache(&fixture.path).unwrap().execute(
            "UPDATE ledger_files SET records_z=x'ff' WHERE path=(SELECT min(path) FROM ledger_files)", [],
        ).unwrap();
        let mut cache = LedgerCache::load_cache(&fixture.path);
        assert!(cache.snapshot.files.is_empty());
        assert!(cache.refresh_cache(&fixture.roots, 0));
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(read_snapshot(&fixture.path).unwrap().unwrap().files.len(), 3);
    }

    #[test]
    fn corrupt_database_starts_empty_and_can_be_rebuilt() {
        let fixture = Fixture::new();
        std::fs::write(&fixture.path, b"not a SQLite database").unwrap();
        let mut cache = LedgerCache::load_cache(&fixture.path);
        assert!(cache.snapshot.files.is_empty());
        std::fs::write(fixture.root.join("a.jsonl"), "{}\n").unwrap();
        assert!(cache.refresh_cache(&fixture.roots, 0));
        assert!(cache.save_cache(&fixture.path));
        assert_eq!(LedgerCache::load_cache(&fixture.path).snapshot.files.len(), 1);
    }
}
