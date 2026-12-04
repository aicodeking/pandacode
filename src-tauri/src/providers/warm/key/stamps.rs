//! Metadata stamps of Claude config files and bounded walks of config and skills folders,
//! which the warm key carries so editing what Claude Code loads at startup starts the next
//! turn cold. Metadata only: never opens a file.
use super::*;

/// How deep, and how many entries, one config folder's metadata walk reads. A `skills` folder
/// costs two entries per skill (`skills_dir_stamp`), so this fits about 500 skills; a larger
/// or pathological folder leaves the launch without a warm key.
const CONFIG_WALK_DEPTH: usize = 3;
pub(in crate::providers::warm) const CONFIG_WALK_ENTRIES: usize = 1024;
/// The file Claude Code loads at startup from each skill folder.
const SKILL_FILE: &str = "SKILL.md";

fn metadata_stamp(meta: &std::fs::Metadata) -> Value {
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_nanos().to_string());
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    };
    #[cfg(not(unix))]
    let identity: Option<(u64, u64)> = None;
    json!([meta.is_dir(), meta.len(), modified, identity])
}

fn error_stamp(error: &std::io::Error) -> Value {
    json!(format!("err:{:?}", error.kind()))
}

pub(in crate::providers::warm) fn config_file_stamp(path: &Path) -> Value {
    let stamp = match std::fs::metadata(path) {
        Ok(meta) => metadata_stamp(&meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(error) => error_stamp(&error),
    };
    with_link_target(path, stamp)
}

/// Wraps `stamp` with `path`'s link text and canonical target when `path` is itself a symlink,
/// so retargeting it counts even where `metadata_stamp` has no inode identity (Windows).
fn with_link_target(path: &Path, stamp: Value) -> Value {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        let link = std::fs::read_link(path).ok();
        let target = path.canonicalize().ok();
        json!([stamp, link.as_deref().map(Path::to_string_lossy), target.as_deref().map(Path::to_string_lossy)])
    } else {
        stamp
    }
}

/// `skills_dir_stamp` for a `skills` folder, `config_dir_stamp` for rules, agents and commands,
/// whose every Markdown file (nested ones included) Claude Code may load at startup.
pub(super) fn config_tree_stamp(root: &Path) -> Option<Value> {
    if root.file_name() == Some(std::ffi::OsStr::new("skills")) {
        skills_dir_stamp(root)
    } else {
        config_dir_stamp(root)
    }
}

/// The `(relative path, stamp)` pairs a folder walk collects.
type Entries = Vec<(String, Value)>;
/// The canonical folders a walk entered, so a link loop cannot recurse.
type Visited = std::collections::HashSet<PathBuf>;

/// A config folder's own metadata and, sorted by relative path, that of every entry up to
/// `CONFIG_WALK_DEPTH` levels. Returns `None` if more than `CONFIG_WALK_ENTRIES` entries
/// would be needed. Never opens a file; a symlinked folder is walked (so editing a linked skill
/// counts) unless its target was already visited, so a link loop cannot recurse.
pub(in crate::providers::warm) fn config_dir_stamp(root: &Path) -> Option<Value> {
    dir_stamp_with(root, |entries, visited| walk_config_dir(root, "", 1, entries, visited))
}

/// A skills folder's own metadata, each top-level entry's metadata and link target, and each
/// skill folder's `SKILL.md`, sorted by relative path. Claude Code loads only `<skill>/SKILL.md`
/// at startup and reads a skill's other files when the skill runs, so a skill's scripts,
/// references and assets are not stamped: adding, removing or renaming a skill changes the
/// folder's entries (and its own mtime), editing `SKILL.md` changes its stamp, and adding,
/// removing or renaming a file directly inside a skill changes that skill folder's mtime. A
/// top-level folder with no `SKILL.md` (a category of skills) gets the full walk to
/// `CONFIG_WALK_DEPTH`. Bounded by `CONFIG_WALK_ENTRIES` like `config_dir_stamp`; never opens
/// a file.
pub(in crate::providers::warm) fn skills_dir_stamp(root: &Path) -> Option<Value> {
    dir_stamp_with(root, |entries, visited| walk_skills_dir(root, entries, visited))
}

