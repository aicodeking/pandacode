//! One-off inputs the user adds to a message: images normalized into the PNG
//! attachment pipeline every harness accepts, documents reduced to bounded text,
//! and folders summarized as a listing. Paths arrive from native pickers, drops
//! and pastes in the trusted main webview; agents never address them directly.
use crate::workspace;
#[cfg(target_os = "macos")]
use crate::workspace::run_process;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{codecs::jpeg::JpegEncoder, DynamicImage, ImageFormat, ImageReader, Limits};
use serde::Serialize;
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[cfg(target_os = "macos")]
use std::process::Command;

const MAX_IMAGE_SOURCE: usize = 24 * 1024 * 1024;
/// What `providers::attachments::load` accepts per image.
const MAX_IMAGE_PNG: usize = 5 * 1024 * 1024;
const MAX_IMAGE_EDGE: u32 = 2048;
/// Largest edge any image may decode to; also bounds raw clipboard pixels.
const MAX_DECODE_EDGE: usize = 12_000;
/// Maximum decoded pixel buffer size (256 MiB); also bounds raw uncompressed
/// macOS clipboard TIFF payloads before copying or decoding.
const MAX_DECODED_BYTES: usize = 256 * 1024 * 1024;
/// Shared with project-file context blocks, so one message stays bounded.
pub const MAX_TEXT: usize = 32 * 1024;
const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
#[cfg(target_os = "macos")]
const EXTRACTOR_OUTPUT: usize = 12 * 1024 * 1024;
#[cfg(target_os = "macos")]
const EXTRACTOR_TIMEOUT: Duration = Duration::from_secs(30);
const LISTING_LINES: usize = 240;
const LISTING_DEPTH: usize = 3;
const LISTING_ENTRIES: usize = 20_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedImage {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Small JPEG data URL for the composer chip; never sent to a model.
    pub thumbnail: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentText {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub text: String,
    pub truncated: bool,
    pub method: &'static str,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    pub name: String,
    pub path: String,
    pub files: usize,
    pub folders: usize,
    pub listing: String,
    pub truncated: bool,
}

pub enum ImageSource {
    Path(PathBuf),
    Data { name: String, data_url: String },
}

fn file_name(path: &Path, fallback: &str) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback)
        .to_owned()
}

fn checked_file(path: &Path, max: u64, what: &str) -> Result<(File, u64), String> {
    if !path.is_absolute() {
        return Err(format!("Choose the {what} with the picker or drop it onto the message."));
    }
    let file = File::open(path).map_err(|_| format!("Could not open this {what}."))?;
    let metadata = file
        .metadata()
        .map_err(|_| format!("Could not read this {what}."))?;
    if !metadata.is_file() {
        return Err(format!("This is not a {what} file."));
    }
    if metadata.len() > max {
        return Err(format!("This {what} is larger than {} MB.", max / 1024 / 1024));
    }
    Ok((file, metadata.len()))
}

fn read_bounded(file: File, max: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err(format!("The file is larger than {} MB.", max / 1024 / 1024));
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> Result<(DynamicImage, ImageFormat), String> {
    let format = image::guess_format(bytes)
        .map_err(|_| "Choose a PNG, JPEG or WebP image. Screenshots and exports work well.")?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err("Choose a PNG, JPEG or WebP image. HEIC, GIF and SVG are not supported yet.".into());
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_EDGE as u32);
    limits.max_image_height = Some(MAX_DECODE_EDGE as u32);
    limits.max_alloc = Some(MAX_DECODED_BYTES as u64);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| "This image is damaged or too large to decode.".to_string())?;
    Ok((image, format))
}

fn encode_png(image: &DynamicImage, edge: u32) -> Result<Vec<u8>, String> {
    let scaled;
    let image = if image.width() > edge || image.height() > edge {
        scaled = image.thumbnail(edge, edge);
        &scaled
    } else {
        image
    };
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .map_err(|_| "Could not prepare this image.".to_string())?;
    Ok(bytes)
}

fn normalize_png(image: &DynamicImage, original_png: Option<&[u8]>) -> Result<Vec<u8>, String> {
    if let Some(bytes) = original_png {
        if bytes.len() <= MAX_IMAGE_PNG && image.width().max(image.height()) <= MAX_IMAGE_EDGE {
            return Ok(bytes.to_vec());
        }
    }
    let mut png = encode_png(image, MAX_IMAGE_EDGE)?;
    for edge in [1600, 1200] {
        if png.len() <= MAX_IMAGE_PNG {
            break;
        }
        png = encode_png(image, edge)?;
    }
    if png.len() > MAX_IMAGE_PNG {
        return Err("This image is too detailed to attach. Export it smaller and try again.".into());
    }
    Ok(png)
}

fn thumbnail(image: &DynamicImage) -> Result<String, String> {
    let small = image.thumbnail(320, 320).to_rgba8();
    // Composite onto white so transparent sketches stay readable in the chip.
    let rgb = image::RgbImage::from_fn(small.width(), small.height(), |x, y| {
        let p = small.get_pixel(x, y).0;
        let a = p[3] as u32;
        image::Rgb([
            ((p[0] as u32 * a + 255 * (255 - a)) / 255) as u8,
            ((p[1] as u32 * a + 255 * (255 - a)) / 255) as u8,
            ((p[2] as u32 * a + 255 * (255 - a)) / 255) as u8,
        ])
    });
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 72)
        .encode_image(&rgb)
        .map_err(|_| "Could not prepare this image.".to_string())?;
    Ok(format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes)))
}

/// Normalize any supported image into a PNG the attachment pipeline accepts and
/// store it beside browser screenshots, which share their IDs, limits and cleanup.
pub fn import_image(dir: &Path, source: ImageSource) -> Result<ImportedImage, String> {
    let allow_appkit_fallback = matches!(&source, ImageSource::Path(p) if is_clipboard_image_path(p));
    let path_hint = match &source {
        ImageSource::Path(p) => p.clone(),
        ImageSource::Data { .. } => PathBuf::new(),
    };
    let (name, bytes) = match source {
        ImageSource::Path(path) => {
            let (file, _) = checked_file(&path, MAX_IMAGE_SOURCE as u64, "image")?;
            (file_name(&path, "Image.png"), read_bounded(file, MAX_IMAGE_SOURCE)?)
        }
        ImageSource::Data { name, data_url } => {
            if data_url.len() > MAX_IMAGE_SOURCE * 4 / 3 + 128 {
                return Err("Each image must be 24 MB or smaller.".into());
            }
            let (prefix, data) = data_url.split_once(',').ok_or("Invalid image data.")?;
            if !matches!(
                prefix,
                "data:image/png;base64" | "data:image/jpeg;base64" | "data:image/webp;base64"
            ) {
                return Err("Choose a PNG, JPEG or WebP image.".into());
            }
            let bytes = STANDARD.decode(data).map_err(|_| "Invalid image data.")?;
            let name = name.trim();
            let name = if name.is_empty() || name.len() > 200 || name.chars().any(char::is_control) {
                "Image.png".to_owned()
            } else {
                name.to_owned()
            };
            (name, bytes)
        }
    };
    let (image, png) = match decode(&bytes) {
        Ok((image, format)) => {
            let png = normalize_png(&image, (format == ImageFormat::Png).then_some(bytes.as_slice()))?;
            (image, png)
        }
        Err(error) => {
            if !allow_appkit_fallback {
                return Err(error);
            }
            // Finder files the Rust decoders lack (HEIC, TIFF, GIF, BMP, AVIF) go through AppKit.
            // When AppKit also fails on one of those, its error is the accurate one; a PNG,
            // JPEG or WebP name keeps the Rust error (such as text saved as `notes.png`).
            let is_extra = cfg!(target_os = "macos") && is_macos_extra_image_path(&path_hint);
            let image = appkit_image(bytes).map_err(|appkit| if is_extra { appkit } else { error })?;
            let png = normalize_png(&image, None)?;
            (image, png)
        }
    };
    let (width, height) = (image.width(), image.height());
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let path = dir.join(format!("{id}.png"));
    std::fs::write(&path, &png).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(ImportedImage {
        id,
        name,
        width,
        height,
        thumbnail: thumbnail(&image)?,
    })
}

