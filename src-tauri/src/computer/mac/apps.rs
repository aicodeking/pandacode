//! Running apps (NSWorkspace), launching without activation, and the clipboard.
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSApplicationActivationOptions, NSApplicationActivationPolicy, NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSBundle, NSData, NSString};
use serde::Serialize;
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct App {
    pub name: String,
    pub bundle_id: String,
    pub pid: i32,
    pub active: bool,
    pub hidden: bool,
}

fn app(running: &NSRunningApplication) -> App {
    App {
        name: running.localizedName().map(|s| s.to_string()).unwrap_or_default(),
        bundle_id: running.bundleIdentifier().map(|s| s.to_string()).unwrap_or_default(),
        pid: running.processIdentifier(),
        active: running.isActive(),
        hidden: running.isHidden(),
    }
}

/// Runs AppKit work in its own autorelease pool (these run on blocking threads that never
/// drain one), with an Objective-C exception turned into an error (`guarded`).
fn pooled<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    super::guarded(|| objc2::rc::autoreleasepool(|_| f()))
}

/// `pooled` for reads with no error to give: `fallback` when AppKit raised (already logged).
fn pooled_or<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    pooled(f).unwrap_or(fallback)
}

/// Apps with a Dock presence (regular activation policy), as the user sees them.
pub fn list() -> Vec<App> {
    pooled_or(Vec::new(), || {
        let running = NSWorkspace::sharedWorkspace().runningApplications();
        running.iter().filter(|r| r.activationPolicy() == NSApplicationActivationPolicy::Regular && !r.isTerminated()).map(|r| app(&r)).collect()
    })
}

pub fn frontmost() -> Option<App> {
    pooled_or(None, || {
        NSWorkspace::sharedWorkspace().frontmostApplication().map(|r| app(&r))
    })
}

/// A running app by bundle id or name (case-insensitive), or a name prefix only one app
/// has (`pick`). Dock apps first; then menu-bar-only apps (`menu_bar_apps`).
pub fn find(query: &str) -> Option<App> {
    pick(&list(), query, true).or_else(|| pick(&menu_bar_apps(), query, true))
}

/// `find` without the prefix: for launch and quit, where "Mail" must never be Mailspring.
pub fn find_exact(query: &str) -> Option<App> {
    pick(&list(), query, false).or_else(|| pick(&menu_bar_apps(), query, false))
}

/// Menu-bar-only apps (accessory activation policy) the user can see now: they show a window
/// or a status item, both of which are on-screen windows of the app (`capture::on_screen`,
/// asked only when no Dock app matched). Background agents with nothing on screen stay out.
fn menu_bar_apps() -> Vec<App> {
    #[cfg(test)]
    MENU_BAR_CALLS.with(|calls| calls.set(calls.get() + 1));
    let shown: std::collections::HashSet<i32> = super::capture::on_screen().iter().map(|window| window.owner).collect();
    pooled_or(Vec::new(), || {
        let running = NSWorkspace::sharedWorkspace().runningApplications();
        running.iter().filter(|r| !r.isTerminated() && targetable_accessory(r.activationPolicy(), shown.contains(&r.processIdentifier()))).map(|r| app(&r)).collect()
    })
}

