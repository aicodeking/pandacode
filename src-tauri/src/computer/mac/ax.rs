//! In-process Accessibility: read one window into a `tree::Node` and act on elements.
//! Every call is a short IPC to the target app, bounded by the messaging timeout.
use objc2_application_services::{AXCopyMultipleAttributeOptions, AXError, AXIsProcessTrustedWithOptions, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFNumber, CFRange, CFRetained, CFString, CFType, CFURL, CGPoint, CGSize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::c_void,
    hash::{Hash, Hasher},
    ptr::NonNull,
    sync::{Arc, Mutex, Once, OnceLock},

};

mod read;
pub use read::Limits;

/// A hung app answers no slower than this, so it cannot block a turn.
const TIMEOUT_SECONDS: f32 = 1.0;
/// For a press by ref: an action that opens a modal answers only once it closes, and a late
/// answer (kAXErrorCannotComplete) already counts as done.
const QUICK_SECONDS: f32 = 0.25;
/// App strings are cut to this many UTF-16 units when read: a value is shown clipped to 120
/// characters, so a multi-megabyte document is never converted whole.
const MAX_TEXT_UNITS: usize = 512;
/// Elements whose value was longer than `MAX_TEXT_UNITS`: later reads take `READ_LONG`. A read
/// takes one snapshot as it starts and adds what it found as it ends (`read::LongText`), so
/// the lock is taken twice per read, not per element.
static LONG_TEXT: Mutex<Option<Arc<HashSet<Element>>>> = Mutex::new(None);
const MAX_LONG_TEXT: usize = 1024;

fn long_text() -> std::sync::MutexGuard<'static, Option<Arc<HashSet<Element>>>> {
    LONG_TEXT.lock().unwrap_or_else(|p| p.into_inner())
}

/// Attribute name arrays by the address and length of their static name list.
type NameArrays = HashMap<(usize, usize), CFRetained<CFArray<CFString>>>;

thread_local! {
    /// The attribute name arrays of `Element::attributes`, built once per thread and list.
    static NAMES: RefCell<NameArrays> = RefCell::new(HashMap::new());
}


/// An accessibility element. Equal and hashed by CFEqual/CFHash, which hold across reads.
#[derive(Clone)]
pub struct Element(pub CFRetained<AXUIElement>);
// SAFETY: AXUIElementRef is an immutable CF handle; AX client calls are thread-safe IPC.
unsafe impl Send for Element {}
unsafe impl Sync for Element {}
impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        let (a, b): (&CFType, &CFType) = (&self.0, &other.0);
        a == b
    }
}
impl Eq for Element {}
impl Hash for Element {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let this: &CFType = &self.0;
        this.hash(state);
    }
}

pub fn trusted(prompt: bool) -> bool {
    if !prompt {
        return unsafe { AXIsProcessTrustedWithOptions(None) };
    }
    let key = CFString::from_static_str("AXTrustedCheckOptionPrompt");
    let options = CFDictionary::<CFString, CFBoolean>::from_slices(&[&key], &[CFBoolean::new(true)]);
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

fn check(error: AXError, what: &str) -> Result<(), String> {
    match error {
        AXError::Success => Ok(()),
        AXError::APIDisabled => Err("PandaCode needs Accessibility permission (Settings → Tools → Computer use).".into()),
        AXError::CannotComplete => Err(format!("{what}: the app did not answer in time.")),
        other => Err(format!("{what} failed (AXError {}).", other.0)),
    }
}

/// How an AX action ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Performed {
    Done,
    /// kAXErrorCannotComplete: the app did not answer in time, which is what an action that
    /// opens a modal (or lands while the app is busy) returns after it ran.
    Busy,
    Unsupported,
}
impl Performed {
    /// Appended to an action's report.
    pub fn note(self) -> &'static str {
        if self == Performed::Busy { " (app busy; verify with a snapshot)" } else { "" }
    }
}
pub fn performed(error: AXError, what: &str) -> Result<Performed, String> {
    match error {
        AXError::CannotComplete => Ok(Performed::Busy),
        AXError::ActionUnsupported => Ok(Performed::Unsupported),
        error => check(error, what).map(|()| Performed::Done),
    }
}


/// The timeout on the system-wide element is the default for every element, children
/// included (the app element's own setting covers only that element).
fn global_timeout() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        AXUIElement::new_system_wide().set_messaging_timeout(TIMEOUT_SECONDS);
    });
}

