use serde::Serialize;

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

#[cfg(any(target_os = "macos", test))]
fn select_material(
    glass_available: bool,
    reduced_transparency: bool,
    increased_contrast: bool,
) -> Material {
    if reduced_transparency || increased_contrast {
        Material::Solid
    } else if glass_available {
        Material::LiquidGlass
    } else {
        Material::Vibrancy
    }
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

fn solid_marker() -> Option<std::path::PathBuf> {
    crate::crash_guard::app_data_dir().map(|dir| dir.join(SOLID_MARKER))
}

/// Whether the user chose solid surfaces (Settings or the app menu).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn solid_stored() -> bool {
    solid_marker().is_some_and(|path| path.is_file())
}

/// Records the solid choice for the next launch; a no-op when it already matches.
pub fn store_solid(enabled: bool) -> Result<(), String> {
    let path = solid_marker().ok_or("Could not find the app data directory.")?;
    if path.is_file() == enabled {
        return Ok(());
    }
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        }
        std::fs::write(&path, b"1").map_err(|error| error.to_string())
    } else {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    }
}

pub fn setup(window: &tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let key = window.ns_window().map_err(|error| error.to_string())? as usize;
        window.on_window_event(move |event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                macos::release(key);
            }
        });
        let solid = solid_stored();
        window
            .with_webview(move |platform| {
                if let Err(error) = macos::apply(platform, solid, false, true, true) {
                    eprintln!("Native appearance initialization failed: {error}");
                }
            })
            .map_err(|error| error.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
    Ok(())
}

pub async fn configure(
    window: tauri::Webview,
    reduced: bool,
    contrast: bool,
    dark_mode: bool,
) -> Result<Appearance, String> {
    window
        .window()
        .set_theme(Some(if dark_mode {
            tauri::Theme::Dark
        } else {
            tauri::Theme::Light
        }))
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |platform| {
                let _ = sender.send(macos::apply(platform, reduced, contrast, dark_mode, false));
            })
            .map_err(|error| error.to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(5), receiver)
            .await
            .map_err(|_| "Native appearance update timed out.".to_string())?
            .map_err(|_| "Window closed before updating its appearance.".to_string())?
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, reduced, contrast);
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
    use std::{cell::RefCell, collections::HashMap};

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
            AnyClass::get(c"NSGlassEffectView").is_some(),
            reduced || preferences.accessibilityDisplayShouldReduceTransparency(),
            contrast || preferences.accessibilityDisplayShouldIncreaseContrast(),
        );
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
                entry.insert(WindowMaterial { root, backing: None });
            }
            let state = windows
                .get_mut(&key)
                .ok_or("Window appearance state is unavailable.")?;
            let swap = plan_swap(state.placement(), requested, initial);
            if let Some(material) = swap.build {
                state.backing = Some(build(mtm, &window, &webview, &state.root, material));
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
            root.addSubview(&background);
            Backing::Glass { _glass: glass, background }
        } else {
            let view = effect();
            view.addSubview(webview);
            root.addSubview(&view);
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
    fn native_material_uses_glass_when_available_and_vibrancy_on_older_systems() {
        assert_eq!(select_material(true, false, false), Material::LiquidGlass);
        assert_eq!(select_material(false, false, false), Material::Vibrancy);
    }

    #[test]
    fn accessibility_overrides_each_translucent_material() {
        for available in [false, true] {
            for (reduced, contrast) in [(true, false), (false, true), (true, true)] {
                assert_eq!(
                    select_material(available, reduced, contrast),
                    Material::Solid
                );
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
