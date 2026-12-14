//! `design.preview`: an artboard rendered to a PNG on the computer for the phone, with
//! Studio's offline Chrome renderer and the shared hardened sanitizer.

use super::canvas;
use crate::Result;
use std::path::Path;
use std::sync::Arc;

mod gate;

/// Whether this platform supports the renderer.
pub(super) const AVAILABLE: bool = cfg!(any(unix, windows));
/// Chrome emits one preview pixel per CSS pixel.
pub(super) const SCALE: f64 = 1.0;

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
pub(super) struct Options {
    width: Option<u32>,
    theme: Option<canvas::BoardTheme>,
}

impl Options {
    fn with_placement(self, placement: Option<canvas::BoardPlacement>) -> Self {
        let Some(placement) = placement else {
            return self;
        };
        Self {
            width: self
                .width
                .or(placement.width.map(|width| width.round() as u32)),
            theme: self.theme.or(placement.theme),
        }
    }

    fn theme(&self) -> Option<&'static str> {
        self.theme.map(|theme| match theme {
            canvas::BoardTheme::Light => "light",
            canvas::BoardTheme::Dark => "dark",
        })
    }
}

#[derive(Clone)]
pub(super) struct Image {
    /// Base64 PNG.
    pub(super) data: Arc<String>,
    /// The file version it shows, so a viewer can tell two renders apart.
    pub(super) key: String,
    pub(super) checkout_id: String,
    pub(super) modified: u64,
    pub(super) render_revision: String,
    /// The render's hit map: its named elements and their boxes in the PNG's CSS pixels
    /// (`canvas::screenshot::HitElement`), cached with the image so every page and every
    /// device served from the cache gets the same map.
    pub(super) elements: Arc<Vec<canvas::screenshot::HitElement>>,
}

mod cache;

struct RenderSnapshot {
    version: String,
    html: String,
    tokens_css: String,
    options: Options,
    checkout_id: String,
    modified: u64,
}

fn scope(checkout_id: &str, name: &str) -> String {
    format!("{checkout_id}\0{name}\0")
}

/// Captures the render inputs and derives the cache version from that snapshot.
fn render_snapshot(root: &Path, name: &str, options: Options) -> Result<RenderSnapshot> {
    let snapshot = canvas::preview_snapshot(root, name)?;
    render_snapshot_from(snapshot, options)
}

fn render_snapshot_from(
    snapshot: canvas::PreviewSnapshot,
    requested: Options,
) -> Result<RenderSnapshot> {
    let canvas::PreviewSnapshot {
        name: canonical_name,
        html,
        artboard_modified,
        tokens_css,
        system_modified,
        checkout_id,
        placement,
    } = snapshot;
    let options = requested.with_placement(placement);
    let width = canvas::screenshot::artboard_width(&html, options.width)?;
    // An automatic theme is derived from the hashed HTML and token stylesheet.
    let number = |value: Option<u32>| value.map(|value| value.to_string()).unwrap_or_default();
    let digest = sha256_hex(&[
        &html,
        &tokens_css,
        &width.to_string(),
        options.theme().unwrap_or_default(),
        &number(requested.width),
        requested.theme().unwrap_or_default(),
    ]);
    let version = format!(
        "{}{artboard_modified}\0{system_modified}\0{digest}",
        scope(&checkout_id, &canonical_name),
    );
    Ok(RenderSnapshot {
        version,
        html,
        tokens_css,
        options,
        checkout_id,
        modified: artboard_modified,
    })
}

/// A short key for `version` (no paths reach the phone).
fn key_of(version: &str) -> String {
    sha256_hex(&[version])
}

