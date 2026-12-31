//! App secrets. On macOS they live in `secrets.json`, a 0600 JSON file in the app data dir
//! keyed `"<service>/<account>"`: PandaCode has no Apple Team ID, so a Keychain item is pinned
//! to the build that made it and every update asked for the login password on each read.
//! Items saved in the Keychain by earlier versions move to the file on first use, at most one
//! prompt per item, ever. Linux and Windows keep the OS store (Secret Service, Credential
//! Manager). Values never enter prompts, logs, the database or the webview.
use serde::{de::DeserializeOwned, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const FILE: &str = "secrets.json";
const LABEL: &str = "PandaCode secrets";
const MAX_SECRETS_FILE_BYTES: u64 = 4 * 1024 * 1024;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Sets the app data dir once, at startup before anything reads a secret (and in the cloud
/// bridge process, which reads provider keys).
pub(crate) fn setup(dir: &Path) {
    let _ = DIR.set(dir.to_owned());
}

/// The dir given to `setup`, for child processes that read secrets.
pub(crate) fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

fn key(service: &str, account: &str) -> String {
    format!("{service}/{account}")
}

/// Linux/Windows: `PANDACODE_SECRETS_FILE=1` keeps secrets in the same 0600 file macOS
/// uses. A server has no Secret Service agent to unlock, and Secret Service cannot answer
/// noninteractive reads; `pandacode serve` sets the variable itself. Off by default.
#[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
fn file_mode() -> bool {
    std::env::var_os("PANDACODE_SECRETS_FILE").is_some_and(|value| value == "1")
}

#[cfg(test)]
fn memory() -> &'static Mutex<std::collections::HashMap<String, String>> {
    static STORE: OnceLock<Mutex<std::collections::HashMap<String, String>>> = OnceLock::new();
    STORE.get_or_init(Default::default)
}

pub(crate) fn set(service: &str, account: &str, value: &str) -> crate::Result<()> {
    let value = value.trim();
    if value.is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return Err("That secret looks empty or malformed.".into());
    }
    #[cfg(test)]
    {
        memory().lock().unwrap().insert(key(service, account), value.to_owned());
        Ok(())
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        file_set(app_dir()?, service, account, Some(value))
    }
    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    {
        if file_mode() {
            file_set(app_dir()?, service, account, Some(value))
        } else {
            keyring::Entry::new(service, account).and_then(|entry| entry.set_password(value)).map_err(|_| "Could not save the secret in secure storage.".into())
        }
    }
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "linux", target_os = "windows"))))]
    {
        let _ = (service, account, value);
        Err("Secure storage is not available on this platform.".into())
    }
}

pub(crate) fn get(service: &str, account: &str) -> Option<String> {
    #[cfg(test)]
    {
        memory().lock().unwrap().get(&key(service, account)).cloned()
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        let dir = app_dir().map_err(|error| eprintln!("{error}")).ok()?;
        file_get(dir, service, account, &legacy::Keychain)
    }
    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    {
        if file_mode() {
            let dir = app_dir().map_err(|error| eprintln!("{error}")).ok()?;
            file_get(dir, service, account, &legacy::NoStore)
        } else {
            keyring::Entry::new(service, account).and_then(|entry| entry.get_password()).ok()
        }
    }
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "linux", target_os = "windows"))))]
    {
        let _ = (service, account);
        None
    }
}

/// The file's value only: no Keychain access of any kind (background usage checks).
#[cfg(target_os = "macos")]
pub(crate) fn peek(service: &str, account: &str) -> Option<String> {
    #[cfg(test)]
    {
        get(service, account)
    }
    #[cfg(not(test))]
    {
        load::<Map>(&app_dir().ok()?.join(FILE), LABEL).ok()?.get(&key(service, account)).cloned()
    }
}