impl Element {
    pub fn application(pid: i32) -> Self {
        global_timeout();
        let app = unsafe { AXUIElement::new_application(pid) };
        unsafe {
            app.set_messaging_timeout(TIMEOUT_SECONDS);
        }
        Element(app)
    }

    /// This element with the short 0.25 s messaging timeout, for reads that may be skipped.
    pub fn quick(self) -> Self {
        unsafe { self.0.set_messaging_timeout(QUICK_SECONDS) };
        self
    }

    /// Whether this is a password field or a multi-line text area (`actions::field_of`):
    /// role, subrole and line number read in one call. None when the read fails.
    pub fn field(&self) -> Option<crate::computer::actions::Field> {
        let values = self.attributes(&["AXRole", "AXSubrole", "AXInsertionPointLineNumber"])?;
        let get = |index: usize| values.get(index).map(|v| text(v)).unwrap_or_default();
        Some(crate::computer::actions::field_of(&get(0), &get(1), !get(2).is_empty()))
    }

    /// The focused element of this application element: None when nothing has focus, Err
    /// when the app did not say (an error or no answer in time).
    pub fn focused(&self) -> Result<Option<Element>, AXError> {
        match self.copy("AXFocusedUIElement") {
            (AXError::Success, value) => Ok(value.and_then(|v| v.downcast::<AXUIElement>().ok()).map(Element)),
            (AXError::NoValue, _) => Ok(None),
            (error, _) => Err(error),
        }
    }

    /// Whether this is a password field, by role and subrole read in one call.
    pub fn is_secure(&self) -> bool {
        let values = self.attributes(&["AXRole", "AXSubrole"]).unwrap_or_default();
        let get = |index: usize| values.get(index).map(|v| text(v)).unwrap_or_default();
        crate::computer::actions::secure_field(&get(0), &get(1))
    }

    /// The process that owns this element.
    pub fn pid(&self) -> Option<i32> {
        let mut pid: libc::pid_t = 0;
        (unsafe { self.0.pid(NonNull::from(&mut pid)) } == AXError::Success).then_some(pid)
    }

