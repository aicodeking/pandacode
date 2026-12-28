//! Daily checked copies of the database, and putting one back when the live file is damaged
//! (docs/crash-recovery.md, "Database backups").
//!
//! Copies live in `<database>.backups/`, owner-only. Only a file named `<ms>.sqlite3` counts: it
//! gets that name after its WAL is merged, its indexes rebuilt, its checks passed and it reached the disk. Until
//! then it is `partial.sqlite3`, which every pass sweeps. Content the user deletes for good is
//! taken out of the copies too (`settle_deleted`).

use super::helpers::ImmediateTxError;
use super::{schema_v38, Result, Store};
use rusqlite::{ffi, types::Value, Connection, ErrorCode, OpenFlags, OptionalExtension};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

const KEEP: usize = 2;
const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Past this age (or without any copy) a clone is made even while agents run.
const OVERDUE_MS: i64 = 2 * DAY_MS;
/// After a failed copy or too little disk space.
const RETRY_MS: i64 = 6 * HOUR_MS;
/// Free space a copy must leave.
const RESERVE: u64 = 5 * 1024 * 1024 * 1024;
const TICK: Duration = Duration::from_secs(300);
/// Ticks (an hour) between tries to take deleted content out of a copy that cannot be changed now.
const DELETED_RETRY_TICKS: u32 = 12;
/// Without runs for this many ticks counts as idle even when background services still write.
const MAX_NOISY_TICKS: u32 = 6;
const PARTIAL: &str = "partial.sqlite3";
/// A database and what sits beside it. The database itself comes first: see `finish_restore`.
const FILE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];

/// Include unpublished tasks too: a copy may still hold their queue or schedules.
/// Routine deletions (sent queue entries, old bot activity, team notes) are left out.
const DELETABLE: [&str; 7] = [
    "sessions", "moodboards", "moodboard_images", "bots", "bot_memories", "bot_schedules", "task_schedules",
];

/// The clock, disk and clone call, so tests control them.
pub(crate) struct Host<'a> {
    pub now: &'a dyn Fn() -> i64,
    pub free: &'a dyn Fn(&Path) -> io::Result<u64>,
    pub clone: &'a dyn Fn(&Path, &Path) -> io::Result<()>,
}

const SYSTEM: Host<'static> = Host { now: &super::now, free: &available_space, clone: &clone_file };

fn available_space(path: &Path) -> io::Result<u64> {
    fs4::available_space(path)
}

/// Copy-on-write by path. Never open the live database here: closing any descriptor of it would
/// drop SQLite's own POSIX locks in this process.
#[cfg(target_os = "macos")]
fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (from, to) = (path(from)?, path(to)?);
    // SAFETY: two NUL-terminated paths that outlive the call.
    if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(not(target_os = "macos"))]
fn clone_file(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Made(PathBuf),
    /// Someone is using the database or the folder, or this copy needs an idle app: try at the
    /// next tick.
    Busy,
    LowSpace,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Backup {
    pub path: PathBuf,
    /// When it was made (epoch ms).
    pub at: i64,
}

impl Backup {
    pub(crate) fn date(&self) -> String {
        chrono::DateTime::from_timestamp_millis(self.at)
            .map(|at| at.with_timezone(&chrono::Local).format("%-d %B %Y at %H:%M").to_string())
            .unwrap_or_default()
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// `path` with `suffix` added to its file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub(crate) fn folder(db: &Path) -> PathBuf {
    beside(db, ".backups")
}

fn missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

/// The good copies, newest first. None without the folder. When it cannot be read that is an
/// error, never "no copies": a start would go on empty, and a deletion would count as done.
pub(crate) fn copies(db: &Path) -> io::Result<Vec<Backup>> {
    #[cfg(test)]
    tests::unreadable()?;
    let entries = match fs::read_dir(folder(db)) {
        Err(error) if missing(&error) => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(at) = entry.file_name().to_str().and_then(|name| name.strip_suffix(".sqlite3")?.parse().ok()) else { continue };
        match entry.file_type() {
            Ok(kind) if kind.is_file() => found.push(Backup { path: entry.path(), at }),
            // Another process dropped it meanwhile.
            Err(error) if !missing(&error) => return Err(error),
            _ => {}
        }
    }
    found.sort_by_key(|copy| std::cmp::Reverse(copy.at));
    Ok(found)
}

pub(crate) fn private_folder(dir: &Path) -> io::Result<()> {
    if let Err(error) = fs::create_dir(dir) {
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::other("the path is taken by something that is not a folder"));
    }
    #[cfg(unix)]
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

fn owner_only(file: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// Owner-only, then flushed to the disk.
fn seal(file: &Path) -> io::Result<()> {
    owner_only(file)?;
    File::options().read(true).write(true).open(file)?.sync_all()
}

/// Nothing stops the desktop and `pandacode serve` from using one data folder: only the holder of
/// the returned file changes the copies or finishes a restore. None while another process does.
fn lock_folder(dir: &Path) -> Result<Option<FolderLock>> {
    private_folder(dir).map_err(text)?;
    let lock = File::options().create(true).truncate(false).write(true).open(dir.join("lock")).map_err(text)?;
    Ok(lock.try_lock().is_ok().then(|| FolderLock(lock)))
}

/// Unlocks when dropped: closing the file is not enough while a child process that is just
/// starting still shares it, and the next backup or restore would find the folder busy.
struct FolderLock(File);

impl Drop for FolderLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn sync_folder(dir: Option<&Path>) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = dir {
        File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if !missing(&error) => Err(error),
        _ => Ok(()),
    }
}

/// The file itself goes last: `sweep_left` looks for that one only.
fn sweep(partial: &Path) -> io::Result<()> {
    FILE_SUFFIXES.iter().rev().try_for_each(|suffix| remove(&beside(partial, suffix)))
}

fn size(file: &Path) -> u64 {
    fs::metadata(file).map_or(0, |meta| meta.len())
}

/// `quick_check` without CHECK constraints: rows whose saved JSON is damaged are repaired or
/// tolerated one by one, and are no reason to go without a backup. Nor is an index entry that
/// does not match its row, which `quick_check` does not see: whoever relies on a copy's indexes makes them again (`REINDEX`).
/// It does see an index with a wrong number of entries: `fill` tries to [`mend`] a new copy then.
fn check(db: &Connection) -> rusqlite::Result<()> {
    schema_v38::register_recovery_utf8(db)?;
    db.execute_batch("PRAGMA ignore_check_constraints=ON")?;
    let verdict: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if verdict == "ok" { Ok(()) } else { Err(failed_check(&verdict)) }
}

/// Makes the indexes of a new copy that failed its check again, and checks it once more. Not when an
/// index has more entries than its table has rows: rows may be lost, and new indexes would hide that.
fn mend(copy: &Connection) -> rusqlite::Result<bool> {
    let indexes: Vec<(String, String)> = copy
        .prepare("SELECT t.name,i.name FROM sqlite_schema t,pragma_index_list(t.name) i WHERE t.type='table' AND NOT i.partial")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (table, index) in indexes {
        // Not COUNT(*), which reads whichever index is smallest.
        let count = |by: &str| copy.query_row(&format!("SELECT TOTAL(1) FROM \"{table}\" {by}"), [], |row| row.get::<_, f64>(0));
        if count(&format!("INDEXED BY \"{index}\""))? > count("NOT INDEXED")? {
            return Ok(false);
        }
    }
    rebuild_indexes(copy)?;
    check_copy(copy).map(|()| true)
}

fn rebuild_indexes(copy: &Connection) -> rusqlite::Result<()> {
    copy.execute_batch("REINDEX")
}

/// `quick_check` tells of a page it could not read in words, like damage.
fn failed_check(verdict: &str) -> rusqlite::Error {
    let unread = verdict.contains("failed to get page") || verdict.contains("unable to get the page") && !verdict.ends_with("error code=11");
    let code = if unread { ffi::SQLITE_IOERR } else { ffi::SQLITE_CORRUPT };
    rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some(format!("quick_check: {verdict}")))
}

/// Whether a failed check says something about the copy itself. Anything else (locked, an I/O
/// error, no permission) can be over at the next try.
fn is_bad(error: &rusqlite::Error) -> bool {
    // `Unknown` is SQLITE_ERROR: a schema or format this SQLite cannot use.
    matches!(error.sqlite_error_code(), None | Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase | ErrorCode::Unknown))
}