/// The first 128 bits of SHA-256 over length-prefixed `parts`, in hex, like the artboard
/// read revision (`read_revision`): stable across builds and Rust releases, unlike
/// `DefaultHasher`, and collision-resistant, so two different renders never share a key.
fn sha256_hex(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    hasher.finalize()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

type RenderMac = hmac::Hmac<sha2::Sha256>;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::Mac;

fn revision_mac(payload: &str) -> RenderMac {
    static KEY: std::sync::LazyLock<uuid::Uuid> = std::sync::LazyLock::new(uuid::Uuid::new_v4);
    let mut mac = RenderMac::new_from_slice(KEY.as_bytes()).expect("valid HMAC key");
    mac.update(payload.as_bytes());
    mac
}

// Sign the capture size and requested overrides so a pin can be verified
// after the cached PNG is evicted, without accepting caller-supplied dimensions.
fn render_revision(key: &str, requested: Options, width: u32, height: u32) -> String {
    let theme = requested.theme().unwrap_or_default();
    let requested_width = requested
        .width
        .map(|value| value.to_string())
        .unwrap_or_default();
    let payload = format!("{key}:{requested_width}:{theme}:{width}:{height}");
    let signature = URL_SAFE_NO_PAD.encode(revision_mac(&payload).finalize().into_bytes());
    format!("{payload}:{signature}")
}

pub(super) fn verify_render_revision(
    root: &Path,
    name: &str,
    expected: &str,
) -> Result<(u32, u32)> {
    const CHANGED: &str =
        "This artboard layout changed since the preview was rendered. Refresh before pinning.";
    let (payload, signature) = expected.rsplit_once(':').ok_or(CHANGED)?;
    if signature.len() != 43 {
        return Err(CHANGED.into());
    }
    let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| CHANGED)?;
    revision_mac(payload)
        .verify_slice(&signature)
        .map_err(|_| CHANGED)?;
    let mut fields = payload.splitn(5, ':');
    let key = fields.next().ok_or(CHANGED)?;
    let requested_width = fields.next().ok_or(CHANGED)?;
    let theme = fields.next().ok_or(CHANGED)?;
    let width = fields.next().ok_or(CHANGED)?.parse().map_err(|_| CHANGED)?;
    let height = fields.next().ok_or(CHANGED)?.parse().map_err(|_| CHANGED)?;
    let requested = Options {
        width: if requested_width.is_empty() {
            None
        } else {
            Some(requested_width.parse().map_err(|_| CHANGED)?)
        },
        theme: match theme {
            "" => None,
            "light" => Some(canvas::BoardTheme::Light),
            "dark" => Some(canvas::BoardTheme::Dark),
            _ => return Err(CHANGED.into()),
        },
    };
    let snapshot = canvas::preview_snapshot_unlocked(root, name).map_err(|_| CHANGED)?;
    let snapshot = render_snapshot_from(snapshot, requested).map_err(|_| CHANGED)?;
    if key_of(&snapshot.version) != key {
        return Err(CHANGED.into());
    }
    Ok((width, height))
}

#[cfg(test)]
pub(super) fn revision_for_test(root: &Path, name: &str, requested: Options) -> String {
    let snapshot = render_snapshot(root, name, requested).unwrap();
    let width = canvas::screenshot::artboard_width(&snapshot.html, snapshot.options.width).unwrap();
    render_revision(&key_of(&snapshot.version), requested, width, 120)
}

fn cached_image(version_prefix: &str, key: &str) -> Result<Option<Image>> {
    Ok(cache::RENDERS
        .lock()
        .map_err(|e| e.to_string())?
        .find(version_prefix, key))
}

fn remember_image(version: String, image: Image) -> Result<()> {
    cache::RENDERS
        .lock()
        .map_err(|e| e.to_string())?
        .remember(version, image, std::time::Instant::now());
    Ok(())
}

/// The request spelling stored in a device's pin. The resolved checkout and board are
/// checked against the cached render before serving an admitted page.
#[derive(Clone, Copy)]
pub(super) struct Page<'a> {
    pub(super) target: &'a super::Target,
    pub(super) name: &'a str,
    pub(super) offset: usize,
}

/// Pins the render between pages so another device's render cannot evict it mid-download.
pub(super) fn track_download(page: Page<'_>, device: &str, key: &str, next_offset: Option<usize>) -> Result<()> {
    cache::RENDERS
        .lock()
        .map_err(|e| e.to_string())?
        .track_download(page, device, key, next_offset, std::time::Instant::now());
    Ok(())
}

#[cfg(test)]
pub(super) fn render(
    root: &Path,
    name: &str,
    expected_key: Option<&str>,
    options: Options,
) -> Result<Image> {
    render_for_device(root, name, expected_key, options, "test-device", 0)
}

pub(super) struct ReadAdmission {
    charged: bool,
    cached: bool,
}

/// Checks only memory before the caller resolves a checkout. Only the first attempt at
/// the next page of this device's active download is free.
pub(super) fn admit_read(
    page: Page<'_>,
    expected_key: Option<&str>,
    device: &str,
) -> Result<ReadAdmission> {
    let continuation = if let Some(key) = expected_key {
        cache::RENDERS.lock().map_err(|e| e.to_string())?
            .continuation(page, key, device, std::time::Instant::now())
    } else {
        None
    };
    if continuation == Some(true) {
        return Ok(ReadAdmission { charged: false, cached: true });
    }
    super::budgets::with_read_budget(
        &super::budgets::READ_BUDGET, device, std::time::Instant::now(), |attempt| {
            attempt.charge();
            Ok(ReadAdmission { charged: true, cached: continuation.is_some() })
        },
    )
}

