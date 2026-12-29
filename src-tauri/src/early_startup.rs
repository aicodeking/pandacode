//! Early desktop startup: the database opened on its own thread, the workspace window built
//! before the run loop (macOS), deferred and background startup work, and boot tracing.

use super::*;

/// Before AppKit starts, register a process-local default that keeps its
/// `NSAutoFillHeuristicController` from launching the ~9.7 MB
/// `SafariPlatformSupport.Helper` XPC service. The coding workspace has no password or
/// credit-card AutoFill fields. Normal text input, IME, dead keys, selection, and copy/paste
/// still work. Registration leaves on-disk preferences and explicit overrides intact.
#[cfg(target_os = "macos")]
pub(crate) fn disable_text_input_autofill_default() {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{ns_string, NSDictionary, NSNumber, NSUserDefaults};

    objc2::rc::autoreleasepool(|_| {
        let disabled = NSNumber::new_bool(false);
        let registration = NSDictionary::<_, AnyObject>::from_slices(
            &[ns_string!("NSEnableTextInputContextBasedAutoFill")],
            &[&disabled],
        );
        // SAFETY: The dictionary's key is an NSString and its value is a property-list NSNumber.
        unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&registration) };
    });
}

#[cfg(all(test, target_os = "macos"))]
mod autofill_tests {
    use super::disable_text_input_autofill_default;
    use objc2_foundation::{ns_string, NSNumber, NSRegistrationDomain, NSUserDefaults};

    #[test]
    fn registers_text_input_autofill_as_disabled() {
        objc2::rc::autoreleasepool(|_| {
            let key = ns_string!("NSEnableTextInputContextBasedAutoFill");
            let defaults = NSUserDefaults::standardUserDefaults();
            let previous = defaults.objectForKey(key);

            disable_text_input_autofill_default();

            // SAFETY: This is Foundation's NSString constant for the registration domain.
            let registration = defaults.volatileDomainForName(unsafe { NSRegistrationDomain });
            let value = registration
                .objectForKey(key)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .expect("the registration domain should contain the AutoFill default");
            assert!(!value.boolValue());
            if previous.is_none() {
                assert!(!defaults.boolForKey(key));
            }
        });
    }
}

/// The database file in the app data folder. The name predates PandaCode; upgrades reuse it.
pub(crate) const DATABASE_FILE: &str = "kingcode.sqlite3";

/// The desktop's database, being opened on a background thread (`open_store_early`).
pub(crate) type EarlyStore = (PathBuf, std::thread::JoinHandle<Result<Store>>);
pub(crate) static EARLY_STORE: Mutex<Option<EarlyStore>> = Mutex::new(None);

/// Opens (and on a first launch creates and migrates) the database on its own thread while
/// the main thread builds the window and AppKit finishes launching; `setup_common` takes it.
/// Called only once the single-instance plugin has let this process go on: opening settles
/// the previous run's interrupted tasks, which a second launch must never do. The folder is
/// Tauri's app data dir (the platform data dir plus the bundle identifier).
pub(crate) fn open_store_early(identifier: &str) {
    let Some(dir) = dirs::data_dir().map(|data| data.join(identifier)) else { return };
    let file = dir.join(DATABASE_FILE);
    let opening = file.clone();
    let spawned = std::thread::Builder::new().name("store-open".into()).spawn(move || {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        open_store(&opening)
    });
    match spawned {
        Ok(handle) => {
            if let Ok(mut early) = EARLY_STORE.lock() {
                *early = Some((file, handle));
            }
        }
        Err(error) => eprintln!("PandaCode: could not open the database early: {error}"),
    }
}

/// The early-opened database for `file`, waiting for it if still opening. None when there is
/// none (or it was for another file, or its thread died), so the caller opens it itself.
pub(crate) fn take_early_store(file: &std::path::Path) -> Option<Result<Store>> {
    let (early_file, handle) = EARLY_STORE.lock().ok()?.take()?;
    let opened = handle.join().ok();
    opened.filter(|_| early_file == file)
}

/// Opens the database, first finishing a restore the user chose that was cut short. A missing or
/// empty file with copies beside it is an error for `recover_store`, not a first launch.
pub(crate) fn open_store(file: &std::path::Path) -> Result<Store> {
    storage::backup::sweep_left(file);
    storage::backup::finish_restore(file)?;
    storage::backup::refuse_lost(file)?;
    let store = Store::open(file)?;
    storage::backup::hold_restored(&store);
    Ok(store)
}

