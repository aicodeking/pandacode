//! One window as a JPEG, sized so image pixels are window points (capped at `MAX_SIDE`).
//! In process through ScreenCaptureKit (macOS 14+), which scales to the target size itself;
//! `/usr/sbin/screencapture` is the fallback.
use objc2_core_foundation::{CFDictionary, CFNumber, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID, CGPreflightScreenCaptureAccess, CGRectMakeWithDictionaryRepresentation, CGRequestScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption};
use std::{process::Command, time::Duration};

const MAX_SIDE: u32 = 1280;

pub fn allowed() -> bool {
    CGPreflightScreenCaptureAccess()
}
pub fn request() -> bool {
    CGRequestScreenCaptureAccess()
}

fn number(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<i64> {
    dict.get(key)?.downcast_ref::<CFNumber>()?.as_i64()
}

/// A window-server window: CGWindowID, bounds (screen points, top-left origin) and layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listed {
    pub id: u32,
    pub bounds: [f64; 4],
    pub layer: i64,
}

/// A window of any process, front to back, as `all_windows` lists them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub owner: i32,
    pub window: Listed,
    /// 0 is fully transparent (an invisible overlay some utilities keep on screen).
    pub alpha: f64,
}

/// Every window, front to back; only those on screen when `on_screen`.
fn all_windows(on_screen: bool) -> Vec<Shown> {
    let option = if on_screen { CGWindowListOption::OptionOnScreenOnly } else { CGWindowListOption::OptionAll };
    let Some(list) = CGWindowListCopyWindowInfo(option | CGWindowListOption::ExcludeDesktopElements, 0) else { return Vec::new() };
    // SAFETY: CGWindowListCopyWindowInfo returns an array of string-keyed dictionaries.
    let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
    let (owner, layer, number_key, bounds_key, alpha) = unsafe { (kCGWindowOwnerPID, kCGWindowLayer, kCGWindowNumber, kCGWindowBounds, kCGWindowAlpha) };
    list.iter()
        .filter_map(|w| {
            let bounds = w.get(bounds_key)?.downcast::<CFDictionary>().ok()?;
            let mut rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } };
            // SAFETY: `bounds` is the window's bounds dictionary; `rect` is a valid out pointer.
            unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut rect) }.then_some(())?;
            let window = Listed { id: number(&w, number_key)? as u32, bounds: [rect.origin.x, rect.origin.y, rect.size.width, rect.size.height], layer: number(&w, layer).unwrap_or(0) };
            let alpha = w.get(alpha).and_then(|v| v.downcast_ref::<CFNumber>().and_then(CFNumber::as_f64)).unwrap_or(1.0);
            Some(Shown { owner: number(&w, owner)? as i32, window, alpha })
        })
        .collect()
}

/// `pid`'s windows, front to back; only those on screen when `on_screen`.
pub fn windows(pid: i32, on_screen: bool) -> Vec<Listed> {
    all_windows(on_screen).into_iter().filter(|w| w.owner == pid).map(|w| w.window).collect()
}

/// Every on-screen window, front to back: list once, then ask `owned` and `visible_in`.
pub fn on_screen() -> Vec<Shown> {
    all_windows(true)
}

/// The window-server layer of pop-up, context and menu bar menus.
pub const POPUP_MENU_LAYER: i64 = 101;

/// Whether one of an app's windows (`owned`/`windows`) is an open menu.
pub fn menu_open(windows: &[Listed]) -> bool {
    windows.iter().any(|w| w.layer == POPUP_MENU_LAYER)
}

/// `pid`'s windows among `windows`, front to back.
pub fn owned(windows: &[Shown], pid: i32) -> Vec<Listed> {
    windows.iter().filter(|w| w.owner == pid).map(|w| w.window).collect()
}

/// Whether a window of `pid` is what the user sees at `point` (screen points): the frontmost
/// visible window there, PandaCode's own overlays aside, is the app's.
pub fn visible_in(windows: &[Shown], pid: i32, point: (f64, f64)) -> bool {
    topmost_owner(windows, point, std::process::id() as i32) == Some(pid)
}

