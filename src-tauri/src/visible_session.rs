//! Which tasks the desktop window shows (`set_visible_session`), and the stream coalescing
//! window each task gets from it.

use super::*;
use std::time::Duration;

#[derive(Default)]
pub(crate) struct VisibleSession {
    pub(crate) session_id: Option<String>,
    pub(crate) secondary_session_id: Option<String>,
    pub(crate) extra_session_ids: Vec<String>,
    pub(crate) generation: Option<u64>,
    pub(crate) reported: bool,
}

const MAX_EXTRA_VISIBLE_SESSIONS: usize = 64;

impl VisibleSession {
    pub(crate) fn update(
        &mut self,
        session_id: Option<String>,
        secondary_session_id: Option<String>,
        extra_session_ids: Option<Vec<String>>,
        generation: Option<u64>,
    ) {
        if let Some(generation) = generation {
            if self.generation.is_some_and(|latest| generation <= latest) {
                return;
            }
            self.generation = Some(generation);
        }
        self.reported = true;
        let clean_str = |id: &str| {
            let trimmed = id.trim();
            (!trimmed.is_empty() && trimmed.len() <= 256).then(|| trimmed.to_owned())
        };
        self.session_id = session_id.as_deref().and_then(clean_str);
        self.secondary_session_id = secondary_session_id.as_deref().and_then(clean_str);
        let mut extras = Vec::new();
        if let Some(ids) = extra_session_ids {
            for raw in ids {
                if extras.len() >= MAX_EXTRA_VISIBLE_SESSIONS {
                    break;
                }
                let Some(id) = clean_str(&raw) else { continue; };
                if self.session_id.as_deref() == Some(id.as_str())
                    || self.secondary_session_id.as_deref() == Some(id.as_str())
                    || extras.iter().any(|existing| existing == &id)
                {
                    continue;
                }
                extras.push(id);
            }
        }
        self.extra_session_ids = extras;
    }

    pub(crate) fn includes(&self, session_id: &str) -> bool {
        self.session_id.as_deref() == Some(session_id)
            || self.secondary_session_id.as_deref() == Some(session_id)
            || self.extra_session_ids.iter().any(|id| id == session_id)
    }

    pub(crate) fn is_reported(&self) -> bool {
        self.reported
            || self.session_id.is_some()
            || self.secondary_session_id.is_some()
            || !self.extra_session_ids.is_empty()
    }

    pub(crate) fn desktop_shows(&self, session_id: &str) -> bool {
        !self.is_reported() || self.includes(session_id)
    }

    pub(crate) fn coalesce_window(&self, session_id: &str, web_visible: impl FnOnce() -> bool) -> Duration {
        if self.desktop_shows(session_id) || web_visible() {
            providers::COALESCE_WINDOW
        } else {
            providers::BACKGROUND_COALESCE_WINDOW
        }
    }
}

/// The desktop window's visible tasks and its latest sequenced report share one lock.
pub(crate) static VISIBLE_SESSION: std::sync::RwLock<VisibleSession> = std::sync::RwLock::new(
    VisibleSession {
        session_id: None,
        secondary_session_id: None,
        extra_session_ids: Vec::new(),
        generation: None,
        reported: false,
    },
);

/// Whether the desktop window is currently displaying `session_id` (or has not reported yet).
pub(crate) fn desktop_shows(session_id: &str) -> bool {
    let visible = VISIBLE_SESSION.read().unwrap_or_else(|poison| poison.into_inner());
    visible.desktop_shows(session_id)
}

/// Tasks visible on the desktop or in a web viewer use `providers::COALESCE_WINDOW` (33 ms).
/// Until the desktop window reports once, every task counts as visible; an explicit empty
/// report (no open task or hidden window) leaves tasks hidden unless a web viewer watches them.
/// Hidden tasks use `providers::BACKGROUND_COALESCE_WINDOW`.
pub(crate) fn coalesce_window(session_id: &str, web_server: Option<&web_server::WebServer>) -> Duration {
    let visible = VISIBLE_SESSION.read().unwrap_or_else(|poison| poison.into_inner());
    visible.coalesce_window(session_id, || web_server.is_some_and(|server| server.is_viewing(session_id)))
}