/// Checked access exclusively for Jev's undo journal. Unlike the legacy
/// best-effort API, an unavailable/corrupt backend must abort a settings save.
pub(crate) fn jev_openrouter_snapshot() -> crate::Result<Option<String>> {
    #[cfg(test)]
    {
        Ok(get("app.pandacode.jev", "openrouter"))
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        Ok(load::<Map>(&app_dir()?.join(FILE), LABEL)?
            .get("app.pandacode.jev/openrouter")
            .cloned())
    }
    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    {
        if file_mode() {
            return Ok(load::<Map>(&app_dir()?.join(FILE), LABEL)?
                .get("app.pandacode.jev/openrouter")
                .cloned());
        }
        match keyring::Entry::new("app.pandacode.jev", "openrouter").and_then(|e| e.get_password())
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err("Could not read the Jev credential backend.".into()),
        }
    }
    #[cfg(all(
        not(test),
        not(any(target_os = "macos", target_os = "linux", target_os = "windows"))
    ))]
    {
        Err("Secure storage is not available on this platform.".into())
    }
}
/// Removal goes through the checked `try_remove` API so a failed deletion
/// aborts the settings save instead of silently dropping the credential.
pub(crate) fn jev_openrouter_write(value: Option<&str>) -> crate::Result<()> {
    if let Some(value) = value {
        return set("app.pandacode.jev", "openrouter", value);
    }
    try_remove("app.pandacode.jev", "openrouter")
}

/// Best-effort removal for callers with nothing to roll back.
pub(crate) fn remove(service: &str, account: &str) {
    let _ = try_remove(service, account);
}

/// Deletes one secret and reports any failure, so a caller never claims a credential is gone
/// while it is still stored. A secret that is already missing counts as removed.
pub(crate) fn try_remove(service: &str, account: &str) -> crate::Result<()> {
    #[cfg(test)]
    {
        memory().lock().unwrap().remove(&key(service, account));
        Ok(())
    }
    #[cfg(all(not(test), target_os = "macos"))]
    {
        file_remove(app_dir()?, service, account, &legacy::Keychain)
    }
    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    {
        if file_mode() {
            file_remove(app_dir()?, service, account, &legacy::NoStore)
        } else {
            keyring_removed(keyring::Entry::new(service, account).and_then(|entry| entry.delete_credential()))
        }
    }
    #[cfg(all(not(test), not(any(target_os = "macos", target_os = "linux", target_os = "windows"))))]
    {
        let _ = (service, account);
        Ok(())
    }
}

/// A keyring deletion: no entry means already removed; any other error is reported.
#[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
fn keyring_removed(result: keyring::Result<()>) -> crate::Result<()> {
    match result {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err("Could not remove the secret from secure storage.".into()),
    }
}

/// Forget the legacy item first so a failed deletion cannot expose it to migration.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn file_remove(dir: &Path, service: &str, account: &str, keychain: &impl legacy::Legacy) -> crate::Result<()> {
    legacy::forget(keychain, service, account)?;
    file_set(dir, service, account, None)
}

#[cfg(all(not(test), any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn app_dir() -> crate::Result<&'static Path> {
    dir().ok_or_else(|| "PandaCode secrets are not available yet.".into())
}

type Map = BTreeMap<String, String>;

/// The file's value, else a legacy Keychain item moved into the file.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn file_get(dir: &Path, service: &str, account: &str, keychain: &impl legacy::Legacy) -> Option<String> {
    let name = key(service, account);
    // A corrupt or unreadable file reads as none and skips migration, which could not save.
    let map: Map = load(&dir.join(FILE), LABEL).map_err(|error| eprintln!("{error}")).ok()?;
    if let Some(value) = map.get(&name) {
        return Some(value.clone());
    }
    legacy::migrate(keychain, service, account, |value| file_set(dir, service, account, Some(value)));
    // Another thread may have saved the item while this caller waited to migrate it.
    // Resolve both cases from disk so a removed item can never come back from memory.
    load::<Map>(&dir.join(FILE), LABEL).map_err(|error| eprintln!("{error}")).ok()?.remove(&name)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn file_set(dir: &Path, service: &str, account: &str, value: Option<&str>) -> crate::Result<()> {
    let name = key(service, account);
    update::<Map>(dir, FILE, LABEL, |mut map| {
        match value {
            Some(value) => map.insert(name, value.to_owned()),
            None => map.remove(&name),
        };
        map
    })
}

/// Serializes read-modify-write of every secrets file in this process.
static WRITE: Mutex<()> = Mutex::new(());