/// The owner of the frontmost window at `point` among `windows` (front to back), skipping
/// `own` windows and fully transparent ones.
fn topmost_owner(windows: &[Shown], point: (f64, f64), own: i32) -> Option<i32> {
    windows.iter().find(|w| w.owner != own && w.alpha > 0.0 && w.window.layer >= 0 && contains(w.window.bounds, point)).map(|w| w.owner)
}

/// The owner of the frontmost window at `point` that a drop would land on: PandaCode's own
/// windows above the normal layer (the click-through agent cursor) aside, PandaCode's main
/// window included.
pub fn drop_owner(windows: &[Shown], point: (f64, f64)) -> Option<i32> {
    drop_owner_with(windows, point, std::process::id() as i32)
}
fn drop_owner_with(windows: &[Shown], point: (f64, f64), own: i32) -> Option<i32> {
    windows.iter().find(|w| !(w.owner == own && w.window.layer > 0) && w.alpha > 0.0 && w.window.layer >= 0 && contains(w.window.bounds, point)).map(|w| w.owner)
}

/// Frames further apart than this (summed over x, y, width and height) are not the same
/// window: a screenshot fails instead of showing another window of the app.
const MAX_FRAME_DISTANCE: f64 = 40.0;

/// The index of the one frame within `MAX_FRAME_DISTANCE` of `frame`; None when none is, or
/// when more than one is (two same-size windows stacked: either could be the wrong one).
fn best_match(frames: impl IntoIterator<Item = [f64; 4]>, frame: [f64; 4]) -> Option<usize> {
    let mut close = frames.into_iter().enumerate().filter(|(_, f)| distance(*f, frame) <= MAX_FRAME_DISTANCE).map(|(i, _)| i);
    let first = close.next()?;
    close.next().is_none().then_some(first)
}

fn distance(a: [f64; 4], b: [f64; 4]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum()
}
fn contains([x, y, w, h]: [f64; 4], (px, py): (f64, f64)) -> bool {
    px >= x && py >= y && px < x + w && py < y + h
}

/// The CGWindowID of `pid`'s on-screen normal window at `frame` (screen points), when exactly
/// one is close (`best_match`).
fn window_id(pid: i32, frame: [f64; 4]) -> Option<u32> {
    let normal: Vec<Listed> = windows(pid, true).into_iter().filter(|w| w.layer == 0).collect();
    best_match(normal.iter().map(|w| w.bounds), frame).map(|i| normal[i].id)
}

/// Why a screenshot did not run: the window could not be told apart from another of the app.
pub(crate) const UNIDENTIFIED: &str = "The window could not be identified for a screenshot (another window of the app has the same place and size). Close or move the other window, or use the tree.";

/// The most a zoomed region is scaled up: about a Retina screen's own pixels.
const MAX_ZOOM: f64 = 2.0;

/// A capture's source rectangle (window points), image size (pixels) and scale (`plan`).
pub type Plan = ([f64; 4], (u32, u32), f64);

/// What to capture of a `frame`-sized window: all of it, or `region` (x, y, w, h in window
/// points). Returns the source rectangle in window points, the image size in pixels (longest
/// side at most `MAX_SIDE`) and the image pixels per window point. A region is scaled up to
/// `MAX_ZOOM` so small text is readable; one not wholly inside the window is an error.
pub fn plan(frame: [f64; 4], region: Option<[f64; 4]>) -> Result<Plan, String> {
    let (width, height) = (frame[2].max(1.0), frame[3].max(1.0));
    let (source, most) = match region {
        None => ([0.0, 0.0, width, height], 1.0),
        Some([x, y, w, h]) => {
            // Half a point of slack for frames rounded in the header.
            let inside = x >= 0.0 && y >= 0.0 && w >= 1.0 && h >= 1.0 && x + w <= width + 0.5 && y + h <= height + 0.5;
            if !inside || [x, y, w, h].iter().any(|v| !v.is_finite()) {
                return Err(format!("region {{x:{x},y:{y},w:{w},h:{h}}} is not inside the window ({}x{} points); give x,y,w,h in window points.", width.round(), height.round()));
            }
            ([x, y, w.min(width - x), h.min(height - y)], MAX_ZOOM)
        }
    };
    let scale = (f64::from(MAX_SIDE) / source[2].max(source[3])).min(most);
    let size = (((source[2] * scale).round() as u32).max(1), ((source[3] * scale).round() as u32).max(1));
    Ok((source, size, scale))
}