/// Hands `bytes` to AppKit as an `NSData` without copying them (sources run up to 24 MB).
/// The `NSData` owns the buffer and frees it through its deallocator block, so it stays
/// valid however long AppKit or ImageIO retain the data.
#[cfg(target_os = "macos")]
fn owned_nsdata(bytes: Vec<u8>) -> objc2::rc::Retained<objc2_foundation::NSData> {
    use objc2::AnyThread;
    use std::{ffi::c_void, ptr::NonNull};
    let boxed = bytes.into_boxed_slice();
    let len = boxed.len();
    if len == 0 {
        return objc2_foundation::NSData::new();
    }
    let raw = Box::into_raw(boxed) as *mut u8;
    let deallocator = block2::RcBlock::new(move |ptr: NonNull<c_void>, length: usize| {
        // SAFETY: `ptr`/`length` are exactly the `raw`/`len` of the box leaked below, and
        // NSData calls its deallocator once.
        unsafe {
            drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr.as_ptr() as *mut u8, length)));
        }
        #[cfg(test)]
        tests::OWNED_NSDATA_FREED.with(|freed| freed.set(freed.get() + length));
    });
    // SAFETY: `raw` is a non-null, live allocation of `len` bytes that nothing else
    // references; ownership passes to the NSData, which frees it via `deallocator`.
    unsafe {
        objc2_foundation::NSData::initWithBytesNoCopy_length_deallocator(
            objc2_foundation::NSData::alloc(),
            NonNull::new_unchecked(raw.cast()),
            len,
            Some(&deallocator),
        )
    }
}

#[cfg(target_os = "macos")]
fn appkit_image(bytes: Vec<u8>) -> Result<DynamicImage, String> {
    let (width, height, rgba) = decode_macos_bitmap_rgba(&owned_nsdata(bytes))?;
    image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .map(DynamicImage::ImageRgba8)
        .ok_or_else(|| "Could not prepare this image.".to_string())
}

#[cfg(not(target_os = "macos"))]
fn appkit_image(_bytes: Vec<u8>) -> Result<DynamicImage, String> {
    Err(String::new())
}

/// Finder image types only AppKit decodes (the Rust decoders cover PNG, JPEG and WebP).
fn is_macos_extra_image_path(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "heic" | "heif" | "tif" | "tiff" | "gif" | "bmp" | "avif"
    )
}

/// File extensions decoded as raster images when a Finder file URL is pasted.
/// Shared with `native_composer.rs` so non-raster files (such as `.svg` or `.pdf`)
/// never route into the image-paste path only to become a silent no-op.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn is_clipboard_image_path(path: &Path) -> bool {
    matches!(
        extension(path).as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
    )
}

/// Resolves every Finder file URL on `board`: `readObjectsForClasses:[NSURL]` first (all
/// items of a multi-file copy), falling back to the single `NSPasteboardTypeFileURL` string,
/// so `prompt_attachments` and `native_composer` never diverge on Finder image pastes.
#[cfg(target_os = "macos")]
pub(crate) fn clipboard_file_url_paths(board: &objc2_app_kit::NSPasteboard) -> Vec<PathBuf> {
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSPasteboardTypeFileURL;
    use objc2_foundation::NSURL;

    objc2::rc::autoreleasepool(|_| {
        // SAFETY: Documented NSPasteboard string/object reads for file URLs.
        unsafe {
            let board_obj = &*std::ptr::from_ref(board).cast::<AnyObject>();
            let paths: Vec<PathBuf> = file_paths_on(board_obj).into_iter().map(PathBuf::from).collect();
            if !paths.is_empty() {
                return paths;
            }
            board
                .stringForType(NSPasteboardTypeFileURL)
                .and_then(|raw| NSURL::URLWithString(&raw))
                .and_then(|url| url.filePathURL())
                .and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()))
                .into_iter()
                .collect()
        }
    })
}

/// The clipboard's image, if any, as raw base64 PNG bytes for the composer's paste
/// fallback: WebKitGTK (Linux) never exposes OS clipboard images as pasted files, and
/// on macOS the native AppKit composer routes image / Finder-image pastes through a
/// synthetic paste event that reads the clipboard here. Returns `Ok(None)` when the
/// clipboard is unavailable, inaccessible, empty, or holds no image; returns `Err`
/// when clipboard image data fails validation, size limits, or decoding. Read only on a paste.
#[cfg(target_os = "linux")]
pub fn clipboard_image() -> Result<Option<String>, String> {
    // Headless sessions or inaccessible clipboards stay a silent no-op paste.
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return Ok(None);
    };
    let shot = match clipboard.get_image() {
        Ok(shot) => shot,
        // Empty, text-only, unsupported, or inaccessible clipboards are silent no-ops.
        Err(
            arboard::Error::ContentNotAvailable
            | arboard::Error::ClipboardNotSupported
            | arboard::Error::ClipboardOccupied,
        ) => return Ok(None),
        Err(e) => return Err(format!("Could not read the clipboard image: {e}")),
    };
    clipboard_png(shot.width, shot.height, shot.bytes.into_owned())
}

