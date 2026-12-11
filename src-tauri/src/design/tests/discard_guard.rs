//! `git.discard`'s design-folder guard decides by directory identity, not spelling.
use super::super::discard_guard::*;
use super::*;
use std::ffi::OsStr;

/// A checkout with `.pandacode/design/comments.json` and an ordinary `src/app.txt`.
fn design_checkout() -> Temp {
    let t = checkout();
    fs::create_dir_all(t.0.join(DIR)).unwrap();
    fs::write(t.0.join(DIR).join(COMMENTS), "[]").unwrap();
    fs::create_dir_all(t.0.join("src")).unwrap();
    fs::write(t.0.join("src/app.txt"), "app").unwrap();
    t
}

fn named(root: &Path, path: &str) -> bool {
    in_checkout(root, |checkout| {
        Ok(names_design_entry(checkout, Path::new(path)))
    })
    .unwrap()
}

#[cfg(unix)]
#[test]
fn discard_guard_compares_parent_identity_with_the_design_folder() {
    let t = design_checkout();
    let by_identity = |parts: &[&str]| {
        let names: Vec<&OsStr> = parts.iter().map(OsStr::new).collect();
        in_checkout(&t.0, |checkout| {
            design_entry_by_identity(checkout, &names).map_err(|e| e.to_string())
        })
    };
    // The canonical spelling is inside, by identity as well as by spelling.
    assert_eq!(
        by_identity(&[".pandacode", "design", "comments.json"]),
        Ok(true)
    );
    assert!(named(&t.0, ".pandacode/design/comments.json"));
    assert!(named(&t.0, "./.pandacode/design/new.html"));
    // Ordinary files and `.pandacode`'s other entries are not.
    assert_eq!(by_identity(&["src", "app.txt"]), Ok(false));
    assert!(!named(&t.0, "src/app.txt"));
    assert!(!named(&t.0, ".pandacode/notes.txt"));
    assert!(!named(&t.0, "missing/dir/file.txt"));
    // A parent spelled differently but naming the same folder is caught by identity. On a
    // case-insensitive volume (macOS by default) a case variant is such an alias; the
    // spelling check is not needed to catch it.
    if t.0.join(".PANDACODE").exists() {
        assert_eq!(
            by_identity(&[".PANDACODE", "DESIGN", "comments.json"]),
            Ok(true)
        );
    }
    // A parent that is the folder through another directory is the folder: a hard-linked
    // directory is impossible, but a bind of the same inode is what identity compares.
    // A symbolic link to it cannot be verified without following it, so it fails closed.
    std::os::unix::fs::symlink(t.0.join(DIR), t.0.join("alias")).unwrap();
    assert!(by_identity(&["alias", "comments.json"]).is_err());
    assert!(named(&t.0, "alias/comments.json"));
    // A link to an unrelated folder fails closed too: the caller runs the authorization.
    std::os::unix::fs::symlink(t.0.join("src"), t.0.join("src-link")).unwrap();
    assert!(named(&t.0, "src-link/app.txt"));
    // A plain file where a parent should be is no directory at all.
    assert_eq!(by_identity(&["src", "app.txt", "below"]), Ok(false));
    // `.pandacode` exists but `design` does not yet: a restore would create the folder.
    fs::remove_dir_all(t.0.join(DIR)).unwrap();
    assert_eq!(
        by_identity(&[".pandacode", "design", "comments.json"]),
        Ok(true)
    );
    // Without `.pandacode` only the spelling remains, which still guards a restore.
    fs::remove_dir_all(t.0.join(".pandacode")).unwrap();
    assert_eq!(
        by_identity(&[".pandacode", "design", "comments.json"]),
        Ok(false)
    );
    assert!(named(&t.0, ".pandacode/design/comments.json"));
    assert!(!named(&t.0, "src/app.txt"));
}

#[test]
fn discard_guard_checks_every_requested_path_and_rename_source() {
    let t = design_checkout();
    let paths = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    assert!(!any_design_entry(&t.0, &paths(&["src/app.txt"])).unwrap());
    assert!(any_design_entry(
        &t.0,
        &paths(&["src/app.txt", ".pandacode/design/comments.json"])
    )
    .unwrap());
    // A parent directory component (never passed by `git.discard`) fails closed.
    assert!(named(&t.0, "src/../.pandacode/design/comments.json"));
}

/// On Windows the 8.3 alias of `.pandacode` (`PANDAC~1`) and a trailing-dot spelling both
/// name the folder; neither passes the plain spelling check.
#[cfg(windows)]
#[test]
fn discard_guard_catches_windows_short_names_and_trailing_dots() {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetShortPathNameW(long: *const u16, short: *mut u16, length: u32) -> u32;
    }
    let t = design_checkout();
    // Trailing dots and spaces are dropped by Win32 path parsing.
    assert!(named(&t.0, ".pandacode./design/comments.json"));
    assert!(named(&t.0, ".pandacode /design. /comments.json"));
    assert!(!named(&t.0, "src/app.txt"));
    let long: Vec<u16> =
        t.0.join(".pandacode")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
    let mut short = vec![0u16; 1024];
    let length = unsafe { GetShortPathNameW(long.as_ptr(), short.as_mut_ptr(), 1024) };
    if length == 0 || length as usize >= short.len() {
        return;
    }
    let short = PathBuf::from(std::ffi::OsString::from_wide(&short[..length as usize]));
    let Some(alias) = short.file_name().and_then(OsStr::to_str) else {
        return;
    };
    // 8.3 names can be disabled on a volume; then there is no alias to test.
    if alias.eq_ignore_ascii_case(".pandacode") {
        return;
    }
    let path = format!("{alias}/design/comments.json");
    let names: Vec<&OsStr> = [alias, "design", "comments.json"]
        .into_iter()
        .map(OsStr::new)
        .collect();
    assert_eq!(
        in_checkout(&t.0, |checkout| {
            design_entry_by_identity(checkout, &names).map_err(|e| e.to_string())
        }),
        Ok(true),
        "{path}"
    );
    assert!(named(&t.0, &path), "{path}");
}