/// [`check`], and that this is PandaCode's database at all: an empty file, or another program's
/// database, passes `quick_check` too.
fn check_copy(db: &Connection) -> rusqlite::Result<()> {
    check(db)?;
    let ours: bool = db.query_row(
        "SELECT (SELECT user_version FROM pragma_user_version)>0 AND COUNT(*)=4 FROM sqlite_schema WHERE type='table' AND name IN ('projects','sessions','messages','queued_messages')",
        [],
        |row| row.get(0),
    )?;
    if ours { Ok(()) } else { Err(rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_NOTADB), Some("it is not a PandaCode database".into()))) }
}

fn open_copy(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

/// Follow SQLite's own filename for both WAL sizing and cloning. Unix resolves a file
/// link and Windows can keep its name. A WAL at the other name may be stale.
fn live_path(store: &Store) -> PathBuf {
    super::database_path(&store.db).unwrap_or_else(|| store.path.clone())
}

/// Clones the database, then its WAL, under the store lock and a write transaction: nothing can
/// be committed and the WAL cannot be reset meanwhile, so replaying it over the clone gives this
/// exact moment even while another connection checkpoints. Never waits for either lock.
fn clone_under_lock(store: &Mutex<Store>, partial: &Path, host: &Host) -> Result<Option<io::Result<()>>> {
    let Ok(store) = store.try_lock() else { return Ok(None) };
    let db = live_path(&store);
    let timeout: i64 = store.db.pragma_query_value(None, "busy_timeout", |row| row.get(0)).map_err(text)?;
    store.db.busy_timeout(Duration::ZERO).map_err(text)?;
    let cloned = store.try_in_transaction_immediate(|| {
        Ok((host.clone)(&db, partial).and_then(|()| match (host.clone)(&beside(&db, "-wal"), &beside(partial, "-wal")) {
            Err(error) if missing(&error) => Ok(()),
            result => result,
        }))
    });
    store.db.pragma_update(None, "busy_timeout", timeout).map_err(text)?;
    match cloned {
        Ok(result) => Ok(Some(result)),
        Err(ImmediateTxError::Busy(_)) => Ok(None),
        Err(ImmediateTxError::Other(error)) => Err(error),
    }
}

/// Copy pages before rebuilding anything: an index may be the only evidence of a lost row.
/// One step keeps a concurrent writer from restarting the backup between steps.
fn copy_pages(db: &Path, partial: &Path) -> Result<()> {
    use rusqlite::backup::{Backup, StepResult};
    let reader = open_copy(db).map_err(text)?;
    let mut copy = Connection::open(partial).map_err(text)?;
    let backup = Backup::new(&reader, &mut copy).map_err(text)?;
    match backup.step(-1).map_err(text)? {
        StepResult::Done => Ok(()),
        other => Err(format!("incomplete SQLite backup: {other:?}")),
    }
}

/// Makes one checked copy and drops all but the newest `KEEP`. While agents run (`!idle`) only a
/// clone will do: it holds the store for milliseconds, where copying pages reads for minutes.
fn make(store: &Mutex<Store>, db: &Path, host: &Host, idle: bool) -> Result<Outcome> {
    let dir = folder(db);
    let Some(_lock) = lock_folder(&dir)? else { return Ok(Outcome::Busy) };
    let partial = dir.join(PARTIAL);
    sweep(&partial).map_err(text)?;
    let made = fill(store, db, &partial, host, idle);
    if !matches!(made, Ok(Outcome::Made(_))) {
        sweep(&partial).map_err(text)?;
    } else if store.lock().map_err(text)?.db.table_exists(None, "deleted_content").map_err(text)? {
        store.lock().map_err(text)?.db.execute("DELETE FROM deleted_content WHERE seq=0 AND kind='refresh'", []).map_err(text)?;
    }
    made
}

fn fill(store: &Mutex<Store>, db: &Path, partial: &Path, host: &Host, idle: bool) -> Result<Outcome> {
    let free = (host.free)(&folder(db)).map_err(text)?;
    // A clone shares its blocks with the live file; merging the WAL writes up to the WAL's size.
    let Some(live) = store.try_lock().ok().map(|store| live_path(&store)) else { return Ok(Outcome::Busy) };
    if free < RESERVE + size(&beside(&live, "-wal")) {
        return Ok(Outcome::LowSpace);
    }
    let Some(cloned) = clone_under_lock(store, partial, host)? else { return Ok(Outcome::Busy) };
    // From here on only the copy, or a separate reader, is touched.
    let _background = crate::crash_guard::os_exec::ScopedBackgroundQoS::enter().ok();
    if cloned.is_err() {
        sweep(partial).map_err(text)?;
        if !idle {
            return Ok(Outcome::Busy);
        }
        if free < RESERVE + 2 * size(db) {
            return Ok(Outcome::LowSpace);
        }
        copy_pages(db, partial)?;
    }
    {
        // One plain file: merges the WAL and drops it.
        let copy = Connection::open_with_flags(partial, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(text)?;
        let mode: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0)).map_err(text)?;
        if mode != "delete" {
            return Err("the copy's WAL could not be merged".into());
        }
        // Allow for private pages of a clone and SQLite's temporary sort files.
        if (host.free)(&folder(db)).map_err(text)? < RESERVE + 2 * size(partial) {
            return Ok(Outcome::LowSpace);
        }
        // A failed partial is discarded. Only a finished copy needs flushing, in seal.
        copy.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF").map_err(text)?;
        match check(&copy) {
            Ok(()) => {
                // Even a matching entry count can hide duplicate keys that prevent restore.
                rebuild_indexes(&copy).map_err(|error| format!("could not rebuild backup indexes: {error}"))?;
                check_copy(&copy).map_err(text)?;
            }
            Err(error) => match mend(&copy) {
                Ok(true) => {}
                Ok(false) => return Err(text(error)),
                Err(reason) => return Err(format!("{error}; could not repair backup: {reason}")),
            },
        }
    }
    seal(partial).map_err(text)?;
    // Later than every copy there is, also after the clock was set back.
    let at = copies(db).map_err(text)?.first().map_or(0, |newest| newest.at + 1).max((host.now)());
    let path = folder(db).join(format!("{at}.sqlite3"));
    fs::rename(partial, &path).and_then(|()| sync_folder(path.parent())).map_err(text)?;
    for old in copies(db).map_err(text)?.iter().skip(KEEP) {
        remove(&old.path).map_err(text)?;
    }
    Ok(Outcome::Made(path))
}