/// The desktop window names the tasks it shows. Web reports are handled by the web server.
#[tauri::command]
pub(crate) async fn set_visible_session(
    session_id: Option<String>,
    generation: Option<u64>,
    secondary_session_id: Option<String>,
    viewer_id: Option<String>,
    extra_session_ids: Option<Vec<String>>,
) -> Result<()> {
    let _ = viewer_id;
    VISIBLE_SESSION.write().unwrap_or_else(|poison| poison.into_inner())
        .update(session_id, secondary_session_id, extra_session_ids, generation);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_uses_foreground_cadence_for_the_desktop_main_and_secondary() {
        let mut visible = VisibleSession::default();
        let window = |visible: &VisibleSession, id| visible.coalesce_window(id, || false);
        assert_eq!(window(&visible, "other"), providers::COALESCE_WINDOW);
        visible.update(Some("main".into()), Some("btw".into()), None, Some(1));
        assert_eq!(window(&visible, "main"), providers::COALESCE_WINDOW);
        assert_eq!(window(&visible, "btw"), providers::COALESCE_WINDOW);
        assert_eq!(window(&visible, "other"), providers::BACKGROUND_COALESCE_WINDOW);
        visible.update(Some("main".into()), None, None, Some(2));
        assert_eq!(window(&visible, "btw"), providers::BACKGROUND_COALESCE_WINDOW);
    }

    #[test]
    fn visible_session_tracks_extra_tile_ids_deduped_and_bounded() {
        let mut visible = VisibleSession::default();
        let mut ids: Vec<String> = (0..80).map(|i| format!("tile-{i}")).collect();
        ids.insert(0, "main".into());
        ids.insert(1, "btw".into());
        ids.insert(2, "   ".into());
        ids.insert(3, "x".repeat(257));
        ids.insert(4, "tile-0".into());
        visible.update(Some("main".into()), Some("btw".into()), Some(ids), Some(1));
        assert!(visible.includes("main"));
        assert!(visible.includes("btw"));
        assert!(visible.includes("tile-0"));
        assert!(visible.includes("tile-63"));
        assert!(!visible.includes("tile-64"));
        assert_eq!(visible.extra_session_ids.len(), MAX_EXTRA_VISIBLE_SESSIONS);
        assert_eq!(visible.coalesce_window("tile-0", || false), providers::COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("tile-64", || false), providers::BACKGROUND_COALESCE_WINDOW);
    }

    #[test]
    fn visible_session_uses_background_cadence_when_desktop_reports_empty_or_hidden() {
        let mut visible = VisibleSession::default();
        // Before the desktop reports anything, every session streams at foreground cadence.
        assert_eq!(visible.coalesce_window("a", || false), providers::COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("b", || false), providers::COALESCE_WINDOW);

        // Viewing session A gives A the foreground cadence and B the background cadence.
        visible.update(Some("a".into()), None, None, Some(1));
        assert_eq!(visible.coalesce_window("a", || false), providers::COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("b", || false), providers::BACKGROUND_COALESCE_WINDOW);

        // An empty or hidden desktop view leaves only web viewers on the foreground cadence.
        visible.update(None, None, None, Some(2));
        assert_eq!(visible.coalesce_window("a", || false), providers::BACKGROUND_COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("b", || false), providers::BACKGROUND_COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("a", || true), providers::COALESCE_WINDOW);
        assert_eq!(visible.coalesce_window("b", || true), providers::COALESCE_WINDOW);

        // An initial empty report also applies the background cadence to unwatched tasks.
        let mut empty_start = VisibleSession::default();
        empty_start.update(None, None, None, Some(1));
        assert_eq!(empty_start.coalesce_window("a", || false), providers::BACKGROUND_COALESCE_WINDOW);
        assert_eq!(empty_start.coalesce_window("a", || true), providers::COALESCE_WINDOW);
    }

    #[test]
    fn stale_visibility_reports_cannot_overwrite_the_newer_task() {
        let mut visible = VisibleSession::default();
        visible.update(Some("newer".into()), Some("btw".into()), Some(vec!["tile-1".into()]), Some(2));
        visible.update(Some("older".into()), None, None, Some(1));
        visible.update(None, None, None, Some(2));
        assert_eq!(visible.session_id.as_deref(), Some("newer"));
        assert_eq!(visible.secondary_session_id.as_deref(), Some("btw"));
        assert!(visible.includes("tile-1"));

        visible.update(Some("legacy".into()), None, None, None);
        visible.update(Some("older".into()), None, None, Some(1));
        assert_eq!(visible.session_id.as_deref(), Some("legacy"));
        assert!(visible.secondary_session_id.is_none());
        assert!(visible.extra_session_ids.is_empty());
    }
}
