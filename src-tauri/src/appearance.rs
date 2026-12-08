use serde::Serialize;
use std::{
    collections::HashMap,
    hash::Hash,
    sync::{Mutex, OnceLock},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Material {
    #[cfg(any(target_os = "macos", test))]
    LiquidGlass,
    #[cfg(any(target_os = "macos", test))]
    Vibrancy,
    Solid,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Appearance {
    pub platform: &'static str,
    pub material: Material,
}

/// The window's native backing. Solid unless the user opted into a translucent window:
/// a full-window glass (or behind-window vibrancy) makes WindowServer blur the desktop and run
/// the glass filter on every composite of the whole window, and AppKit's synchronous
/// WindowServer calls on the main thread wait for it (a new thread drew about 24 ms later with
/// glass, with more variance, than with a solid window).
#[cfg(any(target_os = "macos", test))]
fn select_material(
    translucent: bool,
    glass_available: bool,
    reduced_transparency: bool,
    increased_contrast: bool,
) -> Material {
    if !translucent || reduced_transparency || increased_contrast {
        Material::Solid
    } else if glass_available {
        Material::LiquidGlass
    } else {
        Material::Vibrancy
    }
}

/// The native state a configure call settles on. The window `focus` listener
/// re-asks for the same state constantly; matching it means nothing to redraw.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AppliedAppearance {
    material: Material,
    dark_mode: bool,
}

/// Where a window's web view sits. It moves at most once, when `setup` builds the material
/// before the page draws; a web view taken back out of `NSGlassEffectView` stops drawing (#556).
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Placement {
    /// Directly in Wry's content view, with no material behind it: the solid window.
    Root,
    Glass,
    Vibrancy,
}

/// What one appearance update does to the view hierarchy.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Swap {
    /// The translucent material to build around the web view (only from `Root`, only at setup).
    build: Option<Material>,
    /// What the window shows afterwards, which the page styles itself for.
    shown: Material,
}

/// The one place that decides whether the web view moves. Once a material is built it stays,
/// and solid only quiets it (the page then paints opaque); a window that launched solid stays
/// solid until the next launch, since building glass would move the live web view.
#[cfg(any(target_os = "macos", test))]
fn plan_swap(placement: Placement, requested: Material, initial: bool) -> Swap {
    let translucent = requested != Material::Solid;
    match placement {
        Placement::Root if initial && translucent => Swap { build: Some(requested), shown: requested },
        Placement::Root => Swap { build: None, shown: Material::Solid },
        Placement::Glass => Swap {
            build: None,
            shown: if translucent { Material::LiquidGlass } else { Material::Solid },
        },
        Placement::Vibrancy => Swap {
            build: None,
            shown: if translucent { Material::Vibrancy } else { Material::Solid },
        },
    }
}

/// The marker that keeps Settings → Solid surfaces for the next launch, read before the page
/// exists so `setup` never builds glass for a window that should be solid.
const SOLID_MARKER: &str = "solid-surfaces";

/// The marker that keeps Settings → Appearance → Window glass for the next launch, read before
/// the page exists so `setup` builds glass on launch when opted in.
const WINDOW_GLASS_MARKER: &str = "window-glass";

fn marker_path(name: &str) -> Option<std::path::PathBuf> {
    crate::crash_guard::app_data_dir().map(|dir| dir.join(name))
}

fn marker_present(path: &std::path::Path) -> bool {
    path.is_file()
}

fn store_marker_at(path: &std::path::Path, enabled: bool) -> Result<(), String> {
    if path.is_file() == enabled {
        return Ok(());
    }
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        std::fs::write(path, b"1").map_err(|error| error.to_string())
    } else {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    }
}

/// Whether the user chose solid surfaces (Settings or the app menu).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn solid_stored() -> bool {
    marker_path(SOLID_MARKER).is_some_and(|path| marker_present(&path))
}

