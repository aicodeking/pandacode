//! The agent cursor: a click-through, non-activating panel that shows where an agent acts in
//! a background app. An accent-filled arrow (never the system pointer, so it cannot be taken
//! for the user's own) with a dark pill naming the harness glides to each point, ripples,
//! and fades out after a short linger. One shared panel shows the latest action. It is kept
//! out of screen capture, so it never shows up in agent screenshots; a stop hides it, and so
//! does the task's stop flag while it lingers.
use std::sync::{atomic::AtomicBool, Arc};

/// Panel size and where the arrow's hotspot sits in it, from the top-left: centred, so the
/// pill has room on either side of the arrow and above or below it.
const PANEL: (f64, f64) = (480.0, 144.0);
const HOT: (f64, f64) = (240.0, 72.0);
/// The pill's offset from the tip: right of and below the arrow, or left of and above it.
const PILL_RIGHT: f64 = 10.0;
const PILL_BELOW: f64 = 16.0;
const PILL_LEFT: f64 = 6.0;
const PILL_ABOVE: f64 = 6.0;
/// The pill's widest, so it fits the panel on either side of the tip.
const PILL_MAX_W: f64 = 220.0;

/// The pill's top-left as an offset from the arrow tip at screen point `tip` (top-left
/// points): right of and below the arrow, flipped left and/or up where a `size` pill would
/// leave `visible`, the visible frame (top-left [x, y, w, h]) of the screen holding the tip.
pub fn pill_offset(tip: (f64, f64), (w, h): (f64, f64), [vx, vy, vw, vh]: [f64; 4]) -> (f64, f64) {
    let dx = if tip.0 + PILL_RIGHT + w > vx + vw { -PILL_LEFT - w } else { PILL_RIGHT };
    let dy = if tip.1 + PILL_BELOW + h > vy + vh { -PILL_ABOVE - h } else { PILL_BELOW };
    (dx, dy)
}

/// Bottom-left Cocoa origin of the panel so its hotspot lands on screen point (x, y), given
/// in top-left points as Accessibility reports them. Both coordinate spaces are anchored on
/// the primary display (Cocoa grows up from its bottom edge), so one flip covers every
/// display, including ones above, below or left of the primary.
pub fn panel_origin(primary_height: f64, x: f64, y: f64) -> (f64, f64) {
    (x - HOT.0, primary_height - (y - HOT.1) - PANEL.1)
}

/// The pill text: the harness's name, or "Agent" when the task is unknown.
pub fn harness_label(provider: Option<&str>) -> String {
    provider.and_then(|p| crate::providers::PROVIDERS.iter().find(|(id, _)| *id == p)).map_or_else(|| "Agent".into(), |(_, name)| (*name).into())
}

/// The agent arrow, tip at (0, 0) in points.
const ARROW: [(f64, f64); 7] = [(0.0, 0.0), (0.0, 16.0), (4.2, 12.2), (6.9, 18.6), (9.4, 17.6), (6.8, 11.4), (12.0, 11.4)];
/// White outline, then a faint dark rim so it reads on white too.
const OUTLINE: f64 = 1.5;
const RIM: f64 = 0.75;
/// Room around the arrow for the outline and rim, in points.
const MARGIN: f64 = 3.0;

fn inside(points: &[(f64, f64)], (x, y): (f64, f64)) -> bool {
    let mut odd = false;
    for (i, &(ax, ay)) in points.iter().enumerate() {
        let (bx, by) = points[(i + 1) % points.len()];
        if (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay) {
            odd = !odd;
        }
    }
    odd
}

fn edge_distance(points: &[(f64, f64)], (x, y): (f64, f64)) -> f64 {
    (0..points.len())
        .map(|i| {
            let ((ax, ay), (bx, by)) = (points[i], points[(i + 1) % points.len()]);
            let (dx, dy) = (bx - ax, by - ay);
            let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (x - ax - t * dx).hypot(y - ay - t * dy)
        })
        .fold(f64::INFINITY, f64::min)
}