fn due(copies: &[Backup], now: i64) -> bool {
    none_within(copies, now, DAY_MS)
}

fn overdue(copies: &[Backup], now: i64) -> bool {
    none_within(copies, now, OVERDUE_MS)
}

fn none_within(copies: &[Backup], now: i64, age: i64) -> bool {
    !copies.iter().any(|copy| (0..age).contains(&(now - copy.at)))
}

/// Has `store`'s connection write every row deleted from a `DELETABLE` table into
/// `deleted_content`, in the deleting transaction and whichever code path or cascade did it.
/// The triggers are this connection's own; older versions ignore the table.
fn record_deletions(store: &Store) -> Result<()> {
    if store.trackers_usable {
        store.db.execute_batch("CREATE TABLE IF NOT EXISTS deleted_content(seq INTEGER PRIMARY KEY, kind TEXT, id TEXT)").map_err(text)?;
    }
    // A newer schema gets no new table. Triggers without it would make every deletion fail.
    store.db.prepare("SELECT seq,kind,id FROM main.deleted_content").map_err(text)?;
    DELETABLE.iter().try_for_each(|table| {
        store.db.execute_batch(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS record_deleted_{table} AFTER DELETE ON main.{table}
             BEGIN INSERT INTO deleted_content(kind,id) VALUES('{table}',OLD.id); END;"
        )).map_err(text)
    })
}