#[cfg(target_os = "macos")]
pub fn clipboard_image() -> Result<Option<String>, String> {
    objc2::rc::autoreleasepool(|_| {
        let pasteboard = objc2_app_kit::NSPasteboard::generalPasteboard();
        clipboard_image_from_pasteboard(&pasteboard)
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn clipboard_image() -> Result<Option<String>, String> {
    Ok(None)
}

#[cfg(any(target_os = "macos", test))]
fn check_image_payload_len(len: usize, max_bytes: usize) -> Result<(), String> {
    if len > max_bytes {
        return Err(format!(
            "Each image must be {} MB or smaller.",
            max_bytes / 1024 / 1024
        ));
    }
    Ok(())
}

#[cfg_attr(not(any(target_os = "macos", target_os = "linux", test)), allow(dead_code))]
fn decoded_dimensions_within_limits(width: usize, height: usize) -> bool {
    width > 0
        && height > 0
        && width <= MAX_DECODE_EDGE
        && height <= MAX_DECODE_EDGE
        && width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(4))
            .is_some_and(|bytes| bytes <= MAX_DECODED_BYTES)
}

/// Source bitmap storage bound: the pixel limits plus `bits_per_pixel` (at least 4 bytes per
/// pixel), so 16-bit (64 bpp) and float HDR (128 bpp) sources stay within `MAX_DECODED_BYTES`.
#[cfg(any(target_os = "macos", test))]
fn decoded_bitmap_within_limits(width: usize, height: usize, bits_per_pixel: usize) -> bool {
    let bytes_per_pixel = bits_per_pixel.div_ceil(8).max(4);
    decoded_dimensions_within_limits(width, height)
        && width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
            .is_some_and(|bytes| bytes <= MAX_DECODED_BYTES)
}

/// AppKit reports `bitsPerPixel` per plane for planar reps, so take the larger of it and
/// `samples × bitsPerSample`; invalid or zero values fall back to 32.
#[cfg(any(target_os = "macos", test))]
fn effective_bits_per_pixel(bits_per_pixel: isize, samples_per_pixel: isize, bits_per_sample: isize) -> usize {
    let reported = usize::try_from(bits_per_pixel).unwrap_or(0);
    let planar = usize::try_from(samples_per_pixel)
        .ok()
        .zip(usize::try_from(bits_per_sample).ok())
        .and_then(|(samples, bits)| samples.checked_mul(bits))
        .unwrap_or(0);
    match reported.max(planar) {
        0 => 32,
        bits => bits,
    }
}

#[cfg(target_os = "macos")]
fn clipboard_image_from_pasteboard(
    pasteboard: &objc2_app_kit::NSPasteboard,
) -> Result<Option<String>, String> {
    use objc2_app_kit::{NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeTIFF};
    use objc2_foundation::NSArray;

    objc2::rc::autoreleasepool(|_| {
        // SAFETY: Documented NSPasteboard type queries and data reads.
        unsafe {
            let file_url_types = NSArray::from_slice(&[NSPasteboardTypeFileURL]);
            if pasteboard.availableTypeFromArray(&file_url_types).is_some() {
                let paths = clipboard_file_url_paths(pasteboard);
                return match paths.iter().find(|path| is_clipboard_image_path(path)) {
                    Some(path) => clipboard_image_from_path(path),
                    // Never fall through to Finder's TIFF file-icon representation.
                    None => Ok(None),
                };
            }
            let png = pasteboard.dataForType(NSPasteboardTypePNG);
            let png_len = png.as_ref().map_or(0, |data| data.len());
            // Only look up TIFF when PNG can't be used, so the common path stays a single read.
            let tiff = if png_len == 0 || png_len > MAX_IMAGE_SOURCE {
                pasteboard.dataForType(NSPasteboardTypeTIFF)
            } else {
                None
            };
            let tiff_len = tiff.as_ref().map_or(0, |data| data.len());
            match pasteboard_image_source(png_len, tiff_len)? {
                Some(PasteboardImage::Png) => {
                    if let Some(data) = png {
                        // SAFETY: `data` is an immutable NSData kept alive for this pool scope.
                        return match clipboard_png_rust(data.as_bytes_unchecked()) {
                            Ok(result) => result,
                            // Not PNG after all: AppKit reads the same NSData without a copy.
                            Err(_) => clipboard_image_from_appkit(&data),
                        };
                    }
                }
                Some(PasteboardImage::Tiff) => {
                    if let Some(data) = tiff {
                        return clipboard_image_from_tiff_data(&data);
                    }
                }
                None => {}
            }
            Ok(None)
        }
    })
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, PartialEq, Eq)]
enum PasteboardImage {
    Png,
    Tiff,
}

/// Picks the pasteboard representation to decode. A PNG over `MAX_IMAGE_SOURCE` falls back to
/// TIFF (uncompressed Retina/4K/5K captures, bounded by `MAX_DECODED_BYTES`) when one exists.
#[cfg(any(target_os = "macos", test))]
fn pasteboard_image_source(png_len: usize, tiff_len: usize) -> Result<Option<PasteboardImage>, String> {
    if png_len > 0 && (png_len <= MAX_IMAGE_SOURCE || tiff_len == 0) {
        check_image_payload_len(png_len, MAX_IMAGE_SOURCE)?;
        return Ok(Some(PasteboardImage::Png));
    }
    if tiff_len > 0 {
        check_image_payload_len(tiff_len, MAX_DECODED_BYTES)?;
        return Ok(Some(PasteboardImage::Tiff));
    }
    Ok(None)
}

#[cfg(any(target_os = "macos", test))]
fn clipboard_image_from_path(path: &Path) -> Result<Option<String>, String> {
    if !is_clipboard_image_path(path) {
        return Ok(None);
    }
    let (file, _) = checked_file(path, MAX_IMAGE_SOURCE as u64, "image")?;
    let bytes = read_bounded(file, MAX_IMAGE_SOURCE)?;
    clipboard_image_from_bytes(bytes)
}

#[cfg(any(target_os = "macos", test))]
fn clipboard_image_from_bytes(bytes: Vec<u8>) -> Result<Option<String>, String> {
    clipboard_image_from_bytes_with_limit(bytes, MAX_IMAGE_SOURCE)
}

/// Decodes pasteboard TIFF in place: the `NSData` is borrowed straight into AppKit (never
/// copied) and rendered directly to tightly packed sRGB RGBA8 without a PNG round-trip, then
/// PNG-encoded once by `clipboard_png`. Two bounds apply: the source's pixel storage
/// (accounting for `bitsPerPixel`) is capped at `MAX_DECODED_BYTES` (256 MiB), and the RGBA8
/// target and output buffers are scaled during drawing to `<= MAX_IMAGE_EDGE` (`<= 16 MiB` each).
#[cfg(target_os = "macos")]
fn clipboard_image_from_tiff_data(data: &objc2_foundation::NSData) -> Result<Option<String>, String> {
    if data.is_empty() {
        return Ok(None);
    }
    check_image_payload_len(data.len(), MAX_DECODED_BYTES)?;
    clipboard_image_from_appkit(data)
}

#[cfg(target_os = "macos")]
fn clipboard_image_from_appkit(data: &objc2_foundation::NSData) -> Result<Option<String>, String> {
    let (width, height, rgba) = decode_macos_bitmap_rgba(data)?;
    clipboard_png(width, height, rgba)
}

#[cfg(any(target_os = "macos", test))]
fn clipboard_image_from_bytes_with_limit(
    bytes: Vec<u8>,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    check_image_payload_len(bytes.len(), max_bytes)?;
    match clipboard_png_rust(&bytes) {
        Ok(result) => result,
        // Formats the Rust decoders lack (TIFF, HEIC, GIF, BMP…) go through AppKit.
        #[cfg(target_os = "macos")]
        Err(_) => clipboard_image_from_appkit(&owned_nsdata(bytes)),
        #[cfg(not(target_os = "macos"))]
        Err(error) => Err(error),
    }
}

/// Encodes a PNG, JPEG or WebP clipboard payload with the Rust decoders. The outer `Err`
/// means they cannot decode it, so the caller may try AppKit.
#[cfg(any(target_os = "macos", test))]
fn clipboard_png_rust(bytes: &[u8]) -> Result<Result<Option<String>, String>, String> {
    let (image, format) = decode(bytes)?;
    Ok(normalize_png(&image, (format == ImageFormat::Png).then_some(bytes))
        .map(|png| Some(STANDARD.encode(png))))
}

/// Decodes any AppKit-readable bitmap into tightly packed, straight-alpha sRGB RGBA8.
/// The source is drawn (copy compositing, exact pixel size, so Retina point sizes never
/// scale or clip) into an 8-bit premultiplied RGBA rep, which normalizes CMYK, grayscale,
/// 16-bit, wide-gamut, planar and padded-row sources; alpha is then unpremultiplied.
/// After `imageRepWithData` parses the source, `decoded_bitmap_within_limits` validates its
/// pixel dimensions and storage (`effective_bits_per_pixel`, so interleaved and planar 16-bit
/// and float HDR count fully) against `MAX_DECODED_BYTES` before PandaCode allocates its own
/// target and RGBA buffers. Sources larger than `MAX_IMAGE_EDGE` are scaled down during the
/// draw (aspect kept), so those buffers never exceed `MAX_IMAGE_EDGE² × 4` bytes (16 MiB) each.
#[cfg(target_os = "macos")]
fn decode_macos_bitmap_rgba(
    data: &objc2_foundation::NSData,
) -> Result<(usize, usize, Vec<u8>), String> {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, AnyThread};
    use objc2_app_kit::{
        NSBitmapFormat, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace,
        NSGraphicsContext, NSImageInterpolation,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    const DAMAGED: &str = "This image is damaged or too large to decode.";
    objc2::rc::autoreleasepool(|_| {
        let rep = NSBitmapImageRep::imageRepWithData(data).ok_or(DAMAGED)?;
        let (wide, high) = (rep.pixelsWide(), rep.pixelsHigh());
        let bits_per_pixel =
            effective_bits_per_pixel(rep.bitsPerPixel(), rep.samplesPerPixel(), rep.bitsPerSample());
        if wide <= 0
            || high <= 0
            || !decoded_bitmap_within_limits(wide as usize, high as usize, bits_per_pixel)
        {
            return Err(DAMAGED.into());
        }
        let (width, height) = (wide as usize, high as usize);
        let (out_w, out_h) = capped_dimensions(width, height, MAX_IMAGE_EDGE as usize);
        let scaled = (out_w, out_h) != (width, height);
        // SAFETY: Null planes ask AppKit to allocate a meshed 8-bit RGBA buffer it owns;
        // the color space constant is a valid NSColorSpaceName.
        let target = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                out_w as isize,
                out_h as isize,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                NSBitmapFormat::empty(),
                0,
                32,
            )
        }
        .ok_or("Could not prepare this image.")?;
        // SAFETY: NSColorSpace +sRGBColorSpace and -bitmapImageRepByRetaggingWithColorSpace:
        // are documented AppKit API; retagging keeps the buffer layout and only fixes the space.
        let target: Option<Retained<NSBitmapImageRep>> = unsafe {
            let srgb: Retained<AnyObject> = msg_send![class!(NSColorSpace), sRGBColorSpace];
            msg_send![&*target, bitmapImageRepByRetaggingWithColorSpace: &*srgb]
        };
        let target = target.ok_or("Could not prepare this image.")?;
        let row_bytes = usize::try_from(target.bytesPerRow()).map_err(|_| "Could not prepare this image.")?;
        let base = target.bitmapData();
        if base.is_null() || row_bytes < out_w * 4 {
            return Err("Could not prepare this image.".into());
        }
        // SAFETY: `base` points at `row_bytes * out_h` bytes owned by `target`.
        unsafe { std::ptr::write_bytes(base, 0, row_bytes * out_h) };
        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(out_w as f64, out_h as f64));
        target.setSize(rect.size);
        let context =
            NSGraphicsContext::graphicsContextWithBitmapImageRep(&target).ok_or("Could not prepare this image.")?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&context));
        context.setCompositingOperation(NSCompositingOperation::Copy);
        if scaled {
            context.setImageInterpolation(NSImageInterpolation::High);
        }
        // SAFETY: Zero `fromRect` draws the whole source; no hints dictionary.
        let drawn = unsafe {
            rep.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                rect,
                NSRect::ZERO,
                NSCompositingOperation::Copy,
                1.0,
                false,
                None,
            )
        };
        context.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
        if !drawn {
            return Err(DAMAGED.into());
        }
        let mut rgba = Vec::with_capacity(out_w * out_h * 4);
        for row in 0..out_h {
            // SAFETY: Each row starts inside the buffer and has at least `out_w * 4` bytes.
            let line = unsafe { std::slice::from_raw_parts(base.add(row * row_bytes), out_w * 4) };
            rgba.extend(line.as_chunks::<4>().0.iter().flat_map(unpremultiply));
        }
        Ok((out_w, out_h, rgba))
    })
}

