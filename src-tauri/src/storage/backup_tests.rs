use super::*;
use rusqlite::ffi;
use std::cell::{Cell, RefCell};
use std::ffi::CStr;

const NOW: i64 = 1_800_000_000_000;
const PLENTY: u64 = 1 << 50;

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("pandacode-backup-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn db(&self) -> PathBuf {
        self.0.join("kingcode.sqlite3")
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A store with two threads; the last message is only in the WAL.
fn store(temp: &Temp) -> (Mutex<Store>, [String; 2]) {
    store_at(temp, &temp.db())
}

/// `store`, for a database whose files are at `real`.
fn store_at(temp: &Temp, real: &Path) -> (Mutex<Store>, [String; 2]) {
    let store = Store::open(&temp.db()).unwrap();
    let project = store.add_canonical_project(&temp.0).unwrap().id;
    let ids = ["one", "two"].map(|name| {
        let id = store.create_session(&project, "codex", "default", "ask").unwrap().id;
        for n in 0..200 {
            store.message(&id, "user", &format!("{name} {n} {}", "text ".repeat(40))).unwrap();
        }
        id
    });
    store.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    store.message(&ids[0], "assistant", "only in the WAL").unwrap();
    assert!(size(&beside(real, "-wal")) > 0);
    (Mutex::new(store), ids)
}

/// Every row of every table, read without `Store::open`'s recovery.
fn rows(path: &Path) -> Vec<String> {
    let db = open_copy(path).unwrap();
    schema_v38::register_recovery_utf8(&db).unwrap();
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").unwrap()
        .query_map([], |row| row.get(0)).unwrap().map(|name| name.unwrap()).collect();
    let mut all = Vec::new();
    for table in tables {
        let mut query = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = query.column_count();
        let found = query.query_map([], |row| Ok((0..columns).map(|at| format!("{:?}", row.get_ref(at).unwrap())).collect::<Vec<_>>())).unwrap();
        let mut found: Vec<String> = found.map(|row| format!("{table} {:?}", row.unwrap())).collect();
        found.sort();
        all.extend(found);
    }
    assert!(all.iter().filter(|row| row.starts_with("messages ")).count() > 400);
    all
}

/// Copies both files the slow way, so clone tests run on every system. The test's own
/// connection is the only one, so losing its POSIX locks does not matter.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::copy(from, to).map(drop)
}
fn unsupported(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn make_at(store: &Mutex<Store>, db: &Path, at: i64) -> PathBuf {
    match make(store, db, &Host { now: &|| at, free: &|_| Ok(PLENTY), clone: &copy_file }, true).unwrap() {
        Outcome::Made(path) => path,
        other => panic!("{other:?}"),
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn a_copy_holds_every_row_in_one_private_file() {
    for clone in [&copy_file as &dyn Fn(&Path, &Path) -> io::Result<()>, &unsupported, &clone_file] {
        let temp = Temp::new();
        let (store, _) = store(&temp);
        let made = make(&store, &temp.db(), &Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone }, true).unwrap();
        let path = folder(&temp.db()).join(format!("{NOW}.sqlite3"));
        assert_eq!(made, Outcome::Made(path.clone()));
        assert_eq!(names(&folder(&temp.db())), [format!("{NOW}.sqlite3"), "lock".into()]);
        assert_eq!(rows(&path), rows(&temp.db()));
        let version = |path: &Path| open_copy(path).unwrap().pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!((version(&path), version(&temp.db())), (37, 37));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&folder(&temp.db())), mode(&path)), (0o700, 0o600));
        }
        // The live store keeps working, with its own wait for other writers.
        let store = store.lock().unwrap();
        assert_eq!(store.db.pragma_query_value(None, "busy_timeout", |row| row.get::<_, i64>(0)).unwrap(), 5000);
        assert!(store.db.is_autocommit());
    }
}

#[test]
fn the_newest_two_copies_are_kept_and_one_is_due_a_day() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    assert!(due(&copies(&db).unwrap(), NOW));
    for day in 0..4 {
        make_at(&store, &db, NOW + day * DAY_MS);
    }
    assert_eq!(copies(&db).unwrap().iter().map(|copy| copy.at).collect::<Vec<_>>(), [NOW + 3 * DAY_MS, NOW + 2 * DAY_MS]);
    assert!(!due(&copies(&db).unwrap(), NOW + 4 * DAY_MS - 1));
    assert!(due(&copies(&db).unwrap(), NOW + 4 * DAY_MS));
    // The clock was set back: the new copy still sorts as the newest.
    make_at(&store, &db, NOW);
    assert_eq!(copies(&db).unwrap().iter().map(|copy| copy.at).collect::<Vec<_>>(), [NOW + 3 * DAY_MS + 1, NOW + 3 * DAY_MS]);
}

#[test]
fn low_space_skips_the_copy_and_leaves_nothing() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    let try_with = |free: u64, clone: &dyn Fn(&Path, &Path) -> io::Result<()>| make(&store, &db, &Host { now: &|| NOW, free: &|_| Ok(free), clone }, true).unwrap();
    let wal = size(&beside(&db, "-wal"));
    assert_eq!(try_with(RESERVE + wal - 1, &|_, _| panic!("cloned")), Outcome::LowSpace);
    assert_eq!(try_with(RESERVE + 2 * size(&db) - 1, &unsupported), Outcome::LowSpace);
    assert_eq!(names(&folder(&db)), ["lock"]);
    let partial = folder(&db).join(PARTIAL);
    let free = |_: &Path| Ok(if partial.exists() { RESERVE } else { PLENTY });
    assert_eq!(make(&store, &db, &Host { free: &free, ..ROOMY }, true).unwrap(), Outcome::LowSpace);
    assert_eq!(names(&folder(&db)), ["lock"]);
    assert!(matches!(try_with(RESERVE + wal + 2 * size(&db), &copy_file), Outcome::Made(_)));
    assert!(matches!(try_with(RESERVE + 2 * size(&db), &unsupported), Outcome::Made(_)));
}

const CHILD_DB: &str = "PANDACODE_BACKUP_TEST_DB";

/// The process `a_kill_between_the_two_clone_steps_leaves_no_good_copy` kills; a no-op otherwise.
#[test]
fn clone_child() {
    let Some(db) = std::env::var_os(CHILD_DB).map(PathBuf::from) else { return };
    let store = Mutex::new(Store::open(&db).unwrap());
    let steps = Cell::new(0);
    let stuck = |from: &Path, to: &Path| {
        if steps.replace(steps.get() + 1) == 0 {
            return copy_file(from, to);
        }
        println!("between");
        loop {
            std::thread::park();
        }
    };
    let _ = make(&store, &db, &Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone: &stuck }, true);
}

#[test]
fn a_kill_between_the_two_clone_steps_leaves_no_good_copy() {
    use std::io::BufRead;
    let temp = Temp::new();
    let db = temp.db();
    drop(store(&temp));
    let entry = concat!(module_path!(), "::clone_child").split_once("::").unwrap().1;
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", entry, "--nocapture", "-q", "--test-threads=1"])
        .env(CHILD_DB, &db)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let reached = io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(io::Result::ok).any(|line| line.contains("between"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(reached, "the child never got between the steps");
    assert_eq!(names(&folder(&db)), ["lock", PARTIAL]);
    assert!(copies(&db).unwrap().is_empty() && newest_good(&db).unwrap().is_none());
    // The next launch opens the database, takes the dead process's lock and sweeps its partial.
    let store = Mutex::new(Store::open(&db).unwrap());
    let made = make_at(&store, &db, NOW);
    assert_eq!(names(&folder(&db)), [format!("{NOW}.sqlite3"), "lock".into()]);
    assert_eq!(rows(&made), rows(&db));
}

#[test]
fn a_copy_that_fails_its_check_is_dropped_and_the_older_one_stays() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    let good = make_at(&store, &db, NOW);
    let root = page_of(&store.lock().unwrap(), "messages");
    let broken = |from: &Path, to: &Path| {
        copy_file(from, to)?;
        if !to.to_string_lossy().ends_with("-wal") { damage(to, root); }
        Ok(())
    };
    assert!(make(&store, &db, &Host { now: &|| NOW + DAY_MS, free: &|_| Ok(PLENTY), clone: &broken }, true).is_err());
    assert_eq!(copies(&db).unwrap(), [Backup { path: good, at: NOW }]);
    assert!(!folder(&db).join(PARTIAL).exists());
}

#[test]
fn a_busy_store_or_writer_is_never_waited_for() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    let host = Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone: &|_, _| panic!("cloned") };
    let held = store.lock().unwrap();
    assert_eq!(make(&store, &db, &host, true).unwrap(), Outcome::Busy);
    drop(held);
    let writer = Connection::open(&db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    assert_eq!(make(&store, &db, &host, true).unwrap(), Outcome::Busy);
    assert!(started.elapsed() < Duration::from_secs(4), "waited for the writer");
}

fn page_of(store: &Store, table: &str) -> u64 {
    store.db.query_row("SELECT rootpage FROM sqlite_schema WHERE name=?1", [table], |row| row.get::<_, i64>(0)).unwrap() as u64
}

fn write_at(path: &Path, at: u64, bytes: &[u8]) {
    use std::io::{Seek, Write};
    let mut file = File::options().write(true).open(path).unwrap();
    file.seek(io::SeekFrom::Start(at)).unwrap();
    file.write_all(bytes).unwrap();
}

fn damage(path: &Path, page: u64) {
    write_at(path, (page - 1) * 4096, &[0xAA; 4096]);
}

/// Replaces every frame's page with garbage and gives the WAL valid checksums again, as when
/// bad data was written: SQLite would silently ignore a frame whose checksum is wrong.
fn damage_wal(path: &Path) {
    let mut wal = fs::read(path).unwrap();
    let little = u32::from_be_bytes(wal[..4].try_into().unwrap()) & 1 == 0;
    let word = |bytes: &[u8]| if little { u32::from_le_bytes(bytes.try_into().unwrap()) } else { u32::from_be_bytes(bytes.try_into().unwrap()) };
    let sum = |mut s: [u32; 2], bytes: &[u8]| {
        for pair in bytes.as_chunks::<8>().0 {
            s[0] = s[0].wrapping_add(word(&pair[..4])).wrapping_add(s[1]);
            s[1] = s[1].wrapping_add(word(&pair[4..])).wrapping_add(s[0]);
        }
        s
    };
    let mut running = sum([0, 0], &wal[..24]);
    assert_eq!(running[0].to_be_bytes(), wal[24..28]);
    // The database header page is always read first.
    wal[32..36].copy_from_slice(&1u32.to_be_bytes());
    for frame in wal[32..].as_chunks_mut::<{ 24 + 4096 }>().0 {
        frame[24..].fill(0xAA);
        running = sum(sum(running, &frame[..8]), &frame[24..]);
        frame[16..20].copy_from_slice(&running[0].to_be_bytes());
        frame[20..24].copy_from_slice(&running[1].to_be_bytes());
    }
    fs::write(path, wal).unwrap();
}

#[test]
fn a_damaged_header_page_or_wal_is_recognised_and_restored_row_for_row() {
    for case in ["header", "page", "wal"] {
        let temp = Temp::new();
        let (store, _) = store(&temp);
        let db = temp.db();
        let copy = make_at(&store, &db, NOW);
        let before = rows(&db);
        let store = store.into_inner().unwrap();
        // Every open reads this table. Damage it does not run into is not noticed at launch.
        let read_at_open = page_of(&store, "architect_library");
        // A process that died: the WAL stays behind.
        let wal = beside(&db, "-wal");
        let saved = fs::read(&wal).unwrap();
        drop(store);
        match case {
            "header" => write_at(&db, 0, &[0xAA; 100]),
            "page" => damage(&db, read_at_open),
            _ => {
                fs::write(&wal, &saved).unwrap();
                damage_wal(&wal);
            }
        }
        let damaged = [fs::read(&db).unwrap(), fs::read(&wal).unwrap_or_default()];
        let error = Store::open(&db).err().unwrap_or_else(|| panic!("{case} opened"));
        assert!(is_damage(&error), "{case}: {error}");
        let backup = newest_good(&db).unwrap().unwrap();
        assert_eq!(backup, Backup { path: copy.clone(), at: NOW });

        restore(&db, &backup).unwrap();
        assert_eq!(rows(&db), before, "{case}");
        assert!(!staged(&db).exists() && copy.exists());
        let aside = names(&temp.0).into_iter().filter(|name| name.contains(".damaged-")).map(|name| temp.0.join(name)).collect::<Vec<_>>();
        let main = aside.iter().find(|path| !path.to_string_lossy().ends_with("-wal") && !path.to_string_lossy().ends_with("-shm")).unwrap();
        assert!(fs::read(main).unwrap() == damaged[0], "{case}: the damaged database is kept as it was");
        if case == "wal" {
            assert!(fs::read(beside(main, "-wal")).unwrap() == damaged[1], "the damaged WAL is kept beside it");
        }
        let store = Store::open(&db).unwrap();
        assert_eq!(store.db.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get::<_, i64>(0)).unwrap(), 401);
        assert_eq!(store.db.pragma_query_value(None, "journal_mode", |row| row.get::<_, String>(0)).unwrap(), "wal");
    }
}

#[test]
fn a_copy_that_went_bad_is_passed_over_for_the_older_one() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let old = make_at(&store, &temp.db(), NOW);
    let new = make_at(&store, &temp.db(), NOW + DAY_MS);
    damage(&new, page_of(&store.lock().unwrap(), "messages"));
    assert_eq!(newest_good(&temp.db()).unwrap().unwrap().path, old);
}