/// The folder's own stamp followed by what `walk` collects, or `None` once `walk` is capped.
fn dir_stamp_with(root: &Path, walk: impl FnOnce(&mut Entries, &mut Visited) -> bool) -> Option<Value> {
    let meta = match std::fs::metadata(root) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(Value::Null),
        Err(error) => return Some(error_stamp(&error)),
    };
    if !meta.is_dir() {
        return Some(with_link_target(root, metadata_stamp(&meta)));
    }
    let mut entries = Vec::new();
    let mut visited: Visited = root.canonicalize().into_iter().collect();
    if !walk(&mut entries, &mut visited) {
        return None;
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut stamp = vec![with_link_target(root, metadata_stamp(&meta))];
    stamp.extend(entries.into_iter().map(|(relative, entry)| json!([relative, entry])));
    Some(Value::Array(stamp))
}

/// `dir`'s entry names in order, or `None` once listing them would pass `CONFIG_WALK_ENTRIES`.
/// An unreadable folder is stamped with its error and lists nothing.
fn list_config_dir(dir: &Path, relative: &str, entries: &mut Entries) -> Option<Vec<std::ffi::OsString>> {
    let remaining = CONFIG_WALK_ENTRIES.saturating_sub(entries.len());
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(error) => {
            if remaining == 0 {
                return None;
            }
            entries.push((relative.to_owned(), error_stamp(&error)));
            return Some(Vec::new());
        }
    };
    let mut names = Vec::new();
    for (index, entry) in read.enumerate() {
        if index == remaining {
            return None;
        }
        if let Ok(entry) = entry {
            names.push(entry.file_name());
        }
    }
    names.sort();
    Some(names)
}

/// One stamped entry: where it is, whether it is (or links to) a folder, and, for a link, its
/// canonical target.
struct WalkedEntry {
    path: PathBuf,
    child: String,
    is_dir: bool,
    symlink: bool,
    canonical: Option<PathBuf>,
}

/// Stamps `name` in `dir` into `entries`. A symlink is stamped by its target metadata plus its
/// link text and canonical target, so editing the target or retargeting the link to an
/// equal-size, equal-mtime file counts (even on Windows where `metadata_stamp` has no inode
/// identity). `None` when the entry's metadata cannot be read (its error is stamped instead).
fn stamp_entry(dir: &Path, relative: &str, name: &std::ffi::OsStr, entries: &mut Entries) -> Option<WalkedEntry> {
    let path = dir.join(name);
    let name = name.to_string_lossy();
    let child = if relative.is_empty() { name.into_owned() } else { format!("{relative}/{name}") };
    let link = match std::fs::symlink_metadata(&path) {
        Ok(link) => link,
        Err(error) => {
            entries.push((child, error_stamp(&error)));
            return None;
        }
    };
    let symlink = link.file_type().is_symlink();
    let target = if symlink { std::fs::metadata(&path).ok() } else { None };
    let canonical = if symlink { path.canonicalize().ok() } else { None };
    let stamp = metadata_stamp(target.as_ref().unwrap_or(&link));
    let stamp = if symlink {
        let link_target = std::fs::read_link(&path).ok();
        json!([
            stamp,
            link_target.as_deref().map(Path::to_string_lossy),
            canonical.as_deref().map(Path::to_string_lossy),
        ])
    } else {
        stamp
    };
    entries.push((child.clone(), stamp));
    let is_dir = target.as_ref().map_or(link.is_dir(), std::fs::Metadata::is_dir);
    Some(WalkedEntry { path, child, is_dir, symlink, canonical })
}

/// Whether a walk enters a folder entry: a symlinked folder only when its target was not
/// visited yet, so a link loop cannot recurse.
fn enters(entry: &WalkedEntry, visited: &mut Visited) -> bool {
    let canonical = if entry.symlink { entry.canonical.clone() } else { entry.path.canonicalize().ok() };
    match canonical {
        Some(canonical) => visited.insert(canonical) || !entry.symlink,
        None => !entry.symlink,
    }
}

/// Collects `(relative path, stamp)` for `dir`'s entries in name order; false once capped.
fn walk_config_dir(dir: &Path, relative: &str, depth: usize, entries: &mut Entries, visited: &mut Visited) -> bool {
    let Some(names) = list_config_dir(dir, relative, entries) else { return false };
    for name in names {
        if entries.len() >= CONFIG_WALK_ENTRIES {
            return false;
        }
        let Some(entry) = stamp_entry(dir, relative, &name, entries) else { continue };
        if !entry.is_dir || depth >= CONFIG_WALK_DEPTH {
            continue;
        }
        if enters(&entry, visited) && !walk_config_dir(&entry.path, &entry.child, depth + 1, entries, visited) {
            return false;
        }
    }
    true
}