#[cfg(test)]
thread_local! {
    /// How often this thread took the on-screen window list for `menu_bar_apps`.
    static MENU_BAR_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A just-launched app by bundle id: one AppKit lookup (the running list only when it finds
/// nothing, `launched_with`), never the window list, for the launch poll. Dock and menu-bar apps (a menu-bar app need not show anything yet);
/// background-only agents stay out, as for `find_exact`.
fn launched(bundle: &str) -> Option<App> {
    let launchable = |r: &NSRunningApplication| !r.isTerminated() && matches!(r.activationPolicy(), NSApplicationActivationPolicy::Regular | NSApplicationActivationPolicy::Accessory);
    launched_with(
        bundle,
        |bundle| pooled_or(None, || NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(bundle)).iter().find(|r| launchable(r)).map(|r| app(&r))),
        || pooled_or(Vec::new(), || NSWorkspace::sharedWorkspace().runningApplications().iter().filter(|r| launchable(r)).map(|r| app(&r)).collect()),
    )
}

/// The exact-case lookup (`exact`) first; only when it finds nothing, a case-insensitive
/// match in the running list (`running`): the bundle id may be the agent's spelling when
/// `installed_bundle` could not read the bundle's own, and the AppKit lookup minds case.
fn launched_with(bundle: &str, exact: impl FnOnce(&str) -> Option<App>, running: impl FnOnce() -> Vec<App>) -> Option<App> {
    exact(bundle).or_else(|| running().into_iter().find(|app| app.bundle_id.eq_ignore_ascii_case(bundle)))
}

/// Whether an app of activation `policy` is a menu-bar app `find` may pick: an accessory app
/// with a window or status item on screen (`on_screen`).
fn targetable_accessory(policy: NSApplicationActivationPolicy, on_screen: bool) -> bool {
    policy == NSApplicationActivationPolicy::Accessory && on_screen
}

/// The app `query` names among `apps`: its exact bundle id, else its exact name (both
/// case-insensitive); with `prefix`, else the one app whose name starts with it (none when
/// two do).
pub fn pick(apps: &[App], query: &str, prefix: bool) -> Option<App> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    let exact = apps.iter().find(|a| a.bundle_id.eq_ignore_ascii_case(query)).or_else(|| apps.iter().find(|a| a.name.eq_ignore_ascii_case(query)));
    if exact.is_some() || !prefix {
        return exact.cloned();
    }
    let lower = query.to_lowercase();
    let mut starts = apps.iter().filter(|a| a.name.to_lowercase().starts_with(&lower));
    match (starts.next(), starts.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    }
}

/// Whether the app `pid` has finished launching (`NSRunningApplication.isFinishedLaunching`);
/// None once it is gone.
pub fn finished_launching(pid: i32) -> Option<bool> {
    pooled_or(None, || NSRunningApplication::runningApplicationWithProcessIdentifier(pid).filter(|r| !r.isTerminated()).map(|r| r.isFinishedLaunching()))
}

/// The running app with this pid, any activation policy (helpers and agents too).
pub fn by_pid(pid: i32) -> Option<App> {
    pooled_or(None, || {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid).filter(|r| !r.isTerminated()).map(|r| app(&r))
    })
}

extern "C" {
    // CoreGraphics (linked by objc2-core-graphics); event source state 1 is the HID system
    // state: the user's hardware input only, never events posted to a process.
    fn CGEventSourceSecondsSinceLastEventType(state: i32, event_type: u32) -> f64;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGSessionCopyCurrentDictionary() -> Option<std::ptr::NonNull<CFDictionary>>;
}
const HID_SYSTEM_STATE: i32 = 1;
/// kCGAnyInputEventType.
const ANY_INPUT_EVENT: u32 = u32::MAX;

/// Seconds since the user's last hardware input (the HID state: input agents post to apps
/// never counts), and whether the screen is locked, for `approval::present`. Blocks on the
/// window server: call it from a blocking thread.
pub fn presence() -> (f64, bool) {
    // SAFETY: plain C calls; the Copy function returns a +1 dictionary of string keys.
    let idle = unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, ANY_INPUT_EVENT) };
    let session = unsafe { CGSessionCopyCurrentDictionary() }.map(|raw| unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(CFRetained::from_raw(raw)) });
    // No session dictionary means no GUI session (a login window or SSH): nobody to ask.
    let flag = |key: &'static str| session.as_ref().map(|dict| dict.get(&CFString::from_static_str(key)).map(|v| v.downcast_ref::<CFBoolean>().map(|b| b.as_bool())));
    (idle, away(flag("CGSSessionScreenIsLocked"), flag("kCGSSessionOnConsoleKey")))
}

/// Whether nobody is at this session, from its dictionary's flags: None outside, Some(None)
/// for a missing key, Some(Some(None)) for a value that is not a boolean. Locked unless the
/// lock flag is missing or false, and away unless the session is on the console (another
/// fast-user-switched session has the screen and input); anything unreadable fails closed.
fn away(locked: Option<Option<Option<bool>>>, on_console: Option<Option<Option<bool>>>) -> bool {
    let locked = locked.is_none_or(|flag| flag.is_some_and(|value| value != Some(false)));
    locked || on_console != Some(Some(Some(true)))
}
const LEFT_MOUSE_DOWN: u32 = 1;
const COMMAND_KEYS: [u16; 2] = [54, 55];