/// A `DELETABLE` entry with the recorded ids that are still gone.
type Deleted = (&'static str, Vec<Value>);

fn deleted_rows(db: &Connection) -> rusqlite::Result<Vec<Deleted>> {
    DELETABLE.into_iter().map(|table| {
        let mut query = db.prepare(&format!("SELECT d.id FROM deleted_content d WHERE d.kind=?1 AND NOT EXISTS(SELECT 1 FROM {table} l WHERE l.id=d.id)"))?;
        let ids = query.query_map([table], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok((table, ids))
    }).collect()
}

/// Takes what the user deleted out of every copy. A copy that cannot be changed now (too little
/// space, damage) stays as it is, unless a newer one is good, and the record stays until every
/// copy is done. Rows missing from the live database for any other reason are never looked at.
fn settle_deleted(store: &Mutex<Store>, db: &Path, host: &Host) -> Result<()> {
    let newest = || -> Result<Option<i64>> {
        store.lock().map_err(text)?.db.query_row("SELECT MAX(seq) FROM deleted_content WHERE seq>0", [], |row| row.get(0)).map_err(text)
    };
    if newest()?.is_none() {
        return Ok(());
    }
    // A copy another process is making may still get the rows: look again when it is done.
    let Some(_lock) = lock_folder(&folder(db))? else { return Ok(()) };
    let Some(last) = newest()? else { return Ok(()) };
    let deleted = deleted_rows(&store.lock().map_err(text)?.db).map_err(text)?;
    let _background = crate::crash_guard::os_exec::ScopedBackgroundQoS::enter().ok();
    let (mut clean, mut failed, mut replaced) = (Vec::new(), None, false);
    for copy in copies(db).map_err(text)? {
        let Err(error) = take_out(store, &copy.path, &deleted, host) else {
            clean.push(copy);
            continue;
        };
        // Check each candidate only once, and only when an older copy needs it.
        replaced = replaced || clean.drain(..).any(|newer| trial_restore(&newer.path, host) == Ok(true));
        let error = match replaced.then(|| remove(&copy.path)) {
            Some(Err(gone)) => format!("{error}; {gone}"),
            _ => error,
        };
        failed.get_or_insert(format!("the copy from {}: {error}", copy.date()));
    }
    if let Some(error) = failed {
        return Err(error);
    }
    store.lock().map_err(text)?.db.execute("DELETE FROM deleted_content WHERE seq BETWEEN 1 AND ?1", [last]).map(drop).map_err(text)
}

/// Reads the tables themselves: an index of the copy may miss a row (see [`check`]).
fn holds(copy: &Connection, deleted: &[Deleted]) -> Result<bool> {
    for (table, ids) in deleted {
        let mut query = copy.prepare(&format!("SELECT 1 FROM main.{table} o NOT INDEXED WHERE o.id=?1")).map_err(text)?;
        for id in ids {
            if query.exists([id]).map_err(text)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Deletes the rows, and what cascades from them, from a second copy that then takes `copy`'s
/// name in one rename, so there is a whole checked copy at every moment.
fn take_out(store: &Mutex<Store>, copy: &Path, deleted: &[Deleted], host: &Host) -> Result<()> {
    if !holds(&open_copy(copy).map_err(text)?, deleted)? {
        return Ok(());
    }
    let partial = copy.with_file_name(PARTIAL);
    sweep(&partial).map_err(text)?;
    let done = rewrite(store, copy, &partial, deleted, host);
    if done.is_err() {
        sweep(&partial).map_err(text)?;
    }
    done
}

// Read one complete definition under the live lock. Column order differs between
// upgraded databases and fresh ones, so bind by name when updating the copy.
fn live_schedule(db: &Connection, id: &Value) -> Result<Option<Vec<(String, Value)>>> {
    db.query_row("SELECT * FROM task_schedules WHERE id=?1", [id], |row| {
        row.as_ref().column_names().into_iter().enumerate()
            .map(|(i, name)| Ok((name.to_owned(), row.get(i)?))).collect()
    }).optional().map_err(text)
}

fn copy_schedule(copy: &Connection, columns: &[String], id: &Value, row: &[(String, Value)]) -> rusqlite::Result<bool> {
    let mut assignments = Vec::new();
    let mut values = vec![id];
    for (name, value) in row {
        if name == "id" {
            continue;
        }
        if !columns.contains(name) {
            // Older copies acquire these defaults when opened.
            if (matches!(name.as_str(), "agent_provider" | "agent_model") && *value == Value::Null)
                || (name == "saved_remotely" && *value == Value::Integer(0))
            {
                continue;
            }
            return Ok(false);
        }
        if *value != Value::Null {
            // A workflow is a group of schedules, not a foreign key.
            let reference = match name.as_str() {
                // Do not turn an empty New task into a schedule target on restore.
                "session_id" | "watch_session_id" => "SELECT 1 FROM sessions WHERE id=?1 AND NOT (
                    draft=1 AND NOT EXISTS(SELECT 1 FROM messages WHERE session_id=sessions.id)
                    AND id NOT IN (SELECT session_id FROM architect_workers)
                    AND id NOT IN (SELECT parent_session_id FROM architect_workers))",
                "created_by_session" => "SELECT 1 FROM sessions WHERE id=?1",
                "workflow_id" => "SELECT 1 FROM task_schedules WHERE workflow_id=?1",
                _ => "",
            };
            if !reference.is_empty() && !copy.prepare(reference)?.exists([value])? {
                return Ok(false);
            }
        }
        values.push(value);
        assignments.push(format!("\"{}\"=?{}", name.replace('"', "\"\""), values.len()));
    }
    let sql = format!("UPDATE OR ABORT task_schedules SET {} WHERE id=?1", assignments.join(","));
    match copy.execute(&sql, rusqlite::params_from_iter(values)) {
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) => return Ok(false),
        Ok(0) => return Ok(false),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    // As in schedules::would_loop, follow enabled after schedules from the target.
    // Check each move against the snapshot including earlier moves, dropping the one that closes a loop.
    let removed = copy.execute(
        "DELETE FROM task_schedules WHERE id=?1 AND enabled=1 AND kind='after' AND watch_session_id IN (
            WITH RECURSIVE reach(id) AS (
                SELECT session_id FROM task_schedules WHERE id=?1
                UNION SELECT t.session_id FROM task_schedules t JOIN reach r ON t.watch_session_id=r.id
                WHERE t.enabled=1 AND t.kind='after' AND t.id IS NOT ?1
            ) SELECT id FROM reach
        )", [id],
    )?;
    Ok(removed == 0)
}

// Capture both sets of links before any move or cascade can erase a connection.
// A step may have changed its predecessor, or gained its first successor, since the copy.
fn relink_schedules(store: &Mutex<Store>, copy: &Connection, threads: &[Value]) -> Result<bool> {
    let mut affected = copy.prepare("SELECT id FROM task_schedules NOT INDEXED WHERE session_id=?1 OR watch_session_id=?1").map_err(text)?;
    let mut ids = Vec::new();
    for thread in threads {
        let found = affected.query_map([thread], |row| row.get::<_, Value>(0)).and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()).map_err(text)?;
        for id in found {
            if !ids.contains(&id) { ids.push(id); }
        }
    }
    if ids.is_empty() {
        return Ok(false);
    }
    let columns = copy.prepare("SELECT name FROM pragma_table_info('task_schedules')").map_err(text)?
        .query_map([], |row| row.get(0)).and_then(|rows| rows.collect::<rusqlite::Result<Vec<String>>>()).map_err(text)?;
    let links = "SELECT id,chain_from_id,workflow_id FROM task_schedules NOT INDEXED WHERE chain_from_id IS NOT NULL OR workflow_id IS NOT NULL";
    let (moves, live_links) = {
        let live = store.lock().map_err(text)?;
        let db = live.db.unchecked_transaction().map_err(text)?;
        let mut moves = Vec::new();
        for id in ids {
            if let Some(row) = live_schedule(&db, &id)? {
                moves.push((id, row));
            }
        }
        let rows = db.prepare(links).map_err(text)?.query_map([], |r| Ok((r.get::<_, Value>(0)?, r.get::<_, Value>(1)?, r.get::<_, Value>(2)?)))
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>()).map_err(text)?;
        (moves, rows)
    };
    if moves.is_empty() {
        return Ok(false);
    }
    copy.execute_batch("PRAGMA journal_mode=MEMORY; PRAGMA ignore_check_constraints=OFF;
        CREATE TEMP TABLE links(id,prev,workflow);
        CREATE TEMP TABLE moved(id PRIMARY KEY)").map_err(text)?;
    if columns.iter().any(|name| name == "chain_from_id") {
        copy.execute(&format!("INSERT INTO links {links}"), []).map_err(text)?;
    }
    for link in live_links {
        copy.execute("INSERT INTO links VALUES(?1,?2,?3)", link).map_err(text)?;
    }
    let mut refresh = false;
    for (id, row) in moves {
        copy.execute("INSERT OR IGNORE INTO moved VALUES(?1)", [&id]).map_err(text)?;
        if !copy_schedule(copy, &columns, &id, &row).map_err(text)? {
            refresh = true;
        }
    }
    copy.execute_batch("PRAGMA journal_mode=OFF; PRAGMA ignore_check_constraints=ON").map_err(text)?;
    copy.execute_batch("CREATE TEMP TABLE quiet AS WITH RECURSIVE connected(id) AS (
        SELECT id FROM moved WHERE id IN (
            SELECT id FROM links WHERE prev IS NOT NULL UNION SELECT prev FROM links
            UNION SELECT a.id FROM links a JOIN links b ON a.workflow=b.workflow WHERE a.id<>b.id
        )
        UNION SELECT prev FROM links JOIN connected c ON links.id=c.id WHERE prev IS NOT NULL
        UNION SELECT links.id FROM links JOIN connected c ON prev=c.id
        UNION SELECT b.id FROM links a JOIN connected c ON a.id=c.id JOIN links b ON a.workflow=b.workflow
    ) SELECT id FROM connected").map_err(text)?;
    let quiet = copy.execute("UPDATE task_schedules SET enabled=0,next_run_at=NULL,trigger_ok=NULL WHERE id IN quiet", []).map_err(text)?;
    if refresh || quiet > 0 {
        request_refresh(store)?;
    }
    Ok(quiet > 0 && columns.iter().any(|name| name == "chain_from_id"))
}

// Re-enabling an after step keeps both its predecessor and the thread it watches.
// A mismatched pair could then accept an unrelated turn. Remove broken links after
// all cascades, including those downstream of a step that could not be copied.
fn check_chains(copy: &Connection) -> Result<()> {
    let mut remove = copy.prepare("DELETE FROM task_schedules WHERE id IN quiet AND chain_from_id IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM task_schedules p WHERE p.id=task_schedules.chain_from_id AND p.session_id=task_schedules.watch_session_id)").map_err(text)?;
    while remove.execute([]).map_err(text)? > 0 {}
    Ok(())
}

// Persist before publishing this rewrite. Automatic deletion sequence numbers start at one.
fn request_refresh(store: &Mutex<Store>) -> Result<()> {
    store.lock().map_err(text)?.db.execute("INSERT OR IGNORE INTO deleted_content(seq,kind) VALUES(0,'refresh')", []).map_err(text)?;
    eprintln!("PandaCode: a moved schedule needs a fresh database backup");
    Ok(())
}

fn refresh_requested(store: &Store) -> Result<bool> {
    store.db.query_row("SELECT EXISTS(SELECT 1 FROM deleted_content WHERE seq=0 AND kind='refresh')", [], |row| row.get(0)).map_err(text)
}

fn rewrite(store: &Mutex<Store>, copy: &Path, partial: &Path, deleted: &[Deleted], host: &Host) -> Result<()> {
    let need = |bytes: u64| match (host.free)(copy.parent().unwrap_or(copy)) {
        Ok(free) if free < bytes => Err("too little free disk space".to_string()),
        result => result.map(drop).map_err(text),
    };
    need(RESERVE)?;
    if (host.clone)(copy, partial).is_err() {
        need(RESERVE + size(copy))?;
        sweep(partial).and_then(|()| fs::copy(copy, partial)).map_err(text)?;
    }
    {
        let db = Connection::open_with_flags(partial, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(text)?;
        schema_v38::register_recovery_utf8(&db).map_err(text)?;
        // Rows and what cascades from them are found by index, which may miss some (see `check`).
        // After an error the file is thrown away, but a refused REINDEX has to leave it whole.
        db.execute_batch("PRAGMA synchronous=OFF").map_err(text)?;
        match db.execute_batch("REINDEX") {
            // Two rows a unique index should have kept apart. What the old indexes miss is found below.
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) => {}
            made => made.map_err(text)?,
        }
        let orphans = || db.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| row.get::<_, i64>(0)).map_err(text);
        let before = orphans()?;
        // Deletions need no journal. `secure_delete` blanks the text.
        db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON; PRAGMA ignore_check_constraints=ON").map_err(text)?;
        let mut chains = false;
        for (table, ids) in deleted {
            if *table == "sessions" && !ids.is_empty() && has(&db, "task_schedules", "watch_session_id")? {
                chains = relink_schedules(store, &db, ids)?;
            }
            let mut delete = db.prepare(&format!("DELETE FROM main.{table} WHERE id=?1")).map_err(text)?;
            for id in ids {
                if *table == "bot_memories" {
                    crate::bots::clear_memory_excerpt(&db, id, None).map_err(text)?;
                }
                delete.execute([id]).map_err(text)?;
            }
        }
        if chains { check_chains(&db)?; }
        check(&db).map_err(text)?;
        if holds(&db, deleted)? || orphans()? > before {
            return Err("its damaged indexes hide some of the deleted content".into());
        }
    }
    seal(partial).and_then(|()| fs::rename(partial, copy)).and_then(|()| sync_folder(copy.parent())).map_err(text)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Activity {
    Idle,
    Running,
    Stopped,
}

/// Idle: no run at two ticks in a row and nothing saved between them, or no run for
/// `MAX_NOISY_TICKS` (some services save now and then on their own).
#[derive(Default)]
struct Quiet {
    ticks: u32,
    changes: Option<u64>,
}

impl Quiet {
    fn tick(&mut self, activity: Activity, changes: u64) -> bool {
        if activity != Activity::Idle {
            *self = Self::default();
            return false;
        }
        self.ticks += 1;
        self.changes.replace(changes) == Some(changes) || self.ticks > MAX_NOISY_TICKS
    }
}

/// Starts the backup thread: one wakeup per `TICK`, which also settles the deletions since the
/// last one. It only ever tries the store lock for the clone, holds it for single queries
/// otherwise, and dies with the process, so quitting never waits for it.
pub(crate) fn start(store: std::sync::Arc<Mutex<Store>>, activity: impl Fn() -> Activity + Send + 'static) -> Result<()> {
    let db = {
        let store = store.lock().map_err(text)?;
        record_deletions(&store)?;
        store.path.clone()
    };
    let run = move || {
        let mut quiet = Quiet::default();
        let mut not_before = 0;
        let mut retrying = false;
        let mut skip = 0;
        loop {
            if skip > 0 {
                skip -= 1;
            } else if let Err(error) = settle_deleted(&store, &db, &SYSTEM) {
                eprintln!("PandaCode: deleted content is still in a database backup: {error}");
                skip = DELETED_RETRY_TICKS - 1;
            }
            std::thread::sleep(TICK);
            let activity = activity();
            if activity == Activity::Stopped {
                return;
            }
            let Some((changes, refresh)) = store.try_lock().ok().map(|store| (store.db.total_changes(), refresh_requested(&store))) else { continue };
            let refresh = refresh.unwrap_or_else(|error| {
                eprintln!("PandaCode: could not check for a pending database backup: {error}");
                false
            });
            let now = super::now();
            let idle = quiet.tick(activity, changes);
            // The lower bound frees a wait set before the clock was moved back.
            if (retrying || !refresh) && (not_before - DAY_MS..not_before).contains(&now) {
                continue;
            }
            let made = match copies(&db) {
                // A missing schedule is as urgent as an overdue copy. Only clones run while busy.
                Ok(copies) if !(refresh || idle && due(&copies, now) || overdue(&copies, now)) => continue,
                Ok(_) => make(&store, &db, &SYSTEM, idle),
                Err(error) => Err(text(error)),
            };
            let wait = match made {
                Ok(Outcome::Made(_)) => DAY_MS,
                Ok(Outcome::Busy) => 0,
                Ok(Outcome::LowSpace) => {
                    eprintln!("PandaCode: no database backup, too little free disk space");
                    RETRY_MS
                }
                Err(error) => {
                    eprintln!("PandaCode: the database backup failed: {error}");
                    RETRY_MS
                }
            };
            not_before = now + wait;
            retrying = wait == RETRY_MS;
        }
    };
    std::thread::Builder::new().name("database-backup".into()).spawn(run).map(drop).map_err(text)
}

/// The database is missing or empty although there are copies of it.
const LOST: &str = "the database file is missing or empty";
/// Starts every error about a restore. It can quote SQLite's words about the copy.
const NOT_IN_PLACE: &str = "The database backup could not be put in place";

/// No database file, or one without a byte in it. SQLite would start a new database there.
fn absent(db: &Path) -> bool {
    match fs::metadata(db) {
        Ok(meta) => meta.len() == 0,
        // SQLite creates a missing file through a link too. An unmounted disk has no
        // resolvable parent directory: leave that open for SQLite to refuse.
        Err(error) if missing(&error) => match fs::symlink_metadata(db) {
            Err(error) => missing(&error),
            Ok(meta) => meta.is_symlink() && crate::live_checkpoint::real_path(db)
                .is_some_and(|path| fs::symlink_metadata(path).is_err_and(|error| missing(&error))),
        },
        Err(_) => false,
    }
}

/// The copies are there or may be, but cannot be read now.
fn unread(error: impl std::fmt::Display) -> String {
    format!("PandaCode's database backups could not be read: {error}. Nothing was changed. Start PandaCode again to try again")
}

/// Fails before a lost database is replaced by an empty one whose copies would push out the
/// good ones. Without any copy it is a first launch. Costs a normal open one `stat`.
pub(crate) fn refuse_lost(db: &Path) -> Result<()> {
    if absent(db) && !copies(db).map_err(unread)?.is_empty() { Err(LOST.into()) } else { Ok(()) }
}

pub(crate) fn is_lost(error: &str) -> bool {
    error == LOST
}

/// Whether opening failed with SQLITE_CORRUPT or SQLITE_NOTADB, or found the database lost.
/// `Store::open` reports text, and these are the bundled SQLite's own words for the two codes (a
/// test compares them).
pub(crate) fn is_damage(error: &str) -> bool {
    is_lost(error) || !error.starts_with(NOT_IN_PLACE) && ["database disk image is malformed", "file is not a database", "malformed database schema"].iter().any(|words| error.contains(words))
}

/// Under the folder lock, try the restore on a disposable file. Even a kill during
/// REINDEX leaves the original untouched. Only a duplicate key rules the copy out.
fn trial_restore(copy: &Path, host: &Host) -> Result<bool> {
    let partial = copy.with_file_name(PARTIAL);
    sweep(&partial).map_err(text)?;
    let attempt = || -> Result<bool> {
        if (host.clone)(copy, &partial).is_err() {
            if (host.free)(copy.parent().unwrap_or(copy)).map_err(text)? < size(copy) {
                return Err("too little free disk space".into());
            }
            sweep(&partial).and_then(|()| fs::copy(copy, &partial)).map_err(text)?;
        }
        let db = Connection::open_with_flags(&partial, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(text)?;
        let settle = match begin_settle(&db) {
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation) => return Ok(false),
            result => result.map_err(text)?,
        };
        finish_settle(settle, (host.now)())?;
        Ok(true)
    };
    let result = attempt();
    sweep(&partial).map_err(text)?;
    result
}

/// The newest copy that still passes its check and is PandaCode's. Only a bad copy is passed over:
/// one that cannot be read now is an error, or an older copy, or none, would be used in its place.
pub(crate) fn newest_good(db: &Path) -> Result<Option<Backup>> {
    let candidates = copies(db).map_err(unread)?;
    let compare = candidates.len() > 1;
    let mut duplicate = false;
    for copy in candidates {
        match open_copy(&copy.path).and_then(|opened| check_copy(&opened)) {
            Ok(()) if compare => {
                let _lock = lock_folder(&folder(db)).map_err(unread)?.ok_or_else(|| unread("the backups are busy"))?;
                let name = copy.path.file_name().unwrap_or_default().to_string_lossy();
                if trial_restore(&copy.path, &SYSTEM).map_err(|_| unread(name))? {
                    return Ok(Some(copy));
                }
                duplicate = true;
            }
            Ok(()) => return Ok(Some(copy)),
            Err(error) if is_bad(&error) => eprintln!("PandaCode: the database backup from {} is not usable: {error}", copy.date()),
            Err(error) => {
                // SQLite's own text can hold the full path (see `recover_store_with`).
                let (name, error) = (copy.path.file_name().unwrap_or_default().to_string_lossy(), error.sqlite_error().map(text).unwrap_or_default());
                return Err(unread(format!("{name}: {error}")));
            }
        }
    }
    // A lost database must not start empty just because no index can be rebuilt.
    if duplicate { Err(unread("duplicate keys in the backups")) } else { Ok(None) }
}

fn staged(db: &Path) -> PathBuf {
    beside(db, ".restoring")
}

fn staging(db: &Path) -> PathBuf {
    beside(db, ".restoring-partial")
}

/// Removes what a killed backup or restore left half made: each can hold the full history. While
/// another process holds the folder's lock it may be making one, so a later start looks again.
/// Costs a normal open two `stat`s.
pub(crate) fn sweep_left(db: &Path) {
    let left = [folder(db).join(PARTIAL), staging(db)];
    if left.iter().all(|partial| fs::symlink_metadata(partial).is_err()) {
        return;
    }
    let swept = lock_folder(&folder(db)).and_then(|lock| match lock {
        Some(_lock) => left.iter().try_for_each(|partial| sweep(partial)).map_err(text),
        None => Ok(()),
    });
    if let Err(error) = swept {
        eprintln!("PandaCode: could not remove an unfinished database copy: {error}");
    }
}

/// Puts `backup` in the database's place. Once the complete copy is named `.restoring` the
/// restore is decided; an interruption after that is finished by the next launch.
pub(crate) fn restore(db: &Path, backup: &Backup) -> Result<()> {
    let _lock = lock_restore(db)?;
    let (partial, ready) = (staging(db), staged(db));
    let copy = || -> io::Result<()> {
        remove(&partial)?;
        fs::copy(&backup.path, &partial)?;
        // The damaged files are named after this time, also when a later launch finishes.
        File::options().write(true).open(&partial)?.set_modified(SystemTime::now())?;
        seal(&partial)?;
        fs::rename(&partial, &ready)?;
        sync_folder(db.parent())
    };
    copy().map_err(|error| {
        let _ = remove(&partial);
        format!("The database backup could not be restored: {error}")
    })?;
    finish_locked(db)
}

/// Two processes must not move the same files. An error rather than a wait: the other one can hold
/// the lock for minutes, and the next start goes on with whatever it left.
/// A process that runs on the database (`pandacode serve` beside the desktop) would go on writing
/// to the damaged files once they are aside: its lock in `<database>.live` refuses the restore too.
fn lock_restore(db: &Path) -> Result<FolderLock> {
    let lock = lock_folder(&folder(db)).map_err(|error| format!("{NOT_IN_PLACE}: {error}"))?.ok_or_else(|| {
        format!("{NOT_IN_PLACE}: another PandaCode is using this data folder's backups. Nothing was changed. Close it, or wait until it is done, and start PandaCode again")
    })?;
    if crate::live_checkpoint::another_process(db) {
        // Beside the file itself when the database is a link. Never the full path (see `recover_store_with`).
        let locks = beside(&crate::live_checkpoint::real_path(db).unwrap_or_else(|| db.into()), ".live");
        let locks = locks.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("{NOT_IN_PLACE}: another PandaCode, such as pandacode serve, is running on this data folder. Nothing was changed. Stop it, then start PandaCode again. If none is running, look in the folder {locks} beside the database for a file another user made, and remove it"));
    }
    Ok(lock)
}

/// Finishes a decided restore: the damaged files move aside, never deleted, then the copy takes
/// the name in one rename. The database goes first: from then on there is none, so a start that
/// cannot finish keeps the copy and never opens the old database without its WAL. The WAL never
/// meets the restored file either, since that comes last.
/// Also how a server's owner restores: any copy put at `.restoring` is taken at the next start.
/// Costs a normal open one `stat`.
pub(crate) fn finish_restore(db: &Path) -> Result<()> {
    if fs::symlink_metadata(staged(db)).is_err_and(|error| missing(&error)) {
        return Ok(());
    }
    let _lock = lock_restore(db)?;
    finish_locked(db)
}

/// The owner of a server puts `.restoring` there by hand. Settling writes to it, so it must be a
/// file of its own (a write through a link would change the file behind it), and it holds the full
/// history, so nobody else may read it from here on.
fn own_file(ready: &Path, meta: &fs::Metadata) -> Result<()> {
    #[cfg(unix)]
    let shared = || -> Result<bool> { Ok(std::os::unix::fs::MetadataExt::nlink(meta) > 1) };
    #[cfg(windows)]
    let shared = || -> Result<bool> {
        let file = crate::checkout::open_no_follow(ready).map_err(text)?;
        Ok(crate::checkout::windows_file_info(&file)?.links != 1)
    };
    if !meta.is_file() || shared()? {
        return Err("it is a link or not a plain file. What it leads to was not changed. Put a copy of the backup there instead".into());
    }
    owner_only(ready).map_err(text)
}

fn finish_locked(db: &Path) -> Result<()> {
    let ready = staged(db);
    // Another process may have finished it before this one got the lock.
    let meta = match fs::symlink_metadata(&ready) {
        Err(error) if missing(&error) => return Ok(()),
        meta => meta.map_err(|error| format!("{NOT_IN_PLACE}: {error}"))?,
    };
    // `settle_copy` writes to it, also when it fails: a retry after an interrupted move must find
    // the same time, which names the damaged files.
    let keep_time = || -> io::Result<SystemTime> {
        let modified = meta.modified()?;
        File::options().write(true).open(&ready)?.set_modified(modified)?;
        Ok(modified)
    };
    let settled = own_file(&ready, &meta).and_then(|()| settle_copy(&ready, super::now()).inspect_err(|_| drop(keep_time())));
    if let Err(error) = settled {
        if absent(db) {
            // The damaged database is already aside: this may be the only history there is.
            let name = ready.file_name().unwrap_or_default().to_string_lossy();
            return Err(format!("{NOT_IN_PLACE}: {error}. It is kept as {name} in PandaCode's data folder and tried again at the next start"));
        }
        // Never the live file's place, and not in the way of the next launch either.
        let _ = fs::rename(&ready, unused(beside(db, ".restoring-failed")));
        return Err(format!("{NOT_IN_PLACE}: {error}"));
    }
    let finish = || -> io::Result<()> {
        let at: chrono::DateTime<chrono::Utc> = keep_time()?.into();
        // Keep the decision beside the link, but replace the database at its real name.
        // Resolve again on a retry, even when the database itself has already moved.
        let target = if db.is_symlink() {
            crate::live_checkpoint::real_path(db).ok_or_else(|| io::Error::other("cannot resolve the database path"))?
        } else {
            db.to_path_buf()
        };
        match fs::symlink_metadata(&target) {
            Ok(meta) if !meta.is_file() => return Err(io::Error::other("the database target is not a plain file")),
            Err(error) if !missing(&error) => return Err(error),
            _ => {}
        }
        // SQLite can name sidecars after the target (Unix) or the link (Windows).
        // Move the database first, never the link. A retry skips every name already moved.
        for (path, suffixes) in [(target.as_path(), &FILE_SUFFIXES[..]), (db, &FILE_SUFFIXES[1..])] {
            let aside = beside(path, &format!(".damaged-{}", at.format("%Y%m%d-%H%M%S")));
            for suffix in suffixes {
                match fs::rename(beside(path, suffix), unused(beside(&aside, suffix))) {
                    Err(error) if missing(&error) => continue,
                    moved => moved?,
                }
                #[cfg(test)]
                tests::killed_after_a_move()?;
            }
            if target == db {
                break;
            }
        }
        let db = target.as_path();
        match fs::rename(&ready, db) {
            // A link can lead to another volume. Keep the decision until the new file
            // has been installed there by a rename and flushed.
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
                let partial = staging(db);
                remove(&partial)?;
                fs::copy(&ready, &partial)?;
                seal(&partial)?;
                fs::rename(&partial, db)?;
                sync_folder(db.parent())?;
                fs::remove_file(&ready)?;
            }
            result => {
                result?;
                sync_folder(db.parent())?;
            }
        }
        if ready.parent() != db.parent() {
            sync_folder(ready.parent())?;
        }
        Ok(())
    };
    finish().map_err(|error| format!("{NOT_IN_PLACE}: {error}"))
}

