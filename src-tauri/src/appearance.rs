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
        window
            .with_webview(|platform| {
                if let Err(error) = macos::apply(platform, false, false, false, true) {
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
                let _ = sender.send(macos::apply(platform, translucent, reduced, contrast, dark_mode));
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
            glass: Retained<NSGlassEffectView>,
            background: Retained<NSVisualEffectView>,
        },
        Vibrancy(Retained<NSVisualEffectView>),
    }
    impl Backing {
        fn view(&self) -> &NSView {
            match self {
                Self::Glass { background, .. } => background,
                Self::Vibrancy(view) => view,
            }
        }
    }
    struct WindowMaterial {
        root: Retained<NSView>,
        backing: Option<Backing>,
        material: Material,
        applied: Option<AppliedAppearance>,
    }
    thread_local! {
        // AppKit values never leave the main thread. One retained material
        // hierarchy per live window; preference changes replace it as a unit.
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
    ) -> Result<Appearance, String> {
        let mtm =
            MainThreadMarker::new().ok_or("AppKit appearance must update on the main thread.")?;
        // Tauri documents inner() as WKWebView and ns_window() as NSWindow.
        // Retain these borrowed handles only while moving the existing view;
        // no webview, browser process, or rendering loop is created here.
        let webview = unsafe { Retained::retain(platform.inner().cast::<NSView>()) }
            .ok_or("Webview is unavailable.")?;
        let window = unsafe { Retained::retain(platform.ns_window().cast::<NSWindow>()) }
            .ok_or("Window is unavailable.")?;
        let key = platform.ns_window() as usize;
        let preferences = NSWorkspace::sharedWorkspace();
        let material = select_material(
            translucent,
            AnyClass::get(c"NSGlassEffectView").is_some(),
            reduced || preferences.accessibilityDisplayShouldReduceTransparency(),
            contrast || preferences.accessibilityDisplayShouldIncreaseContrast(),
        );
        let target = AppliedAppearance {
            material,
            dark_mode,
        };
        let previous = WINDOWS.with(|windows| {
            windows
                .borrow()
                .get(&key)
                .and_then(|state| state.applied)
        });
        if !needs_apply(previous, target) {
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
        WINDOWS.with(|windows| -> Result<(), String> {
            let mut windows = windows.borrow_mut();
            if let std::collections::hash_map::Entry::Vacant(entry) = windows.entry(key) {
                // The retained NSWindow still owns Wry's parent content view;
                // this runs on the main thread before any hierarchy mutation.
                let root = unsafe { webview.superview() }.ok_or("Webview has no parent view.")?;
                entry.insert(WindowMaterial {
                    root,
                    backing: None,
                    material: Material::Solid,
                    applied: None,
                });
            }
            let state = windows
                .get_mut(&key)
                .ok_or("Window appearance state is unavailable.")?;
            if state.material != material {
                let responder = window.firstResponder();
                if let Some(Backing::Glass { glass, .. }) = &state.backing {
                    glass.setContentView(None);
                }
                webview.removeFromSuperview();
                if let Some(old) = state.backing.take() {
                    old.view().removeFromSuperview();
                }
                let frame = state.root.bounds();
                webview.setFrame(frame);
                let resize = NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable;
                webview.setAutoresizingMask(resize);
                state.backing = match material {
                    Material::LiquidGlass => {
                        // The documented behind-window material brings desktop
                        // colors into the window for the glass to sample.
                        let background = NSVisualEffectView::initWithFrame(
                            NSVisualEffectView::alloc(mtm),
                            frame,
                        );
                        background.setMaterial(NSVisualEffectMaterial::Sidebar);
                        background.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                        background.setState(NSVisualEffectState::FollowsWindowActiveState);
                        background.setAutoresizingMask(resize);
                        // Public macOS26 API, runtime-gated before class lookup.
                        // Apple requires contentView membership for adaptive
                        // legibility: developer.apple.com/videos/play/wwdc2025/310/
                        let glass =
                            NSGlassEffectView::initWithFrame(NSGlassEffectView::alloc(mtm), frame);
                        glass.setStyle(NSGlassEffectViewStyle::Regular);
                        glass.setCornerRadius(12.0);
                        glass.setAutoresizingMask(resize);
                        glass.setContentView(Some(&webview));
                        background.addSubview(&glass);
                        crate::native_composer::keep_below(key, &state.root, &background);
                        Some(Backing::Glass { glass, background })
                    }
                    Material::Vibrancy => {
                        let view = NSVisualEffectView::initWithFrame(
                            NSVisualEffectView::alloc(mtm),
                            frame,
                        );
                        view.setMaterial(NSVisualEffectMaterial::Sidebar);
                        view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                        view.setState(NSVisualEffectState::FollowsWindowActiveState);
                        view.setAutoresizingMask(resize);
                        view.addSubview(&webview);
                        crate::native_composer::keep_below(key, &state.root, &view);
                        Some(Backing::Vibrancy(view))
                    }
                    Material::Solid => {
                        crate::native_composer::keep_below(key, &state.root, &webview);
                        None
                    }
                };
                if let Some(responder) = responder {
                    window.makeFirstResponder(Some(&responder));
                }
                state.material = material;
            }
            window.setOpaque(material == Material::Solid);
            let color = if material == Material::Solid {
                NSColor::windowBackgroundColor()
            } else {
                NSColor::clearColor()
            };
            window.setBackgroundColor(Some(&color));
            state.applied = Some(target);
            Ok(())
        })?;
        Ok(Appearance {
            platform: "macos",
            material,
        })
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
}
