//! Executable layouts shared with crash recovery.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// `$APPIMAGE`, if this executable lives inside that AppImage's mount: under `<temp>/.mount_*`
/// (where the AppImage runtime mounts, as tauri-utils checks), or under `$APPDIR` when that
/// itself looks like a mount point (`<temp>/.mount_*` or `/run/user/<uid>/<dir>`, never a broad
/// prefix such as `/` or `/usr`), and the image file exists. A PandaCode started from inside
/// another AppImage inherits that app's variables; trusting them would make the foreign image
/// our guard and relaunch target.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn trusted_appimage(
    appimage: Option<&std::ffi::OsStr>,
    appdir: Option<&std::ffi::OsStr>,
    exe: &Path,
    temp: &Path,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let image = PathBuf::from(appimage.filter(|p| !p.is_empty())?);
    let in_appdir = appdir.map(Path::new).is_some_and(|dir| mount_point(dir, temp) && exe.starts_with(dir));
    let in_mount = exe.ancestors().any(|dir| temp_mount(dir, temp));
    (image.is_absolute() && plain(exe) && (in_appdir || in_mount) && is_file(&image)).then_some(image)
}

/// Absolute with no `.`/`..` parts, so `starts_with` means what it says.
fn plain(path: &Path) -> bool {
    use std::path::Component;
    path.is_absolute() && path.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

/// `<temp>/.mount_*` exactly.
fn temp_mount(dir: &Path, temp: &Path) -> bool {
    dir.parent() == Some(temp) && dir.file_name().is_some_and(|name| name.to_string_lossy().starts_with(".mount_"))
}

/// Where an AppImage runtime mounts: `<temp>/.mount_*`, or a directory under `/run/user/<uid>/`.
fn mount_point(dir: &Path, temp: &Path) -> bool {
    let under_run_user = dir
        .strip_prefix("/run/user")
        .is_ok_and(|rest| rest.components().count() >= 2 && rest.components().next().is_some_and(|uid| uid.as_os_str().to_string_lossy().parse::<u32>().is_ok()));
    plain(dir) && (temp_mount(dir, temp) || under_run_user)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// `Foo.app` for `Foo.app/Contents/MacOS/foo`: relaunching the bundle picks up an updated
/// executable even if its name changed.
pub fn bundle_root(target: &Path) -> Option<&Path> {
    let macos = target.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|n| n == name);
    let is_app = bundle.extension().is_some_and(|ext| ext == "app");
    (named(macos, "MacOS") && named(contents, "Contents") && is_app).then_some(bundle)
}

/// The plugin replaces APPIMAGE on Linux (the executable if absent), and
/// otherwise falls back to the executable's parent outside a macOS bundle.
pub(super) fn install_supported(
    os: &str,
    exe: Option<&Path>,
    image: Option<&OsStr>,
    appdir: Option<&OsStr>,
    temp: &Path,
) -> bool {
    match os {
        "macos" => exe.and_then(bundle_root).is_some(),
        "linux" => {
            let Some(exe) = exe else { return false };
            let Some(image) = image.map(Path::new).filter(|p| p.is_absolute() && p.is_file()) else {
                return false;
            };
            // current_exe is resolved even when TMPDIR or APPDIR uses a symlink.
            let temp = temp.canonicalize().unwrap_or_else(|_| temp.to_owned());
            let dir = appdir.map(Path::new).filter(|p| plain(p)).map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()));
            if dir.as_ref().is_some_and(|d| !exe.starts_with(d)) {
                return false;
            }
            trusted_appimage(Some(image.as_os_str()), dir.as_deref().map(Path::as_os_str), exe, &temp, |_| true).is_some()
                // --appimage-extract-and-run uses a temporary tree instead of a mount.
                || (plain(exe) && exe.ancestors().any(|root| {
                    root.parent() == Some(&temp) && (dir.as_deref() == Some(root)
                        || root.file_name().is_some_and(|n| n.to_string_lossy().starts_with("appimage_extracted_")))
                }))
        }
        _ => true,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn install_targets_match_the_running_copy() {
        let temp = std::env::temp_dir().canonicalize().unwrap().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&temp).unwrap();
        let image = temp.join("renamed.AppImage");
        std::fs::write(&image, []).unwrap();
        let image = Some(image.as_os_str());
        let mount = temp.join(".mount_Panda123");
        let extract = temp.join("appimage_extracted_123");
        let exe = |root: &Path| root.join("usr/bin/pandacode");
        for (os, binary, target, dir, expected) in [
            ("windows", temp.join("pandacode.exe"), None, None, true),
            ("macos", temp.join("Renamed.app/Contents/MacOS/pandacode"), None, None, true),
            ("macos", temp.join("debug/pandacode"), None, None, false),
            ("macos", temp.join("other/Contents/MacOS/pandacode"), None, None, false),
            ("linux", exe(Path::new("/")), None, None, false),
            ("linux", exe(Path::new("/")), image, Some(mount.as_os_str()), false),
            ("linux", exe(Path::new("/")), image, None, false),
            ("linux", exe(&mount), None, None, false),
            ("linux", exe(&mount), Some(OsStr::new("")), None, false),
            ("linux", exe(&mount), Some(OsStr::new("missing.AppImage")), None, false),
            ("linux", exe(&mount), image, None, true),
            ("linux", exe(&mount), image, Some(mount.as_os_str()), true),
            ("linux", exe(&mount), image, Some(extract.as_os_str()), false),
            ("linux", exe(&extract), image, None, true),
            ("linux", exe(&extract), image, Some(extract.as_os_str()), true),
            ("linux", exe(&temp.join("squashfs-root")), None, None, false),
        ] {
            assert_eq!(install_supported(os, Some(&binary), target, dir, &temp), expected, "{os} {binary:?} {dir:?}");
        }
        {
            let alias = temp.join("alias");
            std::os::unix::fs::symlink(&temp, &alias).unwrap();
            for root in [mount, extract] {
                std::fs::create_dir(&root).unwrap();
                let dir = alias.join(root.file_name().unwrap());
                assert!(install_supported("linux", Some(&exe(&root)), image, Some(dir.as_os_str()), &alias));
            }
        }
        std::fs::remove_dir_all(temp).unwrap();
    }
}
