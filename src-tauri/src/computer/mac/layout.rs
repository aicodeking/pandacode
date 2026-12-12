//! The current keyboard layout as characters by key code (`UCKeyTranslate` over codes
//! 0..127, with and without Command), cached per layout id and keyboard type. Text Input
//! Sources answer only on the main thread (macOS 14 asserts it), so the read runs there; one
//! that cannot be made in time gives `Layout::unreadable()`, and character chords are refused.
//! Unit tests use the pure US fallback (`actions::layout`), so only `printable` runs there.
#![cfg_attr(test, allow(dead_code))]
use std::{
    ffi::{c_char, c_void},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

use crate::computer::actions::{Layout, CODES};

type CFTypeRef = *const c_void;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> CFTypeRef;
    fn TISGetInputSourceProperty(source: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    static kTISPropertyUnicodeKeyLayoutData: CFTypeRef;
    static kTISPropertyInputSourceID: CFTypeRef;
    fn LMGetKbdType() -> u8;
    #[allow(clippy::too_many_arguments)]
    fn UCKeyTranslate(layout: *const c_void, code: u16, action: u16, modifiers: u32, keyboard: u32, options: u32, dead_keys: *mut u32, max: usize, len: *mut usize, chars: *mut u16) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFStringGetCString(string: CFTypeRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFRelease(object: CFTypeRef);
}

extern "C" {
    static _dispatch_main_q: u8;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn pthread_main_np() -> i32;
}

const KEY_DOWN: u16 = 0;
/// `cmdKey >> 8`, the modifier state UCKeyTranslate takes.
const COMMAND_STATE: u32 = 1;
const NO_DEAD_KEYS: u32 = 1;
const UTF8: u32 = 0x0800_0100;
/// How long the main thread may take to read the layout before the chord is refused.
const WAIT: Duration = Duration::from_millis(500);

static CACHE: Mutex<Option<(String, Arc<Layout>)>> = Mutex::new(None);

/// The current layout; `Layout::unreadable()` when it cannot be read.
pub fn current() -> Arc<Layout> {
    on_main(read, WAIT).flatten().unwrap_or_else(|| Arc::new(Layout::unreadable()))
}

/// Runs `f` on the main thread (at once when already there); None when it has not run
/// within `wait` (the closure still runs later, and its answer is dropped).
fn on_main<T: Send + 'static>(f: fn() -> T, wait: Duration) -> Option<T> {
    // SAFETY: no arguments; true on the process's main thread.
    if unsafe { pthread_main_np() } != 0 {
        return Some(f());
    }
    type Job = Box<dyn FnOnce() + Send>;
    extern "C" fn run(context: *mut c_void) {
        // SAFETY: `context` is the `Box<Job>` leaked below, run exactly once.
        let job = unsafe { Box::from_raw(context.cast::<Job>()) };
        job();
    }
    let (send, receive) = mpsc::channel();
    let job: Box<Job> = Box::new(Box::new(move || {
        let _ = send.send(f());
    }));
    // SAFETY: the main queue lives for the process; `run` takes back the box once.
    unsafe { dispatch_async_f(std::ptr::addr_of!(_dispatch_main_q).cast(), Box::into_raw(job).cast(), run) };
    receive.recv_timeout(wait).ok()
}

fn read() -> Option<Arc<Layout>> {
    // SAFETY: a copy we own and release below.
    let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
    if source.is_null() {
        return None;
    }
    let layout = read_source(source);
    // SAFETY: released once, after the last use of its properties.
    unsafe { CFRelease(source) };
    layout
}

fn read_source(source: CFTypeRef) -> Option<Arc<Layout>> {
    // SAFETY: get-rule properties of a live source; null when missing.
    let (id, data) = unsafe { (TISGetInputSourceProperty(source, kTISPropertyInputSourceID), TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)) };
    // SAFETY: no arguments.
    let keyboard = u32::from(unsafe { LMGetKbdType() });
    let key = format!("{}/{keyboard}", text(id)?);
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, layout)) = cache.as_ref().filter(|(cached, _)| *cached == key) {
        return Some(layout.clone());
    }
    if data.is_null() {
        return None;
    }
    // SAFETY: `data` is a live CFData ('uchr' layout), kept alive by `source`.
    let bytes = unsafe { CFDataGetBytePtr(data) };
    if bytes.is_null() {
        return None;
    }
    let table = |modifiers: u32| -> [Option<char>; CODES] { std::array::from_fn(|code| translate(bytes.cast(), code as u16, modifiers, keyboard)) };
    let layout = Arc::new(Layout { plain: table(0), command: table(COMMAND_STATE) });
    *cache = Some((key, layout.clone()));
    Some(layout)
}

fn text(string: CFTypeRef) -> Option<String> {
    if string.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 256];
    // SAFETY: a live CFString and a buffer of the size given.
    let ok = unsafe { CFStringGetCString(string, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) };
    // SAFETY: on success the buffer holds a NUL-terminated string.
    (ok != 0).then(|| unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned())
}

fn translate(layout: *const c_void, code: u16, modifiers: u32, keyboard: u32) -> Option<char> {
    let (mut dead_keys, mut len, mut units) = (0u32, 0usize, [0u16; 4]);
    // SAFETY: `layout` is 'uchr' data; the output buffer and its length match.
    let status = unsafe { UCKeyTranslate(layout, code, KEY_DOWN, modifiers, keyboard, NO_DEAD_KEYS, &mut dead_keys, units.len(), &mut len, units.as_mut_ptr()) };
    if status != 0 {
        return None;
    }
    printable(&units[..len.min(units.len())])
}

/// One printable character from a key's UTF-16 output; None for nothing, a control
/// character or more than one character.
fn printable(units: &[u16]) -> Option<char> {
    let mut chars = char::decode_utf16(units.iter().copied());
    let c = chars.next()?.ok()?;
    (chars.next().is_none() && !c.is_control()).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_gives_one_printable_character_or_none() {
        assert_eq!(printable(&[0x61]), Some('a'));
        assert_eq!(printable(&[0xE9]), Some('é'));
        assert_eq!(printable(&[0xD83D, 0xDE00]), Some('😀'), "a surrogate pair is one character");
        assert_eq!(printable(&[]), None);
        assert_eq!(printable(&[0x09]), None, "tab is a named key");
        assert_eq!(printable(&[0x61, 0x62]), None);
        assert_eq!(printable(&[0xD83D]), None, "a lone surrogate");
    }
}
