//! `pandacode://open?session=<id>`: lets another app (Tuck's notch, a script, a launcher)
//! bring up a task, the way `vscode://anthropic.claude-code/open?session=<id>` does in VS Code.
//! `id` is a PandaCode task id, or the agent's own session id (Claude Code's `session_id`,
//! a Codex thread id), which PandaCode keeps as the task's resume id.
//!
//! macOS hands the link to the running app as `RunEvent::Opened`; the scheme is declared in
//! `Info.plist`. Opening a link only shows a task: it never sends, starts or changes anything.

#[cfg(any(target_os = "macos", test))]
use std::sync::Mutex;
#[cfg(target_os = "macos")]
use tauri::{AppHandle, Manager};
#[cfg(any(target_os = "macos", test))]
use tauri::Url;

/// The latest linked task, held until the workspace page has subscribed to task events.
#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
pub(crate) struct PendingDeepLinkQueue {
    ready: bool,
    task: Option<String>,
}

#[cfg(any(target_os = "macos", test))]
impl PendingDeepLinkQueue {
    /// Returns the task to emit now, or keeps it for the next `mark_ready`.
    /// The newest link always replaces one still waiting.
    pub(crate) fn deliver_or_queue(&mut self, task_id: String, has_main_webview: bool) -> Option<String> {
        if self.ready && has_main_webview {
            self.task = None;
            return Some(task_id);
        }
        self.task = Some(task_id);
        None
    }

    /// The page has subscribed: returns the waiting task once.
    pub(crate) fn mark_ready(&mut self) -> Option<String> {
        self.ready = true;
        self.task.take()
    }

    /// The page reloaded or closed. A waiting task stays for the next page.
    pub(crate) fn mark_unavailable(&mut self) {
        self.ready = false;
    }
}

/// The id of the latest link macOS delivered before `setup()` managed the store and the queue.
#[cfg(target_os = "macos")]
static EARLY: Mutex<Option<String>> = Mutex::new(None);

/// Takes the id a link asked for before setup, once.
#[cfg(any(target_os = "macos", test))]
fn take_early(early: &Mutex<Option<String>>) -> Option<String> {
    early.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take()
}

/// Returns the id to open now, or keeps it for setup. The newest link always replaces an older one.
#[cfg(any(target_os = "macos", test))]
fn open_or_keep(early: &Mutex<Option<String>>, id: String, set_up: bool) -> Option<String> {
    let mut early = early.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *early = None;
    if set_up {
        return Some(id);
    }
    *early = Some(id);
    None
}

/// Opens the link that arrived before setup, now that the store and the queue are managed.
/// Its window was already asked to show.
#[cfg(target_os = "macos")]
pub(crate) fn open_early_link(app: &AppHandle) {
    if let Some(task) = take_early(&EARLY).and_then(|id| resolve(app, &id)) {
        crate::deliver_deep_link_task(app, task);
    }
}

/// Opens the task each `pandacode://open` link names. Other links are ignored.
#[cfg(target_os = "macos")]
pub fn open_urls(app: &AppHandle, urls: &[Url]) {
    for url in urls {
        match requested_session(url) {
            Some(id) => open(app, &id),
            None => eprintln!("pandacode: ignored link {}", url.scheme()),
        }
    }
}

/// The session a link asks for: `pandacode://open?session=<id>`.
#[cfg(any(target_os = "macos", test))]
fn requested_session(url: &Url) -> Option<String> {
    if url.scheme() != "pandacode"
        || url.host_str() != Some("open")
        || !url.path().is_empty()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let mut query = url.query_pairs();
    let (key, id) = query.next()?;
    if key != "session" || query.next().is_some() {
        return None;
    }
    let id = id.into_owned();
    let valid = !id.is_empty()
        && id.len() <= 128
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some(id)
}

/// The PandaCode task for an id: the task itself, else the task resuming that agent session.
#[cfg(target_os = "macos")]
fn resolve(app: &AppHandle, id: &str) -> Option<String> {
    let state = app.try_state::<crate::AppState>()?;
    let store = state.store.lock().ok()?;
    if let Ok(session) = store.session(id) {
        return Some(session.id);
    }
    ["claude", "codex"]
        .iter()
        .find_map(|provider| store.imported_task(provider, id).ok().flatten())
}

