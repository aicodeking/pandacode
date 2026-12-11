//! Take over: the user takes the apps the agents are using back, without stopping the agents.
//! Every act batch and app action running now in a held app (or in no known app yet) ends at
//! its next step, as with Stop (`run::Stop::why`); calls into other apps go on. The apps stay the user's (`held`, checked by `run::permit`) until
//! Hand back. Nothing latches: the stop generation does not move (the turn's host keeps its
//! tools), `STOPPED_SINCE` stays as it was (Always allow still applies) and no grant is
//! forgotten. A stop (the user's, or turning computer use off) ends the hold too. Memory only.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

/// What a running batch's agent is told (after "Not done: ").
pub const TAKEN_OVER: &str = "the user took over the app. Wait for them to hand it back or ask.";

/// Bumped by every take over (`taken`).
static TAKEN: AtomicU64 = AtomicU64::new(0);
/// Each bundle id a take over held (lowercased) and that take over's generation.
static TAKEN_AT: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

/// The held apps (bundle id, name) and the stop generation they were taken under: a stop
/// since (`stop_all`, which turning computer use off runs too) ends the hold.
struct Held {
    stop: u64,
    apps: Vec<(String, String)>,
}
static HELD: Mutex<Option<Held>> = Mutex::new(None);

pub fn generation() -> u64 {
    TAKEN.load(Ordering::SeqCst)
}

/// Why a new call on `bundle` must not run (after "Not done: "): the user holds it.
pub fn held(bundle: &str) -> Option<String> {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    if held.as_ref().is_some_and(|h| h.stop != super::stop_generation()) {
        *held = None;
    }
    let (_, name) = held.as_ref()?.apps.iter().find(|(id, _)| id.eq_ignore_ascii_case(bundle))?;
    Some(format!("the user has control of {name}. Wait for them to hand it back or ask."))
}

/// Ends the running calls into `bundles` without the stop latch (and those whose app is not
/// known yet: `taken`).
pub fn take_over(bundles: &[String]) {
    // Locked across the bump: `taken` never sees the new generation without its bundles.
    let mut at = TAKEN_AT.lock().unwrap_or_else(|p| p.into_inner());
    let now = TAKEN.fetch_add(1, Ordering::SeqCst) + 1;
    let at = at.get_or_insert_with(HashMap::new);
    for bundle in bundles {
        at.insert(bundle.to_lowercase(), now);
    }
    super::cursor::hide();
}

/// Whether a take over since generation `since` took `bundle`, the app a call works in; any
/// take over since does when the call's app is not known (`None`): it fails closed.
pub fn taken(bundle: Option<&str>, since: u64) -> bool {
    if generation() == since {
        return false;
    }
    let Some(bundle) = bundle else { return true };
    let at = TAKEN_AT.lock().unwrap_or_else(|p| p.into_inner());
    at.as_ref().and_then(|at| at.get(&bundle.to_lowercase())).is_some_and(|taken| *taken > since)
}

/// Holds `apps` (bundle id, name) for the user, besides any already held. Returns the held
/// apps' names.
pub fn hold(apps: Vec<(String, String)>) -> Vec<String> {
    let stop = super::stop_generation();
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    let mut kept = held.take().filter(|h| h.stop == stop).map(|h| h.apps).unwrap_or_default();
    for app in apps {
        if !kept.iter().any(|(id, _)| id == &app.0) {
            kept.push(app);
        }
    }
    let names = kept.iter().map(|(_, name)| name.clone()).collect();
    *held = Some(Held { stop, apps: kept });
    names
}

/// The held apps' names (`computer_status`'s `held`), empty when none or a stop ended the hold.
pub fn held_names() -> Vec<String> {
    let held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    held.as_ref().filter(|h| h.stop == super::stop_generation()).map(|h| h.apps.iter().map(|(_, name)| name.clone()).collect()).unwrap_or_default()
}