/// Queued messages that wait for the user: from a restored copy, or taken by a process that was
/// killed before it saved their prompt (`live_checkpoint`).
pub(crate) const RESTORED_QUEUE: &str =
    "CREATE TABLE IF NOT EXISTS restored_queue(id TEXT PRIMARY KEY REFERENCES queued_messages(id) ON DELETE CASCADE);";

/// What the copy still had to send may have gone out since it was made, so nothing in it sends
/// itself again. Queued messages stay, listed in `restored_queue`: `hold_restored` holds their
/// queues at every launch until the user sends or removes them. Usage-limit resumes and one-off
/// schedules that came due are turned off (`settle_schedules` has the repeating ones). Waiting bot
/// posts become interrupted ones, which bot startup recovery settles as failed. A reply or message
/// that was under way (`live_checkpoint`) gets an owner that never runs, so the next open gives it
/// back, the message held too. Bot channels are off and web chats get a new link: who may write to a
/// bot, and through which link, may have been taken back since. Older versions ignore the extra table, and a copy an older version
/// made may lack any table or column named here. Its indexes are made again first: one with wrong entries
/// passes the check (see [`check`]) and would hide messages. Two rows that a unique index should have
/// kept apart make that fail, and with it the restore.
fn settle_copy(copy: &Path, now: i64) -> Result<()> {
    let db = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(text)?;
    let settle = begin_settle(&db).map_err(text)?;
    finish_settle(settle, now)
}