/// `skills_dir_stamp`'s walk: each top-level entry, then each skill folder's `SKILL.md`, or the
/// full walk of a top-level folder that has none. False once capped.
fn walk_skills_dir(dir: &Path, entries: &mut Entries, visited: &mut Visited) -> bool {
    let Some(names) = list_config_dir(dir, "", entries) else { return false };
    for name in names {
        if entries.len() >= CONFIG_WALK_ENTRIES {
            return false;
        }
        let Some(entry) = stamp_entry(dir, "", &name, entries) else { continue };
        if !entry.is_dir {
            continue;
        }
        let skill = entry.path.join(SKILL_FILE);
        if path_absent(&skill) {
            if enters(&entry, visited) && !walk_config_dir(&entry.path, &entry.child, 2, entries, visited) {
                return false;
            }
            continue;
        }
        if entries.len() >= CONFIG_WALK_ENTRIES {
            return false;
        }
        entries.push((format!("{}/{SKILL_FILE}", entry.child), config_file_stamp(&skill)));
    }
    true
}

/// Claude Code's macOS managed preferences under `root` (`/Library/Managed Preferences`): the
/// machine's `com.anthropic.claudecode.plist` and each user folder's copy, as metadata only, so
/// installing, editing or removing a configuration profile starts the next turn cold. `Null`
/// without a root (other platforms); an unreadable root or entry is stamped with its error;
/// `None` (no warm key) past `PREFERENCES_ENTRIES`, as `claude_roots::managed_preferences_present_in`
/// fails closed there.
pub(in crate::providers::warm) fn managed_preferences_stamp(root: Option<&Path>) -> Option<Value> {
    const PREFERENCES_ENTRIES: usize = 4096;
    let Some(root) = root else { return Some(Value::Null) };
    let file = crate::claude_roots::MANAGED_PREFERENCES_FILE;
    let machine = config_file_stamp(&root.join(file));
    let read = match std::fs::read_dir(root) {
        Ok(read) => read,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(json!([machine, []])),
        Err(error) => return Some(json!([machine, error_stamp(&error)])),
    };
    let mut users: Entries = Vec::new();
    for (index, entry) in read.enumerate() {
        if index >= PREFERENCES_ENTRIES {
            return None;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                users.push((String::new(), error_stamp(&error)));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        // Other domains' plists sit beside the per-user folders; links are followed.
        match std::fs::metadata(entry.path()) {
            Ok(meta) if meta.is_dir() => {
                let plist = config_file_stamp(&entry.path().join(file));
                if !plist.is_null() {
                    users.push((name, plist));
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => users.push((name, error_stamp(&error))),
        }
    }
    users.sort_by(|a, b| a.0.cmp(&b.0));
    Some(json!([machine, users.into_iter().map(|(name, stamp)| json!([name, stamp])).collect::<Vec<_>>()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_preferences_profiles_change_the_stamp() {
        let root = std::env::temp_dir().join(format!("warm-managed-prefs-{}", uuid::Uuid::new_v4()));
        let file = crate::claude_roots::MANAGED_PREFERENCES_FILE;
        let stamp = || managed_preferences_stamp(Some(&root)).expect("bounded folder");
        assert_eq!(managed_preferences_stamp(None), Some(Value::Null), "no folder on this platform");
        let missing = stamp();
        std::fs::create_dir_all(root.join("alice")).unwrap();
        std::fs::write(root.join("com.example.other.plist"), "x").unwrap();
        let empty = stamp();
        assert_eq!(empty, missing, "user folders and other domains without a Claude profile change nothing");
        std::fs::write(root.join("alice").join(file), "a").unwrap();
        let user = stamp();
        assert_ne!(user, empty, "a per-user profile counts");
        std::fs::write(root.join(file), "m").unwrap();
        let machine = stamp();
        assert_ne!(machine, user, "a machine profile counts");
        std::fs::remove_file(root.join("alice").join(file)).unwrap();
        assert_ne!(stamp(), machine, "removing a profile counts");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