/// The user gives every held app back.
pub fn hand_back() {
    *HELD.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// What a take over holds: every busy bundle (`busy`: bundle id, name), named as it runs
/// (`running`: bundle id, name) when it does. By bundle id, never by name: two apps may share
/// a name (Code and Code - Insiders both show "Code").
fn hold_targets(running: &[(String, String)], busy: &[(String, String)]) -> Vec<(String, String)> {
    busy.iter()
        .filter(|(bundle, _)| !bundle.is_empty())
        .map(|(bundle, name)| {
            let shown = running.iter().find(|(id, _)| id == bundle).map_or(name, |(_, running)| running);
            (bundle.clone(), shown.clone())
        })
        .collect()
}

/// The apps the busy batches are using (`run::busy_bundles`).
#[cfg(target_os = "macos")]
fn busy_apps() -> Vec<(String, String)> {
    let running: Vec<(String, String)> = super::mac::apps::list().into_iter().map(|app| (app.bundle_id, app.name)).collect();
    hold_targets(&running, &super::run::busy_bundles())
}
#[cfg(not(target_os = "macos"))]
fn busy_apps() -> Vec<(String, String)> {
    Vec::new()
}

/// Holds `apps`, then ends the running calls into them (`end`: `take_over`). In this order: a call that
/// arrives in between already finds the hold (`held`), instead of reading the new generation
/// and passing `run::permit` before the hold is in place.
fn take_over_holding(apps: Vec<(String, String)>, end: impl FnOnce(&[String])) -> Vec<String> {
    let bundles: Vec<String> = apps.iter().map(|(bundle, _)| bundle.clone()).collect();
    let names = hold(apps);
    end(&bundles);
    names
}

/// The busy chip's Take over: the names of the apps the user now holds.
#[tauri::command]
pub async fn computer_take_over() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(|| take_over_holding(busy_apps(), take_over)).await.map_err(|e| e.to_string())
}

/// The chip's Hand back.
#[tauri::command]
pub async fn computer_hand_back() -> Result<(), String> {
    hand_back();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn safari() -> Vec<(String, String)> {
        vec![("com.apple.Safari".into(), "Safari".into())]
    }

    #[test]
    fn take_over_moves_only_its_own_generation() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        let (stop, latched, mine) = (super::super::stop_generation(), super::super::stopped_since_enabled(), generation());
        take_over(&[]);
        assert_eq!(super::super::stop_generation(), stop, "the host is not latched");
        assert_eq!(super::super::stopped_since_enabled(), latched, "Always allow is not paused");
        assert_ne!(generation(), mine, "running calls end");
        hand_back();
    }

    #[test]
    fn held_refuses_until_hand_back() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        assert_eq!(hold(safari()), vec!["Safari".to_string()]);
        assert_eq!(held("com.apple.safari").as_deref(), Some("the user has control of Safari. Wait for them to hand it back or ask."));
        assert_eq!(held("com.apple.TextEdit"), None, "only the held app");
        hand_back();
        assert_eq!(held("com.apple.Safari"), None);
    }

    #[test]
    fn a_hold_is_in_place_before_running_calls_end() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        let before = generation();
        let names = take_over_holding(safari(), |bundles| {
            assert!(held("com.apple.Safari").is_some(), "held before the generation moves");
            assert_eq!(bundles, ["com.apple.Safari".to_string()]);
            take_over(bundles);
        });
        assert_eq!(names, vec!["Safari".to_string()]);
        assert_ne!(generation(), before);
        assert_eq!(held_names(), vec!["Safari".to_string()]);
        hand_back();
        assert!(held_names().is_empty());
    }

    #[test]
    fn a_take_over_ends_only_calls_into_its_apps() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        let since = generation();
        assert!(!taken(Some("com.apple.Safari"), since) && !taken(None, since), "no take over yet");
        take_over(&["com.apple.Safari".to_string()]);
        assert!(taken(Some("com.apple.safari"), since), "the held app's call ends");
        assert!(!taken(Some("com.apple.TextEdit"), since), "another app's call goes on");
        assert!(taken(None, since), "a call whose app is not known yet ends: fails closed");
        assert!(!taken(Some("com.apple.Safari"), generation()), "a call that started after it goes on");
        hand_back();
    }

    #[test]
    fn take_over_holds_only_the_busy_bundle_when_two_apps_share_a_name() {
        let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
        let running = [pair("com.microsoft.VSCode", "Code"), pair("com.microsoft.VSCodeInsiders", "Code")];
        let busy = [pair("com.microsoft.VSCodeInsiders", "Code")];
        assert_eq!(hold_targets(&running, &busy), vec![pair("com.microsoft.VSCodeInsiders", "Code")]);
        assert_eq!(hold_targets(&running, &[pair("com.example.Gone", "Gone")]), vec![pair("com.example.Gone", "Gone")], "a busy app not listed running is still held");
        assert!(hold_targets(&running, &[]).is_empty());
    }

    #[test]
    fn a_stop_ends_the_hold() {
        let _serial = super::super::PENDING_TESTS.blocking_lock();
        hold(safari());
        super::super::stop_all();
        assert_eq!(held("com.apple.Safari"), None);
        assert!(held_names().is_empty(), "the status lists nothing held after a stop");
        assert_eq!(hold(Vec::new()), Vec::<String>::new(), "a later take over starts afresh");
        hand_back();
    }
}