fn begin_settle(db: &Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    check_copy(db)?;
    let settle = db.unchecked_transaction()?;
    rebuild_indexes(&settle)?;
    Ok(settle)
}

fn finish_settle(settle: rusqlite::Transaction<'_>, now: i64) -> Result<()> {
    if settle.query_row("SELECT EXISTS(SELECT 1 FROM queued_messages)", [], |row| row.get(0)).map_err(text)? {
        settle.execute_batch(RESTORED_QUEUE).map_err(text)?;
        settle.execute("INSERT OR IGNORE INTO restored_queue SELECT id FROM queued_messages", []).map_err(text)?;
    }
    for table in ["live_replies", "queue_deliveries"] {
        // A copy from before these tables has none.
        if settle.table_exists(None, table).map_err(text)? {
            settle.execute(&format!("UPDATE {table} SET owner='restored-'||owner"), []).map_err(text)?;
        }
    }
    if has(&settle, "sessions", "resume_at_reset")? {
        settle.execute("UPDATE sessions SET resume_at_reset=0 WHERE resume_at_reset=1", []).map_err(text)?;
    }
    for table in ["bot_messages", "bot_shared_channel_deliveries"] {
        if has(&settle, table, "status")? {
            settle.execute(&format!("UPDATE {table} SET status='in_progress' WHERE status='queued'"), []).map_err(text)?;
        }
    }
    settle_schedules(&settle, now)?;
    settle_wakes(&settle)?;
    if has(&settle, "bot_channels", "enabled")? {
        settle.execute("UPDATE bot_channels SET enabled=0", []).map_err(text)?;
    }
    // Older clients can send proactive notifications even with the channel off.
    for column in ["notify_channel_id", "notify_thread"] {
        if has(&settle, "bots", column)? {
            settle.execute(&format!("UPDATE bots SET {column}=NULL"), []).map_err(text)?;
        }
    }
    if has(&settle, "bot_channels", "web_token")? {
        // As `bots::channels::web::new_token`: 64 hexadecimal digits.
        settle.execute("UPDATE bot_channels SET web_token=lower(hex(randomblob(32))) WHERE web_token IS NOT NULL", []).map_err(text)?;
    }
    settle.commit().map_err(text)
}