/// After a failed open: when the file is damaged or lost and a checked copy exists, the desktop offers
/// to put it back and goes on with it; Quit ends the process. `serve` only says where it is.
/// Every other error is returned as it came, and copies that cannot be read now are an error too.
pub(crate) fn recover_store(file: &std::path::Path, error: String) -> Result<Store> {
    recover_store_with(file, error, |date| if headless::active() { None } else { ask_to_restore(date) })?.ok_or_else(|| {
        crash_guard::notify_exit();
        std::process::exit(0)
    })
}

/// `ask` gets the copy's date: Some(true) restores, Some(false) quits (`Ok(None)`), None cannot ask.
fn recover_store_with(file: &std::path::Path, error: String, ask: impl FnOnce(&str) -> Option<bool>) -> Result<Option<Store>> {
    use storage::backup;
    if !backup::is_damage(&error) {
        return Err(error);
    }
    eprintln!("PandaCode: the database is damaged: {error}");
    let Some(copy) = backup::newest_good(file)? else {
        if !backup::is_lost(&error) {
            return Err(error);
        }
        backup::refuse_nonempty_copies(file)?;
        return Store::open(file).map(Some);
    };
    match ask(&copy.date()) {
        Some(true) => {
            backup::restore(file, &copy)?;
            open_store(file).map(Some)
        }
        Some(false) => Ok(None),
        None => {
            // The full path only here: on Linux the error can become another program's argument.
            eprintln!("PandaCode: the checked copy is {}", copy.path.display());
            let inside = file.parent().and_then(|dir| copy.path.strip_prefix(dir).ok()).unwrap_or(&copy.path);
            Err(format!(
                "The database is damaged ({error}). Nothing was changed. A checked copy from {} is {} in PandaCode's data folder",
                copy.date(),
                inside.display()
            ))
        }
    }
}

const RESTORE_TITLE: &str = "PandaCode's database is damaged";

fn restore_text(date: &str) -> String {
    format!("Your history cannot be opened. PandaCode has a checked copy from {date}. Restoring it loses what changed after that and brings back the settings and access you had then. Bot channels are off until you turn them on again, and web chats get a new link. The damaged files are kept.")
}

/// Runs on the main thread during setup, like `crash_guard::desktop_startup_failed`'s alert.
#[cfg(not(target_os = "linux"))]
fn ask_to_restore(date: &str) -> Option<bool> {
    let answer = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(RESTORE_TITLE)
        .set_description(restore_text(date))
        .set_buttons(rfd::MessageButtons::OkCancelCustom("Restore".into(), "Quit".into()))
        .show();
    Some(answer == rfd::MessageDialogResult::Ok || matches!(answer, rfd::MessageDialogResult::Custom(label) if label == "Restore"))
}

/// Linux: a dialog of our own would run a nested GTK loop here and can deadlock, so the question
/// comes from the desktop's own program, taken only from /usr/bin or /bin.
#[cfg(target_os = "linux")]
fn ask_to_restore(date: &str) -> Option<bool> {
    let installed = |name: &str| ["/usr/bin", "/bin"].iter().map(|dir| std::path::Path::new(dir).join(name)).find(|path| path.is_file());
    ["zenity", "kdialog"].into_iter().find_map(|name| {
        let status = question_command(&installed(name)?, name, date).stdin(std::process::Stdio::null()).status().ok()?;
        match status.code()? {
            0 => Some(true),
            1 | 2 => Some(false),
            _ => None,
        }
    })
}

/// Without an AppImage's library paths, which would make the system's program load its libraries.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn question_command(program: &std::path::Path, name: &str, date: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.args(question_args(name, date));
    crate::child_env::sanitize(&mut command);
    command
}

/// The date is all these get: other local users can read a program's arguments.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn question_args(program: &str, date: &str) -> Vec<String> {
    let text = restore_text(date);
    if program == "zenity" {
        vec!["--question".into(), "--no-markup".into(), "--ok-label=Restore".into(), "--cancel-label=Quit".into(), format!("--title={RESTORE_TITLE}"), format!("--text={text}")]
    } else {
        vec!["--title".into(), RESTORE_TITLE.into(), "--yes-label".into(), "Restore".into(), "--no-label".into(), "Quit".into(), "--warningyesno".into(), text]
    }
}

/// Daily database copies while no agent runs (`storage/backup.rs`).
pub(crate) fn start_backups(app: &tauri::AppHandle) {
    use storage::backup::{self, Activity};
    let handle = app.clone();
    let activity = move || {
        let state = handle.state::<AppState>();
        if state.shutdown.load(Ordering::SeqCst) != 0 {
            return Activity::Stopped;
        }
        let idle = lock_agents(&state.agents).is_ok_and(|agents| agents.is_empty());
        if idle { Activity::Idle } else { Activity::Running }
    };
    if let Err(error) = backup::start(app.state::<AppState>().store.clone(), activity) {
        eprintln!("PandaCode: database backups are off: {error}");
    }
}