#[cfg(test)]
pub(super) fn render_for_device(
    root: &Path,
    name: &str,
    expected_key: Option<&str>,
    options: Options,
    device: &str,
    offset: usize,
) -> Result<Image> {
    let target = test_target(root);
    let admission = admit_read(Page { target: &target, name, offset }, expected_key, device)?;
    render_admitted(root, name, expected_key, options, device, admission)
}

#[cfg(test)]
fn test_target(root: &Path) -> super::Target {
    super::Target::Project(root.to_string_lossy().into_owned())
}

/// Renders after in-memory read admission. A free candidate that fails scope validation
/// spends a read before loading its snapshot.
pub(super) fn render_admitted(
    root: &Path,
    name: &str,
    expected_key: Option<&str>,
    options: Options,
    device: &str,
    admission: ReadAdmission,
) -> Result<Image> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    const CHANGED: &str = "Artboard changed during preview download.";
    if let Some(key) = expected_key.filter(|_| admission.cached) {
        if let Ok((checkout_id, canonical_name)) = canvas::with_checkout_read_lock(root, || {
            Ok((
                canvas::checkout_token(root)?,
                canvas::resolve_board_name_matching_in(root, name, name.trim().ends_with(".html"))?,
            ))
        }) {
            if let Some(image) = cached_image(&scope(&checkout_id, &canonical_name), key)? {
                return Ok(image);
            }
        }
    }
    let load_snapshot = || {
        canvas::with_checkout_read_lock(root, || render_snapshot(root, name, options))
            .map_err(|e| if expected_key.is_some() { CHANGED.into() } else { e })
    };
    let snapshot = if admission.charged {
        load_snapshot()
    } else {
        super::budgets::with_read_budget(
            &super::budgets::READ_BUDGET, device, std::time::Instant::now(), |attempt| {
                attempt.charge();
                load_snapshot()
            },
        )
    }?;
    let key = key_of(&snapshot.version);
    if expected_key.is_some_and(|expected| expected != key) {
        return Err(CHANGED.into());
    }
    if let Some(image) = cached_image(&snapshot.version, &key)? {
        return Ok(image);
    }
    let _admitted = gate::REMOTE_GATE.admit(device, gate::REMOTE_WAIT)?;
    let (png, width, elements) = canvas::screenshot::render_artboard_preview(
        &snapshot.html,
        &snapshot.tokens_css,
        snapshot.options.theme(),
        snapshot.options.width,
    )?;
    // CDP captures at deviceScaleFactor=1 and clip scale=1, so the
    // PNG's IHDR dimensions are the logical CSS dimensions of the preview.
    let size = png
        .get(12..24)
        .filter(|header| header.starts_with(b"IHDR"))
        .ok_or("Chrome returned invalid preview dimensions.")?;
    let png_width = u32::from_be_bytes(size[4..8].try_into().unwrap());
    let height = u32::from_be_bytes(size[8..12].try_into().unwrap());
    if png_width != width || height == 0 {
        return Err("Chrome returned invalid preview dimensions.".into());
    }
    let render_revision = render_revision(&key, options, width, height);
    let image = Image {
        data: Arc::new(STANDARD.encode(png)),
        key,
        checkout_id: snapshot.checkout_id,
        modified: snapshot.modified,
        render_revision,
        elements: Arc::new(elements),
    };
    remember_image(snapshot.version, image.clone())?;
    Ok(image)
}

#[cfg(test)]
pub(super) fn key(version: &str) -> String {
    key_of(version)
}

#[cfg(test)]
mod round2_tests {
    use super::*;

    fn snapshot(
        root: &Path,
        name: &str,
        options: Options,
    ) -> Result<(String, String, String, Options)> {
        let snapshot = render_snapshot(root, name, options)?;
        Ok((
            snapshot.version,
            snapshot.html,
            snapshot.tokens_css,
            snapshot.options,
        ))
    }

    fn seed_cache(root: &Path, version: String, key: String, data: Arc<String>) {
        let snapshot = canvas::preview_snapshot(root, "home.html").unwrap();
        remember_image(
            version,
            Image {
                data,
                render_revision: render_revision(&key, Options::default(), 1280, 120),
                key,
                checkout_id: snapshot.checkout_id,
                modified: snapshot.artboard_modified,
                elements: Default::default(),
            },
        )
        .unwrap();
    }