#[test]
fn only_what_is_wrong_with_the_copy_itself_makes_it_bad() {
    let bad = |code| is_bad(&rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
    for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_NOTADB, ffi::SQLITE_ERROR] {
        assert!(bad(code), "{code}");
    }
    for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED, ffi::SQLITE_IOERR, ffi::SQLITE_IOERR_READ, ffi::SQLITE_CANTOPEN, ffi::SQLITE_PERM, ffi::SQLITE_READONLY, ffi::SQLITE_AUTH, ffi::SQLITE_NOMEM, ffi::SQLITE_FULL] {
        assert!(!bad(code), "{code}");
    }
    // The bundled SQLite's words for a page it could not read.
    assert!(!is_bad(&failed_check("Tree 5 page 7: unable to get the page. error code=266")));
    assert!(!is_bad(&failed_check("Tree 5 page 7 cell 0: failed to get page 9")));
    assert!(is_bad(&failed_check("Tree 5 page 7: unable to get the page. error code=11")));
    assert!(is_bad(&failed_check("Tree 5 page 7: btreeInitPage() returns error code 11")));
}

#[test]
fn a_copy_without_pandacodes_tables_is_passed_over_for_the_older_one() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    let old = make_at(&store, &db, NOW);
    let new = folder(&db).join(format!("{}.sqlite3", NOW + DAY_MS));
    for schema in [None, Some("VACUUM"), Some("PRAGMA user_version=37; CREATE TABLE sessions(id TEXT)")] {
        let _ = fs::remove_file(&new);
        match schema {
            None => fs::write(&new, b"").unwrap(),
            Some(sql) => Connection::open(&new).unwrap().execute_batch(sql).unwrap(),
        }
        check(&open_copy(&new).unwrap()).expect("SQLite finds nothing wrong with it");
        assert_eq!(newest_good(&db).unwrap().unwrap().path, old, "{schema:?}");
    }
}

#[test]
fn a_file_put_up_for_restore_must_be_a_private_file_of_its_own() {
    #[cfg(unix)]
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[cfg(unix)]
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    // Windows has no such modes.
    #[cfg(not(unix))]
    let mode = |_: &Path| 0_u32;
    let expected = |bits: u32| if cfg!(unix) { bits } else { 0 };
    for lost in [false, true] {
        let temp = Temp::new();
        let (live, _) = store(&temp);
        let db = temp.db();
        let copy = make_at(&live, &db, NOW);
        let before = rows(&db);
        drop(live);
        if lost {
            FILE_SUFFIXES.iter().for_each(|suffix| remove(&beside(&db, suffix)).unwrap());
        }
        let target = temp.0.join("target.sqlite3");
        fs::copy(&copy, &target).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&target, PermissionsExt::from_mode(0o644)).unwrap();
        let bytes = fs::read(&target).unwrap();
        type Put = fn(&Path, &Path);
        let puts: &[Put] = &[
            // Windows lets only some users make one.
            #[cfg(unix)]
            |to, at| symlink(to, at).unwrap(),
            |to, at| fs::hard_link(to, at).unwrap(),
            |_, at| fs::create_dir(at).unwrap(),
        ];
        for put in puts {
            put(&target, &staged(&db));
            let error = finish_restore(&db).unwrap_err();
            assert!(error.contains("link") && error.contains("not changed") && !is_damage(&error), "{error}");
            assert!(fs::read(&target).unwrap() == bytes && mode(&target) == expected(0o644), "the target is as it was");
            assert_eq!(fs::symlink_metadata(staged(&db)).is_ok(), lost, "kept only while there is no database");
            assert_eq!(db.exists(), !lost);
            if lost {
                let at = staged(&db);
                if at.is_dir() { fs::remove_dir(at).unwrap() } else { fs::remove_file(at).unwrap() }
            }
        }
        // A copy made by hand can be readable by everyone. It is private before it is opened.
        fs::copy(&target, staged(&db)).unwrap();
        assert_eq!(mode(&staged(&db)), expected(0o644));
        finish_restore(&db).unwrap();
        assert_eq!((rows(&db), mode(&db)), (before, expected(0o600)));
    }
    let source = include_str!("backup.rs");
    let own = &source[source.find("fn own_file(").unwrap()..];
    assert!(own[..own.find("\n}\n").unwrap()].ends_with("owner_only(ready).map_err(text)"));
    assert!(source.contains("own_file(&ready, &meta).and_then(|()| settle_copy(&ready, super::now())"));
}

#[test]
fn a_start_removes_what_a_killed_backup_or_restore_left() {
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    make_at(&live, &db, NOW);
    drop(live);
    let left = ["-wal", "-journal", ""].iter().flat_map(|suffix| [beside(&folder(&db).join(PARTIAL), suffix), beside(&staging(&db), suffix)]).collect::<Vec<_>>();
    let there = || left.iter().filter(|path| path.exists()).count();
    left.iter().for_each(|path| fs::write(path, "history").unwrap());
    // Another process is making one now.
    let other = File::options().write(true).open(folder(&db).join("lock")).unwrap();
    other.lock().unwrap();
    drop(crate::early_startup::open_store(&db).unwrap());
    assert_eq!(there(), left.len());
    other.unlock().unwrap();
    drop(crate::early_startup::open_store(&db).unwrap());
    assert_eq!(there(), 0);
    assert_eq!(copies(&db).unwrap().len(), 1, "the good copy stays");
}

#[test]
fn bot_channels_of_a_restored_copy_are_off_and_old_web_links_are_dead() {
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    {
        let store = live.lock().unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES('bot','b',?1,'codex','default','ask',1,1)", [project]).unwrap();
        store.db.execute_batch("INSERT INTO bot_channels(id,bot_id,kind,enabled,web_token,created_at) VALUES('chat','bot','telegram',1,NULL,1),('page','bot','web',1,'old-link',1),('other','bot','web',1,'other-link',1);
            INSERT INTO bot_pairings(channel_id,sender_id,sender_name,status,code,created_at) VALUES('chat','42','Sam','approved','1234',1)").unwrap();
        crate::bots::set_notify_target(&store, "bot", Some("chat"), Some("42")).unwrap();
    }
    make_at(&live, &db, NOW);
    drop(live);
    fs::write(&db, [0xAA; 8192]).unwrap();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();
    let store = Store::open(&db).unwrap();
    let channels = crate::bots::channels::list(&store, "bot").unwrap();
    assert!(store.db.prepare("SELECT 1 FROM bots WHERE id='bot' AND notify_channel_id IS NULL AND notify_thread IS NULL").unwrap().exists([]).unwrap());
    assert_eq!(channels.len(), 3);
    assert!(channels.iter().all(|channel| !channel.enabled), "startup connects only channels that are on");
    // Nor does a check-in or a finished run write to whoever was paired then.
    assert!(channels.iter().all(|channel| crate::bots::channels::require_on(channel).is_err()));
    assert!(crate::bots::channels::require_on(&crate::bots::channels::Channel { enabled: true, ..channels[0].clone() }).is_ok());
    let source = include_str!("../bots/channels/mod.rs");
    let send = &source[source.find("pub(crate) async fn send(").unwrap()..];
    assert!(send.find("require_on(&channel)?;").unwrap() < send.find("chunks(").unwrap());
    let token = |id: &str| crate::bots::channels::web_token(&store, id);
    let (page, other) = (token("page").unwrap(), token("other").unwrap());
    assert!(page.len() == 64 && other.len() == 64 && page != other, "each has a new link: {page} {other}");
    assert_eq!(token("chat"), None);
}

#[test]
fn an_interrupted_restore_is_finished_by_the_next_launch() {
    // Killed after each rename: the next launch must reach the same end.
    for moved in 0..3 {
        let temp = Temp::new();
        let (store, _) = store(&temp);
        let db = temp.db();
        let copy = make_at(&store, &db, NOW);
        let before = rows(&db);
        drop(store);
        fs::write(&db, b"damaged").unwrap();
        fs::write(beside(&db, "-wal"), b"old wal").unwrap();
        fs::copy(&copy, staged(&db)).unwrap();
        for suffix in ["", "-wal"].iter().take(moved) {
            fs::rename(beside(&db, suffix), temp.0.join(format!("moved{suffix}"))).unwrap();
        }
        finish_restore(&db).unwrap();
        assert_eq!(rows(&db), before);
        assert!(!staged(&db).exists() && !beside(&db, "-wal").exists());
        finish_restore(&db).unwrap();
        assert_eq!(rows(&db), before, "nothing left to finish");
    }
}

thread_local! {
    /// Ends `finish_locked` after this many renames, as a kill there would. 0: never.
    static KILL_AFTER_MOVES: Cell<usize> = const { Cell::new(0) };
    /// The next `copies` finds a folder that cannot be read.
    static UNREADABLE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn killed_after_a_move() -> io::Result<()> {
    let left = KILL_AFTER_MOVES.get();
    KILL_AFTER_MOVES.set(left.saturating_sub(1));
    if left == 1 { Err(io::Error::other("killed")) } else { Ok(()) }
}

pub(super) fn unreadable() -> io::Result<()> {
    if UNREADABLE.take() { Err(io::Error::other("cannot be read now")) } else { Ok(()) }
}

/// The times in the names of the files set aside, each once.
fn damaged_times(dir: &Path) -> Vec<String> {
    let mut times: Vec<String> = names(dir).into_iter().filter_map(|name| name.split_once(".damaged-").map(|(_, rest)| rest[..15].to_owned())).collect();
    times.sort();
    times.dedup();
    times
}

#[test]
fn a_retry_after_an_interrupted_move_names_every_damaged_file_after_one_time() {
    let temp = Temp::new();
    let (store, ids) = store(&temp);
    let db = temp.db();
    // The check lists it in `restored_queue`, so it writes to the copy.
    crate::message_queue::add(&store.lock().unwrap(), &ids[0], "queued", &serde_json::json!([])).unwrap();
    let copy = make_at(&store, &db, NOW);
    let before = rows(&db);
    drop(store);
    fs::write(&db, b"damaged").unwrap();
    fs::write(beside(&db, "-wal"), b"old wal").unwrap();
    fs::copy(&copy, staged(&db)).unwrap();
    // Chosen an hour ago, so that the time the check writes it differs.
    let chosen = SystemTime::now() - std::time::Duration::from_secs(3600);
    File::options().write(true).open(staged(&db)).unwrap().set_modified(chosen).unwrap();
    KILL_AFTER_MOVES.set(1);
    assert!(finish_restore(&db).unwrap_err().contains("killed"));
    assert!(staged(&db).exists() && !db.exists() && beside(&db, "-wal").exists(), "the database alone moved");
    finish_restore(&db).unwrap();
    let after = rows(&db);
    assert_eq!(after.iter().filter(|row| row.starts_with("restored_queue ")).count(), 1);
    assert_eq!(after.into_iter().filter(|row| !row.starts_with("restored_queue ")).collect::<Vec<_>>(), before);
    let at: chrono::DateTime<chrono::Utc> = chosen.into();
    assert_eq!(damaged_times(&temp.0), [at.format("%Y%m%d-%H%M%S").to_string()]);
}

/// Killed after each of the moves, then the disk is full for two starts: the copy stays up for
/// restore, the old database is never opened without its WAL, and in the end everything is there.
#[test]
fn a_restore_cut_short_after_any_move_is_kept_until_it_can_finish() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    {
        let store = live.lock().unwrap();
        let part = crate::live_checkpoint::Part { generation: 1, end: 2, text: "so".into() };
        crate::live_checkpoint::save(&store, &ids[1], &part).unwrap();
        // More than SQLite's page cache holds, so a check that fails has written to the copy too.
        store.db.execute("WITH RECURSIVE n(n) AS (SELECT 10 UNION ALL SELECT n+1 FROM n WHERE n<40)
            INSERT INTO live_replies SELECT ?1,'gone-'||n,1,n,0,hex(zeroblob(50000)) FROM n", [&ids[1]]).unwrap();
    }
    let copy = make_at(&live, &temp.db(), NOW);
    drop(live);
    // Every try renames the owners once more.
    let all = |db: &Path| {
        Connection::open(db).unwrap().execute("UPDATE live_replies SET owner=replace(owner,'restored-','')", []).unwrap();
        rows(db)
    };
    let whole = {
        let temp = Temp::new();
        fs::copy(&copy, staged(&temp.db())).unwrap();
        finish_restore(&temp.db()).unwrap();
        all(&temp.db())
    };
    let chosen = SystemTime::now() - Duration::from_secs(3600);
    let name = chrono::DateTime::<chrono::Utc>::from(chosen).format("kingcode.sqlite3.damaged-%Y%m%d-%H%M%S").to_string();
    let parts = ["", "-wal", "-shm", "-journal"];
    for moves in 1..=parts.len() {
        let temp = Temp::new();
        let db = temp.db();
        parts.iter().for_each(|part| fs::write(beside(&db, part), format!("damaged{part}")).unwrap());
        fs::copy(&copy, staged(&db)).unwrap();
        let date = || File::options().write(true).open(staged(&db)).unwrap().set_modified(chosen).unwrap();
        date();
        KILL_AFTER_MOVES.set(moves);
        assert!(finish_restore(&db).unwrap_err().contains("killed"));
        let disk = |sql: &str| {
            Connection::open(staged(&db)).unwrap().execute_batch(sql).unwrap();
            date();
        };
        // At the last reply, so what was changed before it no longer fits in the cache.
        disk("CREATE TRIGGER disk BEFORE UPDATE ON live_replies WHEN OLD.end_at=40 BEGIN SELECT RAISE(ABORT,'database or disk is full'); END");
        for _ in 0..2 {
            let error = crate::early_startup::open_store(&db).err().expect("the old database is not opened");
            assert!(error.contains("disk is full") && error.contains(".restoring") && !is_damage(&error), "{moves}: {error}");
            assert!(staged(&db).exists() && !db.exists(), "{moves}: {:?}", names(&temp.0));
            assert!(fs::metadata(staged(&db)).unwrap().modified().unwrap() < chosen + Duration::from_secs(1), "still dated when it was chosen");
        }
        disk("DROP TRIGGER disk");
        finish_restore(&db).unwrap();
        assert!(all(&db) == whole, "{moves}: the whole copy");
        for part in parts {
            assert_eq!(fs::read_to_string(temp.0.join(format!("{name}{part}"))).unwrap(), format!("damaged{part}"), "{moves}");
        }
        assert_eq!(names(&temp.0).len(), 2 + parts.len(), "{moves}: {:?}", names(&temp.0));
    }
}

/// A start looks for the unfinished file itself, so its WAL must never be what is left alone.
#[test]
fn a_sweep_that_stops_halfway_leaves_the_file_the_next_start_looks_for() {
    let temp = Temp::new();
    let partial = temp.0.join(PARTIAL);
    fs::write(&partial, "history").unwrap();
    fs::create_dir(beside(&partial, "-wal")).unwrap();
    sweep(&partial).unwrap_err();
    assert!(partial.exists());
}

/// Windows cannot rename a file another connection keeps open: nothing is lost, and once it is
/// closed the next attempt finishes, every damaged file under one time.
#[cfg(windows)]
#[test]
fn an_open_database_keeps_both_files_until_it_is_closed() {
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    let copy = make_at(&live, &db, NOW);
    fs::copy(&copy, staged(&db)).unwrap();
    let error = finish_restore(&db).unwrap_err();
    assert!(error.contains(NOT_IN_PLACE), "{error}");
    assert!(db.exists() && staged(&db).exists());
    let before = rows(&copy);
    drop(live);
    finish_restore(&db).unwrap();
    assert!(!staged(&db).exists());
    assert_eq!(rows(&db), before);
    assert_eq!(damaged_times(&temp.0).len(), 1, "{:?}", names(&temp.0));
}

#[test]
fn a_restore_never_replaces_files_set_aside_earlier() {
    let temp = Temp::new();
    let taken = temp.0.join("aside");
    assert_eq!(unused(taken.clone()), taken);
    fs::write(&taken, b"1").unwrap();
    fs::write(temp.0.join("aside.2"), b"2").unwrap();
    assert_eq!(unused(taken), temp.0.join("aside.3"));
}

#[test]
fn only_sqlites_two_damage_codes_count() {
    let words = |code| unsafe { CStr::from_ptr(ffi::sqlite3_errstr(code)) }.to_str().unwrap();
    for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_NOTADB] {
        assert!(is_damage(words(code)), "{}", words(code));
    }
    for code in [ffi::SQLITE_BUSY, ffi::SQLITE_LOCKED, ffi::SQLITE_PERM, ffi::SQLITE_READONLY, ffi::SQLITE_FULL, ffi::SQLITE_CANTOPEN, ffi::SQLITE_IOERR, ffi::SQLITE_ERROR, ffi::SQLITE_AUTH] {
        assert!(!is_damage(words(code)), "{}", words(code));
    }
    assert!(!is_damage("malformed JSON"));

    let temp = Temp::new();
    let (store, _) = store(&temp);
    let other = Connection::open(temp.db()).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    store.lock().unwrap().db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let locked = other.execute_batch("BEGIN IMMEDIATE").unwrap_err().to_string();
    assert!(!is_damage(&locked), "{locked}");
    let store = store.into_inner().unwrap();
    store.db.execute_batch("ROLLBACK; PRAGMA user_version=99").unwrap();
    drop((store, other));
    assert!(Store::open(&temp.db()).err().is_none_or(|error| !is_damage(&error)), "a newer schema");
}

const ROOMY: Host = Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone: &copy_file };