/// The arrow as straight RGBA pixels at `scale` pixels per point, filled with `fill`:
/// (width, height, pixels). 4×4 supersampling smooths the edges. The tip sits at
/// (`MARGIN`, `MARGIN`) points from the top-left.
pub fn arrow_pixels(scale: f64, fill: [u8; 3]) -> (u32, u32, Vec<u8>) {
    const SAMPLES: usize = 4;
    let (right, bottom) = ARROW.iter().fold((0.0f64, 0.0f64), |(r, b), &(x, y)| (r.max(x), b.max(y)));
    let (w, h) = (((right + 2.0 * MARGIN) * scale).ceil() as u32, ((bottom + 2.0 * MARGIN) * scale).ceil() as u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for py in 0..h {
        for px in 0..w {
            let (mut rgb, mut alpha) = ([0.0f64; 3], 0.0f64);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at = ((f64::from(px) + (sx as f64 + 0.5) / SAMPLES as f64) / scale - MARGIN, (f64::from(py) + (sy as f64 + 0.5) / SAMPLES as f64) / scale - MARGIN);
                    let distance = if inside(&ARROW, at) { 0.0 } else { edge_distance(&ARROW, at) };
                    let (color, a) = match distance {
                        0.0 => (fill, 1.0),
                        d if d <= OUTLINE => ([255; 3], 1.0),
                        d if d <= OUTLINE + RIM => ([0; 3], 0.3),
                        _ => continue,
                    };
                    for (sum, c) in rgb.iter_mut().zip(color) {
                        *sum += f64::from(c) * a;
                    }
                    alpha += a;
                }
            }
            let n = (SAMPLES * SAMPLES) as f64;
            let channel = |sum: f64| if alpha > 0.0 { (sum / alpha).round() as u8 } else { 0 };
            pixels.extend_from_slice(&[channel(rgb[0]), channel(rgb[1]), channel(rgb[2]), (alpha / n * 255.0).round() as u8]);
        }
    }
    (w, h, pixels)
}

#[cfg(target_os = "macos")]
pub use overlay::{hide, label as agent_label, point};
#[cfg(not(target_os = "macos"))]
pub fn point(_app: &tauri::AppHandle, _session_id: &str, _stopped: &Arc<AtomicBool>, _x: f64, _y: f64) {}
#[cfg(not(target_os = "macos"))]
pub fn hide() {}

#[cfg(target_os = "macos")]
mod overlay {
    use super::{arrow_pixels, harness_label, panel_origin, pill_offset, Arc, AtomicBool, HOT, MARGIN, PANEL, PILL_MAX_W};
    use objc2::{rc::Retained, AnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSColorType, NSFont, NSImage, NSImageView, NSPanel, NSScreen, NSStatusWindowLevel, NSTextField, NSTitlePosition, NSView,
        NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowSharingType, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
    use std::{
        cell::RefCell,
        sync::{
            atomic::{AtomicU64, Ordering},
            Mutex, OnceLock,
        },
        time::{Duration, Instant},
    };
    use tauri::Manager;

    const GLIDE: f64 = 0.15;
    const RIPPLE: f64 = 0.22;
    const FADE: f64 = 0.25;
    const LINGER: Duration = Duration::from_millis(1500);
    /// How often a lingering cursor checks its task's stop flag.
    const STOP_POLL: Duration = Duration::from_millis(100);
    const RIPPLE_SIZE: f64 = 30.0;
    const PILL_H: f64 = 20.0;
    const PILL_PAD: f64 = 8.0;
    const DOT: f64 = 6.0;
    const DOT_GAP: f64 = 5.0;
    /// Pixels per point of the arrow image (sharp on Retina, fine elsewhere).
    const ARROW_SCALE: f64 = 2.0;

    /// Bumped by every point and by hide; a delayed fade only runs if nothing came after it.
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    /// Set on the first point, so a stop from the hotkey can reach the main thread.
    static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
    /// Labels by session, so the task row is read once per session, not per pointer action.
    static LABELS: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);