/// Aspect-preserving size whose longest edge is at most `max_edge` (shorter edge at least 1).
#[cfg(target_os = "macos")]
fn capped_dimensions(width: usize, height: usize, max_edge: usize) -> (usize, usize) {
    if width <= max_edge && height <= max_edge {
        return (width, height);
    }
    if width >= height {
        (max_edge, (height * max_edge / width).max(1))
    } else {
        ((width * max_edge / height).max(1), max_edge)
    }
}

#[cfg(target_os = "macos")]
fn unpremultiply(pixel: &[u8; 4]) -> [u8; 4] {
    let alpha = u32::from(pixel[3]);
    let channel = |value: u8| match alpha {
        0 => 0,
        255 => value,
        _ => ((u32::from(value) * 255 + alpha / 2) / alpha).min(255) as u8,
    };
    [channel(pixel[0]), channel(pixel[1]), channel(pixel[2]), pixel[3]]
}

/// RGBA pixels straight off the clipboard, scaled to the attachment edge and
/// encoded as the PNG `import_image` accepts, so the paste stays inside its caps.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos", test)), allow(dead_code))]
fn clipboard_png(width: usize, height: usize, rgba: Vec<u8>) -> Result<Option<String>, String> {
    if width == 0 || height == 0 {
        return Ok(None);
    }
    // Same bound `decode` puts on any other image source.
    if !decoded_dimensions_within_limits(width, height) {
        return Err("This image is damaged or too large to decode.".into());
    }
    let rgba = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or("Could not read the clipboard image.")?;
    let png = normalize_png(&DynamicImage::ImageRgba8(rgba), None)?;
    Ok(Some(STANDARD.encode(png)))
}

/// A sent image or screenshot as a `data:` URL, so the transcript can show it again.
/// Only registry IDs are accepted; None when the capture was pruned or never existed.
pub fn image_data_url(dir: &Path, id: &str) -> Result<Option<String>, String> {
    if uuid::Uuid::parse_str(id).map(|parsed| parsed.to_string()) != Ok(id.to_owned()) {
        return Err("Invalid image.".into());
    }
    let path = dir.join(format!("{id}.png"));
    let Ok(metadata) = std::fs::symlink_metadata(&path) else { return Ok(None) };
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_PNG as u64 {
        return Ok(None);
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes))))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Decode the string literal that `mdimport -d3` prints for `kMDItemTextContent`:
/// C-style escapes plus `\Uxxxx` code units (surrogate pairs for astral characters).
pub(crate) fn spotlight_text(dump: &str) -> Option<String> {
    let marker = "kMDItemTextContent = \"";
    let start = dump.find(marker)? + marker.len();
    let mut chars = dump[start..].chars();
    let mut text = String::new();
    let mut high: Option<u16> = None;
    loop {
        // Running out of input before the closing quote means the dump was cut short.
        let (unit, ch) = match chars.next()? {
            '"' => break,
            '\\' => match chars.next()? {
                'n' => (None, Some('\n')),
                't' => (None, Some('\t')),
                'r' => (None, Some('\r')),
                'U' | 'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    match u16::from_str_radix(&hex, 16) {
                        Ok(unit) => (Some(unit), None),
                        Err(_) => (None, Some('\u{FFFD}')),
                    }
                }
                other => (None, Some(other)),
            },
            other => (None, Some(other)),
        };
        // UTF-16 units pair up; anything else flushes a dangling high surrogate.
        match (unit, ch) {
            (Some(unit @ 0xDC00..=0xDFFF), _) if high.is_some() => {
                let lead = high.take().unwrap() as u32;
                let code = 0x10000 + ((lead - 0xD800) << 10) + (unit as u32 - 0xDC00);
                text.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            }
            (Some(unit), _) => {
                if high.take().is_some() {
                    text.push('\u{FFFD}');
                }
                if (0xD800..=0xDBFF).contains(&unit) {
                    high = Some(unit);
                } else {
                    text.push(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'));
                }
            }
            (None, Some(ch)) => {
                if high.take().is_some() {
                    text.push('\u{FFFD}');
                }
                text.push(ch);
            }
            (None, None) => {}
        }
    }
    Some(text)
}

fn truncate_text(mut text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

fn looks_like_text(bytes: &[u8]) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // A read that stopped mid-character is still text; anything else is binary.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => return None,
    };
    let control = text
        .chars()
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{0C}'))
        .count();
    (control * 100 <= text.chars().count().max(1)).then_some(text)
}

#[cfg(target_os = "macos")]
fn extract_with(tool: &str, args: &[&str], path: &Path) -> Result<String, String> {
    let mut command = Command::new(tool);
    command.args(args).arg(path);
    let output = run_process(command, tool, EXTRACTOR_OUTPUT, EXTRACTOR_TIMEOUT)?;
    if !output.status.success() && output.stdout.bytes.is_empty() {
        return Err(format!(
            "Could not read this document with {tool}: {}",
            String::from_utf8_lossy(&output.stderr.bytes).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout.bytes).into_owned())
}

#[cfg(not(target_os = "macos"))]
fn extract_with(_tool: &str, _args: &[&str], _path: &Path) -> Result<String, String> {
    Err("Reading PDF and Office documents is available on macOS. Attach a text export instead.".into())
}

/// Reduce a document to bounded text. Plain text is read directly; Office and
/// rich-text formats go through `textutil`, everything else through Spotlight's
/// importers (`mdimport`), which cover PDF, iWork, EPUB and many more.
pub fn read_document(path: &Path) -> Result<DocumentText, String> {
    let (mut file, size) = checked_file(path, MAX_DOCUMENT_BYTES, "document")?;
    let name = file_name(path, "Document");
    let ext = extension(path);
    let mut cut = false;
    let (text, method) = match ext.as_str() {
        "doc" | "docx" | "rtf" | "rtfd" | "odt" | "wordml" | "webarchive" => (
            extract_with("/usr/bin/textutil", &["-convert", "txt", "-stdout"], path)?,
            "textutil",
        ),
        "pdf" | "pages" | "key" | "numbers" | "pptx" | "ppt" | "xlsx" | "xls" | "epub" => {
            (spotlight(path)?, "spotlight")
        }
        _ => {
            // Only the head is read: a text file beyond the budget is cut, not rejected.
            let mut head = Vec::new();
            (&mut file)
                .take(MAX_TEXT as u64 + 1)
                .read_to_end(&mut head)
                .map_err(|_| "Could not read this document.".to_string())?;
            cut = head.len() > MAX_TEXT;
            head.truncate(MAX_TEXT);
            match looks_like_text(&head) {
                Some(text) => (text, "text"),
                None => (spotlight(path)?, "spotlight"),
            }
        }
    };
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err("No readable text was found in this document. It may be scanned images only.".into());
    }
    let (text, truncated) = truncate_text(text, MAX_TEXT);
    Ok(DocumentText {
        name,
        path: path.to_string_lossy().into_owned(),
        size,
        text,
        truncated: truncated || cut,
        method,
    })
}

fn spotlight(path: &Path) -> Result<String, String> {
    let dump = extract_with("/usr/bin/mdimport", &["-t", "-d3"], path)?;
    spotlight_text(&dump).ok_or_else(|| {
        "No readable text was found in this document. It may be scanned images only.".into()
    })
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// A shallow, sorted tree of a folder: enough structure for a model to orient
/// itself, never a full walk. Build folders and version control are skipped.
pub fn describe_folder(path: &Path) -> Result<FolderSummary, String> {
    if !path.is_absolute() {
        return Err("Choose the folder with the picker or drop it onto the message.".into());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "Could not open this folder.")?;
    if !metadata.is_dir() {
        return Err("This is not a folder.".into());
    }
    let name = file_name(path, &path.to_string_lossy());
    let mut listing = Listing {
        lines: Vec::new(),
        files: 0,
        folders: 0,
        budget: LISTING_ENTRIES,
        truncated: false,
        deadline: Instant::now() + Duration::from_secs(2),
    };
    listing.walk(path, 0);
    Ok(FolderSummary {
        name,
        path: path.to_string_lossy().into_owned(),
        files: listing.files,
        folders: listing.folders,
        listing: listing.lines.join("\n"),
        truncated: listing.truncated,
    })
}

struct Listing {
    lines: Vec<String>,
    files: usize,
    folders: usize,
    budget: usize,
    truncated: bool,
    deadline: Instant,
}

impl Listing {
    fn walk(&mut self, dir: &Path, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<(String, bool)> = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let kind = entry.file_type().ok()?;
                let name = entry.file_name().to_str()?.to_owned();
                if kind.is_symlink()
                    || hidden(&name)
                    || workspace::excluded_entry(&name, kind.is_dir())
                {
                    return None;
                }
                (kind.is_dir() || kind.is_file()).then_some((name, kind.is_dir()))
            })
            .collect();
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
        });
        let indent = "  ".repeat(depth);
        for (index, (name, is_dir)) in entries.iter().enumerate() {
            if self.budget == 0 || Instant::now() >= self.deadline {
                self.truncated = true;
                return;
            }
            self.budget -= 1;
            if *is_dir {
                self.folders += 1;
            } else {
                self.files += 1;
            }
            if self.lines.len() >= LISTING_LINES {
                self.truncated = true;
                continue;
            }
            let remaining = entries.len() - index;
            if self.lines.len() + 1 == LISTING_LINES && remaining > 1 {
                self.lines.push(format!("{indent}… {remaining} more"));
                self.truncated = true;
                continue;
            }
            self.lines
                .push(format!("{indent}{name}{}", if *is_dir { "/" } else { "" }));
            if *is_dir && depth + 1 < LISTING_DEPTH {
                self.walk(&dir.join(name), depth + 1);
            } else if *is_dir {
                self.truncated = true;
            }
        }
    }
}