fn settle(store: &Mutex<Store>, db: &Path) {
    settle_deleted(store, db, &ROOMY).unwrap();
}

fn delete(store: &Mutex<Store>, table: &str, id: &str) {
    assert_eq!(store.lock().unwrap().db.execute(&format!("DELETE FROM {table} WHERE id=?1"), [id]).unwrap(), 1);
}

fn has(path: &Path, table: &str, id: &str) -> bool {
    open_copy(path).unwrap().query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id=?1)"), [id], |row| row.get(0)).unwrap()
}

/// Deletions still to be taken out of the copies.
fn waiting(db: &Path) -> i64 {
    open_copy(db).unwrap().query_row("SELECT COUNT(*) FROM deleted_content", [], |row| row.get(0)).unwrap()
}

/// Two copies of a store that records deletions.
fn copied(temp: &Temp) -> (Mutex<Store>, [String; 2], [PathBuf; 2]) {
    let (store, ids) = store(temp);
    record_deletions(&store.lock().unwrap()).unwrap();
    let made = [NOW, NOW + DAY_MS].map(|at| make_at(&store, &temp.db(), at));
    (store, ids, made)
}

/// Runs `delete` on a live store with two copies and tells whether thread one left both.
fn thread_one_goes_after(delete: impl Fn(&Store, &[String; 2])) -> bool {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    delete(&store.lock().unwrap(), &ids);
    settle(&store, &db);
    assert_eq!(waiting(&db), 0);
    assert_eq!(copies(&db).unwrap().len(), 2, "the copies themselves stay");
    assert_eq!(names(&folder(&db)).len(), 3, "nothing but the copies and the lock");
    let held = made.each_ref().map(|copy| {
        check(&open_copy(copy).unwrap()).unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(copy).unwrap().permissions()) & 0o777, 0o600);
        let text = |thread: &str| -> i64 {
            open_copy(copy).unwrap().query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1", [thread], |row| row.get(0)).unwrap()
        };
        let held = has(copy, "sessions", &ids[0]);
        assert_eq!(text(&ids[0]), if held { 201 } else { 0 }, "messages go with their thread");
        // Gone from the file, not only from the table.
        let words = fs::read(copy).unwrap().windows(15).any(|bytes| bytes == b"only in the WAL");
        assert_eq!(words, held);
        held
    });
    assert_eq!(held[0], held[1]);
    !held[0]
}

#[test]
fn deleting_content_for_good_takes_it_out_of_every_copy() {
    assert!(thread_one_goes_after(|store, ids| assert_eq!(store.db.execute("DELETE FROM sessions WHERE id=?1", [&ids[0]]).unwrap(), 1)), "a thread");
    assert!(thread_one_goes_after(|store, ids| {
        let project = store.session(&ids[0]).unwrap().project_id;
        store.remove_project(&project).unwrap();
    }), "a project's threads, by cascade");
    assert!(!thread_one_goes_after(|store, _| {
        let project = store.projects().unwrap()[0].id.clone();
        let draft = store.create_session(&project, "codex", "default", "ask").unwrap().id;
        store.db.execute("DELETE FROM sessions WHERE id=?1", [draft]).unwrap();
    }), "something no copy holds");
    assert!(!thread_one_goes_after(|store, ids| {
        store.db.execute_batch("BEGIN").unwrap();
        store.db.execute("DELETE FROM sessions WHERE id=?1", [&ids[0]]).unwrap();
        store.db.execute_batch("ROLLBACK").unwrap();
    }), "a deletion that was rolled back");
    assert!(!thread_one_goes_after(|store, ids| {
        store.message(&ids[0], "error", "failed").unwrap();
        store.dismiss_error_messages(&ids[0], &[store.db.last_insert_rowid()]).unwrap();
    }), "a dismissed error");
}

#[test]
fn deleting_a_thread_keeps_schedules_moved_or_watching_another_thread() {
    let temp = Temp::new();
    let (store, [a, b]) = store(&temp);
    let db = temp.db();
    let target = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        let target = live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap().id;
        live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_by_session,created_at,updated_at) VALUES
            ('moved',?1,'t','p','once',NULL,'agent',?1,1,1),
            ('watch',?3,'t','p','after',?1,'user',NULL,1,1),
            ('stayed',?1,'t','p','once',NULL,'user',NULL,1,1),
            ('unaffected',?2,'t','snapshot','once',NULL,'user',NULL,1,1),
            ('deleted',?2,'t','p','once',NULL,'user',NULL,1,1)", (&a, &b, &target)).unwrap();
        live.db.execute("UPDATE task_schedules SET prompt='obsolete instruction',kind='interval',interval_minutes=30,next_run_at=123 WHERE id='moved'", []).unwrap();
        target
    };
    let copy = make_at(&store, &db, NOW);
    {
        let live = store.lock().unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1,prompt='replacement',kind='after',watch_session_id=?2,
            interval_minutes=NULL,next_run_at=NULL,enabled=0,run_count=2,max_runs=3,updated_at=4 WHERE id='moved'", (&b, &target)).unwrap();
        live.db.execute("UPDATE task_schedules SET watch_session_id=?1,prompt='new watch' WHERE id='watch'", [&b]).unwrap();
        live.db.execute("UPDATE task_schedules SET prompt='later' WHERE id='unaffected'", []).unwrap();
    }
    delete(&store, "task_schedules", "deleted");
    delete(&store, "sessions", &a);
    settle(&store, &db);
    let saved = open_copy(&copy).unwrap();
    assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='moved' AND session_id=?1 AND created_by_session IS NULL").unwrap().exists([&b]).unwrap());
    assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='watch' AND session_id=?1 AND watch_session_id=?2").unwrap().exists((&target, &b)).unwrap());
    let definition = |db: &Connection, id: &str| {
        db.query_row("SELECT * FROM task_schedules WHERE id=?1", [id], |row| {
            (0..row.as_ref().column_count()).map(|i| row.get(i)).collect::<rusqlite::Result<Vec<Value>>>()
        }).unwrap()
    };
    let enabled = saved.prepare("SELECT * FROM task_schedules").unwrap().column_index("enabled").unwrap();
    for id in ["moved", "watch"] {
        let mut expected = definition(&store.lock().unwrap().db, id);
        assert_eq!(expected[enabled], Value::Integer(i64::from(id == "watch")));
        expected[enabled] = Value::Integer(0);
        assert_eq!(definition(&saved, id), expected);
    }
    assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='unaffected' AND prompt='snapshot'").unwrap().exists([]).unwrap());
    assert!(!fs::read(&copy).unwrap().windows(20).any(|bytes| bytes == b"obsolete instruction"));
    assert!(!has(&copy, "task_schedules", "stayed"));
    assert!(!has(&copy, "task_schedules", "deleted"));
    assert!(!has(&copy, "sessions", &a));
    assert!(!fs::read(copy).unwrap().windows(15).any(|bytes| bytes == b"only in the WAL"));
    assert!(refresh_requested(&store.lock().unwrap()).unwrap());
    assert_eq!(waiting(&db), 1);
}

#[test]
fn moved_schedules_stay_off_when_the_copy_has_older_thread_permissions() {
    let temp = Temp::new();
    let (store, [a, b]) = store(&temp);
    let db = temp.db();
    let other = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        live.db.execute("UPDATE sessions SET mode='full' WHERE id=?1", [&b]).unwrap();
        live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,interval_minutes,created_by,created_at,updated_at,next_run_at) VALUES
            ('phone',?1,'t','old','once',NULL,'user',1,1,?3),
            ('repeat',?1,'t','old','interval',30,'user',1,1,?3),
            ('unchanged',?2,'t','keep','once',NULL,'user',1,1,?3)", (&a, &b, NOW + DAY_MS)).unwrap();
        live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap().id
    };
    make_at(&store, &db, NOW);
    {
        let live = store.lock().unwrap();
        live.db.execute("UPDATE sessions SET mode='ask' WHERE id=?1", [&b]).unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1,prompt='new '||id,saved_remotely=1 WHERE session_id=?2", (&b, &a)).unwrap();
    }
    delete(&store, "sessions", &a);
    settle(&store, &db);
    let older = newest_good(&db).unwrap().unwrap();
    let refresh = refresh_requested(&store.lock().unwrap()).unwrap();
    let pending = waiting(&db);
    let fresh = make_at(&store, &db, NOW + 1);
    assert_eq!(waiting(&db), 0);
    delete(&store, "sessions", &other);
    settle(&store, &db);
    assert_eq!(waiting(&db), 0);
    assert!(!has(&older.path, "sessions", &other));
    assert_eq!(open_copy(&fresh).unwrap().query_row("SELECT count(*) FROM task_schedules JOIN sessions ON sessions.id=session_id
        WHERE mode='ask' AND enabled=1 AND next_run_at=?1", [NOW + DAY_MS], |r| r.get::<_, i64>(0)).unwrap(), 3);
    drop(store);
    restore(&db, &older).unwrap();
    let saved = Store::open(&db).unwrap();
    assert_eq!(saved.session(&b).unwrap().mode, "full");
    assert!(!has(&db, "sessions", &a));
    for (id, rule) in [("phone", "kind='once'"), ("repeat", "kind='interval' AND interval_minutes=30")] {
        assert!(saved.db.prepare(&format!("SELECT 1 FROM task_schedules WHERE id=?1 AND session_id=?2 AND prompt='new '||id
            AND saved_remotely=1 AND enabled=0 AND next_run_at IS NULL AND trigger_ok IS NULL AND {rule}")).unwrap().exists((id, &b)).unwrap(), "{id}");
    }
    assert!(saved.db.prepare("SELECT 1 FROM task_schedules WHERE id='unchanged' AND enabled=1 AND next_run_at=?1").unwrap().exists([NOW + DAY_MS]).unwrap());
    assert!(refresh);
    assert_eq!(pending, 1);
}

// The snapshot keeps A -> B even though the live database turns it off before moving B -> C.
fn restored_after_moves(two_moves: bool, back_to_a: bool) -> (i64, bool) {
    let temp = Temp::new();
    let (store, [a, b]) = store(&temp);
    let db = temp.db();
    let (c, d) = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        let project = live.session(&a).unwrap().project_id;
        let c = live.create_session(&project, "codex", "default", "ask").unwrap().id;
        let d = live.create_session(&project, "codex", "default", "ask").unwrap().id;
        for (id, watch, target) in [("original", &a, &b), ("first", &b, &c), ("second", &d, &c)] {
            if id == "second" && !two_moves {
                continue;
            }
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_at,updated_at)
                VALUES(?1,?2,'t','p','after',?3,'user',1,1)", (id, target, watch)).unwrap();
        }
        (c, d)
    };
    make_at(&store, &db, NOW);
    {
        let live = store.lock().unwrap();
        live.db.execute("UPDATE task_schedules SET enabled=0 WHERE id='original'", []).unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1,prompt='new' WHERE id='first'", [if back_to_a { &a } else { &d }]).unwrap();
        if two_moves {
            live.db.execute("UPDATE task_schedules SET session_id=?1 WHERE id='second'", [&a]).unwrap();
        }
    }
    delete(&store, "sessions", &c);
    settle(&store, &db);
    let refresh = refresh_requested(&store.lock().unwrap()).unwrap();
    drop(store);
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();
    let restored = Store::open(&db).unwrap();
    let saved = &restored.db;
    assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='original' AND enabled=1 AND kind='after' AND watch_session_id=?1 AND session_id=?2")
        .unwrap().exists((&a, &b)).unwrap());
    assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='first' AND enabled=0 AND kind='after' AND watch_session_id=?1 AND session_id=?2 AND prompt='new'")
        .unwrap().exists((&b, if back_to_a { &a } else { &d })).unwrap());
    if two_moves {
        assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='second' AND enabled=0 AND kind='after' AND watch_session_id=?1 AND session_id=?2")
            .unwrap().exists((&d, &a)).unwrap());
        crate::schedules::set_enabled(&restored, "second", true, NOW).unwrap();
    }
    let enable = crate::schedules::set_enabled(&restored, "first", true, NOW);
    if back_to_a || two_moves {
        assert!(enable.unwrap_err().contains("would loop"));
    } else {
        enable.unwrap();
    }
    let moved = saved.query_row("SELECT count(*) FROM task_schedules WHERE id!='original'", [], |row| row.get(0)).unwrap();
    (moved, refresh)
}