/// Whether a copy, maybe from an older version, has this column.
fn has(db: &Connection, table: &str, column: &str) -> Result<bool> {
    db.column_exists(None, table, column).map_err(text)
}

/// One-off schedules that came due are off. Overdue repeating ones and bot check-ins stay on and
/// move to the slot their scheduler would pick after a run now. A pending `after` run is
/// forgotten: the schedule waits for the next end of the task it watches, unless that task's run
/// was still under way elsewhere, whose end it may have seen already: such a schedule is off.
fn settle_schedules(db: &Connection, now: i64) -> Result<()> {
    use crate::bots::schedule::{local_offset_ms, next_run, next_run_zoned};
    for table in ["task_schedules", "bot_schedules"] {
        if !has(db, table, "next_run_at")? {
            continue;
        }
        db.execute(&format!("UPDATE {table} SET enabled=0 WHERE enabled=1 AND kind='once' AND next_run_at<=?1"), [now]).map_err(text)?;
        // Only tasks have weekly schedules, and only they look at the clock change again.
        let tasks = table == "task_schedules";
        let days = if tasks { "days" } else { "'[]'" };
        let mut overdue = db.prepare(&format!("SELECT rowid,kind,interval_minutes,time_of_day,{days} FROM {table} WHERE enabled=1 AND kind NOT IN ('once','after') AND next_run_at<=?1")).map_err(text)?;
        let slots = overdue.query_map([now], |row| {
            // A value that cannot be read gives no next slot: such a schedule never ran either.
            let (kind, minutes, time) = (row.get::<_, String>(1).unwrap_or_default(), row.get(2).unwrap_or_default(), row.get::<_, Option<String>>(3).unwrap_or_default());
            let days: Vec<i64> = row.get::<_, String>(4).ok().and_then(|days| serde_json::from_str(&days).ok()).unwrap_or_default();
            let next = if tasks { next_run_zoned(&kind, minutes, time.as_deref(), &days, now, local_offset_ms) } else { next_run(&kind, minutes, time.as_deref(), now, local_offset_ms(now)) };
            Ok((row.get(0)?, next))
        }).and_then(|rows| rows.collect::<rusqlite::Result<Vec<(i64, Option<i64>)>>>()).map_err(text)?;
        for (row, next) in slots {
            db.execute(&format!("UPDATE {table} SET next_run_at=?2 WHERE rowid=?1"), (row, next)).map_err(text)?;
        }
    }
    if has(db, "task_schedules", "trigger_ok")? {
        db.execute("UPDATE task_schedules SET next_run_at=NULL,trigger_ok=NULL WHERE kind='after' AND next_run_at IS NOT NULL", []).map_err(text)?;
        // A run still under way on another computer or in the cloud is attached again and ends
        // again, although its end before the restore may have woken the schedule already. Other
        // threads on other computers are interrupted at open (`storage::sql::restarting_session`).
        let mut running = Vec::new();
        if has(db, "sessions", "remote_device")? && has(db, "machine_threads", "session_id")? {
            running.push("status IN ('running','waiting') AND remote_device IS NOT NULL AND id IN (SELECT session_id FROM machine_threads)");
        }
        if has(db, "sessions", "cloud")? {
            // As `cloud_agents::active_runs`.
            running.push("CASE WHEN json_valid(cloud) THEN json_extract(cloud,'$.runId') IS NOT NULL END");
        }
        if !running.is_empty() {
            let running = format!("({})", running.join(") OR ("));
            db.execute(&format!("UPDATE task_schedules SET enabled=0 WHERE enabled=1 AND kind='after' AND watch_session_id IN (SELECT id FROM sessions WHERE {running})"), []).map_err(text)?;
        }
    }
    if has(db, "bots", "next_heartbeat_at")? {
        db.execute("UPDATE bots SET next_heartbeat_at=?1+heartbeat_minutes*60000 WHERE heartbeat_minutes>0 AND next_heartbeat_at<=?1", [now]).map_err(text)?;
    }
    Ok(())
}