#[cfg(test)]
mod recover_tests {
    use super::*;
    use storage::backup;

    const DAMAGE: &str = "database disk image is malformed";

    /// A folder with a damaged database and one good copy of it, made before the damage.
    fn damaged() -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pandacode-recover-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(DATABASE_FILE);
        let store = open_store(&file).unwrap();
        store.add_canonical_project(&dir).unwrap();
        std::fs::create_dir(backup::folder(&file)).unwrap();
        store.db.execute("VACUUM INTO ?1", [backup::folder(&file).join("1800000000000.sqlite3").to_string_lossy()]).unwrap();
        drop(store);
        std::fs::write(&file, [0xAA; 8192]).unwrap();
        (dir, file)
    }

    #[test]
    fn restore_goes_on_with_the_copy_and_quit_changes_nothing() {
        let (dir, file) = damaged();
        let error = open_store(&file).err().unwrap();
        let before = std::fs::read(&file).unwrap();
        let quit = recover_store_with(&file, error.clone(), |date| { assert!(date.contains("2027"), "{date}"); Some(false) }).unwrap();
        assert!(quit.is_none());
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let store = recover_store_with(&file, error, |_| Some(true)).unwrap().unwrap();
        assert_eq!(store.projects().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn serve_restores_nothing_and_names_the_copy() {
        let (dir, file) = damaged();
        let before = std::fs::read(&file).unwrap();
        let error = recover_store_with(&file, DAMAGE.into(), |_| None).err().unwrap();
        let copy = backup::copies(&file).unwrap().remove(0);
        assert!(error.contains(DAMAGE) && error.contains(&copy.date()), "{error}");
        assert!(error.contains("1800000000000.sqlite3") && !error.contains(&*dir.to_string_lossy()), "{error}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn other_errors_and_a_missing_copy_offer_nothing() {
        let (dir, file) = damaged();
        for error in ["database is locked", "unable to open database file", "database or disk is full", "attempt to write a readonly database"] {
            assert_eq!(recover_store_with(&file, error.into(), |_| panic!("asked")).err().unwrap(), error);
        }
        std::fs::remove_dir_all(backup::folder(&file)).unwrap();
        assert_eq!(recover_store_with(&file, DAMAGE.into(), |_| panic!("asked")).err().unwrap(), DAMAGE);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_or_empty_database_is_restored_when_there_are_copies() {
        for empty in [false, true] {
            let (dir, file) = damaged();
            let lose = || {
                let _ = std::fs::remove_file(&file);
                if empty { std::fs::write(&file, b"").unwrap(); }
            };
            lose();
            let left = || std::fs::metadata(&file).map(|meta| meta.len()).ok();
            let error = open_store(&file).err().expect("not opened as new");
            assert!(recover_store_with(&file, error.clone(), |_| Some(false)).unwrap().is_none());
            let told = recover_store_with(&file, error.clone(), |_| None).err().unwrap();
            assert!(told.contains("1800000000000.sqlite3"), "{told}");
            assert_eq!(left(), empty.then_some(0), "asking changes nothing");
            let store = recover_store_with(&file, error, |_| Some(true)).unwrap().unwrap();
            assert_eq!(store.projects().unwrap().len(), 1);
            drop(store);

            lose();
            let copy = backup::copies(&file).unwrap().remove(0).path;
            std::fs::write(&copy, [0xAA; 8192]).unwrap();
            for _ in 0..2 {
                let error = open_store(&file).err().unwrap();
                let refused = recover_store_with(&file, error, |_| panic!("asked")).err().expect("not opened as new");
                assert!(refused.contains("kingcode.sqlite3.backups"), "{refused}");
                assert!(!refused.contains(&dir.to_string_lossy()[..]));
                assert!(!backup::is_damage(&refused));
                assert_eq!(left(), empty.then_some(0));
                assert_eq!(std::fs::read(&copy).unwrap(), [0xAA; 8192]);
            }

            std::fs::write(&copy, b"").unwrap();
            let error = open_store(&file).err().unwrap();
            assert!(recover_store_with(&file, error, |_| panic!("asked")).unwrap().unwrap().projects().unwrap().is_empty());
            std::fs::remove_file(copy).unwrap();
            lose();
            assert!(open_store(&file).unwrap().projects().unwrap().is_empty());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_database_behind_links_is_offered_and_restored_in_place() {
        use std::fs;
        use std::os::unix::fs::symlink;
        let (dir, file) = damaged();
        let newest = backup::copies(&file).unwrap().remove(0).path;
        let older = newest.with_file_name("1700000000000.sqlite3");
        fs::copy(&newest, &older).unwrap();
        let before = fs::read(&newest).unwrap();
        fs::remove_file(&file).unwrap();
        symlink("disk/hop", &file).unwrap();
        backup::refuse_lost(&file).unwrap(); // The disk is away.
        let disk = dir.join("disk");
        fs::create_dir(&disk).unwrap();
        symlink("real", disk.join("hop")).unwrap();
        let error = open_store(&file).err().expect("not opened as new");
        assert!(backup::is_lost(&error));
        assert!(recover_store_with(&file, error.clone(), |_| Some(false)).unwrap().is_none());
        assert!(!disk.join("real").exists());
        assert_eq!(fs::read(&newest).unwrap(), before);
        assert_eq!(fs::read(&older).unwrap(), before);

        fs::write(disk.join("real-wal"), b"old WAL").unwrap();
        let store = recover_store_with(&file, error, |_| Some(true)).unwrap().unwrap();
        assert_eq!(store.projects().unwrap().len(), 1);
        drop(store);
        assert_eq!(fs::read_link(&file).unwrap(), PathBuf::from("disk/hop"));
        assert_eq!(fs::read_link(disk.join("hop")).unwrap(), PathBuf::from("real"));
        assert!(fs::read_dir(&disk).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("real.damaged-") && fs::read(entry.path()).unwrap() == b"old WAL"));
        let _ = fs::remove_dir_all(dir);
    }

    /// The copies are there but cannot be read for a moment. Nothing starts empty, nothing is offered.
    #[test]
    fn copies_that_cannot_be_read_now_stop_the_start_and_change_nothing() {
        let (dir, file) = damaged();
        let refused = |error: String| {
            assert_eq!(recover_store_with(&file, error.clone(), |_| panic!("asked")).err().unwrap(), error);
            assert!(error.contains("Nothing was changed") && error.contains("again") && !error.contains(&*dir.to_string_lossy()), "{error}");
        };
        let (folder, away) = (backup::folder(&file), dir.join("away"));
        let hide = |hidden: bool| {
            if hidden {
                // Listing a file as a folder fails on every system, and not with "not found".
                std::fs::rename(&folder, &away).unwrap();
                std::fs::write(&folder, b"").unwrap();
            } else {
                std::fs::remove_file(&folder).unwrap();
                std::fs::rename(&away, &folder).unwrap();
            }
        };
        hide(true);
        refused(recover_store_with(&file, DAMAGE.into(), |_| panic!("asked")).err().unwrap());
        std::fs::remove_file(&file).unwrap();
        refused(open_store(&file).err().expect("not opened as new"));
        assert!(!file.exists());
        hide(false);

        // The folder can be listed, the copy cannot be opened.
        let lost = open_store(&file).err().unwrap();
        let copy = backup::copies(&file).unwrap().remove(0).path;
        #[cfg(unix)]
        let mode = |mode| std::fs::set_permissions(&copy, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        #[cfg(unix)]
        mode(0);
        #[cfg(windows)]
        let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::File::options().read(true), 0).open(&copy).unwrap();
        let error = recover_store_with(&file, lost.clone(), |_| panic!("asked")).err().expect("not opened as new");
        assert!(error.contains("1800000000000.sqlite3"), "{error}");
        refused(error);
        assert!(!file.exists());
        #[cfg(unix)]
        mode(0o600);
        #[cfg(windows)]
        drop(held);
        let store = recover_store_with(&file, lost, |_| Some(true)).unwrap().unwrap();
        assert_eq!(store.projects().unwrap().len(), 1);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bad_file_put_up_for_restore_is_not_damage_to_a_healthy_database() {
        let (dir, file) = damaged();
        std::fs::remove_file(&file).unwrap();
        std::fs::copy(backup::copies(&file).unwrap().remove(0).path, &file).unwrap();
        let mut staged = file.clone().into_os_string();
        staged.push(".restoring");
        std::fs::write(&staged, [0xAA; 8192]).unwrap();
        let error = open_store(&file).err().unwrap();
        assert_eq!(recover_store_with(&file, error.clone(), |_| panic!("asked")).err().unwrap(), error);
        assert_eq!(open_store(&file).unwrap().projects().unwrap().len(), 1, "the next launch goes on");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_linux_question_has_both_choices_and_only_the_date() {
        for program in ["zenity", "kdialog"] {
            let args = question_args(program, "1 May 2026 at 10:00").join(" ");
            assert!(args.contains("Restore") && args.contains("Quit") && args.contains("1 May 2026") && !args.contains('/'), "{args}");
        }
    }

    #[test]
    fn the_question_says_older_settings_and_access_come_back() {
        let text = restore_text("1 May 2026 at 10:00");
        assert!(text.contains("settings") && text.contains("access"), "{text}");
        assert!(text.contains("Bot channels are off until you turn them on again") && text.contains("web chats get a new link"), "{text}");
    }

    /// An AppImage's library paths must not reach `zenity` or `kdialog`.
    #[test]
    fn the_linux_question_starts_without_the_appimage_environment() {
        let source = include_str!("early_startup.rs");
        let body = |name: &str| { let at = &source[source.find(name).unwrap()..]; at[..at.find("\n}\n").unwrap()].to_owned() };
        let command = body("fn question_command(");
        assert!(command.contains("crate::child_env::sanitize(&mut command);") && command.ends_with("\n    command"), "{command}");
        let ask = body("#[cfg(target_os = \"linux\")]\nfn ask_to_restore(");
        assert!(ask.contains("question_command(&") && !ask.contains("Command::new("), "{ask}");
        let program = std::path::Path::new("/usr/bin/zenity");
        let built = question_command(program, "zenity", "1 May 2026 at 10:00");
        assert_eq!(built.get_program(), program.as_os_str());
        assert_eq!(built.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>(), question_args("zenity", "1 May 2026 at 10:00"));
    }
}

/// How long background services wait after setup: the window's first load and
/// `bootstrap_state` read finish well within it on a warm launch.
pub(crate) const DEFERRED_STARTUP: std::time::Duration = std::time::Duration::from_millis(450);

/// Runs `work` on the blocking pool `DEFERRED_STARTUP` after setup, unless shutdown has begun.
pub(crate) fn defer_startup(app: &tauri::AppHandle, name: &'static str, work: impl FnOnce(tauri::AppHandle) + Send + 'static) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DEFERRED_STARTUP).await;
        if app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0 {
            return;
        }
        if let Err(error) = tauri::async_runtime::spawn_blocking(move || {
            if app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0 {
                return;
            }
            work(app);
        })
        .await
        {
            eprintln!("PandaCode: {name} failed to start: {error}");
        }
    });
}

/// Startup housekeeping that must not hold the window back.
pub(crate) fn background_startup(name: &str, work: impl FnOnce() + Send + 'static) {
    if let Err(error) = std::thread::Builder::new().name(name.into()).spawn(work) {
        eprintln!("PandaCode: could not start {name}: {error}");
    }
}

/// Desktop only, managed before the single-instance plugin can call Show.
/// One atomic keeps registration, pending Show, retry and shutdown indivisible.
pub(crate) struct StartupMain {
    phase: AtomicU8,
    menus_started: AtomicBool,
}

impl StartupMain {
    const LAUNCHING: u8 = 0;
    const SHOW_PENDING: u8 = 1;
    const READY: u8 = 2;
    const KEEP_EDITING: u8 = 3;
    const SHUTDOWN: u8 = 4;

    pub(crate) fn launching() -> Self {
        Self { phase: AtomicU8::new(Self::LAUNCHING), menus_started: AtomicBool::new(false) }
    }

    /// Only a ready desktop may look up or rebuild the workspace.
    pub(crate) fn request_show(&self) -> bool {
        matches!(self.phase.fetch_max(Self::SHOW_PENDING, Ordering::AcqRel), Self::READY | Self::KEEP_EDITING)
    }

    /// Returns true once if one or more launches asked to focus the window.
    pub(crate) fn registered(&self) -> bool {
        self.phase.fetch_max(Self::READY, Ordering::AcqRel) == Self::SHOW_PENDING
    }

    pub(crate) fn can_attach(&self) -> bool {
        self.phase.load(Ordering::Acquire) == Self::READY
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn keep_editing(&self, install: impl FnOnce()) {
        if self.phase.compare_exchange(Self::READY, Self::KEEP_EDITING, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            install();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn retry_workspace_on_show(&self, schedule: impl FnOnce(Attach)) {
        if self.phase.compare_exchange(Self::KEEP_EDITING, Self::READY, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            schedule(Attach::Default);
        }
    }

    /// Claim installation only on the main thread. A fallback queued while the
    /// dialog is open must not preempt Keep Editing's synchronous installation.
    pub(crate) fn install_menus_once(&self, menu: impl FnOnce(), tray: impl FnOnce()) {
        if !self.menus_started.swap(true, Ordering::AcqRel) {
            menu();
            tray();
        }
    }

    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn protects_native_editor(&self, has_webview: bool, draft: &boot_composer::LaunchDraft) -> bool {
        // The editor accepts text from first paint, before the menus exist, and
        // attaching WebKit only starts the handoff: protect it until the page saves it.
        // The Dock can reopen a kept editor even when tray setup failed.
        draft.pending() || (!has_webview && self.menus_started.load(Ordering::Acquire))
    }

    fn shutdown(&self) {
        self.phase.store(Self::SHUTDOWN, Ordering::Release);
    }
}

pub(crate) fn stop_main_window(app: &tauri::AppHandle) {
    if let Some(main) = app.try_state::<StartupMain>() {
        main.shutdown();
        workspace_page_gone(app);
    }
}

/// Tao keeps its own content view and applies the configured overlay title bar
/// and maintains its traffic-light inset after launch. Wry adds
/// a child to that view later, without replacing the window or its responder.
#[cfg(target_os = "macos")]
pub(crate) fn open_main_window_early(app: &tauri::App) {
    let Some(config) = app.config().app.windows.iter().find(|window| window.label == "main") else {
        crash_guard::desktop_startup_failed(&"Missing workspace window configuration.");
    };
    let window = tauri::window::WindowBuilder::from_config(app.handle(), config)
        .and_then(|builder| builder.visible(false).focused(false).build())
        .unwrap_or_else(|error| crash_guard::desktop_startup_failed(&format!("The PandaCode window could not be opened: {error}")));
    install_workspace_events(app.handle(), &window);
    if let Err(error) = boot_composer::install_and_show(&window) {
        eprintln!("Native launch composer unavailable: {error}");
        let _ = window.show();
        let _ = window.set_focus();
    }
    boot_mark("window_shown");
    tray::main_window_ready(app.handle());
}

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Attach {
    Configured,
    Default,
    Ask,
    Stop,
}

#[cfg(any(target_os = "macos", test))]
impl Attach {
    fn next(self, attached: bool, shutting_down: bool) -> Self {
        if attached || shutting_down {
            return Self::Stop;
        }
        match self {
            Self::Configured => Self::Default,
            Self::Default => Self::Ask,
            Self::Ask | Self::Stop => Self::Stop,
        }
    }
}

/// The run loop can now dispatch input. Wry must still construct WKWebView on
/// the main thread, so give AppKit one display frame to present the editor
/// and service pending input first. Never run this inline in Tauri setup.
#[cfg(target_os = "macos")]
pub(crate) fn schedule_workspace(app: &tauri::AppHandle, attempt: Attach) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let delay = if attempt == Attach::Configured { 16 } else { 250 };
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
        if !app.state::<StartupMain>().can_attach() {
            return;
        }
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || attach_workspace(&handle, attempt)) {
            eprintln!("Could not schedule the workspace: {error}");
        }
    });
}

#[cfg(target_os = "macos")]
fn attach_workspace(app: &tauri::AppHandle, attempt: Attach) {
    // Exit can also arrive while the callback waits in the main queue.
    let stopping = || !app.state::<StartupMain>().can_attach() || app.state::<AppState>().shutdown.load(Ordering::SeqCst) != 0;
    if stopping() || app.get_webview("main").is_some() {
        return;
    }
    let Some(window) = app.get_window("main") else { return };
    let Some(config) = app.config().app.windows.iter().find(|w| w.label == "main") else { return };
    boot_mark("wk_attach_start");
    let token = uuid::Uuid::new_v4().to_string();
    let mut builder = tauri::webview::WebviewBuilder::from_config(config)
        .focused(false)
        .auto_resize()
        .initialization_script(format!("window.__pandacodeNativeBoot = true; window.__pandacodeBootToken = '{token}';"));
    if attempt == Attach::Configured {
        if let Some(configuration) = local_webview_configuration() {
            builder = builder.with_webview_configuration(configuration);
        }
    }
    // Sample size on the main thread immediately before adding the child. The
    // user may already have resized the window. A sole same-label child is a
    // WebviewWindow for Tauri IPC, capabilities and get_webview_window.
    let result = window.inner_size().and_then(|size| {
        window.add_child(builder, tauri::LogicalPosition::new(0, 0), size)
    });
    match result {
        Ok(webview) => {
            let handle = app.clone();
            if let Err(error) = webview.with_webview(move |platform| boot_composer::attach(platform, handle, token)) {
                eprintln!("Could not connect the launch editor: {error}");
            }
            if let Some(main) = app.get_webview_window("main") {
                setup_workspace_appearance(&main);
            }
            boot_mark("wk_attach_done");
        }
        Err(error) => {
            eprintln!("Could not attach the workspace: {error}");
            match attempt.next(app.get_webview("main").is_some(), stopping()) {
                Attach::Default => schedule_workspace(app, Attach::Default),
                Attach::Ask => {
                    // The NSWindow still owns the editable draft. Do not tear it
                    // down or start its handoff timeout until WebKit exists.
                    let result = rfd::MessageDialog::new()
                        .set_title("PandaCode could not open the workspace")
                        .set_description("Your draft is still in the window. Retry now, or keep editing and click PandaCode in the Dock to retry later.")
                        .set_buttons(rfd::MessageButtons::OkCancelCustom("Retry".into(), "Keep Editing".into()))
                        .show();
                    if matches!(result, rfd::MessageDialogResult::Custom(ref label) if label == "Retry") || result == rfd::MessageDialogResult::Ok {
                        schedule_workspace(app, Attach::Default);
                    } else {
                        app.state::<StartupMain>().keep_editing(|| install_desktop_menus(app));
                    }
                }
                _ => {}
            }
        }
    }
}

/// WebKit's shared process pool (`+[WKProcessPool _sharedProcessPool]`, SPI), when this WebKit has it.
#[cfg(target_os = "macos")]
pub(crate) fn shared_process_pool() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    let class = objc2::runtime::AnyClass::get(c"WKProcessPool")?;
    // SAFETY: NSObject's class `respondsToSelector:`, then the class method it confirmed, which
    // takes no arguments and returns the (autoreleased) shared pool.
    unsafe {
        let available: bool = objc2::msg_send![class, respondsToSelector: objc2::sel!(_sharedProcessPool)];
        if !available {
            return None;
        }
        objc2::msg_send![class, _sharedProcessPool]
    }
}

