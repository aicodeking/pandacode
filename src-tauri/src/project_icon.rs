//! The app's own icon for a project, for its sidebar rows: the first favicon or app icon
//! found in the usual places (web `public/` and `static/` folders, Next.js `app/`, Tauri
//! and Electron icon folders, Xcode asset catalogs, Android launcher icons, the project
//! root), returned as a `data:` URL the webview can show without file access. When the root
//! has none, its direct subfolders are searched the same way, for repositories that keep the
//! app one level down. Only small image files are read; anything else falls back to the
//! sidebar's default icon.
use std::io::Read;
use std::path::Path;

use base64::Engine;

pub mod custom;

const LIMIT: u64 = 256 * 1024;
/// An asset catalog's `Contents.json` lists a few dozen images; anything larger is not one.
const MANIFEST_LIMIT: u64 = 64 * 1024;
/// Subfolders searched when the root has no icon, and folders checked for an asset catalog.
const MAX_SUBFOLDERS: usize = 32;
/// Entries kept from one directory listing, after sorting by name.
const MAX_ENTRIES: usize = 1024;
/// Xcode icon sizes are chosen nearest above this edge in pixels, which the sidebar tile
/// shows sharply while staying well under [`LIMIT`].
const TARGET_EDGE: u32 = 128;

/// Checked in order; the first readable image wins. Vector and larger icons come first.
const CANDIDATES: &[&str] = &[
    "public/favicon.svg", "public/icon.svg", "public/logo.svg", "public/apple-touch-icon.png",
    "public/favicon.png", "public/icon.png", "public/logo.png", "public/favicon.ico",
    "static/favicon.svg", "static/favicon.png", "static/favicon.ico",
    "app/icon.svg", "app/icon.png", "app/apple-icon.png", "app/favicon.ico",
    "src/app/icon.svg", "src/app/icon.png", "src/app/apple-icon.png", "src/app/favicon.ico",
    "src/assets/icon.svg", "src/assets/logo.svg", "src/assets/icon.png", "src/assets/logo.png",
    "assets/icon.svg", "assets/icon.png", "assets/logo.svg", "assets/logo.png",
    "src-tauri/icons/128x128.png", "src-tauri/icons/icon.png",
    "build/icon.png", "resources/icon.png",
    "favicon.svg", "favicon.png", "favicon.ico", "icon.svg", "icon.png", "logo.svg", "logo.png",
];

/// Asset catalogs that hold an Xcode app icon: Flutter's iOS and macOS runners and a catalog
/// at the root. A plain Xcode project keeps it in `<Target>/Assets.xcassets`, so that is
/// checked for each of the root's subfolders (never deeper: one listing per project, not one
/// per subfolder).
const ASSET_CATALOGS: &[&str] = &["ios/Runner/Assets.xcassets", "macos/Runner/Assets.xcassets", "Assets.xcassets"];

/// Android launcher icons (Flutter's `android/` folder or an Android Studio project), larger first.
const ANDROID_CANDIDATES: &[&str] = &[
    "android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png",
    "android/app/src/main/res/mipmap-xxhdpi/ic_launcher.png",
    "app/src/main/res/mipmap-xxxhdpi/ic_launcher.png",
    "app/src/main/res/mipmap-xxhdpi/ic_launcher.png",
];

/// Flutter's default web favicon ranks below every icon the project ships for its apps.
const FALLBACK_CANDIDATES: &[&str] = &["web/favicon.png"];

/// Subfolders never searched: dependencies, build output and caches.
const SKIPPED_FOLDERS: &[&str] = &["node_modules", "build", "dist", "target", "out", "vendor", "Pods", "DerivedData"];

fn media_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        _ => "image/png",
    }
}

/// The project's icon as a `data:` URL, or None when it has none we can show.
pub fn find(root: &Path) -> Option<String> {
    let base = root.canonicalize().ok()?;
    find_in(&base, "").or_else(|| subfolders(&base, "").iter().find_map(|folder| find_in(&base, folder)))
}