    fn copy(&self, name: &str) -> (AXError, Option<CFRetained<CFType>>) {
        let mut out: *const CFType = std::ptr::null();
        let error = unsafe { self.0.copy_attribute_value(&CFString::from_str(name), NonNull::from(&mut out)) };
        // SAFETY: a Copy function returned a +1 reference.
        (error, NonNull::new(out.cast_mut()).map(|out| unsafe { CFRetained::from_raw(out) }))
    }
    pub fn attribute(&self, name: &str) -> Option<CFRetained<CFType>> {
        match self.copy(name) {
            (AXError::Success, value) => value,
            _ => None,
        }
    }
    /// `element`, but None when the app did not answer in time (it may be hung).
    pub fn element_if_answering(&self, name: &str) -> Option<Option<Element>> {
        match self.copy(name) {
            (AXError::CannotComplete, _) => None,
            (AXError::Success, value) => Some(value.and_then(|v| v.downcast::<AXUIElement>().ok()).map(Element)),
            _ => Some(None),
        }
    }
    pub fn string(&self, name: &str) -> String {
        self.attribute(name).map(|v| text(&v)).unwrap_or_default()
    }
    pub fn element(&self, name: &str) -> Option<Element> {
        self.attribute(name).and_then(|v| v.downcast::<AXUIElement>().ok()).map(Element)
    }
    pub fn elements(&self, name: &str) -> Vec<Element> {
        self.attribute(name).map(|v| elements(&v)).unwrap_or_default()
    }
    /// Values of `names` in one IPC round trip, in order (a missing one holds an error value
    /// that reads as nothing). The name array is built once per thread and list.
    fn attributes(&self, names: &'static [&'static str]) -> Option<Vec<CFRetained<CFType>>> {
        let mut out: *const CFArray = std::ptr::null();
        let error = NAMES.with(|cache| {
            let mut cache = cache.borrow_mut();
            let array = cache.entry((names.as_ptr() as usize, names.len())).or_insert_with(|| {
                let names: Vec<CFRetained<CFString>> = names.iter().map(|name| CFString::from_static_str(name)).collect();
                CFArray::from_retained_objects(&names)
            });
            unsafe { self.0.copy_multiple_attribute_values(array.as_opaque(), AXCopyMultipleAttributeOptions::empty(), NonNull::from(&mut out)) }
        });
        // SAFETY: a Copy function returned a +1 reference.
        let values = unsafe { CFRetained::from_raw(NonNull::new(out.cast_mut())?) };
        (error == AXError::Success).then(|| unsafe { values.cast_unchecked::<CFType>() }.iter().collect())
    }
    /// The start of this element's text, `count` UTF-16 units long in all: at most
    /// `MAX_TEXT_UNITS` read with AXStringForRange (an ellipsis marks a cut), else AXValue
    /// (cut where it is read) when the element does not support it.
    fn text_start(&self, count: usize) -> String {
        let mut range = CFRange { location: 0, length: count.min(MAX_TEXT_UNITS) as isize };
        let piece = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast::<c_void>()) }.and_then(|parameter| {
            let mut out: *const CFType = std::ptr::null();
            let error = unsafe { self.0.copy_parameterized_attribute_value(&CFString::from_static_str("AXStringForRange"), &parameter, NonNull::from(&mut out)) };
            // SAFETY: a Copy function returned a +1 reference.
            let value = NonNull::new(out.cast_mut()).map(|out| unsafe { CFRetained::from_raw(out) });
            value.filter(|_| error == AXError::Success)
        });
        match piece.as_deref().and_then(|v| v.downcast_ref::<CFString>()) {
            Some(s) if count > MAX_TEXT_UNITS => {
                let mut units = vec![0u16; (s.length() as usize).min(MAX_TEXT_UNITS)];
                // SAFETY: the range lies inside the string and `units` holds that many UTF-16 units.
                unsafe { s.characters(CFRange { location: 0, length: units.len() as isize }, units.as_mut_ptr()) };
                cut_units(units)
            }
            Some(s) => s.to_string(),
            None => self.string("AXValue"),
        }
    }
    /// Top-left screen point and size, read in one call.
    pub fn frame(&self) -> Option<[f64; 4]> {
        let values = self.attributes(&["AXPosition", "AXSize"])?;
        let position = point(values.first()?)?;
        let size = size(values.get(1)?)?;
        Some([position.x, position.y, size.width, size.height])
    }
    /// Title and frame, read in one call.
    pub fn title_and_frame(&self) -> Option<(String, [f64; 4])> {
        let values = self.attributes(&["AXTitle", "AXPosition", "AXSize"])?;
        let (position, size) = (point(values.get(1)?)?, size(values.get(2)?)?);
        Some((values.first().map(|v| text(v)).unwrap_or_default(), [position.x, position.y, size.width, size.height]))
    }
    /// Unsupported comes back as such, so the caller can fall back to a synthetic event
    /// without asking for the action list first.
    pub fn try_perform(&self, action: &str) -> Result<Performed, String> {
        performed(unsafe { self.0.perform_action(&CFString::from_str(action)) }, action)
    }
    /// `try_perform_quick`, with Unsupported as an error.
    pub fn perform_quick(&self, action: &str) -> Result<Performed, String> {
        match self.try_perform_quick(action)? {
            Performed::Unsupported => Err(format!("{action} is not supported by this element.")),
            done => Ok(done),
        }
    }
    /// `try_perform` with a 0.25 s messaging timeout on this element, then the usual one.
    pub fn try_perform_quick(&self, action: &str) -> Result<Performed, String> {
        unsafe { self.0.set_messaging_timeout(QUICK_SECONDS) };
        let done = self.try_perform(action);
        unsafe { self.0.set_messaging_timeout(TIMEOUT_SECONDS) };
        done
    }
    pub fn settable(&self, name: &str) -> bool {
        let mut settable = 0u8;
        let error = unsafe { self.0.is_attribute_settable(&CFString::from_str(name), NonNull::from(&mut settable)) };
        error == AXError::Success && settable != 0
    }
    pub fn set(&self, name: &str, value: &CFType) -> Result<(), String> {
        check(unsafe { self.0.set_attribute_value(&CFString::from_str(name), value) }, &format!("Setting {name}"))
    }
    pub fn set_text(&self, name: &str, value: &str) -> Result<(), String> {
        self.set(name, &CFString::from_str(value))
    }
    pub fn set_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.set(name, CFBoolean::new(value))
    }
    /// `set_bool` with the raw result, for callers that tell "unsupported" from "busy".
    pub fn try_set_bool(&self, name: &str, value: bool) -> AXError {
        unsafe { self.0.set_attribute_value(&CFString::from_str(name), CFBoolean::new(value)) }
    }
    /// The element of app `pid` at screen point (x, y), top-left origin.
    pub fn at(pid: i32, x: f64, y: f64) -> Option<Element> {
        let app = Element::application(pid);
        let mut out: *const AXUIElement = std::ptr::null();
        let error = unsafe { app.0.copy_element_at_position(x as f32, y as f32, NonNull::from(&mut out)) };
        // SAFETY: a Copy function returned a +1 reference.
        let found = NonNull::new(out.cast_mut()).map(|out| Element(unsafe { CFRetained::from_raw(out) }));
        found.filter(|_| error == AXError::Success)
    }
    pub fn set_range(&self, name: &str, location: usize, length: usize) -> Result<(), String> {
        let mut range = CFRange { location: location as isize, length: length as isize };
        let value = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast::<c_void>()) }.ok_or("Could not make a text range.")?;
        self.set(name, &value)
    }

    /// The AXURL of a web area (a CFURL, or a string in some apps), as text: Some("") when it
    /// has none, None when the read failed or timed out (unknown: a web area is then walled).
    pub fn url(&self) -> Option<String> {
        match self.copy("AXURL") {
            (AXError::Success, value) => Some(value.map(|v| url_text(&v)).unwrap_or_default()),
            (AXError::NoValue | AXError::AttributeUnsupported, _) => Some(String::new()),
            _ => None,
        }
    }

    /// `url` with the 0.25 s messaging timeout, then the usual one: None when the app did not
    /// say (an error or no answer), "" when the web area has no URL.
    pub fn try_url_quick(&self) -> Option<String> {
        self.quickly(|this| match this.copy("AXURL") {
            (AXError::Success, value) => Some(value.map(|v| url_text(&v)).unwrap_or_default()),
            (AXError::NoValue | AXError::AttributeUnsupported, _) => Some(String::new()),
            _ => None,
        })
    }

    /// `f` on this element with the 0.25 s messaging timeout, then the usual one again.
    fn quickly<T>(&self, f: impl FnOnce(&Self) -> T) -> T {
        unsafe { self.0.set_messaging_timeout(QUICK_SECONDS) };
        let out = f(self);
        unsafe { self.0.set_messaging_timeout(TIMEOUT_SECONDS) };
        out
    }

    /// Enabled and focused, in one call with the 0.25 s timeout (a merge that fails falls
    /// back to a full read: it must fail fast); unread ones as a tree read takes them:
    /// enabled, not focused. None when the call fails.
    pub fn states(&self) -> Option<(bool, bool)> {
        let values = self.quickly(|this| this.attributes(&["AXEnabled", "AXFocused"]))?;
        Some((values.first().and_then(|v| boolean(v)).unwrap_or(true), values.get(1).and_then(|v| boolean(v)).unwrap_or(false)))
    }

    /// The direct children now (`baseline::expand`): each one's frame relative to `origin`
    /// and its own children, one call each with the 0.25 s timeout (as `states`). None when
    /// a call fails or there are more than `baseline::MAX_PROBED`.
    pub fn child_probe(&self, origin: (f64, f64)) -> Option<super::baseline::Probe<Element>> {
        let children = self.quickly(|this| this.attribute("AXChildren")).map(|v| elements(&v))?;
        if children.len() > super::baseline::MAX_PROBED {
            return None;
        }
        children
            .into_iter()
            .map(|child| {
                let values = child.quickly(|child| child.attributes(&["AXPosition", "AXSize", "AXChildren"]))?;
                let frame = values.first().and_then(|v| point(v)).zip(values.get(1).and_then(|v| size(v))).map(|(p, s)| [p.x - origin.0, p.y - origin.1, s.width, s.height]);
                let kids = values.get(2).map(|v| elements(v)).unwrap_or_default();
                Some((child, frame, kids))
            })
            .collect()
    }

    /// A text field's length and selection in one call, compared before and after a paste
    /// (`act::text`): None when the call fails.
    pub fn edit_mark(&self) -> Option<EditMark> {
        let values = self.attributes(&["AXNumberOfCharacters", "AXSelectedTextRange"])?;
        let range = values.get(1).and_then(|v| v.downcast_ref::<AXValue>()).and_then(|ax| {
            let mut out = CFRange { location: 0, length: 0 };
            // SAFETY: a CFRange-typed AXValue fills one CFRange.
            unsafe { ax.value(AXValueType::CFRange, NonNull::from(&mut out).cast()) }.then_some((out.location, out.length))
        });
        Some((values.first().and_then(|v| count(v)), range))
    }

    /// The element's role, title, description, identifier and frame (screen points) in one
    /// batched call; None when that call fails.
    pub fn describe(&self) -> Option<Described> {
        let values = self.attributes(&DESCRIBE)?;
        let get = |index: usize| values.get(index).map(|v| &**v);
        let string = |index: usize| get(index).map(text).unwrap_or_default();
        let frame = get(4).and_then(point).zip(get(5).and_then(size)).map(|(p, s)| [p.x, p.y, s.width, s.height]);
        Some(Described { role: string(0), title: string(1), description: string(2), identifier: string(3), frame })
    }

    /// Whether this element lies inside a browser extension's page (`policy::in_extension_page`):
    /// role, URL and parent read in one call per level, up to the first ancestor `known` answers
    /// for. A level that does not answer is walled.
    pub fn in_extension(&self, known: impl Fn(&Element) -> Option<bool>) -> bool {
        crate::computer::policy::in_extension_page(self.clone(), |element| {
            let values = element.attributes(&["AXRole", "AXURL", "AXParent"])?;
            let role = values.first().map(|v| text(v)).unwrap_or_default();
            let url = values.get(1).map_or(Some(String::new()), |v| url_value(v));
            let parent = values.get(2).and_then(|v| v.clone().downcast::<AXUIElement>().ok()).map(Element);
            Some((role, url, parent))
        }, known)
    }

    /// The whole value as text when it is a string of at most `max` UTF-16 units; None when
    /// it is longer or no string. Never call it for a password field.
    pub fn full_text(&self, max: usize) -> Result<String, String> {
        let value = self.attribute("AXValue").ok_or("The element has no text value.")?;
        let string = value.downcast_ref::<CFString>().ok_or("The element's value is not text.")?;
        if string.length() as usize > max {
            return Err(format!("The element's text is over {max} characters; select by start and len."));
        }
        Ok(string.to_string())
    }

    /// The CGWindowID of this window element (`_AXUIElementGetWindow`, private but stable since
    /// 10.5), so a screenshot captures exactly the window the policy checked. None when the
    /// symbol is gone: the capture then matches the window by its frame.
    pub fn window_id(&self) -> Option<u32> {
        let get = get_window()?;
        let mut id = 0u32;
        // SAFETY: a valid AXUIElementRef and a valid out pointer.
        (unsafe { get(&self.0, &mut id) } == 0 && id != 0).then_some(id)
    }

    /// The element's AX action names (AXPress, AXShowMenu…) with the 0.25 s timeout; empty
    /// when it has none or did not answer.
    pub fn action_names(&self) -> Vec<String> {
        let mut out: *const CFArray = std::ptr::null();
        unsafe { self.0.set_messaging_timeout(QUICK_SECONDS) };
        let error = unsafe { self.0.copy_action_names(NonNull::from(&mut out)) };
        unsafe { self.0.set_messaging_timeout(TIMEOUT_SECONDS) };
        // SAFETY: a Copy function returned a +1 reference.
        let Some(array) = NonNull::new(out.cast_mut()).map(|out| unsafe { CFRetained::from_raw(out) }) else { return Vec::new() };
        if error != AXError::Success {
            return Vec::new();
        }
        unsafe { array.cast_unchecked::<CFType>() }.iter().map(|name| text(&name)).collect()
    }
}