/// macOS: starts the workspace window's web content process now, at the top of `run()`, so its
/// launch overlaps the app's own setup instead of following the window
/// (`-[WKProcessPool _warmInitialProcess]`, SPI; the window adopts it through the same pool in
/// `local_webview_configuration`). Off by default: clean-VM A/B runs showed the warm-up making
/// cold starts less reliable and relaunch slightly slower, so it runs only with
/// `PANDACODE_WEB_PREWARM=1`. The older `PANDACODE_NO_WEB_PREWARM` is no longer read. A no-op
/// where WebKit lacks either method.
#[cfg(target_os = "macos")]
pub(crate) fn prewarm_web_content() {
    if !web_prewarm_enabled(std::env::var_os("PANDACODE_WEB_PREWARM").as_deref())
        || objc2::MainThreadMarker::new().is_none()
    {
        return;
    }
    let Some(pool) = shared_process_pool() else { return };
    // SAFETY: on the main thread; the selector is checked first and takes no arguments.
    unsafe {
        let available: bool = objc2::msg_send![&*pool, respondsToSelector: objc2::sel!(_warmInitialProcess)];
        if available {
            let _: () = objc2::msg_send![&*pool, _warmInitialProcess];
        }
    }
}

/// Whether `PANDACODE_WEB_PREWARM` asks for the WebContent warm-up: set, non-empty and not `0`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn web_prewarm_enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