#[test]
fn moved_after_cannot_close_a_loop_with_an_old_schedule() {
    let (moved, refresh) = restored_after_moves(false, true);
    assert_eq!(moved, 1, "A -> B -> A");
    assert!(refresh);
}

#[test]
fn moved_after_schedules_cannot_close_a_loop_together() {
    let (moved, refresh) = restored_after_moves(true, false);
    assert_eq!(moved, 2, "both moves survive but only one can join A -> B");
    assert!(refresh);
}

#[test]
fn moved_after_without_a_loop_is_kept() {
    let (moved, refresh) = restored_after_moves(false, false);
    assert_eq!(moved, 1);
    assert!(refresh);
}

#[test]
fn a_moved_schedule_that_needs_a_missing_column_or_reference_requests_a_fresh_copy() {
    for (before, edit) in [
        ("ALTER TABLE task_schedules DROP COLUMN chain_from_id", "prompt='new'"),
        ("ALTER TABLE task_schedules DROP COLUMN agent_model", "agent_model='new model'"),
        ("", "workflow_id='new workflow'"),
        ("", "chain_from_id='new step',kind='after',watch_session_id=(SELECT session_id FROM task_schedules WHERE id='new step')"),
        ("CREATE UNIQUE INDEX unique_prompt ON task_schedules(prompt)", "prompt='taken'"),
    ] {
        let temp = Temp::new();
        let (store, [a, b]) = store(&temp);
        let db = temp.db();
        let watched = {
            let live = store.lock().unwrap();
            record_deletions(&live).unwrap();
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,created_by,created_at,updated_at) VALUES
                ('moved',?1,'t','old','once','user',1,1),('other',?2,'t','taken','once','user',1,1)", (&a, &b)).unwrap();
            live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap().id
        };
        let copy = make_at(&store, &db, NOW);
        Connection::open(&copy).unwrap().execute_batch(before).unwrap();
        {
            let live = store.lock().unwrap();
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,created_by,created_at,updated_at,workflow_id)
                VALUES('new step',?1,'t','first','once','user',1,1,'new workflow')", [&watched]).unwrap();
            live.db.execute(&format!("UPDATE task_schedules SET session_id=?1,{edit} WHERE id='moved'"), [&b]).unwrap();
        }
        delete(&store, "sessions", &a);
        settle(&store, &db);
        assert!(!has(&copy, "task_schedules", "moved"), "{edit}");
        assert!(has(&copy, "task_schedules", "other"));
        assert!(!has(&copy, "sessions", &a));
        assert!(refresh_requested(&store.lock().unwrap()).unwrap(), "{edit}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn copying_pages_preserves_non_utf8_folder_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let dir = temp.0.join(std::ffi::OsStr::from_bytes(b"copies-\xff"));
    fs::create_dir(&dir).unwrap();
    let copy = dir.join(PARTIAL);
    copy_pages(&temp.db(), &copy).unwrap();
    assert_eq!(rows(&copy), rows(&temp.db()));
    drop(store);
}

#[test]
fn moving_a_one_off_quiets_links_from_both_databases() {
    for linked_in_copy in [true, false] {
        let temp = Temp::new();
        let (store, [old, new]) = store(&temp);
        let db = temp.db();
        let destination;
        let link = "UPDATE task_schedules SET chain_from_id='first' WHERE id='second'";
        {
            let live = store.lock().unwrap();
            record_deletions(&live).unwrap();
            destination = live.create_session(&live.session(&old).unwrap().project_id, "codex", "default", "ask").unwrap().id;
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,chain_from_id,created_by,created_at,updated_at,next_run_at,trigger_ok) VALUES
                ('first',?1,'t','old','once',NULL,NULL,'user',1,1,100,0),
                ('second',?2,'t','p','after',?1,NULL,'user',1,1,101,1),
                ('third',?3,'t','p','after',?2,'second','user',1,1,102,1),
                ('alone',?2,'t','p','once',NULL,NULL,'user',1,1,103,NULL)",
                (&old, &new, live.create_session(&live.session(&old).unwrap().project_id, "codex", "default", "ask").unwrap().id)).unwrap();
            if linked_in_copy { live.db.execute(link, []).unwrap(); }
        }
        let copy = make_at(&store, &db, NOW);
        {
            let live = store.lock().unwrap();
            live.db.execute("UPDATE task_schedules SET session_id=?1,prompt='new',next_run_at=200 WHERE id='first'", [&destination]).unwrap();
            live.db.execute("UPDATE task_schedules SET watch_session_id=?1,chain_from_id=NULL WHERE id='second'", [&destination]).unwrap();
            if !linked_in_copy { live.db.execute(link, []).unwrap(); }
        }
        delete(&store, "sessions", &old);
        settle(&store, &db);
        let saved = open_copy(&copy).unwrap();
        assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='first' AND prompt='new' AND enabled=0 AND next_run_at IS NULL AND trigger_ok IS NULL").unwrap().exists([]).unwrap());
        assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='third' AND enabled=0 AND next_run_at IS NULL AND trigger_ok IS NULL").unwrap().exists([]).unwrap());
        assert!(saved.prepare("SELECT 1 FROM task_schedules WHERE id='alone' AND enabled=1 AND next_run_at=103").unwrap().exists([]).unwrap());
        assert!(refresh_requested(&store.lock().unwrap()).unwrap());
    }
}

#[test]
fn moving_a_predecessor_quiets_an_untouched_successor_and_workflow_sibling() {
    let temp = Temp::new();
    let (store, [old, middle]) = store(&temp);
    let db = temp.db();
    let new = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        let project = live.session(&old).unwrap().project_id;
        let create = || live.create_session(&project, "codex", "default", "ask").unwrap().id;
        live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,chain_from_id,workflow_id,created_by,created_at,updated_at,last_run_at) VALUES
            ('first',?2,'t','p','after',?1,NULL,NULL,'user',1,1,10),
            ('second',?3,'t','p','after',?2,'first','group','user',1,1,NULL),
            ('sibling',?3,'t','p','once',NULL,NULL,'group','user',1,1,NULL)", (&old, &middle, create())).unwrap();
        create()
    };
    let copy = make_at(&store, &db, NOW);
    {
        let live = store.lock().unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1,watch_session_id=?2 WHERE id='first'", (&new, &middle)).unwrap();
        live.db.execute("UPDATE task_schedules SET watch_session_id=?1 WHERE id='second'", [&new]).unwrap();
    }
    delete(&store, "sessions", &old);
    settle(&store, &db);
    let saved = Store::open(&copy).unwrap();
    assert_eq!(crate::schedules::trigger(&saved, &middle, true, NOW).unwrap(), 0);
    assert!(!crate::schedules::get(&saved, "sibling").unwrap().enabled);
    assert!(!crate::schedules::get(&saved, "first").unwrap().enabled);
    assert!(refresh_requested(&store.lock().unwrap()).unwrap());
}

#[test]
fn deleting_a_published_task_also_removes_its_unpublished_queue_from_the_copy() {
    let temp = Temp::new();
    let (store, [a, _]) = store(&temp);
    let db = temp.db();
    let draft = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        let draft = live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap();
        live.mark_draft(&draft.id).unwrap();
        crate::message_queue::add(&live, &draft.id, "queued", &serde_json::json!([])).unwrap();
        draft.id
    };
    let copy = make_at(&store, &db, NOW);
    store.lock().unwrap().message(&draft, "user", "published").unwrap();
    delete(&store, "sessions", &draft);
    settle(&store, &db);
    assert!(!has(&copy, "sessions", &draft));
}

#[test]
fn relinking_a_workflow_keeps_live_moved_rows_and_switches_off_both_ends() {
    use crate::schedules::{get, trigger};
    for pending in [false, true] {
        let temp = Temp::new();
        let (store, [old, middle]) = store(&temp);
        let db = temp.db();
        let (new, last) = {
            let live = store.lock().unwrap();
            record_deletions(&live).unwrap();
            let project = live.session(&old).unwrap().project_id;
            let create = || live.create_session(&project, "codex", "default", "ask").unwrap().id;
            let (new, last) = (create(), create());
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,chain_from_id,created_by,created_at,updated_at,last_run_at,run_count,max_runs) VALUES
                ('first',?2,'t','p','after',?1,NULL,'user',1,1,10,1,4),
                ('second',?3,'t','p','after',?2,'first','user',1,1,20,1,3)", (&old, &middle, &last)).unwrap();
            if pending {
                live.db.execute("UPDATE task_schedules SET kind='interval',interval_minutes=5,watch_session_id=NULL,last_run_at=30,run_count=2 WHERE id='first'", []).unwrap();
                live.db.execute("UPDATE task_schedules SET session_id=?1,next_run_at=40,trigger_ok=1,consecutive_failures=1 WHERE id='second'", [&old]).unwrap();
            }
            (new, last)
        };
        let copy = make_at(&store, &db, NOW);
        {
            let live = store.lock().unwrap();
            live.db.execute("UPDATE task_schedules SET watch_session_id=?1,last_run_at=30,run_count=2 WHERE id='first' AND kind='after'", [&new]).unwrap();
            live.db.execute("UPDATE task_schedules SET session_id=?1,last_run_at=50,run_count=2,next_run_at=NULL,trigger_ok=NULL,consecutive_failures=0 WHERE id='second'", [&last]).unwrap();
        }
        delete(&store, "sessions", &old);
        settle(&store, &db);
        assert!(!open_copy(&copy).unwrap().prepare("SELECT 1 FROM task_schedules WHERE enabled OR next_run_at IS NOT NULL OR trigger_ok IS NOT NULL").unwrap().exists([]).unwrap());
        assert!(refresh_requested(&store.lock().unwrap()).unwrap());
        settle_copy(&copy, NOW).unwrap();
        let restored = Store::open(&copy).unwrap();
        assert_eq!(trigger(&restored, &middle, true, NOW).unwrap(), 0);
        let second = get(&restored, "second").unwrap();
        assert_eq!(second.session_id, last);
        assert_eq!(second.run_count, if pending { 2 } else { 1 });
        let first = get(&restored, "first").unwrap();
        assert_eq!(first.last_run_at, Some(30));
        if !pending {
            assert_eq!(first.watch_session_id, Some(new));
        }
    }
}

#[test]
fn a_moved_step_loses_its_predecessor_in_the_same_rewrite() {
    let temp = Temp::new();
    let (store, [a, b]) = store(&temp);
    let db = temp.db();
    let watched = {
        let live = store.lock().unwrap();
        record_deletions(&live).unwrap();
        let watched = live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap().id;
        live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_at,updated_at) VALUES
            ('first',?2,'t','first','after',?1,'user',1,1),('second',?1,'t','second','once',NULL,'user',1,1)", (&a, &watched)).unwrap();
        watched
    };
    let copy = make_at(&store, &db, NOW);
    Connection::open(&copy).unwrap().execute_batch("ALTER TABLE task_schedules DROP COLUMN agent_model").unwrap();
    {
        let live = store.lock().unwrap();
        live.db.execute("UPDATE task_schedules SET kind='once',watch_session_id=NULL,agent_model='new model' WHERE id='first'", []).unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1,kind='after',watch_session_id=?2,chain_from_id='first' WHERE id='second'", (&b, &watched)).unwrap();
    }
    delete(&store, "sessions", &a);
    settle(&store, &db);
    assert!(!has(&copy, "task_schedules", "first"));
    assert!(!has(&copy, "task_schedules", "second"));
    assert!(refresh_requested(&store.lock().unwrap()).unwrap());
}

#[test]
fn a_schedule_moved_to_a_draft_in_the_copy_survives_the_startup_sweep() {
    for column in ["session_id", "watch_session_id"] {
        let temp = Temp::new();
        let (store, [a, b]) = store(&temp);
        let db = temp.db();
        let destination = {
            let live = store.lock().unwrap();
            record_deletions(&live).unwrap();
            let pair = if column == "session_id" { (&a, &b) } else { (&b, &a) };
            live.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_at,updated_at)
                VALUES('moved',?1,'t','p','after',?2,'user',1,1)", pair).unwrap();
            let new = live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap();
            live.mark_draft(&new.id).unwrap().id
        };
        let copy = make_at(&store, &db, NOW);
        assert!(has(&copy, "sessions", &destination));
        {
            let live = store.lock().unwrap();
            live.message(&destination, "user", "published").unwrap();
            live.db.execute(&format!("UPDATE task_schedules SET {column}=?1"), [&destination]).unwrap();
        }
        delete(&store, "sessions", &a);
        settle(&store, &db);
        assert!(refresh_requested(&store.lock().unwrap()).unwrap(), "{column}");
        make_at(&store, &db, NOW + 1);
        drop(store);
        restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();
        let saved = Store::open(&db).unwrap();
        saved.discard_empty_drafts_before(i64::MAX).unwrap();
        assert!(saved.db.prepare(&format!("SELECT 1 FROM task_schedules WHERE id='moved' AND {column}=?1")).unwrap().exists([&destination]).unwrap());
    }
}