impl crate::computer::actions::MenuElement for Element {
    fn role(&self) -> String {
        self.string("AXRole")
    }
    /// The title, or the description of an untitled element (an icon-only toolbar button).
    fn title(&self) -> String {
        let title = self.string("AXTitle");
        if title.is_empty() { self.string("AXDescription") } else { title }
    }
    fn identifier(&self) -> String {
        self.string("AXIdentifier")
    }
    fn parent(&self) -> Option<Self> {
        self.element("AXParent")
    }
    fn children(&self) -> Vec<Self> {
        self.elements("AXChildren")
    }
    fn shortcut(&self) -> (String, i64) {
        let values = self.attributes(&["AXMenuItemCmdChar", "AXMenuItemCmdModifiers"]).unwrap_or_default();
        let get = |index: usize| values.get(index).map(|v| text(v)).unwrap_or_default();
        (get(0), get(1).parse().unwrap_or(0))
    }
    /// Title (or description) and shortcut in one call.
    fn title_and_shortcut(&self) -> (String, (String, i64)) {
        let values = self.attributes(&["AXTitle", "AXDescription", "AXMenuItemCmdChar", "AXMenuItemCmdModifiers"]).unwrap_or_default();
        let get = |index: usize| values.get(index).map(|v| text(v)).unwrap_or_default();
        let title = Some(get(0)).filter(|t| !t.is_empty()).unwrap_or_else(|| get(1));
        (title, (get(2), get(3).parse().unwrap_or(0)))
    }
}