#[cfg(test)]
mod web_prewarm_tests {
    use super::web_prewarm_enabled;
    use std::ffi::OsStr;

    #[test]
    fn web_prewarm_is_off_unless_asked_for() {
        assert!(!web_prewarm_enabled(None));
        assert!(!web_prewarm_enabled(Some(OsStr::new(""))));
        assert!(!web_prewarm_enabled(Some(OsStr::new("0"))));
        assert!(web_prewarm_enabled(Some(OsStr::new("1"))));
    }
}

/// The workspace webview's configuration: WebKit's defaults, without the fraudulent-website
/// (Safe Browsing) check. The window is for PandaCode's own bundled pages (web links go to the
/// system browser through `open_external_url`), where the check never matches; skipping it keeps
/// the first navigation from waiting on the Safe Browsing lookup service while the app launches.
/// Main thread only.
#[cfg(target_os = "macos")]
pub(crate) fn local_webview_configuration() -> Option<objc2::rc::Retained<objc2_web_kit::WKWebViewConfiguration>> {
    let mtm = objc2::MainThreadMarker::new()?;
    // SAFETY: plain WebKit accessors made on the main thread (`mtm`); `setProcessPool:` is
    // public API taking the WKProcessPool `shared_process_pool` returned.
    unsafe {
        let configuration = objc2_web_kit::WKWebViewConfiguration::new(mtm);
        configuration.preferences().setFraudulentWebsiteWarningEnabled(false);
        // The shared pool, so the window adopts a process `prewarm_web_content` warmed (when on).
        if let Some(pool) = shared_process_pool() {
            let _: () = objc2::msg_send![&*configuration, setProcessPool: &*pool];
        }
        Some(configuration)
    }
}