fn read_regular_file_bounded(path: &Path, max_bytes: u64) -> io::Result<String> {
    let file = crate::pandaos::open_regular(path)?;
    let meta = file.metadata()?;
    if !crate::pandaos::is_plain_file(&meta) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file"));
    }
    let too_large = || io::Error::new(io::ErrorKind::InvalidData, "file is too large");
    if meta.len() > max_bytes {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large());
    }
    String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

/// A JSON secrets file's contents. Missing means default; any other failure is an error.
pub(crate) fn load<T: DeserializeOwned + Default>(path: &Path, label: &str) -> crate::Result<T> {
    let text = match read_regular_file_bounded(path, MAX_SECRETS_FILE_BYTES) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => return Err(format!("Could not read {label} at {}: {error}", path.display())),
    };
    serde_json::from_str(&text).map_err(|error| format!("{label} at {} are corrupt: {error}", path.display()))
}

/// Replaces `dir/file` with `change(current)` atomically (0600 temp, fsync, rename) under this
/// process's lock and the bounded exclusive lock on `<name>.lock` the PandaOS and boat stores use
/// (`pandaos::lock_file`): an advisory lock, or a 0600 dot-lock where the file system refuses
/// advisory locks, so app processes cannot interleave and a stuck holder never hangs a write.
/// A default result deletes the file; a file that could not be read is never replaced.
pub(crate) fn update<T: Serialize + DeserializeOwned + Default + PartialEq>(dir: &Path, file: &str, label: &str, change: impl FnOnce(T) -> T) -> crate::Result<()> {
    let _guard = WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let lock_path = dir.join(format!("{}.lock", file.trim_end_matches(".json")));
    let lock = crate::pandaos::lock_file(&lock_path, &lock_path, std::time::Duration::from_secs(3))
        .map_err(|e| format!("Could not lock {label}: {e}"))?;
    let path = dir.join(file);
    let next = change(load(&path, label)?);
    let saved = if next == T::default() {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not remove {label}: {error}")),
            _ => Ok(()),
        }
    } else {
        let text = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_SECRETS_FILE_BYTES {
            return Err(format!("Could not save {label}: file is too large"));
        }
        write_atomic(dir, &path, file, &text).map_err(|e| format!("Could not save {label}: {e}"))
    };
    drop(lock);
    saved
}

/// Removes temp files that writes interrupted by a crash left beside the credentials file.
pub(crate) fn sweep_abandoned_credentials() -> crate::Result<()> {
    let Some(dir) = dir() else { return Ok(()) };
    if !dir.is_dir() {
        return Ok(());
    }
    let _guard = WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let lock_path = dir.join(format!("{}.lock", FILE.trim_end_matches(".json")));
    let lock = crate::pandaos::lock_file(&lock_path, &lock_path, std::time::Duration::from_secs(3))
        .map_err(|e| format!("Could not lock {LABEL}: {e}"))?;
    let swept = sweep_temps(dir, FILE).map_err(|e| format!("Could not remove abandoned {LABEL} writes: {e}"));
    drop(lock);
    swept
}

/// Deletes `file`'s abandoned temp files (`<file>.<uuid>.tmp` or `<file>.tmp-*`) in `dir`.
fn sweep_temps(dir: &Path, file: &str) -> std::io::Result<()> {
    let mut removed = false;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix(file)) else {
            continue;
        };
        let legacy = suffix.strip_prefix('.').and_then(|suffix| suffix.strip_suffix(".tmp"))
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok());
        if suffix.starts_with(".tmp-") || legacy {
            let kind = entry.file_type()?;
            if kind.is_file() || kind.is_symlink() {
                std::fs::remove_file(entry.path())?;
                removed = true;
            }
        }
    }
    if removed {
        sync_parent_dir(dir)?;
    }
    Ok(())
}

fn sync_parent_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Writes `dir/file` atomically inside a unique staging directory that is later published by
/// rename, so no lock file is left in it; the rename reaches disk before this returns.
pub(crate) fn write_staged_atomic(dir: &Path, file: &str, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic(dir, &dir.join(file), file, bytes)?;
    sync_parent_dir(dir)
}