/// Whether the user is switching apps themselves: a click in the last 0.7 s or Command held
/// (Command-Tab). The focus guard then leaves the front app alone.
pub fn user_switching() -> bool {
    // SAFETY: plain C calls with valid arguments.
    unsafe { CGEventSourceSecondsSinceLastEventType(HID_SYSTEM_STATE, LEFT_MOUSE_DOWN) < 0.7 || COMMAND_KEYS.iter().any(|key| CGEventSourceKeyState(HID_SYSTEM_STATE, *key)) }
}

fn running(pid: i32) -> Result<Retained<NSRunningApplication>, String> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).ok_or_else(|| "The app is no longer running.".into())
}
pub fn activate(pid: i32) -> Result<(), String> {
    pooled(|| {
        running(pid)?.activateWithOptions(NSApplicationActivationOptions::empty()).then_some(()).ok_or_else(|| "The app could not be activated.".into())
    })
    .and_then(|done| done)
}
pub fn hide(pid: i32) -> Result<(), String> {
    pooled(|| {
        running(pid)?.hide().then_some(()).ok_or_else(|| "The app could not be hidden.".into())
    })
    .and_then(|done| done)
}
pub fn quit(pid: i32) -> Result<(), String> {
    pooled(|| {
        running(pid)?.terminate().then_some(()).ok_or_else(|| "The app refused to quit (it may be asking to save).".into())
    })
    .and_then(|done| done)
}

/// Bundle id and name of an installed app: the query as a bundle id when one is installed,
/// else the bundle of `<name>.app` in the usual folders (names may hold dots, never a path).
/// The name is the app's file name, as the user knows it.
pub fn installed_bundle(query: &str) -> Option<(String, String)> {
    pooled_or(None, || {
        let query = query.trim();
        if query.is_empty() || crate::computer::policy::app_query(query).is_err() {
            return None;
        }
        let stem = |path: &std::path::Path| path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if query.contains('.') && !query.contains(' ') {
            if let Some(url) = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&NSString::from_str(query)) {
                let path = url.path().map(|p| p.to_string());
                let name = path.as_deref().map(|p| stem(std::path::Path::new(p))).filter(|n| !n.is_empty()).unwrap_or_else(|| query.to_string());
                // The bundle's own spelling: the lookup ignores case, but the launch poll
                // (`runningApplicationsWithBundleIdentifier`) does not.
                let actual = path.and_then(|p| NSBundle::bundleWithPath(&NSString::from_str(&p))).and_then(|b| b.bundleIdentifier()).map(|id| id.to_string());
                return Some((canonical_bundle(actual, query), name));
            }
        }
        let name = query.trim_end_matches(".app");
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let dirs = [PathBuf::from("/Applications"), PathBuf::from("/System/Applications"), PathBuf::from("/System/Applications/Utilities"), PathBuf::from("/Applications/Utilities"), home.join("Applications")];
        dirs.iter().map(|dir| dir.join(format!("{name}.app"))).find(|path| path.is_dir()).and_then(|path| {
            let bundle = NSBundle::bundleWithPath(&NSString::from_str(&path.to_string_lossy()))?;
            bundle.bundleIdentifier().map(|id| (id.to_string(), stem(&path)))
        })
    })
}

/// The installed bundle's own id when it read and matches `query` (ignoring case), else `query`.
fn canonical_bundle(actual: Option<String>, query: &str) -> String {
    actual.filter(|id| id.eq_ignore_ascii_case(query)).unwrap_or_else(|| query.to_string())
}