    #[test]
    fn exhausted_preview_cache_misses_do_not_touch_the_checkout() {
        use super::super::budgets::{with_read_budget, READ_BUDGET};
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(&root, "home", "<h1>Preview</h1>").unwrap();
        let (version, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        let expired_key = key_of(&version);
        seed_cache(&root, version.clone(), expired_key.clone(), Arc::new("PNGDATA".into()));
        cache::RENDERS.lock().unwrap().entries.retain(|(v, _)| v != &version);
        let device = uuid::Uuid::new_v4().to_string();
        let now = Instant::now() + Duration::from_secs(600);
        for _ in 0..60 {
            with_read_budget(&READ_BUDGET, &device, now, |_| Ok(())).unwrap();
        }
        let refused = std::thread::scope(|threads| {
            let (done, finished) = mpsc::channel();
            canvas::with_checkout_lock(&root, || {
                let root = &root;
                let device = &device;
                threads.spawn(move || {
                    let errors: Vec<_> = [Some("unknown-key"), Some(expired_key.as_str()), None]
                        .into_iter()
                        .map(|key| {
                            render_for_device(root, "home.html", key, Options::default(), device, 4)
                                .err().unwrap()
                        })
                        .collect();
                    let _ = done.send(errors);
                });
                // A checkout read would wait for this exclusive hold to end.
                Ok(finished.recv_timeout(Duration::from_secs(2)))
            }).unwrap()
        });
        std::fs::remove_dir_all(root).unwrap();
        let errors = refused.expect("cache misses tried to lock the checkout before refusing");
        assert_eq!(errors.len(), 3);
        for error in errors {
            assert_eq!(error, "Reading designs too quickly from this device. Try again in 1 s.");
        }
    }

    #[test]
    fn exhausted_preview_continuations_are_bound_to_device_board_and_checkout() {
        use super::super::budgets::{with_read_budget, READ_BUDGET};
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        let other_root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&other_root).unwrap();
        canvas::write(&root, "home", "<h1>Cached</h1>").unwrap();
        canvas::write(&root, "other", "<h1>Other board</h1>").unwrap();
        canvas::write(&other_root, "home", "<h1>Other checkout</h1>").unwrap();
        let (version, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        let key = key_of(&version);
        seed_cache(&root, version.clone(), key.clone(), Arc::new("PNGDATA".into()));
        let device = uuid::Uuid::new_v4().to_string();
        let other_device = uuid::Uuid::new_v4().to_string();
        let target = test_target(&root);
        let first = Page { target: &target, name: "home.html", offset: 0 };
        track_download(first, &device, &key, Some(4)).unwrap();
        let now = Instant::now() + Duration::from_secs(600);
        for device in [&device, &other_device] {
            for _ in 0..60 {
                with_read_budget(&READ_BUDGET, device, now, |_| Ok(())).unwrap();
            }
        }
        let refused = std::thread::scope(|threads| {
            let (done, finished) = mpsc::channel();
            canvas::with_checkout_lock(&root, || {
                canvas::with_checkout_lock(&other_root, || {
                    let (root, other_root, device, other_device, key) =
                        (&root, &other_root, &device, &other_device, &key);
                    threads.spawn(move || {
                        let errors: Vec<_> = [
                            (root, "other.html", device),
                            (root, "home.html", other_device),
                            (other_root, "home.html", device),
                        ]
                        .into_iter()
                        .map(|(root, name, device)| {
                            render_for_device(root, name, Some(key), Options::default(), device, 4)
                                .err()
                        })
                        .collect();
                        let _ = done.send(errors);
                    });
                    Ok(finished.recv_timeout(Duration::from_secs(2)))
                })
            }).unwrap()
        });
        track_download(Page { offset: 4, ..first }, &device, &key, None).unwrap();
        cache::RENDERS.lock().unwrap().entries.retain(|(v, _)| v != &version);
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other_root).unwrap();
        let errors = refused.expect("mismatched preview continuation tried to lock a checkout");
        assert_eq!(errors.len(), 3);
        for error in errors {
            assert_eq!(error.as_deref(), Some("Reading designs too quickly from this device. Try again in 1 s."));
        }
    }