/// Records the solid choice for the next launch; a no-op when it already matches.
pub fn store_solid(enabled: bool) -> Result<(), String> {
    let path = marker_path(SOLID_MARKER).ok_or("Could not find the app data directory.")?;
    store_marker_at(&path, enabled)
}

/// Whether the user opted into translucent window glass (Settings → Appearance → Window glass).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn window_glass_stored() -> bool {
    marker_path(WINDOW_GLASS_MARKER).is_some_and(|path| marker_present(&path))
}

/// Records the window glass opt-in for the next launch; a no-op when it already matches.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn store_window_glass(enabled: bool) -> Result<(), String> {
    let path = marker_path(WINDOW_GLASS_MARKER).ok_or("Could not find the app data directory.")?;
    store_marker_at(&path, enabled)
}

/// Persists the requested `Window glass` option (`None` and `Some(false)` both clear the marker).
#[cfg(test)]
fn store_window_glass_option_at(path: &std::path::Path, translucent: Option<bool>) -> Result<(), String> {
    store_marker_at(path, translucent.unwrap_or(false))
}

/// Records the `Window glass` option from `configure_window_appearance`; `None` and `Some(false)`
/// both clear an existing marker so turning Window glass OFF persists across launches.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn sync_window_glass(translucent: Option<bool>) -> Result<(), String> {
    store_window_glass(translucent.unwrap_or(false))
}

/// Resolves whether a fresh window launches translucent: `Solid surfaces` always wins over
/// `Window glass`.
#[cfg(any(target_os = "macos", test))]
fn launch_translucent(window_glass: bool, solid: bool) -> bool {
    window_glass && !solid
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn needs_apply(previous: Option<AppliedAppearance>, next: AppliedAppearance) -> bool {
    previous != Some(next)
}

/// Last value applied per window, so unchanged requests skip native calls.
struct AppliedCache<K, V> {
    entries: HashMap<K, V>,
}

impl<K: Eq + Hash, V: PartialEq + Copy> AppliedCache<K, V> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
    fn is_current(&self, key: &K, value: V) -> bool {
        self.entries.get(key) == Some(&value)
    }
    fn record(&mut self, key: K, value: V) {
        self.entries.insert(key, value);
    }
    fn forget(&mut self, key: &K) {
        self.entries.remove(key);
    }
}

/// Theme last passed to `set_theme`, keyed by window label; cleared when the
/// window is destroyed so a recreated window with the same label applies again.
fn themes() -> &'static Mutex<AppliedCache<String, bool>> {
    static THEMES: OnceLock<Mutex<AppliedCache<String, bool>>> = OnceLock::new();
    THEMES.get_or_init(|| Mutex::new(AppliedCache::new()))
}

fn forget_theme(label: &str) {
    if let Ok(mut cache) = themes().lock() {
        cache.forget(&label.to_string());
    }
}

fn apply_theme(window: &tauri::Window, dark_mode: bool) -> Result<(), String> {
    let label = window.label().to_string();
    let mut cache = themes()
        .lock()
        .map_err(|_| "Window theme state is unavailable.".to_string())?;
    if cache.is_current(&label, dark_mode) {
        return Ok(());
    }
    window
        .set_theme(Some(if dark_mode {
            tauri::Theme::Dark
        } else {
            tauri::Theme::Light
        }))
        .map_err(|error| error.to_string())?;
    cache.record(label, dark_mode);
    Ok(())
}