/// The window a pointer event at `point` goes to, from the app's on-screen `windows` (front
/// to back): the app's frontmost window above the normal layer there (a context menu or
/// popover, drawn over the main window), else the Accessibility window (`ax`, matched by
/// frame within 2 points) when it holds the point, else the app's frontmost window there (a
/// sheet or another window). None when no window of the app is under the point.
pub fn window_for(windows: &[Listed], ax: [f64; 4], point: (f64, f64)) -> Option<Listed> {
    let popup = windows.iter().find(|w| w.layer > 0 && contains(w.bounds, point));
    let matched = || windows.iter().filter(|w| w.layer == 0 && w.bounds.iter().zip(ax).all(|(a, b)| (a - b).abs() < 2.0)).min_by(|a, b| distance(a.bounds, ax).total_cmp(&distance(b.bounds, ax)));
    popup.or_else(|| matched().filter(|w| contains(w.bounds, point))).or_else(|| windows.iter().find(|w| w.layer >= 0 && contains(w.bounds, point))).copied()
}

/// JPEG of `pid`'s window at `frame` (or of `region` of it, `plan`) and the image pixels per
/// window point. `id`: the window's CGWindowID (`ax::Element::window_id`), captured exactly;
/// without it, the one on-screen window at that frame, or a "Not done:" refusal when that is
/// not one window. `stopped`: the call's stop check, polled while ScreenCaptureKit works.
pub fn window(pid: i32, frame: [f64; 4], id: Option<u32>, region: Option<[f64; 4]>, stopped: &dyn Fn() -> bool) -> Result<(Vec<u8>, f64), String> {
    if !allowed() {
        return Err("PandaCode needs Screen Recording permission for screenshots (Settings → Tools → Computer use).".into());
    }
    let (source, size, scale) = plan(frame, region)?;
    let unidentified = || crate::computer::activity::Failure::not_done(UNIDENTIFIED).message;
    let id = id.or_else(|| window_id(pid, frame)).ok_or_else(unidentified)?;
    let jpeg = sck::capture(id, source, size, stopped).or_else(|error| {
        if stopped() {
            return Err(error);
        }
        eprintln!("Computer use: ScreenCaptureKit failed ({error}); using screencapture.");
        screencapture(id, frame, source, size)
    })?;
    Ok((jpeg, scale))
}

/// The `source` rectangle (window points of a window `width` points wide) of a window
/// capture in backing pixels, at the capture's density (2x on Retina), resized to `w`×`h`.
/// The crop is clamped to the image, so a region at the window's edge is not overrun.
fn crop_resize(image: &image::DynamicImage, width: f64, source: [f64; 4], (w, h): (u32, u32)) -> image::RgbImage {
    let density = f64::from(image.width()) / width.max(1.0);
    let at = |v: f64| (v * density).round().max(0.0) as u32;
    image.crop_imm(at(source[0]), at(source[1]), at(source[2]).max(1), at(source[3]).max(1)).resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgb8()
}

/// `screencapture -l` of window `id`, cropped to `source` (window points of the `frame`-sized
/// window) and resized to `w`×`h`.
fn screencapture(window_id: u32, frame: [f64; 4], source: [f64; 4], (w, h): (u32, u32)) -> Result<Vec<u8>, String> {
    let path = std::env::temp_dir().join(format!("pandacode-computer-{}.png", uuid::Uuid::new_v4().simple()));
    let mut command = Command::new("/usr/sbin/screencapture");
    command.args(["-x", "-o", "-t", "png", &format!("-l{window_id}")]).arg(&path);
    let output = crate::workspace::run_process(command, "screencapture", 64 * 1024, Duration::from_secs(10));
    let bytes = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    let output = output?;
    if !output.status.success() {
        return Err(format!("screencapture failed: {}", String::from_utf8_lossy(&output.stderr.bytes).trim()));
    }
    let image = image::load_from_memory(&bytes.map_err(|e| format!("No screenshot was written: {e}"))?).map_err(|e| e.to_string())?;
    let resized = crop_resize(&image, frame[2], source, (w, h));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80).encode_image(&resized).map_err(|e| e.to_string())?;
    Ok(jpeg)
}