#[test]
fn a_schedule_moved_to_a_new_thread_requests_a_fresh_copy() {
    let temp = Temp::new();
    let (store, [a, _]) = store(&temp);
    let db = temp.db();
    record_deletions(&store.lock().unwrap()).unwrap();
    store.lock().unwrap().db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,created_by,created_at,updated_at)
        VALUES('moved',?1,'t','p','once','user',1,1)", [&a]).unwrap();
    let copy = make_at(&store, &db, NOW);
    {
        let live = store.lock().unwrap();
        let new = live.create_session(&live.session(&a).unwrap().project_id, "codex", "default", "ask").unwrap().id;
        live.message(&new, "user", "new thread").unwrap();
        live.db.execute("UPDATE task_schedules SET session_id=?1", [new]).unwrap();
    }
    delete(&store, "sessions", &a);
    settle(&store, &db);
    assert!(!has(&copy, "task_schedules", "moved"));
    assert!(!has(&copy, "sessions", &a));
    assert!(!fs::read(copy).unwrap().windows(15).any(|bytes| bytes == b"only in the WAL"));
    drop(store);
    let reopened = Mutex::new(Store::open(&db).unwrap());
    record_deletions(&reopened.lock().unwrap()).unwrap();
    settle(&reopened, &db);
    assert!(refresh_requested(&reopened.lock().unwrap()).unwrap());
    assert!(!due(&copies(&db).unwrap(), NOW));
    assert_eq!(make(&reopened, &db, &Host { free: &|_| Ok(0), ..ROOMY }, true).unwrap(), Outcome::LowSpace);
    assert!(refresh_requested(&reopened.lock().unwrap()).unwrap());
    let fresh = make_at(&reopened, &db, NOW + 1);
    assert!(has(&fresh, "task_schedules", "moved"));
    assert_eq!(waiting(&db), 0);
}

#[test]
fn regression_forgotten_memory_leaves_activity_in_live_and_both_copies() {
    use crate::bots::{activity, forget, remember};
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    let marker = "forget-me-🐼";
    // The 120th character is whitespace, trimmed when the summary is logged.
    let excerpt = format!("{marker}{}", "x".repeat(119 - marker.chars().count()));
    let summary = format!("Remembered: {excerpt}");
    let memory = {
        let store = live.lock().unwrap();
        record_deletions(&store).unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        for bot in ["a", "b"] {
            store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES(?1,?1,?2,'codex','default','ask',1,1)", [bot, &project]).unwrap();
            remember(&store, bot, &format!("{excerpt} tail"), "user").unwrap();
            assert_eq!(activity(&store, bot, None, 1).unwrap()[0].summary, summary);
        }
        crate::bots::memories(&store, "a").unwrap().remove(0)
    };
    let old = make_at(&live, &db, NOW);
    forget(&live.lock().unwrap(), "a", &memory.id).unwrap();
    settle(&live, &db);
    let fresh = make_at(&live, &db, NOW + DAY_MS);
    let entries = activity(&live.lock().unwrap(), "a", None, 10).unwrap();
    assert!(entries.iter().all(|row| !row.summary.contains(marker)));
    for path in [&db, &old, &fresh] {
        assert!(!has(path, "bot_memories", &memory.id));
        let copy = open_copy(path).unwrap();
        let first = |bot| copy.query_row("SELECT summary FROM bot_activity WHERE bot_id=?1 ORDER BY id LIMIT 1", [bot], |row| row.get::<_, String>(0)).unwrap();
        assert_eq!(first("a"), "Remembered something");
        assert_eq!(first("b"), summary);
    }
}

#[test]
fn every_deletion_a_user_makes_is_taken_out_too() {
    for table in ["sessions", "moodboards", "moodboard_images", "bots", "bot_memories", "bot_schedules", "task_schedules"] {
        let temp = Temp::new();
        let (store, ids) = store(&temp);
        let db = temp.db();
        {
            let store = store.lock().unwrap();
            record_deletions(&store).unwrap();
            store.db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
            let required: Vec<String> = store.db
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}') WHERE \"notnull\"=1 AND dflt_value IS NULL AND name<>'id'")).unwrap()
                .query_map([], |row| row.get(0)).unwrap().map(|name| name.unwrap()).collect();
            let list = required.iter().map(|name| format!(",\"{name}\"")).collect::<String>();
            store.db.execute_batch(&format!("PRAGMA ignore_check_constraints=ON; INSERT INTO {table}(id{list}) VALUES('x'{}); ", ",0".repeat(required.len()))).unwrap();
        }
        let copy = make_at(&store, &db, NOW);
        assert!(has(&copy, table, "x"));
        delete(&store, table, "x");
        settle(&store, &db);
        assert!(!has(&copy, table, "x"), "{table}");
        assert!(has(&copy, "sessions", &ids[0]) && has(&copy, "sessions", &ids[1]), "{table}");
    }
}

#[test]
fn a_newer_schema_gets_no_table_and_its_deletions_still_work() {
    let temp = Temp::new();
    let (store, ids) = store(&temp);
    store.lock().unwrap().trackers_usable = false;
    assert!(record_deletions(&store.lock().unwrap()).is_err(), "backups stay off");
    delete(&store, "sessions", &ids[0]);
}

#[test]
fn history_lost_from_the_live_database_stays_in_the_copies() {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    let before = made.each_ref().map(|copy| fs::read(copy).unwrap());
    // Lost without anyone deleting it: another program's connection records nothing.
    let other = Connection::open(&db).unwrap();
    schema_v38::register_recovery_utf8(&other).unwrap();
    other.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM sessions").unwrap();
    let project = store.lock().unwrap().projects().unwrap()[0].id.clone();
    let draft = store.lock().unwrap().create_session(&project, "codex", "default", "ask").unwrap().id;
    delete(&store, "sessions", &draft);
    settle(&store, &db);
    assert!(made.each_ref().map(|copy| fs::read(copy).unwrap()) == before, "copies without the draft are not touched");
    assert!(has(&made[1], "sessions", &ids[0]));
    assert_eq!(waiting(&db), 0);
}

#[test]
fn a_deletion_in_a_damaged_live_database_leaves_a_good_copy() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    {
        let store = store.lock().unwrap();
        record_deletions(&store).unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        store.db.execute("INSERT INTO moodboards VALUES('board',?1,'b',1,1)", [project]).unwrap();
    }
    let copy = make_at(&store, &db, NOW);
    {
        let store = store.lock().unwrap();
        store.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
        damage(&db, page_of(&store, "messages"));
        store.db.release_memory().unwrap();
    }
    delete(&store, "moodboards", "board");
    settle(&store, &db);
    assert!(make(&store, &db, &Host { now: &|| NOW + DAY_MS, ..ROOMY }, true).is_err(), "no new copy can be made");
    assert_eq!(newest_good(&db).unwrap().unwrap().path, copy);
    assert!(!has(&copy, "moodboards", "board"));
    rows(&copy);
}

#[test]
fn a_deletion_before_a_quit_is_settled_at_the_next_launch_and_an_emptied_database_keeps_the_copies() {
    let temp = Temp::new();
    let (live, ids, made) = copied(&temp);
    let db = temp.db();
    delete(&live, "sessions", &ids[0]);
    // The process ends here; a new one opens the same database.
    drop(live);
    let live = Mutex::new(Store::open(&db).unwrap());
    record_deletions(&live.lock().unwrap()).unwrap();
    settle(&live, &db);
    assert!(made.iter().all(|copy| !has(copy, "sessions", &ids[0]) && has(copy, "sessions", &ids[1])));

    // Rows that vanished without a deletion (the file was lost and recreated) prove nothing.
    drop(live);
    for suffix in FILE_SUFFIXES {
        remove(&beside(&db, suffix)).unwrap();
    }
    let empty = Mutex::new(Store::open(&db).unwrap());
    record_deletions(&empty.lock().unwrap()).unwrap();
    settle(&empty, &db);
    assert!(made.iter().all(|copy| has(copy, "sessions", &ids[1])));
}

#[test]
fn a_newer_copy_with_hidden_duplicates_cannot_replace_the_last_restorable_copy() {
    let temp = Temp::new();
    let (store, ids, [_, older]) = copied(&temp);
    let db = temp.db();
    delete(&store, "sessions", &ids[0]);
    let newer = make_at(&store, &db, NOW + 2 * DAY_MS);
    assert!(!has(&newer, "sessions", &ids[0]));
    with_wrong_message_indexes(&newer, |copy| (0..2).for_each(|_| add_tool_row(copy, &ids[1], "same")));
    check_copy(&open_copy(&newer).unwrap()).unwrap();
    let before = fs::read(&older).unwrap();
    let damaged = fs::read(&newer).unwrap();
    let full = Host { free: &|_| Ok(RESERVE - 1), ..ROOMY };
    assert!(settle_deleted(&store, &db, &full).unwrap_err().contains("too little free disk space"));
    assert_eq!(waiting(&db), 1);
    assert!(fs::read(&older).unwrap() == before);
    assert_eq!(newest_good(&db).unwrap().unwrap().path, older);
    assert!(fs::read(&newer).unwrap() == damaged);
    settle_copy(&older, NOW).unwrap();
}

#[test]
fn without_disk_space_a_copy_waits_unless_a_newer_good_one_exists() {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    let before = made.each_ref().map(|copy| fs::read(copy).unwrap());
    delete(&store, "sessions", &ids[0]);
    let full = Host { free: &|_| Ok(RESERVE - 1), ..ROOMY };
    let no_room_to_copy = Host { free: &|_| Ok(RESERVE + size(&made[1]) - 1), clone: &unsupported, ..ROOMY };
    for host in [&full, &no_room_to_copy] {
        assert!(settle_deleted(&store, &db, host).is_err());
        assert!(made.each_ref().map(|copy| fs::read(copy).unwrap()) == before, "the only good copies stay as they are");
        assert_eq!((waiting(&db), names(&folder(&db)).len()), (1, 3), "the request is kept, no partial is");
    }
    // A newer copy without the thread that went bad replaces nothing.
    let newer = make_at(&store, &db, NOW + 2 * DAY_MS);
    let good = fs::read(&newer).unwrap();
    damage(&newer, page_of(&store.lock().unwrap(), "messages"));
    assert!(settle_deleted(&store, &db, &full).is_err());
    assert!(made[1].exists());
    fs::write(&newer, &good).unwrap();
    // The rewrite and the trial restore both lack space.
    let no_trial = Host { free: &|_| Ok(0), clone: &unsupported, ..ROOMY };
    assert!(settle_deleted(&store, &db, &no_trial).is_err());
    assert!(made[1].exists());
    assert_eq!(waiting(&db), 1);
    // The trial fits even though the rewrite would dip into the reserve.
    assert!(settle_deleted(&store, &db, &full).is_err(), "still reported");
    assert!(fs::read(&newer).unwrap() == good);
    assert_eq!(copies(&db).unwrap().iter().map(|copy| copy.path.clone()).collect::<Vec<_>>(), [newer]);
    settle_deleted(&store, &db, &full).unwrap();
    assert_eq!(waiting(&db), 0);
}

#[test]
fn an_unreadable_copy_does_not_keep_deleted_content_in_the_others() {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    fs::write(&made[1], [0xAA; 8192]).unwrap();
    delete(&store, "sessions", &ids[0]);
    assert!(settle_deleted(&store, &db, &ROOMY).is_err(), "reported");
    assert!(!has(&made[0], "sessions", &ids[0]));
    assert!(made[1].exists());
    assert_eq!(waiting(&db), 1, "and tried again");
}

#[test]
fn copies_that_cannot_be_listed_keep_the_deletion_for_the_next_pass() {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    delete(&store, "sessions", &ids[0]);
    UNREADABLE.set(true);
    assert!(settle_deleted(&store, &db, &ROOMY).is_err(), "reported");
    assert_eq!(waiting(&db), 1, "and tried again");
    assert!(made.iter().all(|copy| has(copy, "sessions", &ids[0])));
    settle(&store, &db);
    assert!(made.iter().all(|copy| !has(copy, "sessions", &ids[0])));
    assert_eq!(waiting(&db), 0);
}

#[test]
fn a_copy_being_made_by_another_process_is_settled_afterwards() {
    let temp = Temp::new();
    let (store, ids, made) = copied(&temp);
    let db = temp.db();
    delete(&store, "sessions", &ids[0]);
    let other = File::options().write(true).open(folder(&db).join("lock")).unwrap();
    other.lock().unwrap();
    settle(&store, &db);
    assert!(has(&made[0], "sessions", &ids[0]));
    assert_eq!(waiting(&db), 1);
    drop(other);
    settle(&store, &db);
    assert!(made.iter().all(|copy| !has(copy, "sessions", &ids[0])));
    assert_eq!(waiting(&db), 0);
}

#[test]
fn idle_means_no_run_and_nothing_saved_for_a_whole_tick() {
    use Activity::*;
    let after = |ticks: &[(Activity, u64)]| {
        let mut quiet = Quiet::default();
        ticks.iter().map(|(activity, changes)| quiet.tick(*activity, *changes)).collect::<Vec<_>>()
    };
    assert_eq!(after(&[(Idle, 5), (Idle, 5)]), [false, true]);
    assert_eq!(after(&[(Idle, 5), (Idle, 6), (Idle, 6)]), [false, false, true]);
    assert_eq!(after(&[(Idle, 5), (Running, 5), (Idle, 5), (Idle, 5)]), [false, false, false, true]);
    // A service that saves something at every tick does not put backups off for ever.
    let noisy: Vec<_> = (0..=MAX_NOISY_TICKS as u64).map(|n| (Idle, n)).collect();
    assert_eq!(after(&noisy).iter().filter(|idle| **idle).count(), 1);
}