pub fn setup(window: &tauri::WebviewWindow) -> Result<(), String> {
    let label = window.label().to_string();
    // A fresh window starts from the system theme; never trust a cached value
    // left by an earlier window that shared this label.
    forget_theme(&label);
    #[cfg(target_os = "macos")]
    {
        let key = window.ns_window().map_err(|error| error.to_string())? as usize;
        window.on_window_event(move |event| match event {
            tauri::WindowEvent::Destroyed => {
                crate::native_composer::destroy(key);
                crate::boot_composer::destroy(key);
                macos::release(key);
                forget_theme(&label);
            }
            tauri::WindowEvent::Focused(false) => crate::native_composer::window_blurred(key),
            _ => {}
        });
        let solid = solid_stored();
        let translucent = launch_translucent(window_glass_stored(), solid);
        window
            .with_webview(move |platform| {
                if let Err(error) = macos::apply(platform, translucent, solid, false, true, true) {
                    eprintln!("Native appearance initialization failed: {error}");
                }
            })
            .map_err(|error| error.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    window.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            forget_theme(&label);
        }
    });
    Ok(())
}

pub async fn configure(
    window: tauri::Webview,
    translucent: bool,
    reduced: bool,
    contrast: bool,
    dark_mode: bool,
) -> Result<Appearance, String> {
    apply_theme(&window.window(), dark_mode)?;
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |platform| {
                let _ = sender.send(macos::apply(
                    platform,
                    translucent,
                    reduced,
                    contrast,
                    dark_mode,
                    false,
                ));
            })
            .map_err(|error| error.to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
            .await
            .map_err(|_| "Native appearance update timed out.".to_string())?
            .map_err(|_| "Window closed before updating its appearance.".to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, translucent, reduced, contrast);
        Ok(Appearance {
            platform: "other",
            material: Material::Solid,
        })
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use objc2::{rc::Retained, runtime::AnyClass, MainThreadOnly};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSAutoresizingMaskOptions, NSColor, NSGlassEffectView, NSGlassEffectViewStyle, NSView,
        NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
        NSWindow, NSWorkspace,
    };
    use objc2_foundation::MainThreadMarker;
    use std::cell::RefCell;

    enum Backing {
        Glass {
            // Retained so the glass stays alive as the web view's parent.
            _glass: Retained<NSGlassEffectView>,
            background: Retained<NSVisualEffectView>,
        },
        Vibrancy(Retained<NSVisualEffectView>),
    }
    impl Backing {
        fn effect(&self) -> &NSVisualEffectView {
            match self {
                Self::Glass { background, .. } => background,
                Self::Vibrancy(view) => view,
            }
        }
    }
    struct WindowMaterial {
        root: Retained<NSView>,
        backing: Option<Backing>,
        applied: Option<AppliedAppearance>,
    }
    impl WindowMaterial {
        fn placement(&self) -> Placement {
            match self.backing {
                None => Placement::Root,
                Some(Backing::Glass { .. }) => Placement::Glass,
                Some(Backing::Vibrancy(_)) => Placement::Vibrancy,
            }
        }
    }
    thread_local! {
        // AppKit values never leave the main thread. One retained material
        // hierarchy per live window, built once and never torn down while it lives.
        static WINDOWS: RefCell<HashMap<usize, WindowMaterial>> = RefCell::new(HashMap::new());
    }

    pub fn release(key: usize) {
        if MainThreadMarker::new().is_some() {
            WINDOWS.with(|windows| {
                windows.borrow_mut().remove(&key);
            });
        }
    }

    pub fn apply(
        platform: tauri::webview::PlatformWebview,
        translucent: bool,
        reduced: bool,
        contrast: bool,
        dark_mode: bool,
        initial: bool,
    ) -> Result<Appearance, String> {
        let mtm =
            MainThreadMarker::new().ok_or("AppKit appearance must update on the main thread.")?;
        // Tauri documents inner() as WKWebView and ns_window() as NSWindow.
        // Retain these borrowed handles only while placing the existing view;
        // no webview, browser process, or rendering loop is created here.
        let webview = unsafe { Retained::retain(platform.inner().cast::<NSView>()) }
            .ok_or("Webview is unavailable.")?;
        let window = unsafe { Retained::retain(platform.ns_window().cast::<NSWindow>()) }
            .ok_or("Window is unavailable.")?;
        let key = platform.ns_window() as usize;
        let preferences = NSWorkspace::sharedWorkspace();
        let requested = select_material(
            translucent,
            AnyClass::get(c"NSGlassEffectView").is_some(),
            reduced || preferences.accessibilityDisplayShouldReduceTransparency(),
            contrast || preferences.accessibilityDisplayShouldIncreaseContrast(),
        );
        let unchanged = WINDOWS.with(|windows| {
            let windows = windows.borrow();
            let state = windows.get(&key)?;
            let swap = plan_swap(state.placement(), requested, initial);
            let target = AppliedAppearance {
                material: swap.shown,
                dark_mode,
            };
            (!needs_apply(state.applied, target)).then_some(swap.shown)
        });
        if let Some(material) = unchanged {
            // Focus re-requests the state already on screen: skip setAppearance,
            // setOpaque and setBackgroundColor, which each force a redraw.
            return Ok(Appearance {
                platform: "macos",
                material,
            });
        }
        // Apply before selecting background colors so both solid and native
        // translucent materials inherit the user's explicit theme.
        let name = unsafe {
            if dark_mode {
                NSAppearanceNameDarkAqua
            } else {
                NSAppearanceNameAqua
            }
        };
        if let Some(appearance) = NSAppearance::appearanceNamed(name) {
            window.setAppearance(Some(&appearance));
        }
        let shown = WINDOWS.with(|windows| -> Result<Material, String> {
            let mut windows = windows.borrow_mut();
            if let std::collections::hash_map::Entry::Vacant(entry) = windows.entry(key) {
                // The retained NSWindow still owns Wry's parent content view;
                // this runs on the main thread before any hierarchy mutation.
                let root = unsafe { webview.superview() }.ok_or("Webview has no parent view.")?;
                entry.insert(WindowMaterial {
                    root,
                    backing: None,
                    applied: None,
                });
            }
            let state = windows
                .get_mut(&key)
                .ok_or("Window appearance state is unavailable.")?;
            let swap = plan_swap(state.placement(), requested, initial);
            if let Some(material) = swap.build {
                state.backing = Some(build(mtm, key, &window, &webview, &state.root, material));
            }
            // A built material only rests while solid: the web view keeps its parent and
            // the page paints opaque over it (#556).
            if let Some(backing) = &state.backing {
                backing.effect().setState(if swap.shown == Material::Solid {
                    NSVisualEffectState::Inactive
                } else {
                    NSVisualEffectState::FollowsWindowActiveState
                });
            }
            // Opacity follows the hierarchy, not the request, so it never flips under a
            // web view that sits inside a translucent material.
            let opaque = state.backing.is_none();
            window.setOpaque(opaque);
            let color = if opaque {
                NSColor::windowBackgroundColor()
            } else {
                NSColor::clearColor()
            };
            window.setBackgroundColor(Some(&color));
            state.applied = Some(AppliedAppearance {
                material: swap.shown,
                dark_mode,
            });
            Ok(swap.shown)
        })?;
        Ok(Appearance {
            platform: "macos",
            material: shown,
        })
    }

    /// Puts the web view inside a new translucent material. Only `setup` gets here, once per
    /// window, before the page has drawn.
    fn build(
        mtm: MainThreadMarker,
        key: usize,
        window: &NSWindow,
        webview: &NSView,
        root: &NSView,
        material: Material,
    ) -> Backing {
        let responder = window.firstResponder();
        webview.removeFromSuperview();
        let frame = root.bounds();
        webview.setFrame(frame);
        let resize =
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        webview.setAutoresizingMask(resize);
        let effect = || {
            let view = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
            view.setMaterial(NSVisualEffectMaterial::Sidebar);
            view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
            view.setState(NSVisualEffectState::FollowsWindowActiveState);
            view.setAutoresizingMask(resize);
            view
        };
        let backing = if material == Material::LiquidGlass {
            // The documented behind-window material brings desktop
            // colors into the window for the glass to sample.
            let background = effect();
            // Public macOS26 API, runtime-gated before class lookup.
            // Apple requires contentView membership for adaptive
            // legibility: developer.apple.com/videos/play/wwdc2025/310/
            let glass = NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
            glass.setStyle(NSGlassEffectViewStyle::Regular);
            glass.setCornerRadius(12.0);
            glass.setAutoresizingMask(resize);
            glass.setContentView(Some(webview));
            background.addSubview(&glass);
            crate::native_composer::keep_below(key, root, &background);
            Backing::Glass { _glass: glass, background }
        } else {
            let view = effect();
            view.addSubview(webview);
            crate::native_composer::keep_below(key, root, &view);
            Backing::Vibrancy(view)
        };
        if let Some(responder) = responder {
            window.makeFirstResponder(Some(&responder));
        }
        backing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_solid_unless_translucency_is_opted_into() {
        for available in [false, true] {
            assert_eq!(select_material(false, available, false, false), Material::Solid);
        }
    }

    #[test]
    fn opted_in_material_uses_glass_when_available_and_vibrancy_on_older_systems() {
        assert_eq!(select_material(true, true, false, false), Material::LiquidGlass);
        assert_eq!(select_material(true, false, false, false), Material::Vibrancy);
    }

    #[test]
    fn accessibility_overrides_each_translucent_material() {
        for translucent in [false, true] {
            for available in [false, true] {
                for (reduced, contrast) in [(true, false), (false, true), (true, true)] {
                    assert_eq!(
                        select_material(translucent, available, reduced, contrast),
                        Material::Solid
                    );
                }
            }
        }
    }

    const TRANSLUCENT: [Material; 2] = [Material::LiquidGlass, Material::Vibrancy];

    #[test]
    fn setup_builds_the_material_once_and_a_solid_launch_builds_nothing() {
        for material in TRANSLUCENT {
            assert_eq!(
                plan_swap(Placement::Root, material, true),
                Swap { build: Some(material), shown: material }
            );
        }
        assert_eq!(
            plan_swap(Placement::Root, Material::Solid, true),
            Swap { build: None, shown: Material::Solid }
        );
    }

    #[test]
    fn a_live_web_view_never_moves() {
        // #556: taking the web view back out of the glass left a blank window. After setup,
        // no request builds or tears down a material.
        for placement in [Placement::Root, Placement::Glass, Placement::Vibrancy] {
            for material in [Material::Solid, Material::LiquidGlass, Material::Vibrancy] {
                assert_eq!(plan_swap(placement, material, false).build, None);
            }
            if placement != Placement::Root {
                assert_eq!(plan_swap(placement, Material::Solid, true).build, None);
            }
        }
    }

    #[test]
    fn solid_quiets_a_built_material_and_lifting_it_restores_that_material() {
        assert_eq!(plan_swap(Placement::Glass, Material::Solid, false).shown, Material::Solid);
        assert_eq!(plan_swap(Placement::Vibrancy, Material::Solid, false).shown, Material::Solid);
        for material in TRANSLUCENT {
            assert_eq!(plan_swap(Placement::Glass, material, false).shown, Material::LiquidGlass);
            assert_eq!(plan_swap(Placement::Vibrancy, material, false).shown, Material::Vibrancy);
        }
    }

    #[test]
    fn a_window_that_launched_solid_stays_solid_until_relaunch() {
        for material in TRANSLUCENT {
            assert_eq!(
                plan_swap(Placement::Root, material, false),
                Swap { build: None, shown: Material::Solid }
            );
        }
    }

    #[test]
    fn unchanged_appearance_skips_native_reapply() {
        let glass_dark = AppliedAppearance {
            material: Material::LiquidGlass,
            dark_mode: true,
        };
        assert!(needs_apply(None, glass_dark));
        assert!(!needs_apply(Some(glass_dark), glass_dark));
        for changed in [
            AppliedAppearance {
                material: Material::LiquidGlass,
                dark_mode: false,
            },
            AppliedAppearance {
                material: Material::Solid,
                dark_mode: true,
            },
            AppliedAppearance {
                material: Material::Vibrancy,
                dark_mode: true,
            },
        ] {
            assert!(needs_apply(Some(glass_dark), changed));
        }
    }

    #[test]
    fn theme_cache_tracks_each_window_and_forgets_destroyed_ones() {
        let mut cache = AppliedCache::new();
        let main = "main".to_string();
        assert!(!cache.is_current(&main, true));
        cache.record(main.clone(), true);
        assert!(cache.is_current(&main, true));
        assert!(!cache.is_current(&main, false));
        assert!(!cache.is_current(&"overlay".to_string(), true));
        cache.forget(&main);
        assert!(!cache.is_current(&main, true));
    }

    #[test]
    fn appearance_reply_matches_frontend_contract() {
        assert_eq!(
            serde_json::to_value(Appearance {
                platform: "macos",
                material: Material::LiquidGlass
            })
            .unwrap(),
            serde_json::json!({"platform":"macos","material":"liquidGlass"})
        );
    }

    #[test]
    fn window_glass_marker_round_trips_and_solid_precedence_wins() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = TempDir(
            std::env::temp_dir().join(format!("pandacode-appearance-{}-{nanos}", std::process::id())),
        );
        let glass_path = dir.0.join(WINDOW_GLASS_MARKER);
        let solid_path = dir.0.join(SOLID_MARKER);

        assert!(!marker_present(&glass_path));
        assert!(!marker_present(&solid_path));
        assert!(!launch_translucent(
            marker_present(&glass_path),
            marker_present(&solid_path),
        ));

        // Enabling window glass persists the marker and makes launch translucent.
        store_marker_at(&glass_path, true).unwrap();
        assert!(marker_present(&glass_path));
        assert!(launch_translucent(
            marker_present(&glass_path),
            marker_present(&solid_path),
        ));
        // Re-storing the same value is a no-op.
        store_marker_at(&glass_path, true).unwrap();
        assert!(marker_present(&glass_path));

        // Solid surfaces always wins over window glass on launch.
        store_marker_at(&solid_path, true).unwrap();
        assert!(marker_present(&solid_path));
        assert!(!launch_translucent(
            marker_present(&glass_path),
            marker_present(&solid_path),
        ));

        // Lifting solid restores window glass; disabling window glass removes the marker.
        store_marker_at(&solid_path, false).unwrap();
        assert!(launch_translucent(
            marker_present(&glass_path),
            marker_present(&solid_path),
        ));
        store_marker_at(&glass_path, false).unwrap();
        assert!(!marker_present(&glass_path));
        assert!(!launch_translucent(
            marker_present(&glass_path),
            marker_present(&solid_path),
        ));
        // Removing an absent marker is a no-op.
        store_marker_at(&glass_path, false).unwrap();
        assert!(!marker_present(&glass_path));
    }

    #[test]
    fn window_glass_option_none_and_false_both_clear_existing_marker() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = TempDir(std::env::temp_dir().join(format!(
            "pandacode-appearance-opt-{}-{nanos}",
            std::process::id()
        )));
        let glass_path = dir.0.join(WINDOW_GLASS_MARKER);

        store_window_glass_option_at(&glass_path, Some(true)).unwrap();
        assert!(marker_present(&glass_path));

        // `None` (default / Window glass OFF) must delete an existing marker.
        store_window_glass_option_at(&glass_path, None).unwrap();
        assert!(!marker_present(&glass_path));

        // `Some(false)` must also delete an existing marker.
        store_window_glass_option_at(&glass_path, Some(true)).unwrap();
        assert!(marker_present(&glass_path));
        store_window_glass_option_at(&glass_path, Some(false)).unwrap();
        assert!(!marker_present(&glass_path));
    }
}