    thread_local! {
        /// Created lazily, only ever touched on the main thread.
        static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    }

    struct Overlay {
        panel: Retained<NSPanel>,
        pill: Retained<NSBox>,
        dot: Retained<NSBox>,
        label: Retained<NSTextField>,
        ripple: Retained<NSBox>,
        arrow: Retained<NSImageView>,
        /// The accent the arrow, dot and ripple were drawn in.
        accent: [u8; 3],
        text: String,
        /// The label's fitted size, width capped.
        fitted: (f64, f64),
        shown: bool,
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    fn reduce_motion() -> bool {
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    /// Runs `change` inside an animation group of `seconds` (0 applies it at once).
    fn animate(seconds: f64, change: impl FnOnce()) {
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(seconds);
        change();
        NSAnimationContext::endGrouping();
    }

    fn rounded_box(mtm: MainThreadMarker, frame: NSRect, radius: f64) -> Retained<NSBox> {
        let view = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
        view.setBoxType(NSBoxType::Custom);
        view.setTitlePosition(NSTitlePosition::NoTitle);
        view.setContentViewMargins(NSSize::new(0.0, 0.0));
        view.setCornerRadius(radius);
        view.setBorderWidth(0.0);
        view
    }

    /// The accent as sRGB bytes (falls back to a blue if it has no RGB form).
    fn rgb(color: &NSColor) -> [u8; 3] {
        let Some(color) = color.colorUsingType(NSColorType::ComponentBased) else { return [10, 132, 255] };
        let (mut r, mut g, mut b, mut a) = (0.0, 0.0, 0.0, 0.0);
        // SAFETY: four valid out pointers.
        unsafe { color.getRed_green_blue_alpha(&mut r, &mut g, &mut b, &mut a) };
        [r, g, b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// The agent arrow drawn in `fill`, positioned so its tip is on the hotspot.
    fn arrow(mtm: MainThreadMarker, fill: [u8; 3]) -> Option<Retained<NSImageView>> {
        let (w, h, pixels) = arrow_pixels(ARROW_SCALE, fill);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(w, h, pixels)?.write_to(&mut png, image::ImageFormat::Png).ok()?;
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png.get_ref()))?;
        let size = NSSize::new(f64::from(w) / ARROW_SCALE, f64::from(h) / ARROW_SCALE);
        image.setSize(size);
        let view = NSImageView::imageViewWithImage(&image, mtm);
        view.setFrame(rect(HOT.0 - MARGIN, PANEL.1 - (HOT.1 - MARGIN) - size.height, size.width, size.height));
        Some(view)
    }

    impl Overlay {
        fn new(mtm: MainThreadMarker) -> Option<Self> {
            let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
            let panel = NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), rect(0.0, 0.0, PANEL.0, PANEL.1), style, NSBackingStoreType::Buffered, false);
            // SAFETY: the panel is kept in OVERLAY for the life of the app and never closed.
            unsafe { panel.setReleasedWhenClosed(false) };
            panel.setOpaque(false);
            panel.setBackgroundColor(Some(&NSColor::clearColor()));
            panel.setHasShadow(false);
            panel.setIgnoresMouseEvents(true);
            panel.setHidesOnDeactivate(false);
            panel.setLevel(NSStatusWindowLevel);
            panel.setSharingType(NSWindowSharingType::None);
            panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
            panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle | NSWindowCollectionBehavior::FullScreenAuxiliary);
            let content: Retained<NSView> = panel.contentView()?;
            content.setWantsLayer(true);
            let accent = NSColor::controlAccentColor();