pub(crate) fn write_atomic(dir: &Path, path: &Path, file: &str, bytes: &[u8]) -> std::io::Result<()> {
    let temp = dir.join(format!("{file}.{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let renamed = written.and_then(|_| std::fs::rename(&temp, path));
    if renamed.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    renamed
}

/// Keychain items saved by PandaCode before secrets moved to the file.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod legacy {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};

    pub(super) trait Legacy {
        /// Attributes only, never the data, so it cannot prompt.
        fn exists(&self, service: &str, account: &str) -> crate::Result<bool>;
        /// The one read that may prompt.
        fn read(&self, service: &str, account: &str) -> Option<String>;
        fn delete(&self, service: &str, account: &str) -> crate::Result<()>;
    }

    /// Only the names of items already checked this launch. The file owns the values.
    fn tried() -> &'static Mutex<HashSet<String>> {
        static TRIED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
        TRIED.get_or_init(Default::default)
    }

    /// Moves one item into the file: missing costs one attributes query, an item is read once,
    /// saved, then deleted; a failed read is remembered until the next launch.
    pub(super) fn migrate(keychain: &impl Legacy, service: &str, account: &str, save: impl FnOnce(&str) -> crate::Result<()>) {
        let name = super::key(service, account);
        let mut tried = tried().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !tried.insert(name) {
            return;
        }
        match keychain.exists(service, account) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                eprintln!("{error}");
                return;
            }
        }
        let value = keychain.read(service, account);
        match value.as_deref().map(save) {
            Some(Ok(())) => {
                if let Err(error) = keychain.delete(service, account) {
                    eprintln!("{error}");
                }
            }
            Some(Err(error)) => eprintln!("{error}"),
            None => eprintln!("Could not move the Keychain item {service} to PandaCode secrets; it stays until the next launch."),
        }
    }

    /// Clear the legacy item and keep it ineligible for migration this launch.
    pub(super) fn forget(keychain: &impl Legacy, service: &str, account: &str) -> crate::Result<()> {
        let mut tried = tried().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if keychain.exists(service, account)? {
            keychain.delete(service, account)?;
        }
        tried.insert(super::key(service, account));
        Ok(())
    }

    /// File mode away from macOS: there is no legacy store to migrate from or forget.
    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    pub(super) struct NoStore;

    #[cfg(all(not(test), any(target_os = "linux", target_os = "windows")))]
    impl Legacy for NoStore {
        fn exists(&self, _: &str, _: &str) -> crate::Result<bool> {
            Ok(false)
        }
        fn read(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn delete(&self, _: &str, _: &str) -> crate::Result<()> {
            Ok(())
        }
    }

    #[cfg(all(not(test), target_os = "macos"))]
    pub(super) struct Keychain;

    #[cfg(all(not(test), target_os = "macos"))]
    const ITEM_NOT_FOUND: i32 = -25300; // errSecItemNotFound

    #[cfg(all(not(test), target_os = "macos"))]
    impl Legacy for Keychain {
        fn exists(&self, service: &str, account: &str) -> crate::Result<bool> {
            use security_framework::item::{ItemClass, ItemSearchOptions};
            match ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .service(service)
                .account(account)
                .load_attributes(true)
                .search()
            {
                Ok(items) => Ok(!items.is_empty()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(false),
                Err(error) => Err(format!("Keychain lookup for {service} failed ({}): {error}", error.code())),
            }
        }

        fn read(&self, service: &str, account: &str) -> Option<String> {
            match security_framework::passwords::get_generic_password(service, account) {
                Ok(bytes) => String::from_utf8(bytes).ok(),
                Err(error) => {
                    eprintln!("Keychain read for {service} failed ({}): {error}", error.code());
                    None
                }
            }
        }

        fn delete(&self, service: &str, account: &str) -> crate::Result<()> {
            match security_framework::passwords::delete_generic_password(service, account) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(error) => Err(format!("Keychain deletion for {service} failed ({}): {error}", error.code())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A fake Keychain counting each call.
    #[derive(Default)]
    struct Fake {
        item: RefCell<Option<Option<String>>>,
        probes: Cell<u32>,
        reads: Cell<u32>,
        deletes: Cell<u32>,
        fail_lookup: bool,
        fail_delete: bool,
    }

    impl Fake {
        /// `Some(None)` is an item whose read is denied.
        fn with(item: Option<Option<&str>>) -> Self {
            Fake { item: RefCell::new(item.map(|value| value.map(str::to_owned))), ..Fake::default() }
        }
    }

    impl legacy::Legacy for Fake {
        fn exists(&self, _: &str, _: &str) -> crate::Result<bool> {
            self.probes.set(self.probes.get() + 1);
            if self.fail_lookup {
                return Err("Keychain lookup failed".into());
            }
            Ok(self.item.borrow().is_some())
        }
        fn read(&self, _: &str, _: &str) -> Option<String> {
            self.reads.set(self.reads.get() + 1);
            self.item.borrow().clone().flatten()
        }
        fn delete(&self, _: &str, _: &str) -> crate::Result<()> {
            self.deletes.set(self.deletes.get() + 1);
            if self.fail_delete {
                return Err("Keychain deletion failed".into());
            }
            *self.item.borrow_mut() = None;
            Ok(())
        }
    }

    fn unique(prefix: &str) -> String {
        format!("{prefix}-{}", uuid::Uuid::new_v4())
    }

    #[test]
    fn file_round_trip_is_private_and_removing_the_last_key_removes_the_file() {
        let dir = temp_dir();
        let none = Fake::with(None);
        file_set(&dir, "app.pandacode.bots", "c/token", Some("t")).unwrap();
        file_set(&dir, "app.pandacode.cloud", "settings", Some("{}")).unwrap();
        assert_eq!(file_get(&dir, "app.pandacode.bots", "c/token", &none).as_deref(), Some("t"));
        let map: Map = serde_json::from_str(&std::fs::read_to_string(dir.join(FILE)).unwrap()).unwrap();
        assert_eq!(map.get("app.pandacode.cloud/settings").map(String::as_str), Some("{}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        file_set(&dir, "app.pandacode.bots", "c/token", None).unwrap();
        file_set(&dir, "app.pandacode.cloud", "settings", None).unwrap();
        assert!(!dir.join(FILE).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn file_load_never_follows_a_symlink() {
        let dir = temp_dir();
        let target = dir.join("other.json");
        let path = dir.join(FILE);
        std::fs::write(&target, br#"{"service/account":"secret"}"#).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &path).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&target, &path).is_err() {
            return std::fs::remove_dir_all(dir).unwrap(); // Developer Mode may be disabled.
        }
        assert!(load::<Map>(&path, LABEL).is_err());
        assert!(file_set(&dir, "service", "account", None).is_err());
        assert!(std::fs::symlink_metadata(path).unwrap().file_type().is_symlink());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_load_refuses_oversized_json() {
        let dir = temp_dir();
        let path = dir.join(FILE);
        let oversized = format!(r#"{{"secret":"{}"}}"#, "x".repeat(MAX_SECRETS_FILE_BYTES as usize));
        std::fs::write(&path, oversized).unwrap();
        assert!(matches!(load::<Map>(&path, LABEL), Err(error) if error.contains("too large")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn file_load_and_update_refuse_fifo_without_blocking() {
        use std::{os::unix::fs::OpenOptionsExt, sync::mpsc, time::Duration};
        let dir = temp_dir();
        let path = dir.join(FILE);
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());

        let (send, receive) = mpsc::channel();
        let worker_dir = dir.clone();
        let worker = std::thread::spawn(move || {
            send.send(load::<Map>(&worker_dir.join(FILE), LABEL).map(|_| ())).unwrap();
            send.send(update::<Map>(&worker_dir, FILE, LABEL, |_| panic!("FIFO reached the update"))).unwrap();
        });
        for operation in ["load", "update"] {
            // Generous: `update` waits on the process-wide WRITE lock that concurrent tests share,
            // while a regression (an open that blocks on the FIFO) never answers at all.
            let result = receive.recv_timeout(Duration::from_secs(10));
            if result.is_err() {
                // Wake a blocked reader on regression so it cannot retain the write lock.
                let _ = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(&path);
            }
            let error = result.unwrap_or_else(|error| panic!("{operation}: {error}")).unwrap_err();
            assert!(error.contains("not a regular file"), "{operation}: {error}");
        }
        worker.join().unwrap();
        assert!(std::os::unix::fs::FileTypeExt::is_fifo(&std::fs::symlink_metadata(path).unwrap().file_type()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_update_preserves_existing_secrets_when_new_contents_are_oversized() {
        let dir = temp_dir();
        file_set(&dir, "s", "a", Some("original")).unwrap();
        let oversized = "x".repeat(MAX_SECRETS_FILE_BYTES as usize);
        assert!(file_set(&dir, "s", "a", Some(&oversized)).unwrap_err().contains("too large"));
        assert_eq!(load::<Map>(&dir.join(FILE), LABEL).unwrap()["s/a"], "original");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_file_reads_as_none_skips_migration_and_is_kept() {
        let dir = temp_dir();
        std::fs::write(dir.join(FILE), "{not json").unwrap();
        let keychain = Fake::with(Some(Some("old")));
        assert_eq!(file_get(&dir, "s", &unique("a"), &keychain), None);
        assert_eq!((keychain.probes.get(), keychain.reads.get()), (0, 0));
        assert!(file_set(&dir, "s", "a", Some("v")).unwrap_err().contains("corrupt"));
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "{not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_legacy_item_is_read_once_saved_then_deleted() {
        let dir = temp_dir();
        let account = unique("migrate");
        let keychain = Fake::with(Some(Some("old")));
        assert_eq!(file_get(&dir, "s", &account, &keychain).as_deref(), Some("old"));
        assert_eq!(file_get(&dir, "s", &account, &keychain).as_deref(), Some("old"));
        assert_eq!((keychain.probes.get(), keychain.reads.get(), keychain.deletes.get()), (1, 1, 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn external_removal_does_not_revive_a_migrated_secret() {
        let dir = temp_dir();
        let account = unique("external-remove");
        let keychain = Fake::with(Some(Some("old")));
        assert_eq!(file_get(&dir, "boat", &account, &keychain).as_deref(), Some("old"));
        file_set(&dir, "boat", &account, None).unwrap();
        assert_eq!(file_get(&dir, "boat", &account, &keychain), None);
        assert_eq!((keychain.probes.get(), keychain.reads.get(), keychain.deletes.get()), (1, 1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_legacy_item_is_never_read() {
        let dir = temp_dir();
        let keychain = Fake::with(None);
        let account = unique("missing");
        for _ in 0..2 {
            assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        }
        assert_eq!((keychain.probes.get(), keychain.reads.get(), keychain.deletes.get()), (1, 0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_read_is_not_retried_this_launch() {
        let dir = temp_dir();
        let account = unique("denied");
        let keychain = Fake::with(Some(None));
        for _ in 0..3 {
            assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        }
        assert_eq!((keychain.probes.get(), keychain.reads.get(), keychain.deletes.get()), (1, 1, 0));
        // A removal deletes the legacy item without enabling another migration attempt.
        legacy::forget(&keychain, "s", &account).unwrap();
        assert_eq!(keychain.deletes.get(), 1);
        assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        assert_eq!(keychain.reads.get(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_file_removal_is_reported_and_a_missing_secret_counts_as_removed() {
        let dir = temp_dir();
        std::fs::write(dir.join(FILE), "{not json").unwrap();
        let keychain = Fake::with(Some(Some("old")));
        assert!(file_remove(&dir, "s", "a", &keychain).unwrap_err().contains("corrupt"));
        assert_eq!(keychain.deletes.get(), 1, "legacy deletion precedes the file update");
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "{not json");
        std::fs::write(dir.join(FILE), r#"{"s/a":"v"}"#).unwrap();
        file_remove(&dir, "s", "a", &keychain).unwrap();
        assert!(!dir.join(FILE).exists());
        assert_eq!(keychain.deletes.get(), 1);
        file_remove(&dir, "s", "a", &Fake::with(None)).unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_remove_reports_legacy_lookup_and_deletion_errors() {
        let dir = temp_dir();
        let account = unique("remove");
        let mut keychain = Fake::with(Some(Some("old")));
        keychain.fail_lookup = true;
        file_set(&dir, "s", &account, Some("new")).unwrap();
        assert_eq!(file_remove(&dir, "s", &account, &keychain).unwrap_err(), "Keychain lookup failed");
        assert_eq!(keychain.deletes.get(), 0);

        keychain.fail_lookup = false;
        keychain.fail_delete = true;
        assert_eq!(file_remove(&dir, "s", &account, &keychain).unwrap_err(), "Keychain deletion failed");
        assert_eq!(keychain.deletes.get(), 1);
        assert!(keychain.item.borrow().is_some());

        keychain.fail_delete = false;
        file_remove(&dir, "s", &account, &keychain).unwrap();
        assert_eq!(keychain.deletes.get(), 2);
        assert!(keychain.item.borrow().is_none());
        file_remove(&dir, "s", &account, &keychain).unwrap();
        assert_eq!(keychain.deletes.get(), 2);
        assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_legacy_deletion_preserves_the_current_boat_record() {
        let dir = temp_dir();
        let account = unique("boat-remove");
        let mut keychain = Fake::with(Some(Some("old-server-a-key")));
        keychain.fail_delete = true;
        let current = r#"{"v":1,"key":"current-key","apiUrl":"https://server-b.example/api/v1"}"#;
        file_set(&dir, "boat", &account, Some(current)).unwrap();
        assert_eq!(file_remove(&dir, "boat", &account, &keychain).unwrap_err(), "Keychain deletion failed");
        assert_eq!(file_get(&dir, "boat", &account, &keychain).as_deref(), Some(current));
        assert_eq!(keychain.reads.get(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migration_skips_failed_lookups_and_keeps_a_saved_value_if_legacy_deletion_fails() {
        let dir = temp_dir();
        let account = unique("migrate-failed");
        let mut keychain = Fake::with(Some(Some("old")));
        keychain.fail_lookup = true;
        assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        assert_eq!((keychain.reads.get(), keychain.deletes.get()), (0, 0));
        assert!(!dir.join(FILE).exists());

        keychain.fail_lookup = false;
        assert_eq!(file_get(&dir, "s", &account, &keychain), None);
        assert_eq!(keychain.probes.get(), 1);
        let account = unique("migrate-delete-failed");
        keychain.fail_delete = true;
        assert_eq!(file_get(&dir, "s", &account, &keychain).as_deref(), Some("old"));
        assert_eq!(load::<Map>(&dir.join(FILE), LABEL).unwrap()[&key("s", &account)], "old");
        assert_eq!((keychain.reads.get(), keychain.deletes.get()), (1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_holds_the_fallback_dot_lock() {
        let dir = temp_dir();
        let lock_path = dir.join("secrets.lock.dotlock");
        crate::pandaos::FORCE_DOT_LOCK.with(|force| {
            force.set(true);
            let written = update::<Map>(&dir, FILE, LABEL, |mut map| {
                assert!(lock_path.is_file(), "the fallback lock covers the update");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(std::fs::metadata(&lock_path).unwrap().permissions().mode() & 0o777, 0o600);
                }
                map.insert(key("app.pandacode.cloud", "boat_key"), "test-key".into());
                map
            });
            force.set(false);
            written.unwrap();
        });
        assert!(!lock_path.exists());
        let saved: Map = load(&dir.join(FILE), LABEL).unwrap();
        assert_eq!(saved["app.pandacode.cloud/boat_key"], "test-key");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_writers_keep_every_key() {
        let dir = temp_dir();
        std::thread::scope(|scope| {
            for thread in 0..8 {
                let dir = &dir;
                scope.spawn(move || {
                    for n in 0..10 {
                        file_set(dir, "s", &format!("{thread}-{n}"), Some("v")).unwrap();
                    }
                });
            }
        });
        let map: Map = load(&dir.join(FILE), LABEL).unwrap();
        assert_eq!(map.len(), 80);
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, vec![std::ffi::OsString::from(FILE), std::ffi::OsString::from("secrets.lock")]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