/// The first icon in the folder `dir` (relative to `base`, "" for the root), in rank order.
fn find_in(base: &Path, dir: &str) -> Option<String> {
    let at = |path: &str| if dir.is_empty() { path.to_owned() } else { format!("{dir}/{path}") };
    let fixed = |list: &[&str]| list.iter().find_map(|candidate| data_url(base, &at(candidate)));
    fixed(CANDIDATES)
        .or_else(|| {
            let catalogs = ASSET_CATALOGS.iter().map(|catalog| at(catalog));
            // Only at the root: a subfolder search listing every child again costs up to
            // 32×32 directory reads per iconless project.
            let nested = if dir.is_empty() { subfolders(base, dir) } else { Vec::new() };
            let nested = nested.into_iter().map(|folder| format!("{folder}/Assets.xcassets"));
            catalogs.chain(nested).find_map(|catalog| xcode_icon(base, &catalog))
        })
        .or_else(|| fixed(ANDROID_CANDIDATES))
        .or_else(|| fixed(FALLBACK_CANDIDATES))
}

/// The candidate as a `data:` URL when it is a small image of the type its name says.
fn data_url(base: &Path, candidate: &str) -> Option<String> {
    let bytes = read_icon(base, candidate)?;
    if !looks_like(candidate, &bytes) {
        return None;
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{encoded}", media_type(candidate)))
}

/// The app icon in an Xcode asset catalog: an `AppIcon.appiconset` (else the first other
/// `.appiconset`) whose `Contents.json` names its PNGs and their sizes. The smallest image of
/// at least [`TARGET_EDGE`] pixels comes first, then the larger of the smaller ones.
fn xcode_icon(base: &Path, catalog: &str) -> Option<String> {
    let mut sets: Vec<String> = list_dir(base, catalog)?
        .into_iter()
        .filter(|(name, is_dir)| *is_dir && name.ends_with(".appiconset"))
        .map(|(name, _)| name)
        .collect();
    sets.sort_by_key(|name| (name != "AppIcon.appiconset", name.clone()));
    sets.iter().find_map(|set| {
        let folder = format!("{catalog}/{set}");
        let manifest = read_inside(base, &format!("{folder}/Contents.json"), MANIFEST_LIMIT)?;
        icon_files(&manifest).iter().find_map(|file| data_url(base, &format!("{folder}/{file}")))
    })
}

/// The PNG file names an `.appiconset`'s `Contents.json` lists, best size first. Names that
/// are not a plain file in the set itself are ignored.
fn icon_files(manifest: &[u8]) -> Vec<String> {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(manifest) else { return Vec::new() };
    let Some(images) = json.get("images").and_then(|images| images.as_array()) else { return Vec::new() };
    let mut files: Vec<(u32, String)> = images
        .iter()
        .filter_map(|image| {
            let file = image.get("filename")?.as_str()?;
            let plain = Path::new(file).file_name().and_then(|name| name.to_str()) == Some(file);
            if !plain || file.starts_with('.') || !file.to_ascii_lowercase().ends_with(".png") {
                return None;
            }
            Some((pixel_edge(image)?, file.to_owned()))
        })
        .collect();
    files.sort_by_key(|(edge, file)| {
        let rank = if *edge >= TARGET_EDGE { (0, *edge) } else { (1, u32::MAX - edge) };
        (rank, file.clone())
    });
    files.dedup_by(|a, b| a.1 == b.1);
    files.into_iter().map(|(_, file)| file).collect()
}

/// An asset catalog image's edge in pixels: `"size": "60x60"` times `"scale": "3x"` (1x when
/// absent). Images without a size (single-size catalogs) count as 1024 pixels.
fn pixel_edge(image: &serde_json::Value) -> Option<u32> {
    let points = match image.get("size").and_then(|size| size.as_str()) {
        Some(size) => size.split('x').next()?.trim().parse::<f32>().ok()?,
        None => 1024.0,
    };
    let scale = match image.get("scale").and_then(|scale| scale.as_str()) {
        Some(scale) => scale.trim_end_matches('x').parse::<f32>().ok()?,
        None => 1.0,
    };
    let edge = (points * scale).round();
    (edge.is_finite() && edge > 0.0 && edge <= 4096.0).then_some(edge as u32)
}

/// The folders directly inside `dir` worth searching, sorted by name and capped: no hidden
/// folders, dependency or build folders, or symlinks.
fn subfolders(base: &Path, dir: &str) -> Vec<String> {
    let Some(entries) = list_dir(base, dir) else { return Vec::new() };
    let mut folders: Vec<String> = entries
        .into_iter()
        .filter(|(name, is_dir)| *is_dir && !name.starts_with('.') && !SKIPPED_FOLDERS.contains(&name.as_str()))
        .map(|(name, _)| if dir.is_empty() { name } else { format!("{dir}/{name}") })
        .collect();
    folders.sort();
    folders.truncate(MAX_SUBFOLDERS);
    folders
}

/// The entries of the folder `dir` under the canonical `base` as (name, is a real folder),
/// sorted by name and capped, or None when it is missing or resolves outside `base`. Sorting
/// before the cap keeps the result independent of the file system's listing order. Symlinks
/// never count as folders.
fn list_dir(base: &Path, dir: &str) -> Option<Vec<(String, bool)>> {
    let resolved = base.join(dir).canonicalize().ok()?;
    if !resolved.starts_with(base) {
        return None;
    }
    let mut entries: Vec<std::fs::DirEntry> = std::fs::read_dir(&resolved).ok()?.filter_map(Result::ok).collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    Some(
        entries
            .into_iter()
            .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.file_type().ok()?.is_dir())))
            .take(MAX_ENTRIES)
            .collect(),
    )
}