pub use sck::forget_content;

/// ScreenCaptureKit through the Objective-C runtime: the framework is loaded on first use
/// (PandaCode still runs on macOS 12) and `SCScreenshotManager` needs macOS 14.
mod sck {
    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
        AnyThread, Encoding, RefEncode,
    };
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImageCompressionFactor};
    use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::{
        ffi::CStr,
        sync::{mpsc, Mutex, OnceLock},
        time::{Duration, Instant},
    };

    /// Both callbacks together; the caller's thread waits, never the main thread.
    const TIMEOUT: Duration = Duration::from_millis(1500);
    const QUALITY: f64 = 0.7;

    /// An opaque CGImageRef.
    #[repr(C)]
    pub struct CGImage {
        _private: [u8; 0],
    }
    // SAFETY: CGImageRef is a pointer to the CGImage struct.
    unsafe impl RefEncode for CGImage {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

    /// An object handed from a completion queue to the waiting thread, which alone uses it.
    struct Handoff(Retained<AnyObject>);
    // SAFETY: ScreenCaptureKit's result objects are immutable once delivered.
    unsafe impl Send for Handoff {}

    fn class(name: &CStr) -> Result<&'static AnyClass, String> {
        AnyClass::get(name).ok_or_else(|| format!("{name:?} is unavailable."))
    }

    fn available() -> bool {
        static LOADED: OnceLock<bool> = OnceLock::new();
        *LOADED.get_or_init(|| {
            let path = c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit";
            // SAFETY: a system framework path; the handle is kept for the life of the process.
            let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
            !handle.is_null() && AnyClass::get(c"SCScreenshotManager").is_some()
        })
    }

    fn message(error: *mut NSError, what: &str) -> String {
        // SAFETY: a non-null NSError from the completion handler, alive for the call.
        unsafe { error.as_ref() }.map_or_else(|| format!("{what} failed."), |e| format!("{what}: {}", e.localizedDescription()))
    }

    /// The answer on `rx`, polled every `POLL` so a stop ends the wait early.
    fn wait<T>(rx: &mpsc::Receiver<Result<T, String>>, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<T, String> {
        const POLL: Duration = Duration::from_millis(50);
        loop {
            if stopped() {
                return Err("Stopped before ScreenCaptureKit answered.".into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left.min(POLL)) {
                Ok(answer) => return answer,
                Err(mpsc::RecvTimeoutError::Timeout) if !left.is_zero() => {}
                Err(_) => return Err("ScreenCaptureKit did not answer in time.".into()),
            }
        }
    }

    /// Listing shareable content costs tens of milliseconds; screenshots in a row reuse it.
    /// A window is always matched by its CGWindowID, and a miss lists again once.
    const CONTENT_TTL: Duration = Duration::from_secs(5);
    static CONTENT: Mutex<Option<(Instant, Handoff)>> = Mutex::new(None);

    /// Lets go of the cached list (`mac::forget_all`).
    pub fn forget_content() {
        CONTENT.lock().unwrap_or_else(|p| p.into_inner()).take();
    }

    /// The cached list, or a new one. The lock is not held while listing (up to the
    /// deadline): two callers that race both list, and the last to finish is kept.
    fn content(deadline: Instant, fresh: bool, stopped: &dyn Fn() -> bool) -> Result<Retained<AnyObject>, String> {
        let cached = || CONTENT.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, content)) = cached().as_ref().filter(|(at, _)| !fresh && at.elapsed() < CONTENT_TTL) {
            return Ok(content.0.clone());
        }
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |content: *mut AnyObject, error: *mut NSError| {
            // SAFETY: the handler's content is a valid object or nil; retain keeps it alive.
            let content = unsafe { Retained::retain(content) }.map(Handoff).ok_or_else(|| message(error, "Listing windows"));
            let _ = tx.send(content);
        });
        let shareable = class(c"SCShareableContent")?;
        // SAFETY: the documented class method and argument types.
        super::super::guarded(|| unsafe {
            let _: () = msg_send![shareable, getShareableContentExcludingDesktopWindows: true, onScreenWindowsOnly: false, completionHandler: &*done];
        })?;
        let content = wait(&rx, deadline, stopped)?.0;
        *cached() = Some((Instant::now(), Handoff(content.clone())));
        Ok(content)
    }

    /// The SCWindow whose CGWindowID is `id` in `content`.
    fn match_window(content: &AnyObject, id: u32) -> Result<Option<Retained<AnyObject>>, String> {
        // SAFETY: `windows` is an NSArray<SCWindow *>; `windowID` a CGWindowID (uint32_t).
        super::super::guarded(|| unsafe {
            let windows: Retained<NSArray<AnyObject>> = msg_send![content, windows];
            (0..windows.count()).map(|i| windows.objectAtIndex(i)).find(|w| {
                let window_id: u32 = msg_send![&**w, windowID];
                window_id == id
            })
        })
    }

    /// Window `id` from ScreenCaptureKit's own list; a cached list that misses it (the window
    /// is new) is listed again once.
    fn find_window(id: u32, deadline: Instant, stopped: &dyn Fn() -> bool) -> Result<Retained<AnyObject>, String> {
        if let Some(window) = match_window(&*content(deadline, false, stopped)?, id)? {
            return Ok(window);
        }
        match_window(&*content(deadline, true, stopped)?, id)?.ok_or_else(|| "ScreenCaptureKit cannot see this window.".into())
    }

    /// JPEG straight from the CGImage, on ScreenCaptureKit's queue (where an exception would
    /// otherwise end the app).
    fn jpeg(image: *mut CGImage, error: *mut NSError) -> Result<Vec<u8>, String> {
        super::super::guarded(|| encode(image, error)).and_then(|jpeg| jpeg)
    }
    fn encode(image: *mut CGImage, error: *mut NSError) -> Result<Vec<u8>, String> {
        if image.is_null() {
            return Err(message(error, "Capturing the window"));
        }
        // SAFETY: a valid CGImage for the duration of the completion handler.
        let rep: Option<Retained<NSBitmapImageRep>> = unsafe { msg_send![NSBitmapImageRep::alloc(), initWithCGImage: image] };
        let rep = rep.ok_or("The screenshot could not be read.")?;
        let quality = NSNumber::new_f64(QUALITY);
        let value: &AnyObject = &quality;
        // SAFETY: an AppKit constant.
        let properties = NSDictionary::from_slices(&[unsafe { NSImageCompressionFactor }], &[value]);
        // SAFETY: the properties are a valid image property dictionary.
        let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::JPEG, &properties) }.ok_or("The screenshot could not be encoded.")?;
        Ok(data.to_vec())
    }

    /// `source` (window points) of window `id` at exactly `width`×`height` pixels as JPEG,
    /// without its shadow or the cursor.
    pub fn capture(id: u32, source: [f64; 4], (width, height): (u32, u32), stopped: &dyn Fn() -> bool) -> Result<Vec<u8>, String> {
        if !available() {
            return Err("ScreenCaptureKit screenshots need macOS 14.".into());
        }
        // A zero size or empty rect would only reach ScreenCaptureKit as an exception.
        if width == 0 || height == 0 || !(source[2] > 0.0 && source[3] > 0.0) {
            return Err("The window has no visible area to capture.".into());
        }
        let deadline = Instant::now() + TIMEOUT;
        let window = find_window(id, deadline, stopped)?;
        let rect = CGRect { origin: CGPoint { x: source[0], y: source[1] }, size: CGSize { width: source[2], height: source[3] } };
        let (tx, rx) = mpsc::channel();
        let done = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
            let _ = tx.send(jpeg(image, error));
        });
        let (filters, configs, screenshots) = (class(c"SCContentFilter")?, class(c"SCStreamConfiguration")?, class(c"SCScreenshotManager")?);
        // SAFETY: documented initializers, setters and class method with matching types.
        let made = super::super::guarded(|| unsafe {
            let filter: Allocated<AnyObject> = msg_send![filters, alloc];
            // A nil filter or config (a window torn down mid-capture) must not panic: release builds abort.
            let filter: Option<Retained<AnyObject>> = msg_send![filter, initWithDesktopIndependentWindow: &*window];
            let config: Option<Retained<AnyObject>> = msg_send![configs, new];
            let (Some(filter), Some(config)) = (filter, config) else { return false };
            let _: () = msg_send![&*config, setWidth: width as usize];
            let _: () = msg_send![&*config, setHeight: height as usize];
            let _: () = msg_send![&*config, setSourceRect: rect];
            let _: () = msg_send![&*config, setShowsCursor: false];
            let _: () = msg_send![&*config, setIgnoreShadowsSingleWindow: true];
            let _: () = msg_send![screenshots, captureImageWithFilter: &*filter, configuration: &*config, completionHandler: &*done];
            true
        })?;
        if !made {
            return Err("ScreenCaptureKit could not set up a capture of this window".into());
        }
        wait(&rx, deadline, stopped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screencapture fallback crops a region of a window PNG at its density: a window
    /// 100x50 points, red on its left half, blue top right, green bottom right.
    #[test]
    fn the_screencapture_fallback_crops_the_region_at_the_capture_density() {
        let color = |x: u32, y: u32, density: u32| match (x < 50 * density, y < 25 * density) {
            (true, _) => image::Rgb([255, 0, 0]),
            (false, true) => image::Rgb([0, 0, 255]),
            (false, false) => image::Rgb([0, 255, 0]),
        };
        for density in [1, 2] {
            let window = image::RgbImage::from_fn(100 * density, 50 * density, |x, y| color(x, y, density));
            let mut png = Vec::new();
            image::DynamicImage::ImageRgb8(window).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            let image = image::load_from_memory(&png).unwrap();
            let only = |region: [f64; 4], size: (u32, u32), want: [u8; 3]| {
                let out = crop_resize(&image, 100.0, region, size);
                assert_eq!(out.dimensions(), size, "{density}x {region:?}");
                assert!(out.pixels().all(|p| p.0 == want), "{density}x {region:?}: every pixel from the region");
            };
            only([0.0, 0.0, 50.0, 50.0], (25, 25), [255, 0, 0]);
            only([50.0, 25.0, 50.0, 25.0], (40, 20), [0, 255, 0]);
            only([60.0, 0.0, 40.0, 25.0], (80, 50), [0, 0, 255]);
            // Past the window's edge: clamped to the capture, still the requested size.
            only([80.0, 30.0, 40.0, 40.0], (16, 8), [0, 255, 0]);
        }
    }

    #[test]
    fn pointer_events_go_to_the_window_under_the_point() {
        let main = Listed { id: 10, bounds: [100.0, 100.0, 800.0, 600.0], layer: 0 };
        let other = Listed { id: 11, bounds: [0.0, 0.0, 400.0, 300.0], layer: 0 };
        let popup = Listed { id: 12, bounds: [150.0, 150.0, 200.0, 300.0], layer: 101 };
        let ax = [100.5, 99.5, 800.0, 600.0];
        assert_eq!(window_for(&[other, main], ax, (500.0, 500.0)).map(|w| w.id), Some(10), "the AX window, though another is in front");
        assert_eq!(window_for(&[other, main], ax, (200.0, 200.0)).map(|w| w.id), Some(10), "the AX window wins where both hold the point");
        assert_eq!(window_for(&[popup, other, main], ax, (40.0, 40.0)).map(|w| w.id), Some(11), "outside it, the app's window there");
        assert_eq!(window_for(&[popup, main], [0.0; 4], (200.0, 200.0)).map(|w| w.id), Some(12), "a popup in front");
        assert_eq!(window_for(&[main], ax, (5000.0, 5.0)), None, "no window under the point");
        assert_eq!(window_for(&[], ax, (500.0, 500.0)), None);
        let menu = Listed { id: 13, bounds: [300.0, 300.0, 150.0, 200.0], layer: 101 };
        assert_eq!(window_for(&[menu, main], ax, (350.0, 350.0)).map(|w| w.id), Some(13), "a context menu over the main window takes the click");
        assert_eq!(window_for(&[menu, main], ax, (700.0, 650.0)).map(|w| w.id), Some(10), "the main window outside the menu");
    }

    #[test]
    fn screenshots_match_a_close_window_or_none() {
        let frame = [100.0, 100.0, 800.0, 600.0];
        assert_eq!(best_match([[0.0, 0.0, 300.0, 200.0], [101.0, 99.0, 800.0, 602.0]], frame), Some(1));
        assert_eq!(best_match([[0.0, 0.0, 300.0, 200.0]], frame), None, "another window of the app is not a match");
        assert_eq!(best_match([[100.0, 100.0, 800.0, 641.0]], frame), None, "past the distance limit");
        assert_eq!(best_match([], frame), None);
    }

    #[test]
    fn best_match_returns_none_on_a_tie() {
        let frame = [100.0, 100.0, 800.0, 600.0];
        assert_eq!(best_match([frame, frame], frame), None, "two same-frame windows: either could be wrong");
        assert_eq!(best_match([[101.0, 100.0, 800.0, 600.0], [100.0, 100.0, 800.0, 600.0]], frame), None, "two within the tolerance");
        assert_eq!(best_match([[0.0, 0.0, 10.0, 10.0], frame], frame), Some(1), "one close, one far");
    }

    #[test]
    fn regions_zoom_inside_the_window_only() {
        let frame = [50.0, 60.0, 1000.0, 800.0];
        let (source, size, scale) = plan(frame, None).unwrap();
        assert_eq!((source, size, scale), ([0.0, 0.0, 1000.0, 800.0], (1000, 800), 1.0));
        let (source, size, scale) = plan(frame, Some([10.0, 20.0, 200.0, 100.0])).unwrap();
        assert_eq!((source, size, scale), ([10.0, 20.0, 200.0, 100.0], (400, 200), 2.0), "small text is scaled up");
        let (_, size, _) = plan(frame, Some([0.0, 0.0, 1000.0, 400.0])).unwrap();
        assert_eq!(size, (1280, 512), "at most MAX_SIDE");
        for outside in [[-1.0, 0.0, 10.0, 10.0], [995.0, 0.0, 10.0, 10.0], [0.0, 0.0, 0.0, 10.0], [0.0, 790.0, 10.0, 20.0], [f64::NAN, 0.0, 1.0, 1.0]] {
            assert!(plan(frame, Some(outside)).is_err(), "{outside:?}");
        }
    }

    #[test]
    fn the_cursor_shows_only_over_the_visible_target() {
        let shown = |owner, layer, alpha, bounds| Shown { owner, window: Listed { id: owner as u32, bounds, layer }, alpha };
        let target = shown(10, 0, 1.0, [0.0, 0.0, 800.0, 600.0]);
        let other = shown(20, 0, 1.0, [400.0, 300.0, 400.0, 300.0]);
        let own = shown(99, 1000, 1.0, [0.0, 0.0, 2000.0, 2000.0]);
        let clear = shown(30, 25, 0.0, [0.0, 0.0, 2000.0, 2000.0]);
        let windows = [own, clear, other, target];
        assert_eq!(topmost_owner(&windows, (100.0, 100.0), 99), Some(10), "PandaCode's overlay and a transparent window are skipped");
        assert_eq!(topmost_owner(&windows, (500.0, 400.0), 99), Some(20), "another app covers the point");
        assert_eq!(topmost_owner(&windows, (1500.0, 1500.0), 99), None);
        let main = shown(99, 0, 1.0, [600.0, 0.0, 200.0, 200.0]);
        let windows = [own, clear, main, other, target];
        assert_eq!(drop_owner_with(&windows, (100.0, 100.0), 99), Some(10), "a drop passes through the agent cursor");
        assert_eq!(drop_owner_with(&windows, (500.0, 400.0), 99), Some(20), "another app covers the end point");
        assert_eq!(drop_owner_with(&windows, (700.0, 100.0), 99), Some(99), "PandaCode's own main window takes the drop");
    }
}