/// The first mark comes from main.rs before desktop dispatch. Keep epoch ms
/// for correlation with JS, and use Instant for elapsed time across clock changes.
fn boot_origin() -> Option<std::time::Instant> {
    static ORIGIN: std::sync::OnceLock<Option<std::time::Instant>> = std::sync::OnceLock::new();
    *ORIGIN.get_or_init(|| {
        (std::env::var_os("PANDACODE_BOOT_TRACE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(std::time::Instant::now)
    })
}

pub(crate) fn boot_trace_on() -> bool {
    boot_origin().is_some()
}

fn boot_line(name: &str, epoch_ms: f64, elapsed: std::time::Duration) -> String {
    format!("[boot] {epoch_ms:.1} rust:{name} +{:.3}ms", elapsed.as_secs_f64() * 1000.0)
}

pub fn boot_mark(name: &str) {
    if let Some(origin) = boot_origin() {
        let elapsed = origin.elapsed();
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0);
        eprintln!("{}", boot_line(name, ms, elapsed));
    }
}

#[cfg(test)]
mod boot_tests {
    use super::*;

    #[test]
    fn shutdown_cancels_queued_attachment_and_cannot_be_undone_by_a_late_registration() {
        let main = StartupMain::launching();
        assert!(!main.can_attach());
        assert!(!main.registered());
        assert!(main.can_attach());
        main.shutdown();
        let mut attempts = 0;
        for _ in [Attach::Configured, Attach::Default] {
            if main.can_attach() {
                attempts += 1;
            }
        }
        assert_eq!(attempts, 0);
        assert!(!main.request_show());

        let pending = StartupMain::launching();
        assert!(!pending.request_show());
        pending.shutdown();
        assert!(!pending.registered());
        assert!(!pending.can_attach());
        assert!(!pending.request_show());
    }

    #[test]
    fn keep_editing_retries_the_default_once_on_show_unless_stopped() {
        let main = StartupMain::launching();
        assert!(!main.registered());
        let mut scheduled = Vec::new();
        main.keep_editing(|| {});
        assert!(!main.can_attach(), "wait for Show");
        assert!(main.request_show());
        main.retry_workspace_on_show(|attempt| scheduled.push(attempt));
        assert_eq!(scheduled, [Attach::Default]);
        assert!(main.can_attach());
        assert!(main.request_show());
        main.retry_workspace_on_show(|_| panic!("duplicate retry"));

        // Another failed attempt can offer Keep Editing again. Shutdown
        // wins even over a Show that already looked up the window.
        main.keep_editing(|| {});
        assert!(main.request_show());
        main.shutdown();
        assert!(!main.request_show());
        main.retry_workspace_on_show(|_| panic!("retry after shutdown"));
        main.keep_editing(|| panic!("late dialog resurrected the editor"));
        assert!(!main.can_attach());
    }

    #[test]
    fn elapsed_time_survives_a_backward_wall_clock_jump() {
        use std::time::Duration;
        assert_eq!(boot_line("main", 1000.0, Duration::ZERO), "[boot] 1000.0 rust:main +0.000ms");
        assert_eq!(boot_line("window_shown", 700.0, Duration::from_micros(123456)), "[boot] 700.0 rust:window_shown +123.456ms");
    }

    #[test]
    fn attach_falls_back_once_then_asks_and_never_duplicates_or_reopens_on_exit() {
        use Attach::*;
        assert_eq!(Configured.next(false, false), Default);
        assert_eq!(Default.next(false, false), Ask);
        for step in [Configured, Default, Ask, Stop] {
            assert_eq!(step.next(true, false), Stop);
            assert_eq!(step.next(false, true), Stop);
        }
    }
}

/// The main window has drawn its first usable frame: the app menu and the menu bar item are
/// built now, off the path to it. `marks` are the page's launch marks (epoch ms), printed for
/// boot traces.
#[tauri::command]
pub(crate) fn boot_painted(app: tauri::AppHandle, marks: Vec<(String, f64)>) {
    if boot_trace_on() {
        for (name, ms) in marks.iter().take(64) {
            eprintln!("[boot] {ms:.1} js:{}", name.chars().take(64).collect::<String>());
        }
    }
    install_desktop_menus(&app);
}