/// Reads one candidate under the canonical `base`, or None. `projects.icons` serves this to
/// phones at View access, so it never leaves the project: the path must resolve inside `base`
/// (a symlinked `public/` pointing elsewhere is refused), the file itself is opened without
/// following a symlink, and the opened handle must be a small regular file with one hard link
/// that is the very file the path resolved to.
fn read_icon(base: &Path, candidate: &str) -> Option<Vec<u8>> {
    read_inside(base, candidate, LIMIT)
}

/// [`read_icon`] with its own size limit, for asset catalog manifests too.
fn read_inside(base: &Path, candidate: &str, limit: u64) -> Option<Vec<u8>> {
    let path = base.join(candidate);
    let resolved = path.canonicalize().ok()?;
    if !resolved.starts_with(base) {
        return None;
    }
    let checked = std::fs::metadata(&resolved).ok()?;
    if !checked.is_file() {
        return None;
    }
    let file = open_no_follow(&path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > limit || !single_link_same_file(&meta, &checked) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (!bytes.is_empty() && bytes.len() as u64 <= limit).then_some(bytes)
}

/// Opens `path` for reading without following a symlink at its last component (and without
/// blocking on a FIFO swapped in after the checks).
fn open_no_follow(path: &Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
    }
    #[cfg(not(unix))]
    {
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        std::fs::File::open(path)
    }
}

/// Whether the opened file has exactly one hard link and is the file `checked` describes.
#[cfg(unix)]
fn single_link_same_file(opened: &std::fs::Metadata, checked: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    opened.nlink() == 1 && opened.dev() == checked.dev() && opened.ino() == checked.ino()
}
#[cfg(not(unix))]
fn single_link_same_file(_opened: &std::fs::Metadata, _checked: &std::fs::Metadata) -> bool {
    true
}

/// A cheap check that the file is the image its name says, so a stray text file or an
/// unrelated binary named `icon.png` never reaches the sidebar.
fn looks_like(path: &str, bytes: &[u8]) -> bool {
    match media_type(path) {
        "image/svg+xml" => {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
            head.contains("<svg")
        }
        "image/x-icon" => bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(b"\x89PNG"),
        _ => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
    }
}