/// Start an app in the background (`open -g`: no activation; with `hidden`, `-j` also hides
/// it) and wait until it runs. `stopped` (why the call must stop, once it must) is asked
/// while `open` runs and on every poll after: a stop ends the launch as not done.
pub fn launch_until(bundle: &str, hidden: bool, stopped: &dyn Fn() -> Option<&'static str>) -> Result<App, String> {
    let mut command = Command::new("/usr/bin/open");
    command.args(if hidden { &["-g", "-j", "-b"][..] } else { &["-g", "-b"][..] }).arg(bundle);
    open_until(command, bundle, stopped)?;
    wait_running(|| launched(bundle), Instant::now() + RUNNING_CAP, stopped, std::thread::sleep).ok_or_else(|| format!("{bundle} did not start within 10 seconds."))?
}

/// Runs `open` until it exits, its cap, or a stop (which kills it: not done for its reason).
fn open_until(command: Command, bundle: &str, stopped: &dyn Fn() -> Option<&'static str>) -> Result<(), String> {
    let running = || stopped().map_or(Ok(()), |why| Err(why.to_string()));
    let output = crate::workspace::run_process_with_input_until(command, "open", 64 * 1024, Instant::now() + OPEN_CAP, None, &running);
    if let Some(why) = stopped() {
        return Err(crate::computer::activity::Failure::not_done(why).message);
    }
    let output = output.map_err(String::from)?;
    if !output.status.success() {
        return Err(format!("Could not launch {bundle}: {}", String::from_utf8_lossy(&output.stderr.bytes).trim()));
    }
    Ok(())
}

/// `launch_until` that only its caps stop (the eval runner).
#[cfg(test)]
pub fn launch(bundle: &str, hidden: bool) -> Result<App, String> {
    launch_until(bundle, hidden, &|| None)
}

const OPEN_CAP: Duration = Duration::from_secs(20);
const RUNNING_CAP: Duration = Duration::from_secs(10);
const RUNNING_POLL: Duration = Duration::from_millis(100);

/// Polls `find` every `RUNNING_POLL` until it finds the app (Some(Ok)), a stop (Some(Err),
/// not done for its reason) or `deadline` (None).
fn wait_running<T>(find: impl Fn() -> Option<T>, deadline: Instant, stopped: &dyn Fn() -> Option<&'static str>, mut sleep: impl FnMut(Duration)) -> Option<Result<T, String>> {
    loop {
        if let Some(why) = stopped() {
            return Some(Err(crate::computer::activity::Failure::not_done(why).message));
        }
        if let Some(found) = find() {
            return Some(Ok(found));
        }
        if Instant::now() >= deadline {
            return None;
        }
        sleep(RUNNING_POLL);
    }
}

/// Marker types (nspasteboard.org): concealed and transient items are secrets or one-shot
/// data that clipboard managers skip and that must not be written back.
const CONCEALED: &str = "org.nspasteboard.ConcealedType";
const TRANSIENT: &str = "org.nspasteboard.TransientType";
const AUTO_GENERATED: &str = "org.nspasteboard.AutoGeneratedType";

/// Whether a clipboard holding these types must be cleared rather than restored.
pub fn sensitive<S: AsRef<str>>(types: &[S]) -> bool {
    types.iter().any(|t| matches!(t.as_ref(), CONCEALED | TRANSIENT | AUTO_GENERATED))
}

/// Everything on the clipboard, to put back after a paste; None when it held something
/// sensitive (then it is only cleared).
pub struct Clipboard(Option<Vec<Item>>);
type Item = Vec<(Retained<NSString>, Retained<NSData>)>;

fn clipboard_types(items: &NSArray<NSPasteboardItem>) -> Vec<String> {
    items.iter().flat_map(|item| item.types().iter().map(|t| t.to_string()).collect::<Vec<_>>()).collect()
}

/// Whether the clipboard now holds something concealed or transient (a copied password);
/// true when the clipboard could not be read (fail closed).
pub fn clipboard_sensitive() -> bool {
    pooled_or(true, || {
        NSPasteboard::generalPasteboard().pasteboardItems().is_some_and(|items| sensitive(&clipboard_types(&items)))
    })
}

/// A clipboard bigger than this (all its items and types together) cannot be put back after
/// a paste, so the paste is refused; reading stops as soon as the total passes it.
const MAX_RESTORE_BYTES: usize = 8 * 1024 * 1024;