/// A CF value as text: strings (cut to `MAX_TEXT_UNITS`, an ellipsis marking the cut),
/// numbers and booleans; anything else is empty.
pub fn text(value: &CFType) -> String {
    if let Some(s) = value.downcast_ref::<CFString>() {
        if s.length() as usize <= MAX_TEXT_UNITS {
            return s.to_string();
        }
        let mut units = vec![0u16; MAX_TEXT_UNITS];
        // SAFETY: the range lies inside the string and `units` holds that many UTF-16 units.
        unsafe { s.characters(CFRange { location: 0, length: MAX_TEXT_UNITS as isize }, units.as_mut_ptr()) };
        return cut_units(units);
    }
    if let Some(b) = value.downcast_ref::<CFBoolean>() {
        return b.as_bool().to_string();
    }
    if let Some(n) = value.downcast_ref::<CFNumber>() {
        return n.as_i64().map(|i| i.to_string()).or_else(|| n.as_f64().map(|f| f.to_string())).unwrap_or_default();
    }
    String::new()
}
/// `Element::describe`'s batched read.
const DESCRIBE: [&str; 6] = ["AXRole", "AXTitle", "AXDescription", "AXIdentifier", "AXPosition", "AXSize"];

/// A text field's length and selection (location, length): `Element::edit_mark`.
pub type EditMark = (Option<usize>, Option<(isize, isize)>);