            // Content views grow up from the bottom-left; the layout constants are top-left.
            let ripple = rounded_box(mtm, rect(HOT.0 - RIPPLE_SIZE / 2.0, PANEL.1 - HOT.1 - RIPPLE_SIZE / 2.0, RIPPLE_SIZE, RIPPLE_SIZE), RIPPLE_SIZE / 2.0);
            ripple.setBorderWidth(2.0);
            ripple.setAlphaValue(0.0);
            // A dark neutral pill with white text reads on every accent and wallpaper; the
            // accent shows in the dot and the arrow.
            let pill = rounded_box(mtm, rect(0.0, 0.0, 0.0, PILL_H), PILL_H / 2.0);
            pill.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(20.0 / 255.0, 20.0 / 255.0, 20.0 / 255.0, 0.85));
            let dot = rounded_box(mtm, rect(0.0, 0.0, DOT, DOT), DOT / 2.0);
            let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
            label.setFont(Some(&NSFont::boldSystemFontOfSize(11.0)));
            label.setTextColor(Some(&NSColor::whiteColor()));
            let fill = rgb(&accent);
            let arrow = arrow(mtm, fill)?;

            for view in [&*ripple as &NSView, &pill, &dot, &label, &arrow] {
                content.addSubview(view);
            }
            let mut overlay = Self { panel, pill, dot, label, ripple, arrow, accent: fill, text: String::new(), fitted: (0.0, 0.0), shown: false };
            overlay.paint_accent(&accent);
            Some(overlay)
        }

        /// Colors the ripple and dot in `accent`.
        fn paint_accent(&mut self, accent: &NSColor) {
            self.ripple.setBorderColor(accent);
            self.ripple.setFillColor(&accent.colorWithAlphaComponent(0.18));
            self.dot.setFillColor(accent);
        }

        /// The accent is read on every show: a change of the system accent redraws the
        /// arrow, dot and ripple.
        fn follow_accent(&mut self, mtm: MainThreadMarker) {
            let accent = NSColor::controlAccentColor();
            let fill = rgb(&accent);
            if fill == self.accent {
                return;
            }
            let Some(arrow) = arrow(mtm, fill) else { return };
            let Some(content) = self.panel.contentView() else { return };
            self.arrow.removeFromSuperview();
            content.addSubview(&arrow);
            self.arrow = arrow;
            self.accent = fill;
            self.paint_accent(&accent);
        }

        fn set_text(&mut self, text: &str) {
            if self.text == text {
                return;
            }
            text.clone_into(&mut self.text);
            self.label.setStringValue(&NSString::from_str(text));
            self.label.sizeToFit();
            let fitted = self.label.frame().size;
            let lead = PILL_PAD + DOT + DOT_GAP;
            self.fitted = (fitted.width.min(PILL_MAX_W - lead - PILL_PAD), fitted.height);
        }

        /// Lays the pill out at `offset` from the tip (`pill_offset`), in the panel.
        fn layout_pill(&self, (dx, dy): (f64, f64)) {
            let (width, height) = self.fitted;
            let lead = PILL_PAD + DOT + DOT_GAP;
            let (left, bottom) = (HOT.0 + dx, PANEL.1 - (HOT.1 + dy) - PILL_H);
            self.pill.setFrame(rect(left, bottom, self.pill_width(), PILL_H));
            self.dot.setFrame(rect(left + PILL_PAD, bottom + (PILL_H - DOT) / 2.0, DOT, DOT));
            self.label.setFrame(rect(left + lead, bottom + (PILL_H - height) / 2.0, width, height));
        }
        fn pill_width(&self) -> f64 {
            PILL_PAD + DOT + DOT_GAP + self.fitted.0 + PILL_PAD
        }

        fn place(&mut self, mtm: MainThreadMarker, text: &str, x: f64, y: f64) {
            let screens = NSScreen::screens(mtm);
            let Some(primary) = screens.firstObject() else { return };
            let primary_height = primary.frame().size.height;
            self.follow_accent(mtm);
            self.set_text(text);
            // Top-left frames; the visible frame of the screen holding the point keeps the
            // pill off the menu bar, the Dock and the screen's edges.
            let top_left = |r: NSRect| [r.origin.x, primary_height - r.origin.y - r.size.height, r.size.width, r.size.height];
            let inside = |[fx, fy, fw, fh]: [f64; 4]| x >= fx && y >= fy && x < fx + fw && y < fy + fh;
            let screen = screens.iter().find(|s| inside(top_left(s.frame()))).unwrap_or(primary);
            self.layout_pill(pill_offset((x, y), (self.pill_width(), PILL_H), top_left(screen.visibleFrame())));
            let (ox, oy) = panel_origin(primary_height, x, y);
            let frame = rect(ox, oy, PANEL.0, PANEL.1);
            let reduce = reduce_motion();
            // Jump on first show; through the animator either way, since a new group
            // replaces a running fade where a direct set may not.
            animate(if self.shown && !reduce { GLIDE } else { 0.0 }, || {
                self.panel.animator().setFrame_display(frame, true);
                self.panel.animator().setAlphaValue(1.0);
            });
            self.panel.orderFrontRegardless();
            self.shown = true;
            if !reduce {
                self.ripple.setAlphaValue(1.0);
                animate(RIPPLE, || self.ripple.animator().setAlphaValue(0.0));
            }
        }

        fn fade(&self) {
            let seconds = if reduce_motion() { 0.0 } else { FADE };
            animate(seconds, || self.panel.animator().setAlphaValue(0.0));
        }

        fn hide(&mut self) {
            self.panel.orderOut(None);
            self.shown = false;
        }
    }

    fn with_overlay(change: impl FnOnce(&mut Overlay, MainThreadMarker)) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        OVERLAY.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = Overlay::new(mtm);
            }
            if let Some(overlay) = slot.as_mut() {
                change(overlay, mtm);
            }
        });
    }

    /// Runs on the main thread only if no point or hide came after `generation`.
    fn on_main_if_current(app: &tauri::AppHandle, generation: u64, change: fn(&mut Overlay)) {
        let _ = app.run_on_main_thread(move || {
            if GENERATION.load(Ordering::SeqCst) == generation {
                with_overlay(|overlay, _| change(overlay));
            }
        });
    }

    /// The harness's name for `session_id` ("Claude Code", or "Agent"), cached per session.
    pub fn label(app: &tauri::AppHandle, session_id: &str) -> String {
        if let Some(text) = LABELS.lock().ok().and_then(|labels| labels.as_ref().and_then(|map| map.get(session_id).cloned())) {
            return text;
        }
        // The store is read outside the cache lock.
        let provider = app.try_state::<crate::AppState>().and_then(|state| state.store.lock().ok().and_then(|store| store.session(session_id).ok()).map(|task| task.provider));
        let text = harness_label(provider.as_deref());
        if let Ok(mut labels) = LABELS.lock() {
            let map = labels.get_or_insert_with(std::collections::HashMap::new);
            if map.len() >= 256 {
                map.clear();
            }
            map.insert(session_id.to_string(), text.clone());
        }
        text
    }

    /// Show the cursor at screen point (x, y), top-left origin. Never blocks the caller. It
    /// hides at once if `stopped` is set while it lingers.
    pub fn point(app: &tauri::AppHandle, session_id: &str, stopped: &Arc<AtomicBool>, x: f64, y: f64) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let _ = APP.set(app.clone());
        let text = label(app, session_id);
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = app.run_on_main_thread(move || with_overlay(|overlay, mtm| overlay.place(mtm, &text, x, y)));
        let (app, stopped) = (app.clone(), stopped.clone());
        tauri::async_runtime::spawn(async move {
            let until = Instant::now() + LINGER;
            while Instant::now() < until {
                tokio::time::sleep(STOP_POLL).await;
                if GENERATION.load(Ordering::SeqCst) != generation {
                    return;
                }
                if stopped.load(Ordering::SeqCst) {
                    on_main_if_current(&app, generation, Overlay::hide);
                    return;
                }
            }
            on_main_if_current(&app, generation, |overlay| overlay.fade());
            tokio::time::sleep(Duration::from_secs_f64(FADE)).await;
            on_main_if_current(&app, generation, Overlay::hide);
        });
    }

    /// Hide the cursor now (task stop or the stop hotkey).
    pub fn hide() {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        if let Some(app) = APP.get() {
            let _ = app.run_on_main_thread(|| with_overlay(|overlay, _| overlay.hide()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_origin_flips_to_cocoa_on_every_display() {
        // Primary 900 pt tall; the hotspot sits at the panel's centre (240, 72), 144 pt tall.
        assert_eq!(panel_origin(900.0, 300.0, 100.0), (60.0, 900.0 - 28.0 - 144.0));
        assert_eq!(panel_origin(900.0, 240.0, 72.0), (0.0, 900.0 - 144.0), "panel at the primary's top-left corner");
        // A display above the primary has negative top-left y and Cocoa y above 900.
        assert_eq!(panel_origin(900.0, 300.0, -500.0), (60.0, 900.0 + 572.0 - 144.0));
        // Below it, Cocoa y goes negative; left of it, x goes negative.
        assert_eq!(panel_origin(900.0, -300.0, 1200.0), (-540.0, 900.0 - 1128.0 - 144.0));
    }

    #[test]
    fn the_pill_stays_inside_the_visible_frame() {
        let visible = [0.0, 25.0, 1440.0, 800.0];
        assert_eq!(pill_offset((100.0, 100.0), (120.0, 20.0), visible), (PILL_RIGHT, PILL_BELOW), "right of and below the arrow");
        assert_eq!(pill_offset((1400.0, 100.0), (120.0, 20.0), visible), (-PILL_LEFT - 120.0, PILL_BELOW), "flips left at the right edge");
        assert_eq!(pill_offset((100.0, 815.0), (120.0, 20.0), visible), (PILL_RIGHT, -PILL_ABOVE - 20.0), "flips up above the Dock");
        let (dx, dy) = pill_offset((1430.0, 820.0), (PILL_MAX_W, 20.0), visible);
        assert!(1430.0 + dx >= 0.0 && 1430.0 + dx + PILL_MAX_W <= 1440.0 && 820.0 + dy + 20.0 <= 825.0, "a corner keeps it on screen");
        assert!(HOT.0 - PILL_LEFT - PILL_MAX_W >= 0.0 && HOT.0 + PILL_RIGHT + PILL_MAX_W <= PANEL.0, "the panel holds it either side");
        assert!(HOT.1 - PILL_ABOVE - 20.0 >= 0.0 && HOT.1 + PILL_BELOW + 20.0 <= PANEL.1);
    }

    #[test]
    fn arrow_is_filled_outlined_and_transparent_around() {
        let (w, h, pixels) = arrow_pixels(2.0, [10, 20, 200]);
        assert_eq!((w, h, pixels.len()), (36, 50, 36 * 50 * 4));
        let at = |x: f64, y: f64| {
            let i = (((y + MARGIN) * 2.0) as usize * w as usize + ((x + MARGIN) * 2.0) as usize) * 4;
            &pixels[i..i + 4]
        };
        assert_eq!(at(3.0, 9.0), [10, 20, 200, 255], "inside is the accent");
        assert_eq!(&at(-0.8, 8.0)[..3], [255, 255, 255], "a white outline");
        assert_eq!(at(10.0, 2.0)[3], 0, "transparent away from the arrow");
    }

    #[test]
    fn label_names_the_harness() {
        assert_eq!(harness_label(Some("claude")), "Claude Code");
        assert_eq!(harness_label(Some("codex")), "Codex");
        assert_eq!(harness_label(Some("nope")), "Agent");
        assert_eq!(harness_label(None), "Agent");
    }
}