/// The files in the current drag. HTML5 drops carry no paths, but AppKit's shared drag
/// pasteboard still holds them when the drop event arrives.
#[cfg(target_os = "macos")]
pub fn dragged_file_paths() -> Vec<String> {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSString;
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        static NSPasteboardNameDrag: &'static NSString;
    }
    // SAFETY: a class method taking a valid NSString, returning a shared pasteboard.
    let board: Retained<AnyObject> = unsafe { msg_send![class!(NSPasteboard), pasteboardWithName: NSPasteboardNameDrag] };
    file_paths_on(&board)
}

#[cfg(not(target_os = "macos"))]
pub fn dragged_file_paths() -> Vec<String> {
    Vec::new()
}

#[cfg(target_os = "macos")]
fn file_paths_on(board: &objc2::runtime::AnyObject) -> Vec<String> {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSURL;
    // SAFETY: documented NSPasteboard and NSArray calls; asking for NSURL objects means
    // every returned item is an NSURL.
    unsafe {
        let classes: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObject: class!(NSURL)];
        let none: *const AnyObject = std::ptr::null();
        let items: Option<Retained<AnyObject>> = msg_send![board, readObjectsForClasses: &*classes, options: none];
        let Some(items) = items else { return Vec::new() };
        let count: usize = msg_send![&*items, count];
        (0..count)
            .filter_map(|index| {
                let url: Retained<NSURL> = msg_send![&*items, objectAtIndex: index];
                // `filePathURL` resolves the file reference URLs Finder publishes.
                Some(url.filePathURL()?.path()?.to_string())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn oversized_pasteboard_png_falls_back_to_tiff() {
        use super::{pasteboard_image_source, PasteboardImage, MAX_DECODED_BYTES, MAX_IMAGE_SOURCE};
        let big_png = MAX_IMAGE_SOURCE + 1;
        assert_eq!(pasteboard_image_source(1024, 4096), Ok(Some(PasteboardImage::Png)));
        assert_eq!(pasteboard_image_source(big_png, 64 << 20), Ok(Some(PasteboardImage::Tiff)));
        assert_eq!(pasteboard_image_source(0, 4096), Ok(Some(PasteboardImage::Tiff)));
        assert_eq!(pasteboard_image_source(0, 0), Ok(None));
        let err = pasteboard_image_source(big_png, 0).unwrap_err();
        assert_eq!(err, "Each image must be 24 MB or smaller.");
        assert!(pasteboard_image_source(big_png, MAX_DECODED_BYTES + 1).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn dragged_paths_keep_file_urls_and_skip_web_links() {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        use objc2_foundation::{NSString, NSURL};
        // SAFETY: a private pasteboard, written and read with documented calls.
        unsafe {
            let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
            let file = NSURL::fileURLWithPath(&NSString::from_str("/tmp/My Folder"));
            let web = NSURL::URLWithString(&NSString::from_str("https://example.com/page")).unwrap();
            let items: Retained<AnyObject> = msg_send![class!(NSMutableArray), array];
            let _: () = msg_send![&*items, addObject: &*file];
            let _: () = msg_send![&*items, addObject: &*web];
            let _: isize = msg_send![&*board, clearContents];
            let written: bool = msg_send![&*board, writeObjects: &*items];
            assert!(written);
            assert_eq!(super::file_paths_on(&board), ["/tmp/My Folder"]);
            let _: () = msg_send![&*board, releaseGlobally];
        }
    }

    use super::*;

    #[cfg(target_os = "macos")]
    thread_local! {
        /// Bytes `owned_nsdata` deallocators freed on this thread.
        pub(super) static OWNED_NSDATA_FREED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn owned_nsdata_keeps_exact_bytes_and_frees_them_on_drop() {
        let freed = || OWNED_NSDATA_FREED.with(std::cell::Cell::get);
        let before = freed();
        let bytes: Vec<u8> = (0..=255u8).cycle().take(4099).collect();
        let data = owned_nsdata(bytes.clone());
        // SAFETY: `data` is immutable and alive while the slice is read.
        assert_eq!(unsafe { data.as_bytes_unchecked() }, bytes.as_slice());
        assert_eq!(freed(), before, "the buffer lives as long as the NSData");
        drop(data);
        assert_eq!(freed(), before + 4099, "dropping the NSData frees the Rust buffer once");

        let empty = owned_nsdata(Vec::new());
        assert!(empty.is_empty());
        drop(empty);
        assert_eq!(freed(), before + 4099, "empty input never installs a deallocator");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn damaged_appkit_only_images_report_appkit_decode_errors() {
        let dir = temp_dir("broken-appkit");
        let heic = dir.join("broken.heic");
        std::fs::write(&heic, b"\0\0\0\x18ftypheic\0\0\0\0mif1heic-truncated").unwrap();
        let gif = dir.join("broken.gif");
        std::fs::write(&gif, b"GIF89a\x10\0\x10\0\x80\0\0\xff\xff\xff\0\0\0,\0\0").unwrap();
        for path in [heic, gif] {
            let err = import_image(&dir.join("captures"), ImageSource::Path(path.clone())).unwrap_err();
            assert_eq!(err, "This image is damaged or too large to decode.", "{path:?}");
            assert!(!err.contains("not supported yet"));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

    #[test]
    fn sent_images_are_read_back_by_registry_id_only() {
        let dir = temp_dir("sent-image");
        let id = uuid::Uuid::new_v4().to_string();
        std::fs::write(dir.join(format!("{id}.png")), [1, 2, 3]).unwrap();
        assert_eq!(image_data_url(&dir, &id).unwrap().as_deref(), Some("data:image/png;base64,AQID"));
        assert_eq!(image_data_url(&dir, &uuid::Uuid::new_v4().to_string()).unwrap(), None);
        assert!(image_data_url(&dir, "../secret").is_err());
        assert!(image_data_url(&dir, &id.to_uppercase()).is_err());
    }

    #[test]
    fn clipboard_image_becomes_base64_png() {
        use image::GenericImageView;
        let base64 = clipboard_png(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap().unwrap();
        let (image, format) = decode(&STANDARD.decode(base64).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn empty_clipboard_dimensions_are_ignored() {
        assert_eq!(clipboard_png(0, 0, Vec::new()).unwrap(), None);
    }

    #[test]
    fn clipboard_buffers_that_do_not_match_their_dimensions_are_refused() {
        assert!(clipboard_png(1, 2, vec![1, 2, 3, 4]).is_err());
        assert!(clipboard_png(12_001, 1, Vec::new()).is_err());
    }

    #[test]
    fn large_clipboard_images_are_scaled_to_the_attachment_edge() {
        let base64 = clipboard_png(4000, 10, vec![200; 4000 * 10 * 4]).unwrap().unwrap();
        let (image, _) = decode(&STANDARD.decode(base64).unwrap()).unwrap();
        assert_eq!(image.width(), MAX_IMAGE_EDGE);
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pandacode-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn imports_png_data_and_files_as_png_attachments_with_thumbnails() {
        let dir = temp_dir("images");
        let imported = import_image(
            &dir.join("captures"),
            ImageSource::Data { name: "Mockup.png".into(), data_url: format!("data:image/png;base64,{PNG}") },
        )
        .unwrap();
        assert_eq!((imported.width, imported.height, imported.name.as_str()), (1, 1, "Mockup.png"));
        assert!(imported.thumbnail.starts_with("data:image/jpeg;base64,"));
        let stored = dir.join("captures").join(format!("{}.png", imported.id));
        assert!(std::fs::read(&stored).unwrap().starts_with(b"\x89PNG"));
        uuid::Uuid::parse_str(&imported.id).unwrap();

        // A JPEG on disk is re-encoded as PNG so every harness receives the same format.
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 80)
            .encode_image(&image::RgbImage::from_pixel(3000, 40, image::Rgb([200, 30, 30])))
            .unwrap();
        let photo = dir.join("photo.jpg");
        std::fs::write(&photo, jpeg).unwrap();
        let imported = import_image(&dir.join("captures"), ImageSource::Path(photo)).unwrap();
        assert_eq!((imported.width, imported.height), (3000, 40));
        let bytes = std::fs::read(dir.join("captures").join(format!("{}.png", imported.id))).unwrap();
        let (decoded, format) = decode(&bytes).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert!(decoded.width() <= MAX_IMAGE_EDGE, "large sources are scaled to the pipeline's edge");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_non_images_relative_paths_and_foreign_data_urls() {
        let dir = temp_dir("bad-images");
        assert!(import_image(&dir, ImageSource::Path(PathBuf::from("relative.png"))).is_err());
        let text = dir.join("notes.png");
        std::fs::write(&text, b"not an image").unwrap();
        assert!(import_image(&dir, ImageSource::Path(text)).unwrap_err().contains("PNG, JPEG or WebP"));
        assert!(import_image(&dir, ImageSource::Data { name: "x".into(), data_url: "data:image/svg+xml;base64,PHN2Zy8+".into() }).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decodes_spotlight_string_literals() {
        let dump = "{\n    kMDItemContentType = \"com.adobe.pdf\";\n    kMDItemTextContent = \"Hello \\\"quoted\\\" caf\\U00e9 \\U2014 \\U2713\\nTab\\there \\\\ done \\Ud83d\\Ude00!\";\n    kMDItemTitle = \"x\";\n}";
        assert_eq!(spotlight_text(dump).unwrap(), "Hello \"quoted\" café — ✓\nTab\there \\ done 😀!");
        assert_eq!(spotlight_text("{ kMDItemTitle = \"x\"; }"), None);
        assert_eq!(spotlight_text("kMDItemTextContent = \"unterminated"), None);
    }

    #[test]
    fn reads_plain_text_documents_bounded_and_refuses_binary_without_an_extractor() {
        let dir = temp_dir("docs");
        let notes = dir.join("notes.md");
        std::fs::write(&notes, "# Plan\n\nShip it — with unicode ✓\n").unwrap();
        let document = read_document(&notes).unwrap();
        assert_eq!((document.method, document.truncated), ("text", false));
        assert_eq!(document.text, "# Plan\n\nShip it — with unicode ✓");
        assert_eq!(document.name, "notes.md");

        let big = dir.join("big.log");
        std::fs::write(&big, "x".repeat(MAX_TEXT + 500)).unwrap();
        let document = read_document(&big).unwrap();
        assert!(document.truncated);
        assert_eq!(document.text.len(), MAX_TEXT);

        assert!(read_document(Path::new("relative.txt")).is_err());
        assert!(read_document(&dir).is_err(), "folders are not documents");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn extracts_text_from_rich_text_and_spotlight_indexed_documents() {
        let dir = temp_dir("rich");
        let rtf = dir.join("brief.rtf");
        std::fs::write(&rtf, "{\\rtf1\\ansi Bold {\\b brief} text.}").unwrap();
        let document = read_document(&rtf).unwrap();
        assert_eq!(document.method, "textutil");
        assert!(document.text.contains("Bold brief text."), "{}", document.text);

        // A minimal PDF goes through Spotlight's PDF importer.
        let pdf = dir.join("brief.pdf");
        std::fs::write(&pdf, b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 144] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj\n4 0 obj << /Length 44 >> stream\nBT /F1 24 Tf 20 60 Td (Hello PandaCode) Tj ET\nendstream endobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n").unwrap();
        let document = read_document(&pdf).unwrap();
        assert_eq!(document.method, "spotlight");
        assert!(document.text.contains("Hello PandaCode"), "{}", document.text);

        // Binary data with no importer is refused rather than pasted as garbage.
        let blob = dir.join("page.unknownext");
        std::fs::write(&blob, b"\x00\x01binary prefix").unwrap();
        let error = read_document(&blob).unwrap_err();
        assert!(error.contains("No readable text") || error.contains("Could not read"), "{error}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn describes_folders_as_a_shallow_sorted_tree_skipping_build_output() {
        let dir = temp_dir("folder");
        std::fs::create_dir_all(dir.join("src/components/deep/deeper")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        std::fs::write(dir.join("src/main.ts"), "").unwrap();
        std::fs::write(dir.join("src/components/Button.tsx"), "").unwrap();
        std::fs::write(dir.join("src/components/deep/x.ts"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let summary = describe_folder(&dir).unwrap();
        assert_eq!(
            summary.listing,
            "src/\n  components/\n    deep/\n    Button.tsx\n  main.ts\nREADME.md"
        );
        assert_eq!((summary.files, summary.folders), (3, 3));
        assert!(summary.truncated, "a folder below the depth limit marks the listing partial");
        assert!(!summary.listing.contains("node_modules") && !summary.listing.contains(".git"));
        assert!(describe_folder(&dir.join("README.md")).is_err());
        assert!(describe_folder(Path::new("relative")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn listing_stops_at_the_line_budget_with_a_remainder_note() {
        let dir = temp_dir("wide");
        for index in 0..(LISTING_LINES + 20) {
            std::fs::write(dir.join(format!("file-{index:04}.txt")), "").unwrap();
        }
        let summary = describe_folder(&dir).unwrap();
        assert!(summary.truncated);
        assert_eq!(summary.listing.lines().count(), LISTING_LINES);
        assert!(summary.listing.lines().last().unwrap().starts_with("… 21 more"));
        assert_eq!(summary.files, LISTING_LINES + 20, "counts continue past the printed lines");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_bytes_decode_scale_and_reject_oversized_or_invalid_data() {
        use image::GenericImageView;

        assert_eq!(clipboard_image_from_bytes(Vec::new()).unwrap(), None);
        assert!(clipboard_image_from_bytes(b"not an image".to_vec()).is_err());
        assert!(clipboard_image_from_bytes(vec![0u8; MAX_IMAGE_SOURCE + 1]).is_err());

        // Small PNG passes through as raw base64 PNG without a data: prefix.
        let png_bytes = STANDARD.decode(PNG).unwrap();
        let encoded = clipboard_image_from_bytes(png_bytes.clone()).unwrap().unwrap();
        assert!(!encoded.starts_with("data:"));
        let (decoded, format) = decode(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((decoded.width(), decoded.height()), (1, 1));

        // Oversized PNG is scaled down to MAX_IMAGE_EDGE.
        let wide = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            3200,
            24,
            image::Rgba([40, 120, 220, 255]),
        ));
        let mut wide_png = Vec::new();
        wide.write_to(&mut Cursor::new(&mut wide_png), ImageFormat::Png).unwrap();
        let encoded = clipboard_image_from_bytes(wide_png.clone()).unwrap().unwrap();
        let (decoded, format) = decode(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(decoded.width(), MAX_IMAGE_EDGE);
        assert_eq!(decoded.get_pixel(0, 0).0, [40, 120, 220, 255]);
    }

    #[test]
    fn clipboard_file_paths_decode_supported_images_and_skip_non_raster_files() {
        let dir = temp_dir("clipboard-paths");
        let png_path = dir.join("shot.PNG");
        std::fs::write(&png_path, STANDARD.decode(PNG).unwrap()).unwrap();
        let encoded = clipboard_image_from_path(&png_path).unwrap().unwrap();
        let (decoded, format) = decode(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((decoded.width(), decoded.height()), (1, 1));

        // Non-image files and non-raster SVGs return None so Finder icons are never attached.
        for name in ["spec.pdf", "notes.md", "app.ts", "diagram.svg", "noext"] {
            let path = dir.join(name);
            std::fs::write(&path, b"payload").unwrap();
            assert_eq!(clipboard_image_from_path(&path).unwrap(), None, "{name}");
        }

        // Every supported raster extension is recognized case-insensitively.
        for ext in ["png", "JPG", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif"]
        {
            assert!(is_clipboard_image_path(Path::new(&format!("/tmp/sample.{ext}"))), "{ext}");
        }
        assert!(!is_clipboard_image_path(Path::new("/tmp/vector.svg")));
        assert!(!is_clipboard_image_path(Path::new("/tmp/doc.pdf")));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_pasteboard_handles_tiff_screenshots_png_and_finder_file_urls() {
        use objc2_app_kit::{
            NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypeFileURL,
            NSPasteboardTypePNG, NSPasteboardTypeTIFF,
        };
        use objc2_foundation::{NSData, NSDictionary, NSString, NSURL};

        let dir = temp_dir("macos-pasteboard");
        let make_tiff = |width: u32, height: u32, color: [u8; 4]| -> Vec<u8> {
            let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                width,
                height,
                image::Rgba(color),
            ));
            let mut png = Vec::new();
            img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
            let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).unwrap();
            let props = NSDictionary::new();
            // SAFETY: Empty properties dictionary; TIFF representation returns NSData.
            let tiff = unsafe {
                rep.representationUsingType_properties(NSBitmapImageFileType::TIFF, &props)
            }
            .unwrap();
            tiff.to_vec()
        };

        // 1. Direct TIFF bytes (macOS screenshot format) convert to base64 PNG.
        let tiff_bytes = make_tiff(16, 12, [10, 200, 30, 255]);
        let encoded = clipboard_image_from_bytes(tiff_bytes.clone()).unwrap().unwrap();
        let (decoded, format) = decode(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((decoded.width(), decoded.height()), (16, 12));

        // 2. Private pasteboard tests (never touches the user's generalPasteboard).
        let board = NSPasteboard::pasteboardWithUniqueName();
        unsafe {
            // Raw TIFF screenshot on pasteboard -> base64 PNG.
            board.clearContents();
            assert!(board.setData_forType(Some(&NSData::with_bytes(&tiff_bytes)), NSPasteboardTypeTIFF));
            let shot = clipboard_image_from_pasteboard(&board).unwrap().unwrap();
            let (decoded, _) = decode(&STANDARD.decode(shot).unwrap()).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (16, 12));

            // Raw PNG on pasteboard -> base64 PNG.
            board.clearContents();
            let png_bytes = STANDARD.decode(PNG).unwrap();
            assert!(board.setData_forType(Some(&NSData::with_bytes(&png_bytes)), NSPasteboardTypePNG));
            let pasted = clipboard_image_from_pasteboard(&board).unwrap().unwrap();
            let (decoded, _) = decode(&STANDARD.decode(pasted).unwrap()).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (1, 1));

            // Non-image Finder file (FileURL + TIFF icon) -> Ok(None), never attaches TIFF icon.
            let pdf_path = dir.join("spec.pdf");
            std::fs::write(&pdf_path, b"%PDF-1.4").unwrap();
            let pdf_url = NSURL::fileURLWithPath(&NSString::from_str(pdf_path.to_str().unwrap()));
            board.clearContents();
            assert!(board.setString_forType(&pdf_url.absoluteString().unwrap(), NSPasteboardTypeFileURL));
            assert!(board.setData_forType(Some(&NSData::with_bytes(&tiff_bytes)), NSPasteboardTypeTIFF));
            assert_eq!(clipboard_image_from_pasteboard(&board).unwrap(), None);

            // Image Finder file (FileURL + small TIFF icon) -> reads full-res file from disk, not icon.
            let full_res = dir.join("full.png");
            let full_img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                64,
                48,
                image::Rgba([255, 80, 0, 255]),
            ));
            full_img.save_with_format(&full_res, ImageFormat::Png).unwrap();
            let full_url = NSURL::fileURLWithPath(&NSString::from_str(full_res.to_str().unwrap()));
            board.clearContents();
            assert!(board.setString_forType(&full_url.absoluteString().unwrap(), NSPasteboardTypeFileURL));
            assert!(board.setData_forType(Some(&NSData::with_bytes(&tiff_bytes)), NSPasteboardTypeTIFF));
            let pasted = clipboard_image_from_pasteboard(&board).unwrap().unwrap();
            let (decoded, _) = decode(&STANDARD.decode(pasted).unwrap()).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (64, 48));

            let _: () = objc2::msg_send![&*board, releaseGlobally];
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_tiff_decode_is_bounded_to_max_image_edge() {
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
        use objc2_foundation::{NSData, NSDictionary, NSSize};

        let tiff = |width: u32, height: u32, retina: bool| {
            let source = image::RgbaImage::from_pixel(width, height, image::Rgba([40, 80, 120, 255]));
            let mut png = Vec::new();
            DynamicImage::ImageRgba8(source).write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
            let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).unwrap();
            if retina {
                rep.setSize(NSSize::new(f64::from(width) / 2.0, f64::from(height) / 2.0));
            }
            // SAFETY: Empty properties dictionary; TIFF representation returns NSData.
            unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::TIFF, &NSDictionary::new()) }
                .unwrap()
        };
        let (w, h, rgba) = decode_macos_bitmap_rgba(&tiff(3000, 1500, false)).unwrap();
        assert_eq!((w, h), (2048, 1024));
        assert_eq!(rgba.len(), 2048 * 1024 * 4);
        assert_eq!(&rgba[..4], &[40, 80, 120, 255]);
        let (w, h, rgba) = decode_macos_bitmap_rgba(&tiff(4, 2, true)).unwrap();
        assert_eq!((w, h, rgba.len()), (4, 2, 32));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_tiff_decodes_directly_to_exact_rgba_at_full_retina_pixel_size() {
        use image::GenericImageView;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
        use objc2_foundation::{NSData, NSDictionary, NSSize};

        // 4x2: opaque red, 50% green, fully transparent, opaque blue on row 0.
        let pixels = [
            [255, 0, 0, 255],
            [0, 255, 0, 128],
            [0, 0, 0, 0],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
            [12, 34, 56, 255],
            [200, 100, 50, 64],
            [0, 0, 0, 255],
        ];
        let source = image::RgbaImage::from_fn(4, 2, |x, y| image::Rgba(pixels[(y * 4 + x) as usize]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(source)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).unwrap();
        // Retina: point size is half the pixel size.
        rep.setSize(NSSize::new(2.0, 1.0));
        let props = NSDictionary::new();
        // SAFETY: Empty properties dictionary; TIFF representation returns NSData.
        let tiff = unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::TIFF, &props)
        }
        .unwrap();
        assert!(NSBitmapImageRep::imageRepWithData(&tiff).unwrap().size().width == 2.0);

        let encoded = clipboard_image_from_tiff_data(&tiff).unwrap().unwrap();
        let (decoded, format) = decode(&STANDARD.decode(encoded).unwrap()).unwrap();
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((decoded.width(), decoded.height()), (4, 2));
        for (index, expected) in pixels.iter().enumerate() {
            let (x, y) = (index as u32 % 4, index as u32 / 4);
            let actual = decoded.get_pixel(x, y).0;
            assert_eq!(actual[3], expected[3], "alpha at {x},{y}: {actual:?}");
            for channel in 0..3 {
                let diff = (i16::from(actual[channel]) - i16::from(expected[channel])).abs();
                assert!(diff <= 2, "pixel {x},{y}: {actual:?} vs {expected:?}");
            }
        }
        assert_eq!(clipboard_image_from_tiff_data(&NSData::new()).unwrap(), None);
        assert!(clipboard_image_from_tiff_data(&NSData::with_bytes(b"corrupt")).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unpremultiply_restores_straight_alpha() {
        assert_eq!(unpremultiply(&[0, 128, 0, 128]), [0, 255, 0, 128]);
        assert_eq!(unpremultiply(&[9, 9, 9, 0]), [0, 0, 0, 0]);
        assert_eq!(unpremultiply(&[10, 20, 30, 255]), [10, 20, 30, 255]);
        assert_eq!(unpremultiply(&[200, 0, 0, 100]), [255, 0, 0, 100]);
    }

    #[test]
    fn effective_bits_per_pixel_counts_planar_storage() {
        use super::effective_bits_per_pixel as bpp;
        assert_eq!(bpp(32, 4, 8), 32);
        assert_eq!(bpp(16, 4, 16), 64);
        assert_eq!(bpp(32, 4, 32), 128);
        assert_eq!(bpp(0, 0, 0), 32);
        assert_eq!(bpp(-1, 4, 8), 32);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn imports_tiff_and_bmp_files_through_appkit() {
        let dir = temp_dir("appkit-files");
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = (40u32, 30u32);
        // Uncompressed 8-bit grayscale TIFF: header, 8-entry IFD, then the pixels.
        let mut tiff = b"II*\0\x08\0\0\0\x08\0".to_vec();
        for (tag, kind, value) in [
            (256u16, 3u16, w), (257, 3, h), (258, 3, 8), (259, 3, 1),
            (262, 3, 1), (273, 4, 110), (277, 3, 1), (279, 4, w * h),
        ] {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(1u32.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }
        tiff.extend(0u32.to_le_bytes());
        tiff.resize(110 + (w * h) as usize, 128);
        // 24-bit bottom-up BMP; 40 px × 3 B rows are already 4-byte aligned.
        let pixels = w * h * 3;
        let mut bmp = b"BM".to_vec();
        for v in [54 + pixels, 0, 54, 40, w, h] {
            bmp.extend(v.to_le_bytes());
        }
        bmp.extend(1u16.to_le_bytes());
        bmp.extend(24u16.to_le_bytes());
        for v in [0u32, pixels, 2835, 2835, 0, 0] {
            bmp.extend(v.to_le_bytes());
        }
        bmp.resize(54 + pixels as usize, 90);
        for (name, bytes) in [("scan.tiff", tiff), ("icon.bmp", bmp)] {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            let imported = import_image(&dir.join("captures"), ImageSource::Path(path)).unwrap();
            assert_eq!(imported.name, name);
            assert_eq!((imported.width, imported.height), (40, 30));
            assert!(imported.thumbnail.starts_with("data:image/jpeg;base64,"));
            let png = std::fs::read(dir.join("captures").join(format!("{}.png", imported.id))).unwrap();
            assert_eq!(decode(&png).unwrap().1, ImageFormat::Png);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decoded_bitmap_limits_account_for_bits_per_pixel() {
        use super::decoded_bitmap_within_limits as fits;
        // 8192² × 4 B = 256 MiB: fits at 8-bit RGBA (and below 32 bpp, floored to 4 B/px).
        assert!(fits(8192, 8192, 32));
        assert!(fits(8192, 8192, 24));
        // 16-bit RGBA (64 bpp) doubles storage: 8192 × 4096 fits, 8192² does not.
        assert!(!fits(8192, 8192, 64));
        assert!(fits(8192, 4096, 64));
        assert!(!fits(8192, 4097, 64));
        // Float HDR (128 bpp): 4096² × 16 B = 256 MiB fits, one more row does not.
        assert!(fits(4096, 4096, 128));
        assert!(!fits(4096, 4097, 128));
        assert!(!fits(0, 1, 32));
    }

    #[test]
    fn clipboard_payload_and_decoded_dimension_caps_reject_before_decoding() {
        // Pre-copy payload length check rejects oversized PNG (>24 MiB) and TIFF (>256 MiB)
        // with user-facing errors without allocating or decoding.
        assert!(check_image_payload_len(MAX_IMAGE_SOURCE, MAX_IMAGE_SOURCE).is_ok());
        assert!(
            check_image_payload_len(MAX_IMAGE_SOURCE + 1, MAX_IMAGE_SOURCE)
                .unwrap_err()
                .contains("24 MB")
        );
        assert!(check_image_payload_len(MAX_DECODED_BYTES, MAX_DECODED_BYTES).is_ok());
        assert!(
            check_image_payload_len(MAX_DECODED_BYTES + 1, MAX_DECODED_BYTES)
                .unwrap_err()
                .contains("256 MB")
        );

        // Size limit is enforced before decoding: non-image bytes above limit yield size error.
        let err = clipboard_image_from_bytes_with_limit(b"not-an-image-payload".to_vec(), 8).unwrap_err();
        assert!(err.contains("MB or smaller"), "{err}");

        // Pixel dimension checks allow Retina/4K/5K but reject >MAX_DECODE_EDGE or >MAX_DECODED_BYTES.
        assert!(decoded_dimensions_within_limits(3456, 2234)); // MacBook Pro 16" Retina
        assert!(decoded_dimensions_within_limits(3840, 2160)); // 4K
        assert!(decoded_dimensions_within_limits(5120, 2880)); // 5K
        assert!(decoded_dimensions_within_limits(MAX_DECODE_EDGE, 1));
        assert!(!decoded_dimensions_within_limits(0, 100));
        assert!(!decoded_dimensions_within_limits(100, 0));
        assert!(!decoded_dimensions_within_limits(MAX_DECODE_EDGE + 1, 1));
        assert!(!decoded_dimensions_within_limits(1, MAX_DECODE_EDGE + 1));
        // 10_000 x 10_000 x 4 = 400 MB > 256 MiB even though both edges <= 12_000.
        assert!(!decoded_dimensions_within_limits(10_000, 10_000));
        assert!(clipboard_png(10_000, 10_000, Vec::new()).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_pasteboard_accepts_large_uncompressed_tiff_and_falls_through_empty_png() {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        use objc2_app_kit::{
            NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardTypeFileURL,
            NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
        };
        use objc2_foundation::{NSData, NSDictionary, NSString, NSURL};

        let dir = temp_dir("macos-tiff-and-url");
        let make_tiff = |width: u32, height: u32, color: [u8; 4]| -> Vec<u8> {
            let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                width,
                height,
                image::Rgba(color),
            ));
            let mut png = Vec::new();
            img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png).unwrap();
            let rep = NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).unwrap();
            let props = NSDictionary::new();
            // SAFETY: Empty properties dictionary; TIFF representation returns NSData.
            let tiff = unsafe {
                rep.representationUsingType_properties(NSBitmapImageFileType::TIFF, &props)
            }
            .unwrap();
            tiff.to_vec()
        };

        let board = NSPasteboard::pasteboardWithUniqueName();
        // SAFETY: Private pasteboard written and read with documented AppKit APIs.
        unsafe {
            // 1. Uncompressed Retina-sized TIFF > 24 MiB (2600x2600x4 ≈ 25.8 MiB) is accepted
            //    and normalized to <= MAX_IMAGE_EDGE and <= MAX_IMAGE_PNG.
            let large_tiff = make_tiff(2600, 2600, [30, 90, 210, 255]);
            assert!(
                large_tiff.len() > MAX_IMAGE_SOURCE,
                "expected uncompressed TIFF > 24 MiB, got {} bytes",
                large_tiff.len()
            );
            assert!(large_tiff.len() <= MAX_DECODED_BYTES);
            board.clearContents();
            assert!(board.setData_forType(Some(&NSData::with_bytes(&large_tiff)), NSPasteboardTypeTIFF));
            let encoded = clipboard_image_from_pasteboard(&board).unwrap().unwrap();
            let png_bytes = STANDARD.decode(&encoded).unwrap();
            assert!(png_bytes.len() <= MAX_IMAGE_PNG);
            let (decoded, format) = decode(&png_bytes).unwrap();
            assert_eq!(format, ImageFormat::Png);
            assert_eq!((decoded.width(), decoded.height()), (MAX_IMAGE_EDGE, MAX_IMAGE_EDGE));

            // 2. Empty (0-byte) PNG payload falls through to valid TIFF payload.
            let small_tiff = make_tiff(20, 10, [15, 220, 90, 255]);
            board.clearContents();
            assert!(board.setData_forType(Some(&NSData::new()), NSPasteboardTypePNG));
            assert!(board.setData_forType(Some(&NSData::with_bytes(&small_tiff)), NSPasteboardTypeTIFF));
            let encoded = clipboard_image_from_pasteboard(&board).unwrap().unwrap();
            let (decoded, format) = decode(&STANDARD.decode(&encoded).unwrap()).unwrap();
            assert_eq!(format, ImageFormat::Png);
            assert_eq!((decoded.width(), decoded.height()), (20, 10));

            // 3. Empty (0-byte) PNG and empty TIFF -> Ok(None); text-only clipboard -> Ok(None).
            board.clearContents();
            assert!(board.setData_forType(Some(&NSData::new()), NSPasteboardTypePNG));
            assert!(board.setData_forType(Some(&NSData::new()), NSPasteboardTypeTIFF));
            assert_eq!(clipboard_image_from_pasteboard(&board).unwrap(), None);

            board.clearContents();
            assert!(board.setString_forType(&NSString::from_str("plain text"), NSPasteboardTypeString));
            assert_eq!(clipboard_image_from_pasteboard(&board).unwrap(), None);

            // 4. Corrupt TIFF / corrupt Finder image FileURL return Err (not Ok(None)).
            board.clearContents();
            assert!(board.setData_forType(Some(&NSData::with_bytes(b"corrupt-tiff")), NSPasteboardTypeTIFF));
            assert!(clipboard_image_from_pasteboard(&board).is_err());

            let broken_png = dir.join("broken.png");
            std::fs::write(&broken_png, b"not a valid png").unwrap();
            let broken_url = NSURL::fileURLWithPath(&NSString::from_str(broken_png.to_str().unwrap()));
            board.clearContents();
            assert!(board.setString_forType(&broken_url.absoluteString().unwrap(), NSPasteboardTypeFileURL));
            assert!(clipboard_image_from_pasteboard(&board).is_err());

            // 5. Shared clipboard_file_url_paths resolves both stringForType and writeObjects([NSURL])
            //    and ignores web URLs / plain text.
            let sample = dir.join("sample.png");
            std::fs::write(&sample, STANDARD.decode(PNG).unwrap()).unwrap();
            let sample_url = NSURL::fileURLWithPath(&NSString::from_str(sample.to_str().unwrap()));

            board.clearContents();
            assert!(board.setString_forType(&sample_url.absoluteString().unwrap(), NSPasteboardTypeFileURL));
            assert_eq!(clipboard_file_url_paths(&board), vec![sample.clone()]);

            board.clearContents();
            let items: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObject: &*sample_url];
            let written: bool = msg_send![&*board, writeObjects: &*items];
            assert!(written);
            assert_eq!(clipboard_file_url_paths(&board), vec![sample.clone()]);

            board.clearContents();
            let web_url = NSURL::URLWithString(&NSString::from_str("https://example.com/x.png")).unwrap();
            let items: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObject: &*web_url];
            let written: bool = msg_send![&*board, writeObjects: &*items];
            assert!(written);
            assert!(clipboard_file_url_paths(&board).is_empty());

            let _: () = msg_send![&*board, releaseGlobally];
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