/// One element as `Element::describe` reads it; `frame` is x, y, width, height in screen points.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Described {
    pub role: String,
    pub title: String,
    pub description: String,
    pub identifier: String,
    pub frame: Option<[f64; 4]>,
}

type GetWindow = unsafe extern "C" fn(&AXUIElement, *mut u32) -> i32;

/// HIServices' private `_AXUIElementGetWindow`, looked up once with dlsym (never linked, so
/// PandaCode still launches if a macOS drops it); None if it is gone.
fn get_window() -> Option<GetWindow> {
    static FOUND: OnceLock<Option<GetWindow>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let path = c"/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices";
        // SAFETY: a system framework path; the handle is kept for the life of the process.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the symbol has this C signature (AXError (AXUIElementRef, CGWindowID *)).
        let symbol = unsafe { libc::dlsym(handle, c"_AXUIElementGetWindow".as_ptr()) };
        (!symbol.is_null()).then(|| unsafe { std::mem::transmute::<*mut c_void, GetWindow>(symbol) })
    })
}

/// A URL from a batched read (`Element::attributes`): Some("") for a missing or unsupported
/// attribute, None for any other error the batch put in its place (unknown).
fn url_value(value: &CFType) -> Option<String> {
    let error = value.downcast_ref::<AXValue>().filter(|ax| unsafe { ax.r#type() } == AXValueType::AXError);
    let Some(ax) = error else { return Some(url_text(value)) };
    let mut code = 0i32;
    // SAFETY: an AXError value holds one AXError (an i32).
    if !unsafe { ax.value(AXValueType::AXError, NonNull::from(&mut code).cast()) } {
        return None;
    }
    [AXError::NoValue, AXError::AttributeUnsupported].contains(&AXError(code)).then(String::new)
}

fn url_text(value: &CFType) -> String {
    value.downcast_ref::<CFURL>().map_or_else(|| text(value), |url| url.string().to_string())
}
/// UTF-16 units of a string's start as text with an ellipsis, without a split surrogate pair.
fn cut_units(mut units: Vec<u16>) -> String {
    if units.last().is_some_and(|unit| (0xD800..0xDC00).contains(unit)) {
        units.pop();
    }
    String::from_utf16_lossy(&units) + "…"
}
/// A value as text and, when it is a string longer than `MAX_TEXT_UNITS`, its length.
fn value_of(value: &CFType) -> (String, Option<usize>) {
    let length = value.downcast_ref::<CFString>().map(|s| s.length() as usize).filter(|length| *length > MAX_TEXT_UNITS);
    (text(value), length)
}
/// A non-negative number (AXNumberOfCharacters).
fn count(value: &CFType) -> Option<usize> {
    value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64).and_then(|n| usize::try_from(n).ok())
}

/// What `act::settle` polls before its one full read: the app's focused window and element,
/// the window's title and child count, and the focused element's text length. Three
/// Accessibility calls, against hundreds for a tree read.
#[derive(Clone, PartialEq)]
pub struct Fingerprint {
    window: Option<Element>,
    focused: Option<Element>,
    title: String,
    children: usize,
    chars: Option<usize>,
}

pub fn fingerprint(pid: i32, window: &Element) -> Fingerprint {
    let app = Element::application(pid).attributes(&["AXFocusedWindow", "AXFocusedUIElement"]).unwrap_or_default();
    let element = |index: usize| app.get(index).and_then(|v| v.clone().downcast::<AXUIElement>().ok()).map(Element);
    let (focused_window, focused) = (element(0), element(1));
    let shown = window.attributes(&["AXTitle", "AXChildren"]).unwrap_or_default();
    let chars = focused.as_ref().and_then(|f| f.attribute("AXNumberOfCharacters")).and_then(|v| count(&v));
    Fingerprint { window: focused_window, focused, title: shown.first().map(|v| text(v)).unwrap_or_default(), children: shown.get(1).map_or(0, |v| elements(v).len()), chars }
}
fn boolean(value: &CFType) -> Option<bool> {
    value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool).or_else(|| value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i64).map(|n| n != 0))
}
fn point(value: &CFType) -> Option<CGPoint> {
    let ax = value.downcast_ref::<AXValue>()?;
    let mut out = CGPoint { x: 0.0, y: 0.0 };
    unsafe { ax.value(AXValueType::CGPoint, NonNull::from(&mut out).cast()) }.then_some(out)
}
fn size(value: &CFType) -> Option<CGSize> {
    let ax = value.downcast_ref::<AXValue>()?;
    let mut out = CGSize { width: 0.0, height: 0.0 };
    unsafe { ax.value(AXValueType::CGSize, NonNull::from(&mut out).cast()) }.then_some(out)
}
fn elements(value: &CFType) -> Vec<Element> {
    let Some(array) = value.downcast_ref::<CFArray>() else { return Vec::new() };
    unsafe { array.cast_unchecked::<CFType>() }.iter().filter_map(|item| item.downcast::<AXUIElement>().ok()).map(Element).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_string_is_cut_without_splitting_a_surrogate_pair() {
        let mut units: Vec<u16> = "ab😀".encode_utf16().collect();
        units.pop();
        assert_eq!(cut_units(units), "ab…");
        assert_eq!(cut_units("abc".encode_utf16().collect()), "abc…");
        let long = CFString::from_str(&"x".repeat(MAX_TEXT_UNITS * 4));
        assert_eq!(text(&long).chars().count(), MAX_TEXT_UNITS + 1, "cut where it is read");
        assert_eq!(text(&CFString::from_str("short")), "short");
    }

    #[test]
    fn long_values_carry_their_length() {
        let long = CFString::from_str(&"y".repeat(MAX_TEXT_UNITS + 10));
        let (value, length) = value_of(&long);
        assert_eq!((value.chars().count(), length), (MAX_TEXT_UNITS + 1, Some(MAX_TEXT_UNITS + 10)), "cut, with the full length for diffs");
        assert_eq!(value_of(&CFString::from_str("short")), ("short".to_string(), None));
        assert_eq!(count(&CFNumber::new_i64(42)), Some(42));
        assert_eq!(count(&CFNumber::new_i64(-1)), None);
    }

    #[test]
    fn cannot_complete_from_an_action_counts_as_done() {
        assert_eq!(performed(AXError::CannotComplete, "AXPress"), Ok(Performed::Busy));
        assert!(Performed::Busy.note().contains("verify with a snapshot"));
        assert_eq!(performed(AXError::Success, "AXPress"), Ok(Performed::Done));
        assert_eq!(performed(AXError::ActionUnsupported, "AXPress"), Ok(Performed::Unsupported));
        assert!(performed(AXError::Failure, "AXPress").is_err());
        assert!(performed(AXError::APIDisabled, "AXPress").unwrap_err().contains("Accessibility"));
    }

}