/// The media type of an image the user picked, by the same checks `looks_like` applies to a
/// found icon (PNG first: an ICO check also accepts PNG bytes), or None when it is none of them.
fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.is_empty() {
        return None;
    }
    ["icon.png", "icon.ico", "icon.svg"].into_iter().find(|name| looks_like(name, bytes)).map(media_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("pandacode-icon-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn finds_the_first_real_icon_in_the_usual_places() {
        let root = project();
        assert_eq!(find(&root), None);
        std::fs::create_dir_all(root.join("public")).unwrap();
        std::fs::write(root.join("public/favicon.ico"), [0u8, 0, 1, 0, 1, 0]).unwrap();
        assert!(find(&root).unwrap().starts_with("data:image/x-icon;base64,"));
        std::fs::write(root.join("public/favicon.svg"), "<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        assert!(find(&root).unwrap().starts_with("data:image/svg+xml;base64,"), "an SVG is preferred");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skips_files_that_are_not_what_they_claim_or_are_too_large() {
        let root = project();
        std::fs::write(root.join("icon.png"), "not a png").unwrap();
        std::fs::write(root.join("logo.svg"), vec![b'x'; (LIMIT + 1) as usize]).unwrap();
        assert_eq!(find(&root), None);
        std::fs::write(root.join("favicon.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert!(find(&root).unwrap().starts_with("data:image/png;base64,"));
        std::fs::remove_dir_all(root).unwrap();
    }
    /// `projects.icons` is a View method: an icon name must never read a file outside the project.
    #[cfg(unix)]
    #[test]
    fn never_reads_through_symlinks_or_hard_links() {
        let root = project();
        let outside = project();
        std::fs::write(outside.join("favicon.svg"), "<svg>outside</svg>").unwrap();
        std::fs::write(outside.join("logo.png"), b"\x89PNG\r\n\x1a\nsecret").unwrap();
        // A symlinked `public` folder pointing outside the project.
        std::os::unix::fs::symlink(&outside, root.join("public")).unwrap();
        assert_eq!(find(&root), None, "symlinked folder");
        // A symlinked icon file.
        std::os::unix::fs::symlink(outside.join("favicon.svg"), root.join("favicon.svg")).unwrap();
        assert_eq!(find(&root), None, "symlinked file");
        // A hard-linked icon (its other name may be anywhere).
        std::fs::hard_link(outside.join("logo.png"), root.join("logo.png")).unwrap();
        assert_eq!(find(&root), None, "hard-linked file");
        // A plain icon still works alongside them.
        std::fs::write(root.join("icon.png"), b"\x89PNG\r\n\x1a\nmine").unwrap();
        let url = find(&root).unwrap();
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nmine");
        assert_eq!(url, format!("data:image/png;base64,{png}"));
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }

    fn png(tag: &str) -> Vec<u8> {
        [b"\x89PNG\r\n\x1a\n".as_slice(), tag.as_bytes()].concat()
    }

    fn url_of(bytes: &[u8]) -> String {
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// An asset catalog set with Contents.json listing `(file, size, scale)` and a PNG per file.
    fn icon_set(folder: &std::path::Path, images: &[(&str, &str, &str)]) {
        std::fs::create_dir_all(folder).unwrap();
        let listed: Vec<serde_json::Value> = images
            .iter()
            .map(|(file, size, scale)| serde_json::json!({ "filename": file, "idiom": "iphone", "size": size, "scale": scale }))
            .collect();
        std::fs::write(folder.join("Contents.json"), serde_json::json!({ "images": listed }).to_string()).unwrap();
        for (file, ..) in images {
            std::fs::write(folder.join(file), png(file)).unwrap();
        }
    }

    #[test]
    fn finds_the_xcode_app_icon_nearest_above_the_target_size() {
        let root = project();
        icon_set(
            &root.join("ios/Runner/Assets.xcassets/AppIcon.appiconset"),
            &[("Icon-20.png", "20x20", "1x"), ("Icon-60@3x.png", "60x60", "3x"), ("Icon-1024.png", "1024x1024", "1x"), ("Icon-40@2x.png", "40x40", "2x")],
        );
        assert_eq!(find(&root), Some(url_of(&png("Icon-60@3x.png"))), "180 px is the smallest at least 128 px");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn falls_back_to_the_largest_smaller_xcode_icon_and_skips_unreadable_ones() {
        let root = project();
        let set = root.join("macos/Runner/Assets.xcassets/AppIcon.appiconset");
        icon_set(&set, &[("small.png", "16x16", "1x"), ("mid.png", "32x32", "2x"), ("big.png", "512x512", "2x")]);
        std::fs::write(set.join("big.png"), vec![0u8; (LIMIT + 1) as usize]).unwrap();
        assert_eq!(find(&root), Some(url_of(&png("mid.png"))), "an oversized icon is skipped for the next best");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn finds_a_plain_xcode_projects_catalog_and_android_launcher_icons() {
        let root = project();
        let android = root.join("android/app/src/main/res/mipmap-xxxhdpi");
        std::fs::create_dir_all(&android).unwrap();
        std::fs::write(android.join("ic_launcher.png"), png("android")).unwrap();
        assert_eq!(find(&root), Some(url_of(&png("android"))));
        icon_set(&root.join("MyApp/Assets.xcassets/AppIcon.appiconset"), &[("icon.png", "128x128", "1x")]);
        assert_eq!(find(&root), Some(url_of(&png("icon.png"))), "the Xcode icon ranks above Android's");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ranks_web_icons_first_and_flutters_default_favicon_last() {
        let root = project();
        std::fs::create_dir_all(root.join("web")).unwrap();
        std::fs::write(root.join("web/favicon.png"), png("flutter-web")).unwrap();
        assert_eq!(find(&root), Some(url_of(&png("flutter-web"))));
        icon_set(&root.join("ios/Runner/Assets.xcassets/AppIcon.appiconset"), &[("app.png", "1024x1024", "1x")]);
        assert_eq!(find(&root), Some(url_of(&png("app.png"))), "the app icon beats Flutter's default favicon");
        std::fs::write(root.join("favicon.png"), png("root")).unwrap();
        assert_eq!(find(&root), Some(url_of(&png("root"))), "the existing web candidates keep their priority");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn searches_subfolders_when_the_root_has_no_icon() {
        let root = project();
        for skipped in ["node_modules/pkg/public", ".hidden/public", "build/public"] {
            std::fs::create_dir_all(root.join(skipped)).unwrap();
            std::fs::write(root.join(skipped).join("favicon.png"), png(skipped)).unwrap();
        }
        assert_eq!(find(&root), None, "dependency, build and hidden folders are skipped");
        std::fs::create_dir_all(root.join("website/public")).unwrap();
        std::fs::write(root.join("website/public/favicon.png"), png("website")).unwrap();
        icon_set(&root.join("app/ios/Runner/Assets.xcassets/AppIcon.appiconset"), &[("app.png", "60x60", "3x")]);
        assert_eq!(find(&root), Some(url_of(&png("app.png"))), "subfolders are searched in name order");
        std::fs::write(root.join("logo.png"), png("root")).unwrap();
        assert_eq!(find(&root), Some(url_of(&png("root"))), "an icon at the root still wins");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn looks_for_plain_xcode_catalogs_only_one_level_below_the_root() {
        let root = project();
        icon_set(&root.join("apps/MyApp/Assets.xcassets/AppIcon.appiconset"), &[("deep.png", "128x128", "1x")]);
        assert_eq!(find(&root), None, "a catalog two levels down is not searched");
        icon_set(&root.join("apps/ios/Runner/Assets.xcassets/AppIcon.appiconset"), &[("runner.png", "128x128", "1x")]);
        assert_eq!(find(&root), Some(url_of(&png("runner.png"))), "fixed catalog paths still apply in a subfolder");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lists_folders_in_name_order_before_capping() {
        let root = project();
        for index in (0..MAX_ENTRIES + 8).rev() {
            std::fs::create_dir_all(root.join(format!("d{index:05}"))).unwrap();
        }
        let listed = list_dir(&root.canonicalize().unwrap(), "").unwrap();
        assert_eq!(listed.len(), MAX_ENTRIES);
        let names: Vec<_> = listed.iter().map(|(name, _)| name.clone()).collect();
        let expected: Vec<_> = (0..MAX_ENTRIES).map(|index| format!("d{index:05}")).collect();
        assert_eq!(names, expected, "the first names in order survive the cap, whatever the listing order");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ignores_catalog_entries_that_point_outside_their_set() {
        let root = project();
        let set = root.join("Assets.xcassets/AppIcon.appiconset");
        std::fs::create_dir_all(&set).unwrap();
        std::fs::write(root.join("Assets.xcassets/secret.png"), png("secret")).unwrap();
        let manifest = serde_json::json!({ "images": [
            { "filename": "../secret.png", "size": "128x128", "scale": "1x" },
            { "filename": "/etc/hosts.png", "size": "128x128", "scale": "1x" },
            { "filename": "notes.txt", "size": "128x128", "scale": "1x" },
        ] });
        std::fs::write(set.join("Contents.json"), manifest.to_string()).unwrap();
        assert_eq!(find(&root), None);
        std::fs::write(set.join("Contents.json"), "not json").unwrap();
        assert_eq!(find(&root), None, "a broken manifest is no icon, not an error");
        std::fs::remove_dir_all(root).unwrap();
    }
}