/// Types an app usually provides lazily (file promises, dynamic types): reading them makes
/// the source app render them now, which can be slow or huge, so they are not saved.
fn lazy(kind: &str) -> bool {
    kind.starts_with("dyn.") || kind.to_ascii_lowercase().contains("promise")
}

/// Uncompressed image types: an item that also offers another type (PNG, a URL, text) is
/// saved without them, since one TIFF of a screenshot is tens of MB.
const HEAVY: [&str; 3] = ["public.tiff", "NeXT TIFF v4.0 pasteboard type", "com.apple.pict"];

/// The types of one item worth saving: not lazy, and no heavy image type when a lighter one
/// is there.
fn kept_kinds<S: AsRef<str>>(kinds: &[S]) -> Vec<&S> {
    let kinds: Vec<&S> = kinds.iter().filter(|kind| !lazy(kind.as_ref())).collect();
    let lighter = kinds.iter().any(|kind| !HEAVY.contains(&kind.as_ref()));
    kinds.into_iter().filter(|kind| !lighter || !HEAVY.contains(&kind.as_ref())).collect()
}

/// Reads `kinds` in order with `read` (data and its length), adding to the running `total`
/// of the whole clipboard; None as soon as it passes `MAX_RESTORE_BYTES`, without reading
/// the rest. A type that cannot be read is left out.
fn read_capped<K, T>(kinds: &[K], total: &mut usize, mut read: impl FnMut(&K) -> Option<(T, usize)>) -> Option<Vec<T>> {
    let mut kept = Vec::new();
    for kind in kinds {
        let Some((data, len)) = read(kind) else { continue };
        *total = total.saturating_add(len);
        if *total > MAX_RESTORE_BYTES {
            return None;
        }
        kept.push(data);
    }
    Some(kept)
}

/// Saves the clipboard to put back after a paste: every item's kept types (`kept_kinds`).
/// A clipboard that holds something sensitive is only cleared after. One over
/// `MAX_RESTORE_BYTES` in all, or one that could not be read, is refused (`Err`): the paste
/// would erase it and could not put it back.
pub fn save_clipboard() -> Result<Clipboard, String> {
    pooled_or(Err(UNREADABLE_CLIPBOARD.into()), || {
        let items = NSPasteboard::generalPasteboard().pasteboardItems().unwrap_or_default();
        if sensitive(&clipboard_types(&items)) {
            return Ok(Clipboard(None));
        }
        let read_item = |item: Retained<NSPasteboardItem>, total: &mut usize| {
            let kinds: Vec<String> = item.types().iter().map(|kind| kind.to_string()).collect();
            let read = |kind: &&String| {
                let kind = NSString::from_str(kind);
                item.dataForType(&kind).map(|data| (data.length(), kind, data)).map(|(len, kind, data)| ((kind, data), len))
            };
            read_capped(&kept_kinds(&kinds), total, read)
        };
        save_items(items.iter(), read_item).map(|saved| Clipboard(Some(saved)))
    })
}

/// Why a paste was not sent: the clipboard it would replace cannot be put back.
pub const CLIPBOARD_TOO_BIG: &str = "The clipboard holds more than 8 MB; PandaCode won't replace it. Use type instead, or copy something smaller.";
const UNREADABLE_CLIPBOARD: &str = "Could not read the clipboard to put it back afterwards, so nothing was pasted.";

/// Every item read with `read` (its kept entries, adding to the running total); an item over
/// the cap (`read_capped` None) refuses the whole save. Items with nothing kept are dropped.
fn save_items<I, T>(items: impl IntoIterator<Item = I>, mut read: impl FnMut(I, &mut usize) -> Option<Vec<T>>) -> Result<Vec<Vec<T>>, String> {
    let mut total = 0;
    let mut saved = Vec::new();
    for item in items {
        let entries = read(item, &mut total).ok_or(CLIPBOARD_TOO_BIG)?;
        if !entries.is_empty() {
            saved.push(entries);
        }
    }
    Ok(saved)
}