#[cfg(target_os = "macos")]
fn open(app: &AppHandle, id: &str) {
    let set_up = app.try_state::<crate::AppState>().is_some() && app.try_state::<Mutex<PendingDeepLinkQueue>>().is_some();
    let task = open_or_keep(&EARLY, id.to_owned(), set_up).and_then(|id| resolve(app, &id));
    // Like a Dock click, show even for an unknown id and retry attachment
    // if Keep Editing left just the native window.
    crate::tray::show(app);
    if let Some(task) = task {
        crate::deliver_deep_link_task(app, task);
    }
}

#[cfg(test)]
mod tests {
    use super::{open_or_keep, requested_session, take_early, PendingDeepLinkQueue};
    use std::sync::Mutex;
    use tauri::Url;

    fn id(link: &str) -> Option<String> {
        requested_session(&Url::parse(link).unwrap())
    }

    #[test]
    fn reads_the_session_from_an_open_link() {
        let uuid = "1d7ccb3a-409e-4ee8-87af-44ee349b6cc5";
        assert_eq!(id(&format!("pandacode://open?session={uuid}")).as_deref(), Some(uuid));
    }

    #[test]
    fn deep_link_reaches_a_ready_main_with_a_browser_guest_and_requeues_after_reload() {
        let mut links = PendingDeepLinkQueue::default();
        // Cold start: the page exists before it subscribes, and only the newest link opens.
        assert_eq!(links.deliver_or_queue("a".into(), false), None);
        assert_eq!(links.deliver_or_queue("b".into(), true), None);
        assert_eq!(links.mark_ready().as_deref(), Some("b"));
        assert_eq!(links.mark_ready(), None);

        // Look main up by its own label, as get_webview does, whatever else its window hosts.
        let webviews = ["main", "browser-guest"];
        assert_eq!(links.deliver_or_queue("a".into(), webviews.contains(&"main")).as_deref(), Some("a"));
        assert_eq!(links.task, None);

        links.mark_unavailable();
        assert_eq!(links.deliver_or_queue("b".into(), true), None);
        assert_eq!(links.deliver_or_queue("c".into(), true), None);
        links.mark_unavailable();
        assert_eq!(links.mark_ready().as_deref(), Some("c"), "a second reload keeps the waiting link");
        assert_eq!(links.mark_ready(), None);

        // A link that found no webview must not replay after a newer one was delivered.
        assert_eq!(links.deliver_or_queue("old".into(), false), None);
        assert_eq!(links.deliver_or_queue("new".into(), true).as_deref(), Some("new"));
        assert_eq!(links.mark_ready(), None);
    }

    #[test]
    fn a_link_before_setup_waits_for_the_queue_and_the_newest_wins() {
        let early = Mutex::new(None);
        for link in ["pandacode://open?session=a", "pandacode://open?session=b", "pandacode://open?session=../etc"] {
            // As `open_urls` does: only a valid link gets this far.
            if let Some(id) = id(link) {
                assert_eq!(open_or_keep(&early, id, false), None, "{link}");
            }
        }
        let mut links = PendingDeepLinkQueue::default();
        let waiting = take_early(&early).expect("the link survives until setup");
        assert_eq!(links.deliver_or_queue(waiting, true), None);
        assert_eq!(links.mark_ready().as_deref(), Some("b"));
        assert_eq!(take_early(&early), None, "a link opens once");
    }

    #[test]
    fn a_link_after_setup_opens_at_once_and_drops_an_early_one() {
        let early = Mutex::new(None);
        assert_eq!(open_or_keep(&early, "old".into(), false), None);
        assert_eq!(open_or_keep(&early, "new".into(), true).as_deref(), Some("new"));
        assert_eq!(take_early(&early), None);
    }

    #[test]
    fn rejects_ambiguous_open_links() {
        for link in [
            "pandacode://open/",
            "pandacode://open/abc",
            "pandacode://open/extra/path?session=abc",
            "pandacode://open?session=abc&session=abc",
            "pandacode://open?session=abc&%73ession=def",
            "pandacode://user:pass@open?session=abc",
            "pandacode://open:42?session=abc",
            "pandacode://open?session=abc#fragment",
            "pandacode://open?session=abc#",
            "pandacode://open?session=abc&other=def",
        ] {
            assert_eq!(id(link), None, "{link}");
        }
    }

    #[test]
    fn ignores_other_links_and_odd_ids() {
        assert_eq!(id("pandacode://settings?session=abc"), None);
        assert_eq!(id("https://open?session=abc"), None);
        assert_eq!(id("pandacode://open?session=../etc"), None);
        assert_eq!(id("pandacode://open?session="), None);
        assert_eq!(id(&format!("pandacode://open?session={}", "a".repeat(129))), None);
    }
}