#[test]
fn the_clone_runs_inside_a_write_transaction_database_first() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    // SQLite's own path: the temporary folder is behind a link on macOS.
    let live = PathBuf::from(store.lock().unwrap().db.path().unwrap());
    let db = temp.db();
    let seen = RefCell::new(Vec::new());
    let clone = |from: &Path, to: &Path| {
        let other = Connection::open(&db).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        assert!(other.execute_batch("BEGIN IMMEDIATE").is_err(), "another process could write");
        seen.borrow_mut().push(from.to_owned());
        copy_file(from, to)
    };
    assert!(matches!(make(&store, &db, &Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone: &clone }, true).unwrap(), Outcome::Made(_)));
    assert_eq!(*seen.borrow(), [live.clone(), beside(&live, "-wal")]);
}

#[test]
fn an_overdue_copy_while_agents_run_requires_cloning() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let db = temp.db();
    let old = [Backup { path: PathBuf::new(), at: NOW }];
    assert!(!overdue(&old, NOW + OVERDUE_MS - 1) && due(&old, NOW + OVERDUE_MS - 1));
    assert!(overdue(&old, NOW + OVERDUE_MS) && overdue(&[], NOW));

    let host = |clone| Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone };
    assert_eq!(make(&store, &db, &host(&unsupported), false).unwrap(), Outcome::Busy);
    assert_eq!(names(&folder(&db)), ["lock"], "copying pages waits for idle");
    assert!(matches!(make(&store, &db, &host(&copy_file), false).unwrap(), Outcome::Made(_)));
    assert!(matches!(make(&store, &db, &host(&unsupported), true).unwrap(), Outcome::Made(_)));
}

#[test]
fn nothing_in_a_restored_copy_sends_itself() {
    use crate::message_queue;
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    {
        let store = live.lock().unwrap();
        message_queue::add(&store, &ids[0], "send me once", &serde_json::json!([])).unwrap();
        store.db.execute("UPDATE sessions SET resume_at_reset=1,limited_at=1,limited_until=2 WHERE id=?1", [&ids[1]]).unwrap();
        for (id, kind, at) in [("past", "once", 5), ("later", "once", i64::MAX), ("daily", "daily", 5)] {
            store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,time_of_day,next_run_at,created_by,created_at,updated_at) VALUES(?1,?2,'t','p',?3,'09:00',?4,'user',1,1)", rusqlite::params![id, ids[0], kind, at]).unwrap();
        }
        store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,next_run_at,trigger_ok,created_by,created_at,updated_at) VALUES('triggered',?1,'t','p','after',?2,5,1,'user',1,1)", [&ids[0], &ids[1]]).unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,heartbeat_minutes,next_heartbeat_at,created_at,updated_at) VALUES('bot','b',?1,'codex','default','ask',30,5,1,1)", [project]).unwrap();
        for (id, kind, at) in [("past", "once", 5), ("later", "once", i64::MAX), ("daily", "daily", 5)] {
            store.db.execute("INSERT INTO bot_schedules(id,bot_id,title,prompt,kind,time_of_day,next_run_at,created_by,created_at) VALUES(?1,'bot','t','p',?2,'09:00',?3,'user',1)", rusqlite::params![id, kind, at]).unwrap();
        }
    }
    make_at(&live, &db, NOW);
    drop(live);
    fs::write(&db, [0xAA; 8192]).unwrap();
    let restored_at = super::super::now();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();

    let open = || {
        let store = Store::open(&db).unwrap();
        hold_restored(&store);
        store
    };
    let store = open();
    let entry = message_queue::list(&store, Some(&ids[0])).unwrap().remove(0);
    assert_eq!(entry.text, "send me once", "the text is kept");
    assert!(message_queue::is_queue_held(&ids[0]) && !message_queue::is_queue_held(&ids[1]));
    assert!(store.due_limit_resumes(i64::MAX).unwrap().is_empty());
    for table in ["task_schedules", "bot_schedules"] {
        let enabled = |id: &str| store.db.query_row(&format!("SELECT enabled FROM {table} WHERE id=?1"), [id], |row| row.get::<_, bool>(0)).unwrap();
        assert_eq!(["past", "later", "daily"].map(enabled), [false, true, true], "{table}");
        let next: i64 = store.db.query_row(&format!("SELECT next_run_at FROM {table} WHERE id='daily'"), [], |row| row.get(0)).unwrap();
        assert!(next > restored_at, "{table}: its next slot, not the missed one");
    }
    assert!(crate::schedules::due(&store, restored_at).unwrap().is_empty());
    let (schedules, check_ins) = crate::bots::schedule::due(&store, restored_at).unwrap();
    assert!(schedules.is_empty() && check_ins.is_empty());
    let after = store.db.query_row("SELECT enabled,next_run_at,trigger_ok FROM task_schedules WHERE id='triggered'", [], |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, Option<i64>>(2)?))).unwrap();
    assert_eq!(after, (true, None, None), "it waits for the next run of its thread");
    drop(store);

    // Any later launch, `serve` too, holds it again until the user sends or removes it.
    message_queue::set_queue_held(&ids[0], false);
    let store = open();
    assert!(message_queue::is_queue_held(&ids[0]));
    message_queue::remove(&store, &entry.id).unwrap();
    message_queue::set_queue_held(&ids[0], false);
    message_queue::add(&store, &ids[0], "new", &serde_json::json!([])).unwrap();
    hold_restored(&store);
    assert!(!message_queue::is_queue_held(&ids[0]), "a message queued after the restore is an ordinary one");
}

#[test]
fn overdue_repeating_schedules_move_to_the_slot_their_scheduler_would_pick() {
    use crate::bots::schedule::{local_offset_ms, next_run, next_run_zoned};
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let cases = [("interval", Some(30), None, "[]"), ("daily", None, Some("09:00"), "[]"), ("weekdays", None, Some("23:59"), "[]"), ("weekly", None, Some("06:30"), "[0,3]")];
    {
        let store = live.lock().unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        store.db.execute("INSERT INTO bots(id,name,project_id,provider,model,mode,created_at,updated_at) VALUES('bot','b',?1,'codex','default','ask',1,1)", [project]).unwrap();
        for (kind, minutes, time, days) in cases {
            store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,interval_minutes,time_of_day,days,next_run_at,created_by,created_at,updated_at) VALUES(?1,?2,'t','p',?1,?3,?4,?5,?6,'user',1,1)", rusqlite::params![kind, ids[0], minutes, time, days, NOW]).unwrap();
            if kind != "weekly" {
                store.db.execute("INSERT INTO bot_schedules(id,bot_id,title,prompt,kind,interval_minutes,time_of_day,next_run_at,created_by,created_at) VALUES(?1,'bot','t','p',?1,?2,?3,?4,'user',1)", rusqlite::params![kind, minutes, time, NOW]).unwrap();
            }
        }
        // Still ahead: left alone.
        store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,interval_minutes,next_run_at,created_by,created_at,updated_at) VALUES('ahead',?1,'t','p','interval',30,?2,'user',1,1)", rusqlite::params![ids[0], NOW + 1]).unwrap();
    }
    let copy = make_at(&live, &temp.db(), NOW);
    settle_copy(&copy, NOW).unwrap();
    let db = open_copy(&copy).unwrap();
    let next = |table: &str, id: &str| db.query_row(&format!("SELECT next_run_at FROM {table} WHERE id=?1 AND enabled=1"), [id], |row| row.get::<_, Option<i64>>(0)).unwrap();
    for (kind, minutes, time, days) in cases {
        let days: Vec<i64> = serde_json::from_str(days).unwrap();
        let expected = next_run_zoned(kind, minutes, time, &days, NOW, local_offset_ms);
        assert!(expected.unwrap() > NOW);
        assert_eq!(next("task_schedules", kind), expected, "{kind}");
        if kind != "weekly" {
            assert_eq!(next("bot_schedules", kind), next_run(kind, minutes, time, NOW, local_offset_ms(NOW)), "bot {kind}");
        }
    }
    assert_eq!(next("task_schedules", "ahead"), Some(NOW + 1));
}

/// Threads on other computers, the wakes about them, and a team's queued workers.
#[test]
fn a_restored_copy_wakes_no_task_for_what_had_settled_and_keeps_waiting_for_what_runs() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    {
        let store = live.lock().unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        let wake = |kind| {
            let text = crate::architect::internal_turns::encode(kind, "news").unwrap();
            store.db.query_row("INSERT INTO messages(session_id,role,content,created_at) VALUES(?1,'coordination',?2,1) RETURNING id", [&ids[0], &text], |row| row.get::<_, i64>(0)).unwrap()
        };
        use crate::architect::internal_turns::CoordinationKind::{MachineLink, MachineThreads};
        let told = wake(MachineThreads);
        // Name, status, computer, reported, the wake that reported it.
        for (name, status, device, reported, by) in [
            ("settled", "idle", Some("mac"), 0, None),
            // The wake never reached its agent, so `recover_wakes` would claim it again.
            ("claimed", "idle", Some("mac"), 1, Some(told)),
            // On this computer now: opening the copy interrupts it.
            ("detached", "running", None, 0, None),
            ("running", "running", Some("mac"), 0, None),
        ] {
            let id = store.create_session(&project, "codex", "default", "ask").unwrap().id;
            store.db.execute("UPDATE sessions SET title=?2,draft=0,status=?3,remote_device=?4,remote_session=CASE WHEN ?4 IS NOT NULL THEN id END WHERE id=?1", rusqlite::params![id, name, status, device]).unwrap();
            store.db.execute("INSERT INTO machine_threads(parent_session_id,session_id,created_at,reported,reported_by) VALUES(?1,?2,1,?3,?4)", rusqlite::params![ids[0], id, reported, by]).unwrap();
        }
        // The answer to a link request, saved as a turn that never reached its agent.
        wake(MachineLink);
        store.db.execute("INSERT INTO architect_teams(session_id,content) VALUES(?1,?2)", [&ids[1], r#"{"status":"ready","workers":["odd",{"status":"completed"},{"status":"queued"}]}"#]).unwrap();
    }
    let copy = make_at(&live, &db, NOW);
    drop(live);
    let thread = |store: &Store, name: &str| store.db.query_row("SELECT m.reported,m.reported_by FROM machine_threads m JOIN sessions s ON s.id=m.session_id WHERE s.title=?1", [name], |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<i64>>(1)?))).unwrap();
    let link_answer = |store: &Store| store.db.query_row("SELECT content LIKE '%machine_link%' FROM messages WHERE session_id=?1 ORDER BY id DESC LIMIT 1", [&ids[0]], |row| row.get::<_, bool>(0)).unwrap();
    let team = |store: &Store| store.db.query_row("SELECT json_extract(content,'$.status') FROM architect_teams WHERE session_id=?1", [&ids[1]], |row| row.get::<_, String>(0)).unwrap();
    {
        // The same copy opened as it is: each of these would start a turn at launch.
        let raw = temp.0.join("raw.sqlite3");
        fs::copy(&copy, &raw).unwrap();
        let store = Store::open(&raw).unwrap();
        assert_eq!(["settled", "claimed", "detached"].map(|name| thread(&store, name)).map(|(reported, by)| reported && by.is_none()), [false; 3]);
        assert!(link_answer(&store));
        assert_eq!(team(&store), "ready");
    }
    fs::write(&db, [0xAA; 8192]).unwrap();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();

    let store = Store::open(&db).unwrap();
    for name in ["settled", "claimed", "detached"] {
        assert_eq!(thread(&store, name), (true, None), "{name}");
    }
    assert_eq!(thread(&store, "running"), (false, None), "it reports when it finishes");
    assert!(!link_answer(&store), "no link answer is left to deliver");
    assert_eq!(team(&store), "interrupted", "its queued worker is not started");
}

/// A run still under way on another computer or in the cloud when the copy was made had already
/// ended and woken its `after` schedule before the restore; it ends again once PandaCode attaches.
#[test]
fn an_after_schedule_on_a_run_still_under_way_in_the_copy_does_not_fire_again() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    let watched = {
        let store = live.lock().unwrap();
        let project = store.projects().unwrap()[0].id.clone();
        let cloud = r#"{"provider":"daytona","stage":"running","runId":"run-1"}"#;
        ["remote", "cloud", "idle"].map(|name| {
            let id = store.create_session(&project, "codex", "default", "ask").unwrap().id;
            store.db.execute("UPDATE sessions SET title=?2,draft=0 WHERE id=?1", [&id, name]).unwrap();
            match name {
                "remote" => {
                    // A thread a task started there, which keeps running through an open.
                    store.db.execute("INSERT INTO machine_threads(parent_session_id,session_id,created_at) VALUES(?1,?2,1)", [&ids[1], &id]).unwrap();
                    store.db.execute("UPDATE sessions SET status='running',remote_device='mac',remote_session=id WHERE id=?1", [&id]).unwrap()
                }
                "cloud" => store.db.execute("UPDATE sessions SET cloud=?2 WHERE id=?1", [&id, cloud]).unwrap(),
                _ => 0,
            };
            store.db.execute("INSERT INTO task_schedules(id,session_id,title,prompt,kind,watch_session_id,created_by,created_at,updated_at) VALUES(?1,?2,'t','p','after',?3,'user',1,1)", [name, &ids[0], &id]).unwrap();
            id
        })
    };
    make_at(&live, &db, NOW);
    drop(live);
    fs::write(&db, [0xAA; 8192]).unwrap();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();

    let store = Store::open(&db).unwrap();
    assert_eq!(crate::cloud_agents::active_runs(&store).unwrap(), [watched[1].clone()], "the cloud run is attached again");
    let ended = |id: &str, at: i64| crate::schedules::trigger(&store, id, true, at).unwrap();
    assert!(crate::remote::mirror::finish_once(&store, &watched[0], true, false).unwrap(), "the remote run ends through its finish path");
    let at = super::super::now();
    assert_eq!(ended(&watched[0], at) + ended(&watched[1], at), 0);
    assert!(crate::schedules::due(&store, at).unwrap().is_empty());
    let enabled = |id: &str| store.db.query_row("SELECT enabled FROM task_schedules WHERE id=?1", [id], |row| row.get::<_, bool>(0)).unwrap();
    assert_eq!(["remote", "cloud", "idle"].map(enabled), [false, false, true]);
    // The idle thread's next run is a new one.
    assert_eq!(ended(&watched[2], at), 1);
    assert_eq!(crate::schedules::due(&store, at).unwrap().into_iter().map(|due| due.id).collect::<Vec<_>>(), ["idle"]);
}