/// The agent's text, marked concealed and transient so clipboard managers do not keep it.
/// Returns the clipboard's change count after the write, which `restore_clipboard` compares.
/// An exception leaves no change count of ours (`isize::MIN`), so nothing is restored over it.
pub fn set_clipboard(text: &str) -> (isize, Result<(), String>) {
    pooled(|| {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        let item = NSPasteboardItem::new();
        // SAFETY: a framework constant.
        let mut written = item.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
        for marker in [CONCEALED, TRANSIENT] {
            written &= item.setData_forType(&NSData::new(), &NSString::from_str(marker));
        }
        let items: Vec<Retained<ProtocolObject<dyn objc2_app_kit::NSPasteboardWriting>>> = vec![ProtocolObject::from_retained(item)];
        let result = (written && board.writeObjects(&NSArray::from_retained_slice(&items))).then_some(()).ok_or_else(|| "Could not write the clipboard.".into());
        (board.changeCount(), result)
    })
    .unwrap_or_else(|error| (isize::MIN, Err(error)))
}

/// Puts `saved` back, but only while the clipboard still holds our write (change count
/// `ours`): a copy someone made since is left alone. Returns whether it was put back.
pub fn restore_clipboard(saved: Clipboard, ours: isize) -> bool {
    pooled_or(false, || {
        let board = NSPasteboard::generalPasteboard();
        if !still_ours(board.changeCount(), ours) {
            return false;
        }
        board.clearContents();
        let Some(saved) = saved.0 else { return true };
        let items: Vec<Retained<ProtocolObject<dyn objc2_app_kit::NSPasteboardWriting>>> = saved
            .iter()
            .map(|entries| {
                let item = NSPasteboardItem::new();
                for (kind, data) in entries {
                    item.setData_forType(data, kind);
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        if !items.is_empty() {
            board.writeObjects(&NSArray::from_retained_slice(&items));
        }
        true
    })
}

/// Whether the clipboard still holds the write that left change count `ours`.
fn still_ours(now: isize, ours: isize) -> bool {
    now == ours
}

#[cfg(test)]
mod tests {
    use super::{canonical_bundle, launched, launched_with, open_until, pick, targetable_accessory, wait_running, App, NSApplicationActivationPolicy, MENU_BAR_CALLS};

    #[test]
    fn canonical_bundle_takes_the_bundles_own_case() {
        assert_eq!(canonical_bundle(Some("com.apple.TextEdit".into()), "com.apple.textedit"), "com.apple.TextEdit");
        assert_eq!(canonical_bundle(Some("com.other.App".into()), "com.apple.textedit"), "com.apple.textedit");
        assert_eq!(canonical_bundle(None, "com.apple.textedit"), "com.apple.textedit");
    }

    fn named(name: &str, bundle_id: &str) -> App {
        App { name: name.into(), bundle_id: bundle_id.into(), pid: 1, active: false, hidden: false }
    }

    #[test]
    fn a_stop_ends_the_wait_for_a_launched_app() {
        let polls = std::cell::Cell::new(0);
        let stopped = || (polls.get() >= 3).then_some("stopped by the user.");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        let waited = wait_running(|| None::<App>, deadline, &stopped, |_| polls.set(polls.get() + 1));
        assert_eq!(waited.map(|r| r.map(|a| a.pid)), Some(Err("Not done: stopped by the user.".to_string())));
        assert_eq!(polls.get(), 3, "the stop is seen on the first poll after it");
        let found = wait_running(|| Some(7), deadline, &|| None, |_| panic!("found at once: no sleep"));
        assert_eq!(found, Some(Ok(7)));
        let past = std::time::Instant::now();
        assert_eq!(wait_running(|| None::<i32>, past, &|| None, |_| panic!("past the deadline: no sleep")), None);
    }

    #[test]
    fn the_launch_poll_never_takes_the_window_list_and_a_stop_ends_it() {
        let (lookups, polls) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let lookup = || {
            lookups.set(lookups.get() + 1);
            launched("com.example.pandacode.never-installed")
        };
        let stopped = || (polls.get() >= 50).then_some("stopped by the user.");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3600);
        let before = MENU_BAR_CALLS.with(|c| c.get());
        let waited = wait_running(lookup, deadline, &stopped, |_| polls.set(polls.get() + 1));
        assert_eq!(waited.map(|r| r.map(|a| a.pid)), Some(Err("Not done: stopped by the user.".to_string())));
        assert_eq!((lookups.get(), polls.get()), (50, 50), "one cheap lookup per poll until the stop");
        assert_eq!(MENU_BAR_CALLS.with(|c| c.get()), before, "no on-screen window list in the loop");
    }

    #[test]
    fn the_launch_poll_finds_an_app_whose_bundle_id_differs_only_in_case() {
        let (lookups, scans) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
        let find = || {
            launched_with(
                "com.apple.textedit",
                |bundle| {
                    lookups.set(lookups.get() + 1);
                    (bundle == "com.apple.TextEdit").then(|| named("TextEdit", bundle))
                },
                || {
                    scans.set(scans.get() + 1);
                    vec![named("Finder", "com.apple.finder"), named("TextEdit", "com.apple.TextEdit")]
                },
            )
        };
        let deadline = std::time::Instant::now() + super::RUNNING_CAP;
        let found = wait_running(find, deadline, &|| None, |_| panic!("found on the first poll: no sleep"));
        assert_eq!(found.map(|r| r.map(|a| a.bundle_id)), Some(Ok("com.apple.TextEdit".to_string())));
        assert_eq!((lookups.get(), scans.get()), (1, 1), "one exact lookup, then the scan");
        let exact = launched_with("com.apple.TextEdit", |b| Some(named("TextEdit", b)), || panic!("an exact hit never scans"));
        assert_eq!(exact.map(|a| a.bundle_id), Some("com.apple.TextEdit".to_string()));
        assert!(launched_with("com.apple.textedit", |_| None, || vec![named("Finder", "com.apple.finder")]).is_none());
    }

    #[test]
    fn a_stop_while_open_runs_kills_it_and_is_not_done() {
        // The guard is asked once before the spawn, then on each wait poll: it says stop
        // from its second call on, so only a kill can end a child that would run 30 s.
        let calls = std::cell::Cell::new(0);
        let stopped = || {
            calls.set(calls.get() + 1);
            (calls.get() >= 2).then_some("stopped by the user.")
        };
        let mut child = std::process::Command::new("/bin/sleep");
        child.arg("30");
        let started = std::time::Instant::now();
        assert_eq!(open_until(child, "com.example.app", &stopped), Err("Not done: stopped by the user.".to_string()));
        assert!(started.elapsed() < std::time::Duration::from_secs(25), "the child was killed, not waited out");
        assert!(calls.get() >= 3, "a poll during the run and the check after it saw the stop");
    }

    #[test]
    fn a_prefix_picks_only_a_single_app_and_never_for_launch_or_quit() {
        let preview = [named("Safari Technology Preview", "com.apple.SafariTechnologyPreview")];
        assert!(pick(&preview, "Safari", false).is_none(), "launch and quit match exactly");
        assert_eq!(pick(&preview, "safari", true).map(|a| a.name), Some("Safari Technology Preview".into()), "one app starts with it");
        let mail = [named("Mailspring", "com.getmailspring.Mailspring"), named("Mailbutler", "com.mailbutler")];
        assert!(pick(&mail, "Mail", true).is_none(), "two apps start with it");
        let both = [mail[0].clone(), named("Mail", "com.apple.mail")];
        assert_eq!(pick(&both, "mail", true).map(|a| a.bundle_id), Some("com.apple.mail".into()), "an exact name beats a prefix");
        assert_eq!(pick(&both, "COM.APPLE.MAIL", false).map(|a| a.name), Some("Mail".into()), "an exact bundle id");
        assert!(pick(&both, "  ", true).is_none());
    }

    #[test]
    fn only_menu_bar_apps_with_something_on_screen_are_targets() {
        assert!(targetable_accessory(NSApplicationActivationPolicy::Accessory, true));
        assert!(!targetable_accessory(NSApplicationActivationPolicy::Accessory, false), "a background agent with nothing shown");
        assert!(!targetable_accessory(NSApplicationActivationPolicy::Prohibited, true), "a helper without UI");
        assert!(!targetable_accessory(NSApplicationActivationPolicy::Regular, true), "Dock apps come from `list`");
    }

    #[test]
    fn presence_needs_an_unlocked_session_on_the_console() {
        let (on, off, missing, odd) = (Some(Some(Some(true))), Some(Some(Some(false))), Some(None), Some(Some(None)));
        assert!(!super::away(missing, on), "unlocked, on the console: present");
        assert!(!super::away(off, on));
        assert!(super::away(on, on), "locked");
        assert!(super::away(odd, on), "an unreadable lock flag");
        assert!(super::away(missing, off), "another user's session has the console");
        assert!(super::away(missing, missing), "no console flag: fail closed");
        assert!(super::away(missing, odd));
        assert!(super::away(None, None), "no GUI session");
    }

    #[test]
    fn concealed_clipboards_are_not_restored() {
        assert!(super::sensitive(&["public.utf8-plain-text", "org.nspasteboard.ConcealedType"]));
        assert!(super::sensitive(&["org.nspasteboard.TransientType"]));
        assert!(super::sensitive(&["org.nspasteboard.AutoGeneratedType"]));
        assert!(!super::sensitive(&["public.utf8-plain-text", "public.rtf"]));
        assert!(!super::sensitive::<&str>(&[]));
    }

    #[test]
    fn lazy_and_huge_clipboard_items_are_not_restored() {
        assert!(super::lazy("dyn.ah62d4rv4gu8y"));
        assert!(super::lazy("com.apple.pasteboard.promised-file-url"));
        assert!(super::lazy("NSPromiseContentsPboardType"));
        assert!(!super::lazy("public.utf8-plain-text") && !super::lazy("public.png"));
        assert_eq!(super::kept_kinds(&["public.tiff", "public.png", "dyn.x"]), [&"public.png"], "PNG over TIFF, no lazy type");
        assert_eq!(super::kept_kinds(&["public.tiff", "public.utf8-plain-text"]), [&"public.utf8-plain-text"]);
        assert_eq!(super::kept_kinds(&["public.tiff", "dyn.x"]), [&"public.tiff"], "a TIFF alone is kept");
        let reads = std::cell::Cell::new(0);
        let read = |len: &usize| {
            reads.set(reads.get() + 1);
            Some((*len, *len))
        };
        let mut total = 0;
        assert_eq!(super::read_capped(&[10, 20], &mut total, read), Some(vec![10, 20]));
        assert_eq!(total, 30, "the total runs across items");
        reads.set(0);
        let over = [super::MAX_RESTORE_BYTES, 1, 5, 5];
        assert_eq!(super::read_capped(&over, &mut total, read), None, "over 8 MB in all");
        assert_eq!(reads.get(), 1, "reading stops once the total passes the cap");
        let mut total = 0;
        assert_eq!(super::read_capped(&[1, 2], &mut total, |len| (*len != 1).then_some((*len, *len))), Some(vec![2]), "an unreadable type is left out");
        assert_eq!(super::read_capped(&[super::MAX_RESTORE_BYTES - 2], &mut total, read), Some(vec![super::MAX_RESTORE_BYTES - 2]), "exactly at the cap");
        assert_eq!(super::read_capped::<usize, usize>(&[], &mut 0, read), Some(vec![]));
    }

    #[test]
    fn a_clipboard_too_big_to_put_back_refuses_the_paste() {
        let read = |kinds: Vec<usize>, total: &mut usize| super::read_capped(&kinds, total, |len| Some((*len, *len)));
        assert_eq!(super::save_items(vec![vec![10], vec![], vec![20, 5]], read), Ok(vec![vec![10], vec![20, 5]]), "items with nothing kept are dropped");
        let over = vec![vec![super::MAX_RESTORE_BYTES - 1], vec![2]];
        assert_eq!(super::save_items(over, read), Err(super::CLIPBOARD_TOO_BIG.to_string()), "over 8 MB across items: refused, never an empty backup");
        assert_eq!(super::save_items(Vec::<Vec<usize>>::new(), read), Ok(vec![]), "an empty clipboard is saved as empty");
    }

    #[test]
    fn a_copy_during_the_paste_hold_is_not_overwritten() {
        assert!(super::still_ours(41, 41), "nothing else wrote: restore");
        assert!(!super::still_ours(42, 41), "the user copied meanwhile: leave it");
    }
}