/// Turns PandaCode starts by itself at launch: for threads on other computers that settled, for the
/// answer to a link request, and for queued workers of a team at rest.
fn settle_wakes(db: &Connection) -> Result<()> {
    if has(db, "machine_threads", "reported_by")? {
        // Without `reported_by`, `recover_wakes` cannot claim one again. A thread still running on
        // its computer reports when it ends; one whose computer is unknown is interrupted at open.
        db.execute("UPDATE machine_threads SET reported=1,reported_by=NULL WHERE session_id NOT IN (SELECT id FROM sessions WHERE status IN ('running','waiting') AND remote_device IS NOT NULL)", []).map_err(text)?;
    }
    // As `abandon_wake`: a wake its agent never answered goes, or `recover_wakes` delivers it again.
    db.execute(
        "DELETE FROM messages WHERE role='coordination' AND content LIKE '%\"kind\":\"machine_link\"%'
           AND id IN (SELECT (SELECT MAX(id) FROM messages m WHERE m.session_id=s.id) FROM sessions s)",
        [],
    ).map_err(text)?;
    if has(db, "architect_teams", "content")? {
        // Opening the copy interrupts a running team, and with it the workers that wait to start.
        db.execute(
            "UPDATE architect_teams SET content=json_set(content,'$.status','running')
             WHERE CASE WHEN json_valid(content,2) THEN json_extract(content,'$.status')='ready'
               AND EXISTS(SELECT 1 FROM json_each(content,'$.workers') w WHERE json_extract(content,w.fullkey||'.status')='queued') END",
            [],
        ).map_err(text)?;
    }
    Ok(())
}

/// Holds every queue that still has a message listed in `restored_queue`. Until there is one the
/// table does not exist and this is one failed `prepare`.
pub(crate) fn hold_restored(store: &Store) {
    let Ok(mut query) = store.db.prepare("SELECT q.id,q.session_id FROM restored_queue r JOIN queued_messages q ON q.id=r.id") else { return };
    let held = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?))).and_then(|rows| rows.collect::<rusqlite::Result<Vec<(String, String)>>>());
    match held {
        Ok(entries) => entries.iter().for_each(|(id, session)| {
            crate::message_queue::hold_returned(id, session);
        }),
        Err(error) => eprintln!("PandaCode: could not hold the restored queues: {error}"),
    }
}

/// `path`, or the first `path.N` that does not exist: a rename must not replace an older file.
fn unused(path: PathBuf) -> PathBuf {
    let taken = |path: &Path| fs::symlink_metadata(path).is_ok();
    if !taken(&path) {
        return path;
    }
    (2..).map(|n| beside(&path, &format!(".{n}"))).find(|other| !taken(other)).unwrap_or(path)
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