    #[test]
    fn phone_preview_cache_misses_spend_shared_reads_before_loading_snapshots() {
        use super::super::budgets::{with_read_budget, READ_BUDGET};
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(&root, "home", "before").unwrap();
        let (version, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        let expired_key = key_of(&version);
        seed_cache(&root, version.clone(), expired_key.clone(), Arc::new("PNGDATA".into()));
        cache::RENDERS.lock().unwrap().entries.retain(|(v, _)| v != &version);
        canvas::write(&root, "home", "after").unwrap();
        let device = uuid::Uuid::new_v4().to_string();
        // Freeze this device's refill clock so slow CI cannot replenish its burst.
        let now = Instant::now() + Duration::from_secs(600);
        with_read_budget(&READ_BUDGET, &device, now, |_| Ok(())).unwrap();
        READ_BUDGET.lock().unwrap().refund(&device);
        for index in 0..60 {
            let (name, key) = match index % 3 {
                0 => ("home.html", "unknown-key"),
                1 => ("home.html", expired_key.as_str()),
                _ => ("missing.html", "unknown-key"),
            };
            let error = render_for_device(&root, name, Some(key), Options::default(), &device, 0)
                .err().unwrap();
            assert_eq!(error, "Artboard changed during preview download.");
        }
        let limited = "Reading designs too quickly from this device. Try again in 1 s.";
        assert_eq!(
            with_read_budget(&READ_BUDGET, &device, now, |_| Ok(())).unwrap_err(),
            limited
        );
        // Admission wins over both stale-key conflicts and missing-snapshot errors.
        for key in [None, Some("unknown-key")] {
            assert_eq!(
                render_for_device(&root, "missing.html", key, Options::default(), &device, 0)
                    .err().unwrap(),
                limited
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn phone_preview_first_page_setup_spends_reads_but_cached_key_pages_stay_free() {
        use super::super::budgets::{with_read_budget, READ_BUDGET};
        use std::time::{Duration, Instant};
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(&root, "home", "<h1>Cached</h1>").unwrap();
        let (version, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        let key = key_of(&version);
        let data = Arc::new("PNGDATA".to_owned());
        seed_cache(&root, version.clone(), key.clone(), Arc::clone(&data));
        let device = uuid::Uuid::new_v4().to_string();
        let target = test_target(&root);
        let first = Page { target: &target, name: "home.html", offset: 0 };
        track_download(first, &device, &key, Some(4)).unwrap();
        let now = Instant::now() + Duration::from_secs(600);
        with_read_budget(&READ_BUDGET, &device, now, |_| Ok(())).unwrap();
        READ_BUDGET.lock().unwrap().refund(&device);
        for _ in 0..60 {
            let image = render_for_device(&root, "home.html", None, Options::default(), &device, 0)
                .unwrap();
            assert!(Arc::ptr_eq(&image.data, &data));
        }
        let limited = "Reading designs too quickly from this device. Try again in 1 s.";
        assert_eq!(
            render_for_device(&root, "home.html", None, Options::default(), &device, 0)
                .err().unwrap(),
            limited
        );
        assert_eq!(
            render_for_device(&root, "home.html", Some(&key), Options::default(), &device, 0)
                .err().unwrap(),
            limited,
        );
        let image = render_for_device(&root, "home.html", Some(&key), Options::default(), &device, 4)
            .unwrap();
        assert!(Arc::ptr_eq(&image.data, &data));
        assert_eq!(
            render_for_device(&root, "home.html", Some(&key), Options::default(), &device, 4)
                .err().unwrap(),
            limited,
        );
        assert_eq!(
            with_read_budget(&READ_BUDGET, &device, now, |_| Ok(())).unwrap_err(),
            limited
        );
        let other = uuid::Uuid::new_v4().to_string();
        assert!(render_for_device(&root, "home.html", None, Options::default(), &other, 0).is_ok());
        track_download(Page { offset: 4, ..first }, &device, &key, None).unwrap();
        cache::RENDERS.lock().unwrap().entries.retain(|(v, _)| v != &version);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn phone_preview_defaults_to_saved_placement_and_accepts_overrides() {
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(
            &root,
            "Home",
            "<meta name='artboard-width' content='1280'><h1>Preview</h1>",
        )
        .unwrap();
        let placement_file = root.join(canvas::DIR).join("canvas.json");
        std::fs::write(
            &placement_file,
            r#"{"boards":{"home.html":{"x":0,"y":0,"width":390,"theme":"dark"}}}"#,
        )
        .unwrap();
        let (saved_version, html, css, saved) =
            snapshot(&root, "HOME", Options::default()).unwrap();
        assert_eq!(
            canvas::screenshot::artboard_width(&html, saved.width).unwrap(),
            390
        );
        assert!(canvas::screenshot::prepare_html(&html, &css, saved.theme())
            .unwrap()
            .contains("data-theme=\"dark\""));

        let explicit: Options =
            serde_json::from_value(serde_json::json!({"width": 760, "theme": "light"})).unwrap();
        let (explicit_version, _, _, overridden) = snapshot(&root, "HOME", explicit).unwrap();
        assert_eq!(overridden.width, Some(760));
        assert_eq!(overridden.theme(), Some("light"));
        assert_ne!(saved_version, explicit_version);

        std::fs::write(&placement_file, "{corrupt").unwrap();
        let (fallback_version, _, _, fallback) =
            snapshot(&root, "HOME", Options::default()).unwrap();
        assert_eq!(fallback.width, None);
        assert_eq!(fallback.theme(), None);
        assert_ne!(saved_version, fallback_version);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_pages_use_the_pinned_revision_or_report_a_conflict() {
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(&root, "home", "before").unwrap();
        let (before, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        let key = key_of(&before);
        let data = Arc::new("A".repeat(200 * 1024));
        seed_cache(&root, before.clone(), key.clone(), Arc::clone(&data));
        let first = render(&root, "home.html", Some(&key), Options::default()).unwrap();
        assert!(Arc::ptr_eq(&first.data, &data));
        let first_page = super::super::preview_page(&first, 0).unwrap();
        let pinned = canvas::preview_snapshot(&root, "home.html").unwrap();
        assert_eq!(first_page["checkoutId"], pinned.checkout_id);
        assert_eq!(first_page["modified"], pinned.artboard_modified);
        assert_eq!(
            first_page["renderRevision"],
            render_revision(&key, Options::default(), 1280, 120)
        );
        let offset = first_page["data"].as_str().unwrap().len();
        assert_eq!(first_page["done"], false);
        let target = test_target(&root);
        let request = Page { target: &target, name: "home.html", offset: 0 };
        track_download(request, "test-device", &key, Some(offset)).unwrap();

        canvas::write(&root, "home", "after").unwrap();
        let (after, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        assert_ne!(before, after);
        let next = render_for_device(&root, "home.html", Some(&key), Options::default(), "test-device", offset)
            .unwrap();
        assert!(Arc::ptr_eq(&next.data, &data));
        let last_page = super::super::preview_page(&next, offset).unwrap();
        assert!(last_page.get("checkoutId").is_none() && last_page.get("modified").is_none());
        assert!(last_page.get("renderRevision").is_none());
        assert_eq!(last_page["done"], true);
        track_download(Page { offset, ..request }, "test-device", &key, None).unwrap();

        cache::RENDERS
            .lock()
            .unwrap()
            .entries
            .retain(|(v, _)| v != &before);
        assert_eq!(
            render(&root, "home.html", Some(&key), Options::default())
                .err()
                .unwrap(),
            "Artboard changed during preview download."
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_cache_keys_aliases_to_canonical_stored_name() {
        let root = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        canvas::write(&root, "home", "<h1>Canonical</h1>").unwrap();
        let (alias_version, _, _, _) = snapshot(&root, "Home", Options::default()).unwrap();
        let (exact_version, _, _, _) = snapshot(&root, "home.html", Options::default()).unwrap();
        assert_eq!(alias_version, exact_version);

        let key = key_of(&exact_version);
        let data = Arc::new("PNGDATA".to_owned());
        seed_cache(&root, exact_version.clone(), key.clone(), Arc::clone(&data));
        let via_alias = render(&root, "Home", Some(&key), Options::default()).unwrap();
        let via_exact = render(&root, "home.html", Some(&key), Options::default()).unwrap();
        assert!(Arc::ptr_eq(&via_alias.data, &data));
        assert!(Arc::ptr_eq(&via_exact.data, &data));
        assert_eq!(via_alias.key, key);
        assert_eq!(via_exact.key, key);
        let matching = cache::RENDERS
            .lock()
            .unwrap()
            .entries
            .iter()
            .filter(|(v, _)| v == &exact_version)
            .count();
        assert_eq!(matching, 1);

        cache::RENDERS
            .lock()
            .unwrap()
            .entries
            .retain(|(v, _)| v != &exact_version);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn round2_phone_preview_tokens_injection_and_cache_invalidation() {
        let dir = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        crate::design::write(&dir, "home", "<p>Tokens</p>").unwrap();
        let (initial, _, _, _) = snapshot(&dir, "home.html", Options::default()).unwrap();
        let mut tokens = canvas::DesignTokens::default();
        tokens
            .colors
            .light
            .insert("preview".into(), "#123456".into());
        canvas::system_save(&dir, tokens, "Rules").unwrap();
        let (saved, html, css, _) = snapshot(&dir, "home.html", Options::default()).unwrap();
        assert_ne!(initial, saved);
        let html = canvas::screenshot::prepare_html(&html, &css, None).unwrap();
        assert!(html.contains("--color-preview: #123456;"));
        assert!(html.contains("data-pandacode-tokens") && html.contains("--color-bg:"));
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn round2_phone_tokens_are_injected_before_author_css() {
        let dir = std::env::temp_dir().join(format!("pandacode-phone-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        crate::design::write(
            &dir,
            "home",
            "<style>p{color:var(--color-text)}</style><p>Tokens</p>",
        )
        .unwrap();
        let (_, html, css, _) = snapshot(&dir, "home.html", Options::default()).unwrap();
        let html = canvas::screenshot::prepare_html(&html, &css, None).unwrap();
        assert!(html.contains("--color-text:"));
        assert!(html.find("data-pandacode-tokens").unwrap() < html.find("<style>p").unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

// Desktop captures and phone previews share one hardened sanitizer.
#[cfg(test)]
mod sanitizer_tests {
    use crate::design::screenshot::{
        neutralise_urls, safe_preview_url, sanitize_artboard, PREVIEW_CSP,
    };

    #[test]
    fn smil_animation_tags_are_removed() {
        let html = r##"<svg><a><set attributeName="href" to="https://x.test/"/><animate attributeName="href" values="javascript:alert(1)"/><animateMotion dur="1s"></animateMotion><ANIMATETRANSFORM attributeName="transform"/><text>keep</text><settings>kept</settings></a></svg>"##;
        let out = sanitize_artboard(html).unwrap();
        for tag in ["<set ", "<animate", "<ANIMATE", "</animateMotion"] {
            assert!(!out.contains(tag), "{tag} in {out}");
        }
        assert!(
            out.contains("<text>keep</text>") && out.contains("<settings>"),
            "{out}"
        );
    }

    #[test]
    fn artboard_previews_load_nothing_from_outside() {
        let html = r##"<!doctype html><html><head><title>A</title><style>@import url("https://x.test/a.css"); @import 'file:///etc/x.css'; body{background:url(https://x.test/bg.png)} .a{background:url( '/Users/me/secret.png' )} .b{background:url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC)}</style><meta http-equiv="refresh" content="0;url=https://x.test/"><base href="//x.test/"></head>
<body><img src="https://x.test/p.png"><img/src='file:///etc/passwd'><img src=/abs/path.png><img src="../../../Users/me/a.png"><img srcset="https://x.test/1.png 1x, data:image/png;base64,AA 2x"><a href="#top">top</a><img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC" data-src="https://x.test/keep-attr-name">
<svg><image xlink:href="http://x.test/s.svg"/></svg><div style="background-image:url(&quot;http://x.test/q&quot;)"></div><img SRC = " &#104;ttp://x.test/e.png"></body></html>"##;
        let out = sanitize_artboard(html).unwrap();
        for leaked in [
            "https://x.test/a.css",
            "file:///etc",
            "https://x.test/bg.png",
            "/Users/me/secret.png",
            "x.test/p.png",
            "/abs/path.png",
            "../../../Users",
            "x.test/1.png",
            "http-equiv=\"refresh",
            "//x.test/\"",
            "x.test/s.svg",
            "x.test/q",
            "&#104;ttp",
            "@import",
            "<base",
        ] {
            assert!(!out.contains(leaked), "{leaked} survived: {out}");
        }
        assert!(out.contains("url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC)"));
        assert!(out.contains(r##"href="#top""##));
        assert!(out.contains(r#"src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC""#));
        assert!(
            out.contains("data-src="),
            "data-* attributes are not URL attributes"
        );
        assert!(out.contains("<title>A</title>"));
        assert_eq!(
            PREVIEW_CSP,
            "default-src 'none'; img-src data:; font-src data:; style-src 'unsafe-inline'; \
             base-uri 'none'; form-action 'none'; frame-src 'none'"
        );
    }

    /// The CSP is the document's first element, ahead of anything the artboard wrote.
    fn csp_first(out: &str) -> bool {
        out.starts_with(&format!("<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{PREVIEW_CSP}\">")) && out.matches("<meta").count() == 1 && out.matches("<!doctype").count() == 1
    }

    #[test]
    fn every_artboard_gets_the_csp_first() {
        for html in [
            "<div>hi</div>",
            "<html lang=en><p>x</p>",
            "<!DOCTYPE html><html><head></head><body></body></html>",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src *\"><p>x",
        ] {
            let out = sanitize_artboard(html).unwrap();
            assert!(csp_first(&out), "{out}");
        }
        assert!(
            safe_preview_url(" DATA:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC", false)
                && safe_preview_url("'#a'", true)
                && !safe_preview_url("'#a'", false)
                && !safe_preview_url("//x", true)
                && !safe_preview_url("C:\\x", true)
        );
    }

    #[test]
    fn a_head_inside_a_comment_cannot_hide_the_csp() {
        // The confirmed bypass: the old sanitizer put the CSP after the first `<head` match,
        // which here sat inside a comment.
        let out = sanitize_artboard("<!--<head>--><html><head></head><body><div style=\"background:url(file:///Users/me/secret.png)\"></div><img src=\"http://x.test/a\"></body></html>").unwrap();
        assert!(csp_first(&out), "{out}");
        assert!(
            !out.contains("<!--") && !out.contains("file:") && !out.contains("x.test"),
            "{out}"
        );
        // An unterminated comment swallows the rest rather than hiding anything.
        assert!(csp_first(
            &sanitize_artboard("<p>a</p><!-- <img src=http://x.test/>").unwrap()
        ));
    }

    #[test]
    fn css_escapes_and_encodings_cannot_spell_a_url() {
        let attacks = [
            // The confirmed bypass: a CSS escape for `u`.
            r#"<div style="background:\75rl(file:///Users/me/secret.png)"></div>"#,
            r#"<style>.a{background:\75 rl('file:///Users/me/secret.png')}</style>"#,
            r#"<style>.a{background:u\rl(file:///Users/me/secret.png)}</style>"#,
            r#"<style>@\69mport 'http://x.test/a.css';</style>"#,
            // An entity decoding to `\` or `u` in an attribute, or in SVG's decoded <style>.
            r#"<div style="background:&#92;75rl(file:///Users/me/secret.png)"></div>"#,
            r#"<div style="background:&#117;rl(file:///Users/me/secret.png)"></div>"#,
            r#"<svg><rect fill="&#x75;rl(file:///Users/me/secret.png)"/></svg>"#,
            r#"<svg><style>rect{fill:&#117;rl(file:///Users/me/secret.png)}</style></svg>"#,
            // Removed markup joining the pieces back together.
            r#"<div style="background:u<!---->rl(file:///Users/me/secret.png)"></div>"#,
            r#"<style>.a{background:u<link>rl(file:///Users/me/secret.png)}</style>"#,
            // URL-taking functions without `url(`.
            r#"<div style="background:image-set('file:///Users/me/secret.png' 1x)"></div>"#,
            r#"<div style="background:-webkit-image-set('file:///Users/me/secret.png' 1x)"></div>"#,
        ];
        for attack in attacks {
            let out = sanitize_artboard(attack).unwrap();
            assert!(csp_first(&out), "{out}");
            // What is left of a URL is inert text: nothing can load it.
            let lower = out.to_ascii_lowercase();
            for loader in ["\\", "&#", "url(", "image-set(", "@import"] {
                assert!(!lower.contains(loader), "{loader} survived {attack}: {out}");
            }
        }
        // A URL attribute hidden in another attribute's quotes, where `ATTR` cannot see it.
        for attack in [
            r#"<p>x="<img src=http://x.test/a>"</p>"#,
            r#"<p>x='<img src="http://x.test/a">'</p>"#,
            r#"<p title="<img SRC = //x.test/a>">t</p>"#,
            r#"<p>x="<svg><image xlink:href=http://x.test/a /></svg>"</p>"#,
            r#"<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"src=http://x.test/a>"#,
            r#"<a href="data:text/html,<img src=http://x.test/a>">a</a>"#,
            "<p>a=\"<video poster=file:///etc/x srcset=a.png background=b.png formaction=c action=d data=e>\"</p>",
        ] {
            let out = sanitize_artboard(attack).unwrap();
            for url in ["x.test", "file:", "a.png", "b.png", "=c", "=d", "=e"] {
                assert!(!out.contains(url), "{url} survived {attack}: {out}");
            }
        }
        assert_eq!(
            neutralise_urls(
                r##"<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"><a href="#top" data-src=x.png>"##
            ),
            r##"<img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC"><a href="#top" data-src=x.png>"##
        );
        assert_eq!(
            neutralise_urls("<p>x=\"<img src=http://x.test/a>\"</p>"),
            "<p>x=\"<img src=\"\">\"</p>"
        );
        // Text attributes may keep their entities.
        assert!(
            sanitize_artboard(r#"<img alt="Tom &amp; Jerry" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC">"#)
                .unwrap()
                .contains("Tom &amp; Jerry")
        );
    }

    #[test]
    fn script_spellings_inside_quoted_attributes_preserve_the_artboard() {
        let out = sanitize_artboard(
            r#"<h1 title="<script>">Hello</h1><p title='</iframe><script>bob'>World</p><script data-note=">">drop()</script><iframe><p>also drop</p></iframe><p>Kept</p>"#,
        )
        .unwrap();
        for text in ["Hello", "World", "Kept"] {
            assert!(out.contains(text), "{out}");
        }
        assert!(!out.contains("drop"), "{out}");
    }

    #[test]
    fn embeds_scripts_and_base_are_stripped() {
        let out = sanitize_artboard(r#"<head><base href="http://x.test/"><link rel=stylesheet href=a.css><script>fetch('http://x.test')</script></head><body><iframe src="data:text/html,x"></iframe><object data="data:text/html,x"></object><embed src="data:,x"><SCRIPT src=data:,x></SCRIPT><p>kept</p></body>"#).unwrap();
        for tag in [
            "<base", "<link", "<script", "<SCRIPT", "<iframe", "<object", "<embed", "fetch(",
        ] {
            assert!(!out.contains(tag), "{tag} survived: {out}");
        }
        assert!(out.contains("<p>kept</p>"));
    }
}