#[test]
fn a_copy_from_before_a_table_or_column_is_settled_too() {
    for change in [
        "DROP TABLE machine_threads",
        "DROP INDEX machine_threads_reported_by; ALTER TABLE machine_threads DROP COLUMN reported_by",
        "DROP TABLE task_schedules; DROP TABLE bot_schedules",
        "DROP TABLE live_replies; DROP TABLE queue_deliveries",
        "DROP TABLE architect_teams",
        "ALTER TABLE sessions DROP COLUMN cloud",
        // Threads on other computers came with `remote_device`, before `machine_threads`.
        "DROP TABLE machine_threads; DROP INDEX sessions_remote; DROP INDEX sessions_remote_pending; ALTER TABLE sessions DROP COLUMN remote_device",
    ] {
        let temp = Temp::new();
        let (live, _) = store(&temp);
        let copy = make_at(&live, &temp.db(), NOW);
        {
            let old = Connection::open(&copy).unwrap();
            schema_v38::register_recovery_utf8(&old).unwrap();
            old.execute_batch(&format!("PRAGMA foreign_keys=OFF; {change}")).unwrap();
        }
        settle_copy(&copy, NOW).unwrap_or_else(|error| panic!("{change}: {error}"));
    }
}

/// `finish_restore` and `restore` while another process has the backups' lock.
#[test]
fn a_restore_waits_for_the_process_that_holds_the_backups() {
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    let copy = make_at(&live, &db, NOW);
    let before = rows(&db);
    drop(live);
    let other = File::options().write(true).open(folder(&db).join("lock")).unwrap();
    for lost in [false, true] {
        other.lock().unwrap();
        let backup = newest_good(&db).unwrap().unwrap();
        if lost {
            FILE_SUFFIXES.iter().for_each(|suffix| remove(&beside(&db, suffix)).unwrap());
        } else {
            FILE_SUFFIXES.iter().take(3).for_each(|suffix| remove(&beside(&db, suffix)).unwrap());
            fs::write(&db, b"damaged").unwrap();
        }
        assert!(restore(&db, &backup).unwrap_err().contains("another PandaCode"));
        assert!(!staged(&db).exists(), "not even staged");
        fs::copy(&copy, staged(&db)).unwrap();
        let there = names(&temp.0);
        let error = crate::early_startup::open_store(&db).err().expect("opened while another process restores");
        assert!(error.contains("another PandaCode") && !is_damage(&error), "{error}");
        assert_eq!(names(&temp.0), there, "nothing is created or moved");
        assert_eq!(size(&db), if lost { 0 } else { 7 });
        other.unlock().unwrap();
        finish_restore(&db).unwrap();
        assert_eq!(rows(&db), before);
        assert!(!staged(&db).exists());
    }
}

/// `pandacode serve` on the same data folder keeps a lock in `<database>.live` while it runs.
#[test]
fn a_restore_refuses_while_another_process_runs_on_the_data_folder() {
    let temp = Temp::new();
    let (live, _) = store(&temp);
    let db = temp.db();
    let copy = make_at(&live, &db, NOW);
    let before = rows(&db);
    drop(live);
    fs::write(&db, [0xAA; 8192]).unwrap();
    let locks = db.with_added_extension("live");
    fs::create_dir_all(&locks).unwrap();
    // Left by a process that was killed: nobody holds it.
    fs::write(locks.join(uuid::Uuid::new_v4().to_string()), b"").unwrap();
    let serve = File::options().create_new(true).write(true).open(locks.join(uuid::Uuid::new_v4().to_string())).unwrap();
    serve.lock().unwrap();
    let (there, damaged) = (names(&temp.0), fs::read(&db).unwrap());
    let error = restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap_err();
    assert!(error.contains("pandacode serve") && error.contains("Nothing was changed") && error.contains("Stop it") && error.contains("kingcode.sqlite3.live"), "{error}");
    assert!(!is_damage(&error), "{error}");
    assert_eq!((names(&temp.0), fs::read(&db).unwrap()), (there.clone(), damaged.clone()), "nothing is created or moved");
    // A copy put up for the next start waits too.
    fs::copy(&copy, staged(&db)).unwrap();
    let error = crate::early_startup::open_store(&db).err().expect("opened under a running process");
    assert!(error.contains("pandacode serve"), "{error}");
    assert_eq!(fs::read(&db).unwrap(), damaged);
    fs::remove_file(staged(&db)).unwrap();
    serve.unlock().unwrap();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();
    assert_eq!(rows(&db), before, "the stale lock does not block it");
}

/// Fills the indexes on `messages` with wrong thread ids, also for the rows `work` adds: looking up
/// the messages of a thread finds none, and `quick_check`, which only counts entries, does not notice.
fn with_wrong_message_indexes(path: &Path, work: impl FnOnce(&Connection)) {
    let open = || {
        let db = Connection::open(path).unwrap();
        schema_v38::register_recovery_utf8(&db).unwrap();
        db.execute_batch("PRAGMA writable_schema=ON").unwrap();
        db
    };
    let edit = |sql: &str| assert!(open().execute(sql, []).unwrap() > 0);
    edit("UPDATE sqlite_schema SET sql=replace(sql,'(session_id,','(session_id||id,') WHERE type='index' AND tbl_name='messages'");
    let db = open();
    db.execute_batch("REINDEX messages").unwrap();
    work(&db);
    drop(db);
    edit("UPDATE sqlite_schema SET sql=replace(sql,'(session_id||id,','(session_id,') WHERE type='index' AND tbl_name='messages'");
    let db = open_copy(path).unwrap();
    check(&db).unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM messages WHERE session_id IN (SELECT id FROM sessions)", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
}

/// Runs `work` on the database at `path` while two indexes on `messages` leave out tool rows, so
/// that they hold fewer entries than the table has rows. `quick_check` counts them and notices.
fn with_missing_index_entries(path: &Path, work: impl FnOnce(&Connection)) {
    let open = || {
        let db = Connection::open(path).unwrap();
        db.execute_batch("PRAGMA writable_schema=ON").unwrap();
        db
    };
    let edit = |sql: &str| assert_eq!(open().execute(&format!("UPDATE sqlite_schema SET sql={sql} WHERE name IN ('messages_session','messages_tool')"), []).unwrap(), 2);
    edit("sql||' WHERE role<>''tool'''");
    work(&open());
    edit("replace(sql,' WHERE role<>''tool''','')");
    let error = check(&open_copy(path).unwrap()).unwrap_err().to_string();
    assert!(error.contains("wrong # of entries in index"), "{error}");
}

fn add_tool_row(db: &Connection, thread: &str, tool: &str) {
    db.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?1,'tool','unlisted',1,?2)", [thread, tool]).unwrap();
}

#[test]
fn an_index_that_misses_entries_does_not_stop_backups() {
    for clone in [&copy_file as &dyn Fn(&Path, &Path) -> io::Result<()>, &unsupported] {
        let temp = Temp::new();
        let (store, ids) = store(&temp);
        let db = temp.db();
        with_missing_index_entries(&db, |db| add_tool_row(db, &ids[1], "a"));
        let files = || ["", "-wal"].map(|suffix| fs::read(beside(&db, suffix)).unwrap());
        let before = files();
        let made = make(&store, &db, &Host { now: &|| NOW, free: &|_| Ok(PLENTY), clone }, true).unwrap();
        assert!(files() == before, "the live database is only read");
        let Outcome::Made(copy) = made else { panic!("{made:?}") };
        assert_eq!(rows(&copy), rows(&db));
        assert_eq!(scanned(&copy, &ids[1]), (1, 201));
        let copy = open_copy(&copy).unwrap();
        assert_eq!(copy.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap(), "ok");
        assert_eq!(copy.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0)).unwrap(), 37);
    }
}

#[test]
fn a_copy_whose_indexes_cannot_be_made_again_is_refused_and_the_older_one_stays() {
    let temp = Temp::new();
    let (store, ids) = store(&temp);
    let db = temp.db();
    let good = make_at(&store, &db, NOW);
    let bytes = fs::read(&good).unwrap();
    // Two rows a unique index should have kept apart.
    with_missing_index_entries(&db, |db| (0..2).for_each(|_| add_tool_row(db, &ids[1], "same")));
    let error = make(&store, &db, &Host { now: &|| NOW + DAY_MS, ..ROOMY }, true).unwrap_err();
    assert!(error.contains("wrong # of entries in index"), "{error}");
    assert_eq!(copies(&db).unwrap(), [Backup { path: good.clone(), at: NOW }]);
    assert!(fs::read(&good).unwrap() == bytes && !folder(&db).join(PARTIAL).exists());
}

/// The indexes are then the only sign that a row is gone: made again, they would hide it.
#[test]
fn a_copy_whose_table_lost_a_row_is_refused_and_the_older_one_stays() {
    let temp = Temp::new();
    let (store, ids) = store(&temp);
    let db = temp.db();
    let good = make_at(&store, &db, NOW);
    let root = page_of(&store.lock().unwrap(), "messages") as usize;
    store.lock().unwrap().message(&ids[1], "assistant", "lost").unwrap();
    store.lock().unwrap().db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    // The table's last leaf goes back to what it was before that message, as after a lost write.
    let last_leaf = |file: &[u8]| {
        let page = &file[(root - 1) * 4096..][..4096];
        assert_eq!(page[0], 5, "an inner page");
        let leaf = u32::from_be_bytes(page[8..12].try_into().unwrap()) as usize;
        assert_eq!(file[(leaf - 1) * 4096], 13, "a leaf");
        leaf
    };
    let stale = |from: &Path, to: &Path| {
        copy_file(from, to)?;
        if !to.to_string_lossy().ends_with("-wal") {
            let old = fs::read(&good)?;
            let leaf = last_leaf(&old);
            assert_eq!(last_leaf(&fs::read(to)?), leaf);
            write_at(to, (leaf as u64 - 1) * 4096, &old[(leaf - 1) * 4096..][..4096]);
        }
        Ok(())
    };
    let error = make(&store, &db, &Host { now: &|| NOW + DAY_MS, clone: &stale, ..ROOMY }, true).unwrap_err();
    assert!(error.contains("wrong # of entries in index"), "{error}");
    assert_eq!(copies(&db).unwrap(), [Backup { path: good.clone(), at: NOW }]);
}

#[test]
fn regression_without_cloning_a_lost_queue_row_cannot_replace_either_good_copy() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    let offset = (page_of(&live.lock().unwrap(), "queued_messages") - 1) * 4096;
    let empty = &fs::read(&db).unwrap()[offset as usize..][..4096];
    live.lock().unwrap().db.execute("INSERT INTO queued_messages(id,session_id,position,text,created_at,updated_at) VALUES('q',?1,0,'next',0,0)", [&ids[0]]).unwrap();
    let daily = |day| make(&live, &db, &Host { now: &|| NOW + day * DAY_MS, clone: &unsupported, ..ROOMY }, true);
    let good = [0_i64, 1].map(|day| {
        let Outcome::Made(path) = daily(day).unwrap() else { panic!("no backup") };
        assert!(has(&path, "queued_messages", "q"));
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    live.lock().unwrap().db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    write_at(&db, offset, empty);
    assert!(check(&open_copy(&db).unwrap()).unwrap_err().to_string().contains("wrong # of entries in index"));
    for day in [2, 3] {
        let error = daily(day).unwrap_err();
        assert!(error.contains("wrong # of entries in index"), "{error}");
        assert_eq!(copies(&db).unwrap().len(), 2);
        for (path, bytes) in &good {
            assert!(fs::read(path).unwrap() == *bytes);
        }
    }
}

/// Changes thread `id` in the index of thread ids only: looking the thread up finds nothing.
fn unlist_thread(path: &Path, id: &str) {
    let root: i64 = open_copy(path).unwrap().query_row("SELECT rootpage FROM sqlite_schema WHERE name='sqlite_autoindex_sessions_1'", [], |row| row.get(0)).unwrap();
    let start = (root as usize - 1) * 4096;
    let page = &fs::read(path).unwrap()[start..start + 4096];
    let at = page.windows(id.len()).position(|bytes| bytes == id.as_bytes()).unwrap();
    write_at(path, (start + at + id.len() - 1) as u64, b"~");
    check(&open_copy(path).unwrap()).unwrap();
    assert!(!has(path, "sessions", id));
}

/// Rows of a thread, read from the tables themselves.
fn scanned(path: &Path, id: &str) -> (i64, i64) {
    open_copy(path).unwrap().query_row(
        "SELECT (SELECT COUNT(*) FROM sessions NOT INDEXED WHERE id=?1),(SELECT COUNT(*) FROM messages NOT INDEXED WHERE session_id=?1)",
        [id], |row| Ok((row.get(0)?, row.get(1)?))).unwrap()
}

#[test]
fn a_copy_with_damaged_indexes_gives_every_message_back() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    let copy = make_at(&live, &db, NOW);
    let before = rows(&db);
    drop(live);
    with_wrong_message_indexes(&copy, |_| {});
    unlist_thread(&copy, &ids[1]);
    fs::write(&db, [0xAA; 8192]).unwrap();
    restore(&db, &newest_good(&db).unwrap().unwrap()).unwrap();
    assert_eq!(rows(&db), before);
    let store = Store::open(&db).unwrap();
    let verdict: String = store.db.query_row("PRAGMA integrity_check", [], |row| row.get(0)).unwrap();
    assert_eq!(verdict, "ok");
    for (id, messages) in ids.iter().zip([201, 200]) {
        store.session(id).unwrap();
        assert_eq!(store.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1", [id], |row| row.get::<_, i64>(0)).unwrap(), messages);
    }
}

#[test]
fn deleting_a_thread_leaves_nothing_in_copies_with_damaged_indexes() {
    let temp = Temp::new();
    let (store, ids, [old, new]) = copied(&temp);
    with_wrong_message_indexes(&old, |_| {});
    unlist_thread(&new, &ids[0]);
    delete(&store, "sessions", &ids[0]);
    settle(&store, &temp.db());
    for copy in [old, new] {
        assert_eq!((scanned(&copy, &ids[0]), scanned(&copy, &ids[1])), ((0, 0), (1, 200)));
        assert!(!fs::read(&copy).unwrap().windows(15).any(|bytes| bytes == b"only in the WAL"));
    }
    assert_eq!(waiting(&temp.db()), 0);
}

#[test]
fn unbuildable_daily_copies_never_replace_restorable_ones() {
    let temp = Temp::new();
    let (store, ids, originals) = copied(&temp);
    let db = temp.db();
    with_wrong_message_indexes(&db, |copy| (0..2).for_each(|_| add_tool_row(copy, &ids[1], "same")));
    let attempts = [2, 3].map(|day| make(&store, &db, &Host { now: &|| NOW + day * DAY_MS, ..ROOMY }, true));
    assert!(originals.iter().all(|path| path.exists()), "{attempts:?}");
    for attempt in attempts { assert!(attempt.unwrap_err().contains("UNIQUE")); }
    assert_eq!(names(&folder(&db)).len(), 3);
    assert!(overdue(&copies(&db).unwrap(), NOW + 3 * DAY_MS));
    settle_copy(&originals[1], NOW).unwrap();
}

/// Two rows a unique index should have kept apart: no index can be made of them again.
#[test]
fn a_copy_with_a_duplicate_is_refused_and_its_deletions_are_never_called_done() {
    let temp = Temp::new();
    let (store, ids, copies) = copied(&temp);
    let db = temp.db();
    for copy in &copies {
        with_wrong_message_indexes(copy, |copy| {
            for _ in 0..2 {
                copy.execute("INSERT INTO messages(session_id,role,content,created_at,tool_id) VALUES(?1,'tool','twice',1,'same')", [&ids[1]]).unwrap();
            }
        });
    }
    delete(&store, "sessions", &ids[0]);
    assert!(settle_deleted(&store, &db, &ROOMY).is_err());
    assert_eq!(waiting(&db), 1, "the messages could not be found, so the record stays");
    assert_eq!(copies.each_ref().map(|copy| scanned(copy, &ids[0])), [(1, 201); 2], "and the copies are whole");
    drop(store);
    let before = fs::read(&db).unwrap();
    assert!(newest_good(&db).unwrap_err().contains("duplicate keys"));
    let error = restore(&db, &super::copies(&db).unwrap()[0]).unwrap_err();
    assert!(error.contains("UNIQUE") && !is_damage(&error), "{error}");
    assert!(fs::read(&db).unwrap() == before, "the database stays");
    assert!(copies.iter().all(|copy| copy.exists()) && beside(&db, ".restoring-failed").exists() && !staged(&db).exists());
}

/// A child process that is just starting shares the lock's file until it runs its own program.
#[test]
fn a_finished_backup_frees_the_folder_while_a_child_still_shares_its_lock() {
    let temp = Temp::new();
    let lock = lock_folder(&temp.0).unwrap().unwrap();
    let _child = lock.0.try_clone().unwrap();
    assert!(lock_folder(&temp.0).unwrap().is_none());
    drop(lock);
    assert!(lock_folder(&temp.0).unwrap().is_some());
}

/// This process's own locks never count as another process.
#[test]
fn only_a_lock_another_process_holds_counts() {
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    assert!(!crate::live_checkpoint::another_process(&db), "no locks yet");
    {
        let store = live.lock().unwrap();
        let part = crate::live_checkpoint::Part { generation: 1, end: 2, text: "so".into() };
        crate::live_checkpoint::save(&store, &ids[0], &part).unwrap();
    }
    let locks = fs::read_dir(Path::new(live.lock().unwrap().db.path().unwrap()).with_added_extension("live")).unwrap().count();
    assert_eq!(locks, 1, "the store holds its lock");
    assert!(!crate::live_checkpoint::another_process(&db), "our own lock");
    let dir = db.with_added_extension("live");
    fs::create_dir_all(&dir).unwrap();
    let other = File::options().create_new(true).write(true).open(dir.join(uuid::Uuid::new_v4().to_string())).unwrap();
    other.lock().unwrap();
    assert!(crate::live_checkpoint::another_process(&db));
    other.unlock().unwrap();
    assert!(!crate::live_checkpoint::another_process(&db));
}

/// SQLite names the lock folder after the file a linked database leads to, whatever its name.
#[cfg(unix)]
#[test]
fn a_process_on_a_database_behind_a_link_is_seen_under_the_files_own_name() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    fs::create_dir(temp.0.join("elsewhere")).unwrap();
    let real = temp.0.join("elsewhere/real.sqlite3");
    symlink("elsewhere/hop.sqlite3", temp.db()).unwrap();
    symlink("real.sqlite3", temp.0.join("elsewhere/hop.sqlite3")).unwrap();
    let (live, ids) = store_at(&temp, &real);
    let copy = make_at(&live, &temp.db(), NOW);
    {
        let part = crate::live_checkpoint::Part { generation: 1, end: 2, text: "so".into() };
        crate::live_checkpoint::save(&live.lock().unwrap(), &ids[0], &part).unwrap();
    }
    drop(live);
    let locks = real.with_added_extension("live");
    assert!(locks.is_dir(), "that is where SQLite's name for it puts them");
    let serve = File::options().create_new(true).write(true).open(locks.join(uuid::Uuid::new_v4().to_string())).unwrap();
    for missing in [false, true] {
        if missing {
            fs::remove_file(&real).unwrap();
        }
        serve.lock().unwrap();
        assert!(crate::live_checkpoint::another_process(&temp.db()), "missing: {missing}");
        assert!(restore(&temp.db(), &Backup { path: copy.clone(), at: NOW }).unwrap_err().contains("pandacode serve"));
        serve.unlock().unwrap();
        assert!(!crate::live_checkpoint::another_process(&temp.db()));
    }
}

#[cfg(unix)]
#[test]
fn a_restore_interrupted_after_moving_a_link_target_resumes_through_the_link() {
    let temp = Temp::new();
    let db = temp.db();
    let real = temp.0.join("real.sqlite3");
    std::os::unix::fs::symlink(&real, &db).unwrap();
    let (live, ids) = store_at(&temp, &real);
    let copy = make_at(&live, &db, NOW);
    drop(live);
    fs::write(&real, b"damaged").unwrap();
    fs::write(beside(&real, "-wal"), b"old WAL").unwrap();
    fs::copy(copy, staged(&db)).unwrap();
    KILL_AFTER_MOVES.set(1);
    assert!(finish_restore(&db).unwrap_err().contains("killed"));
    assert!(db.is_symlink() && !real.exists() && beside(&real, "-wal").exists());
    finish_restore(&db).unwrap();
    assert_eq!(fs::read_link(&db).unwrap(), real);
    assert!(has(&real, "sessions", &ids[0]) && !staged(&db).exists());
    assert_eq!(damaged_times(&temp.0).len(), 1);
}

#[cfg(any(unix, windows))]
#[test]
fn a_link_restore_can_resume_after_each_target_and_link_move() {
    let temp = Temp::new();
    let db = temp.db();
    let real = temp.0.join("real.sqlite3");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &db).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&real, &db).is_err() {
        return;
    }
    let active = if cfg!(windows) { &db } else { &real };
    let (store, _) = store_at(&temp, active);
    let wal = fs::read(beside(active, "-wal")).unwrap();
    let copy = make_at(&store, &db, NOW);
    drop(store);
    for stop in 1..=7 {
        for path in [&db, &real] {
            fs::write(beside(path, "-wal"), if path == &db { &wal[..] } else { b"stale" }).unwrap();
            fs::write(beside(path, "-shm"), b"old shm").unwrap();
            fs::write(beside(path, "-journal"), b"old journal").unwrap();
        }
        fs::copy(&copy, staged(&db)).unwrap();
        KILL_AFTER_MOVES.set(stop);
        assert!(finish_restore(&db).unwrap_err().contains("killed"));
        assert!(staged(&db).exists() && !real.exists());
        finish_restore(&db).unwrap();
        assert!(db.is_symlink() && real.exists() && !staged(&db).exists());
        for path in [&db, &real] {
            for suffix in &FILE_SUFFIXES[1..] {
                assert!(!beside(path, suffix).exists(), "{path:?}{suffix} after move {stop}");
            }
        }
        assert_eq!(names(&temp.0).iter().filter(|name| name.contains(".damaged-")).count(), stop * 7);
    }
}

#[cfg(unix)]
#[test]
fn a_copy_of_a_database_behind_a_link_has_its_newest_commits() {
    let temp = Temp::new();
    fs::create_dir(temp.0.join("elsewhere")).unwrap();
    let real = temp.0.join("elsewhere/real.sqlite3");
    std::os::unix::fs::symlink(&real, temp.db()).unwrap();
    let (store, _) = store_at(&temp, &real);
    let copy = make_at(&store, &temp.db(), NOW);
    assert_eq!(rows(&copy), rows(&temp.db()));
    let newest: i64 = open_copy(&copy).unwrap().query_row("SELECT COUNT(*) FROM messages WHERE content='only in the WAL'", [], |row| row.get(0)).unwrap();
    assert_eq!(newest, 1);
}

/// A copy made while a reply streamed and a queued message was on its way to its agent.
#[test]
fn a_restored_copy_gives_back_what_was_under_way_and_holds_the_message() {
    use crate::message_queue;
    let temp = Temp::new();
    let (live, ids) = store(&temp);
    let db = temp.db();
    {
        let store = live.lock().unwrap();
        let entry = message_queue::add(&store, &ids[0], "on its way", &serde_json::json!([])).unwrap();
        message_queue::take(&store, &entry.id).unwrap();
        let part = crate::live_checkpoint::Part { generation: 1, end: 6, text: "so far".into() };
        crate::live_checkpoint::save(&store, &ids[1], &part).unwrap();
    }
    make_at(&live, &db, NOW);
    fs::write(staged(&db), fs::read(&newest_good(&db).unwrap().unwrap().path).unwrap()).unwrap();
    // The process whose rows these are still runs: a restored copy's rows are leftovers anyway.
    // Windows cannot move a database that is open.
    #[cfg(windows)]
    drop(live);
    finish_restore(&db).unwrap();
    for _ in 0..2 {
        message_queue::set_queue_held(&ids[0], false);
        let store = Store::open(&db).unwrap();
        hold_restored(&store);
        let queue = message_queue::list(&store, Some(&ids[0])).unwrap();
        assert_eq!(queue.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(), ["on its way"]);
        assert!(message_queue::is_queue_held(&ids[0]));
        let replies: i64 = store.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1 AND role='assistant' AND content='so far'", [&ids[1]], |row| row.get(0)).unwrap();
        assert_eq!(replies, 1);
    }
    message_queue::set_queue_held(&ids[0], false);
}

#[test]
fn a_bad_file_put_up_for_restore_is_refused_and_moved_away() {
    let temp = Temp::new();
    let db = temp.db();
    drop(store(&temp));
    let before = rows(&db);
    fs::write(staged(&db), [0xAA; 8192]).unwrap();
    let error = finish_restore(&db).unwrap_err();
    assert!(!is_damage(&error), "not the live database's: {error}");
    assert_eq!(rows(&db), before);
    assert!(beside(&db, ".restoring-failed").exists());
    finish_restore(&db).unwrap();
}

#[test]
fn a_restore_that_cannot_finish_now_keeps_its_file_while_there_is_no_database() {
    for left in [None, Some(b"")] {
        let temp = Temp::new();
        let (live, ids) = store(&temp);
        let db = temp.db();
        live.lock().unwrap().db.execute("UPDATE sessions SET resume_at_reset=1 WHERE id=?1", [&ids[0]]).unwrap();
        let copy = make_at(&live, &db, NOW);
        drop(live);
        // Killed after the damaged files moved aside, then the disk is full.
        fs::rename(&copy, staged(&db)).unwrap();
        FILE_SUFFIXES.iter().for_each(|suffix| remove(&beside(&db, suffix)).unwrap());
        if let Some(bytes) = left {
            fs::write(&db, bytes).unwrap();
        }
        let disk = |sql: &str| Connection::open(staged(&db)).unwrap().execute_batch(sql).unwrap();
        disk("CREATE TRIGGER disk BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT,'database or disk is full'); END");
        for _ in 0..2 {
            let error = finish_restore(&db).unwrap_err();
            assert!(error.contains("disk is full") && error.contains(".restoring") && !is_damage(&error), "{error}");
            assert!(staged(&db).exists() && size(&db) == 0);
        }
        disk("DROP TRIGGER disk");
        finish_restore(&db).unwrap();
        assert!(has(&db, "sessions", &ids[0]) && !staged(&db).exists());
    }
}

/// A copy loses a thread's content with its `sessions` row, so a table with thread content must
/// lose its rows with that row. A new table that does not belongs in `DELETABLE`.
#[test]
fn every_table_with_a_thread_goes_with_its_thread() {
    let temp = Temp::new();
    let (store, _) = store(&temp);
    let store = store.into_inner().unwrap();
    let loose: Vec<String> = store.db.prepare(
        "SELECT t.name FROM sqlite_schema t WHERE t.type='table'
           AND EXISTS(SELECT 1 FROM pragma_table_info(t.name) c WHERE c.name LIKE '%session_id')
           AND NOT EXISTS(SELECT 1 FROM pragma_foreign_key_list(t.name) f WHERE f.\"table\"='sessions' AND f.on_delete='CASCADE')
         ORDER BY 1",
    ).unwrap().query_map([], |row| row.get(0)).unwrap().map(|name| name.unwrap()).collect();
    // Ids and a status only, gone with their team, subagent or message row.
    assert_eq!(loose, ["architect_team_meta", "running_subagents", "running_tools"]);
    // Nor may a reference stop a deletable row from leaving a copy.
    for table in DELETABLE {
        let blocked: i64 = store.db.query_row(
            "SELECT COUNT(*) FROM sqlite_schema t JOIN pragma_foreign_key_list(t.name) f WHERE t.type='table' AND f.\"table\"=?1 AND f.on_delete NOT IN ('CASCADE','SET NULL')",
            [table], |row| row.get(0)).unwrap();
        assert_eq!(blocked, 0, "{table}");
    }
}
