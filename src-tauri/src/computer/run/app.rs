//! The app tool: list, launch (in the background), activate, hide and quit.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use super::{allowed_app, approved, leased, native, permit, present, refresh_walls, snapshot, string, turn, walls_known, Busy, FocusGuard, Stop};
use crate::computer::activity::{self, Outcome};
use crate::computer::approval::{self, Scope};
use crate::computer::mac::{
    self,
    apps::{self, App},
};
use crate::computer::policy;

/// How long a launch waits for the app's first window, which a snapshot reads.
const FIRST_WINDOW: Duration = Duration::from_secs(3);
const WINDOW_POLL: Duration = Duration::from_millis(100);

/// How a launch's wait for the first window ended.
#[derive(Debug, PartialEq)]
enum FirstWindow {
    Shown,
    /// The app finished launching and still had no window (a menu bar or windowless app).
    None,
    /// `FIRST_WINDOW` passed, or a stop.
    Waited,
}

/// Waits (at most `FIRST_WINDOW`, and not past a stop) until the launched app `pid` has a
/// window, or has finished launching without one.
async fn first_window(pid: i32, stop: &Stop) -> Result<FirstWindow, String> {
    let stop = stop.clone();
    native(move || {
        let probe = || (mac::apps::finished_launching(pid) != Some(false), !mac::ax::Element::application(pid).quick().elements("AXWindows").is_empty());
        Ok(await_window(probe, Instant::now() + FIRST_WINDOW, || stop.hit(), std::thread::sleep))
    })
    .await
}

/// Polls `probe` (finished launching, has a window) every `WINDOW_POLL` until a window shows,
/// two polls in a row find the app launched with none (one grace poll: an app may open its
/// window just after it finished launching), `deadline` passes or `stopped()`.
fn await_window(probe: impl Fn() -> (bool, bool), deadline: Instant, stopped: impl Fn() -> bool, mut sleep: impl FnMut(Duration)) -> FirstWindow {
    let mut finished_before = false;
    loop {
        let (finished, window) = probe();
        if window {
            return FirstWindow::Shown;
        }
        if finished && finished_before {
            return FirstWindow::None;
        }
        finished_before = finished;
        if Instant::now() >= deadline || stopped() {
            return FirstWindow::Waited;
        }
        sleep(WINDOW_POLL);
    }
}

/// Starts `bundle` without bringing it forward (hidden too when `hidden`), puts the user's app
/// back in front if it came forward anyway (the note says so), and lists the launch in the
/// activity. A stop ends the launch as not done.
async fn background_launch(app: &tauri::AppHandle, session: &str, stop: &Stop, bundle: &str, name: &str, hidden: bool) -> Result<(App, String), String> {
    let (session_id, id, stop) = (session.to_string(), bundle.to_string(), stop.clone());
    let (handle, shown) = (app.clone(), name.to_string());
    let result = native(move || {
        present("pandacode_computer_app", Some("launch")).map_err(|f| f.message)?;
        // The agent's name is a database lookup: here, off the async runtime.
        let _busy = Busy::of(&handle, &session_id, &shown, &id);
        let front = apps::frontmost();
        let launched = mac::apps::launch_until(&id, hidden, &|| stop.why())?;
        let note = FocusGuard::new(&session_id, launched.clone(), front).check().map(|n| format!(" {n}.")).unwrap_or_default();
        Ok((launched, note))
    })
    .await;
    match &result {
        Ok(_) => activity::record_as(app, session, "app", name, &format!("Launched {name}{}", if hidden { " hidden" } else { "" }), Outcome::Ok),
        Err(error) if error.starts_with(activity::NOT_DONE) => activity::record_as(app, session, "app", name, &format!("Not done in {name}: {}", activity::body(error)), Outcome::NotDone),
        Err(error) => activity::record_as(app, session, "app", name, &format!("Could not launch {name}: {error}"), Outcome::Failed),
    }
    result
}

/// The launched app's first snapshot (tree mode, default line cap), read as
/// `pandacode_computer_snapshot` reads it: behind the page walls, in this call's turn and
/// within its deadline. The launch's approval covers it (Act includes View).
async fn first_snapshot(app: &tauri::AppHandle, session: &str, stop: &Stop, launched: App) -> Result<String, String> {
    let held = turn(session, stop, &launched).await?;
    let (handle, session, stop) = (app.clone(), session.to_string(), stop.clone());
    native(move || {
        let _held = held;
        walls_known(refresh_walls(&handle).err().as_ref(), mac::may_show_web(&launched.bundle_id, Some(launched.pid))).map_err(|f| f.message)?;
        let tree = snapshot(&handle, &session, &stop, launched, &json!({}))?;
        Ok(tree.as_str().unwrap_or_default().to_string())
    })
    .await
}

/// A launch's result: what is running, then its first snapshot, or why there is none (the
/// agent takes one itself).
fn with_tree(told: String, tree: Result<String, String>) -> String {
    match tree {
        Ok(tree) => format!("{told}\n{tree}"),
        Err(error) => format!("{told}\nNo snapshot yet ({error}); take one with pandacode_computer_snapshot."),
    }
}

/// Apps an agent may be told about: none that is never driven (password managers, security
/// UI, System Settings, PandaCode itself). Terminals stay listed; the switch gates them.
pub(super) fn listable(app: &App) -> bool {
    policy::denied(&app.bundle_id, app.pid as u32 == std::process::id(), true).is_none()
}


pub(super) async fn manage(app: &tauri::AppHandle, session: &str, stop: &Stop, args: &Value) -> Result<Value, String> {
    let action = string(args, "action").unwrap_or_default();
    if action == "list" {
        return native(|| Ok(json!(list_text(&mac::apps::list().into_iter().filter(listable).collect::<Vec<_>>())))).await;
    }
    let query = string(args, "app").ok_or("Missing argument: app")?;
    let purpose = approval::purpose(args["purpose"].as_str());
    if action == "launch" {
        let lookup = query.clone();
        // Exactly: "Mail" must not find Mailspring and report it running.
        let running = native(move || Ok(mac::apps::find_exact(&lookup))).await?;
        if let Some(running) = running {
            // The policy first: a protected app is refused, not reported as running.
            if let Err(refused) = allowed_app(&running.name, &running.bundle_id, Some(running.pid)) {
                activity::record_as(app, session, "app", &running.name, &format!("Blocked {}: {}", running.name, refused.body()), Outcome::Denied);
                return Err(refused.message);
            }
            return Ok(json!(format!("{} ({}) is already running.", running.name, running.bundle_id)));
        }
        let lookup = query.clone();
        let (bundle, name) = native(move || mac::apps::installed_bundle(&lookup).ok_or_else(|| format!("No app named {lookup} was found in Applications."))).await?;
        // The app's own name, not the agent's words, is what the prompt and "always" keep.
        permit(app, session, stop, ("app", Scope::Act), &bundle, &name, None, purpose.as_deref()).await?;
        // Hidden and in the background (`open -g -j`), as T3 Code does.
        let (launched, note) = background_launch(app, session, stop, &bundle, &name, true).await?;
        if first_window(launched.pid, stop).await? == FirstWindow::None {
            return Ok(json!(format!("{} ({}) is running, hidden and in the background, with no window yet: a snapshot needs one (its menu, e.g. File > New, or pandacode_computer_app activate may open one).{note}", launched.name, launched.bundle_id)));
        }
        let told = format!("{} ({}) is running, hidden and in the background: actions by ref work; pointer actions need a visible window (pandacode_computer_app activate shows it).{note}", launched.name, launched.bundle_id);
        return Ok(json!(with_tree(told, first_snapshot(app, session, stop, launched).await)));
    }
    let (verb, did): (_, &'static str) = match action.as_str() {
        "activate" => ("Brought forward", "brought forward"),
        "hide" => ("Hid", "hidden"),
        "quit" => ("Asked to quit", "asked to quit"),
        _ => return Err("Unknown app action.".into()),
    };
    // Quit matches exactly (an existing grant would skip its prompt for the wrong app).
    let target = approved(app, session, stop, "app", Scope::Act, (query, action == "quit"), purpose.as_deref()).await?;
    let held = leased(app, session, stop, "app", &target).await?;
    let (handle, session_id, name, bundle, pid, kind) = (app.clone(), session.to_string(), target.name.clone(), target.bundle_id.clone(), target.pid, action.clone());
    // As with act, the lease and the busy chip last until the work really ends, even when the
    // host drops this call first.
    let done = native(move || {
        let _held = held;
        present("pandacode_computer_app", Some(&kind)).map_err(|f| f.message)?;
        let _busy = Busy::of(&handle, &session_id, &name, &bundle);
        match kind.as_str() {
            "activate" => mac::apps::activate(pid),
            "hide" => mac::apps::hide(pid),
            _ => mac::apps::quit(pid),
        }
        .map(|()| did)
    })
    .await;
    match &done {
        Ok(_) => activity::record_as(app, session, "app", &target.name, &format!("{verb} {}", target.name), Outcome::Ok),
        Err(error) => activity::record_as(app, session, "app", &target.name, &format!("Could not {action} {}: {error}", target.name), Outcome::Failed),
    }
    Ok(json!(format!("{} {}.", target.name, done?)))
}

/// `app list`: one app per line, name and bundle id; the pid too where two share a name.
fn list_text(apps: &[App]) -> String {
    if apps.is_empty() {
        return "No app that computer use may drive is running.".into();
    }
    let shared = |app: &App| apps.iter().filter(|other| other.name.eq_ignore_ascii_case(&app.name)).count() > 1;
    apps.iter().map(|app| if shared(app) { format!("{} ({}) pid {}\n", app.name, app.bundle_id, app.pid) } else { format!("{} ({})\n", app.name, app.bundle_id) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windowless_app_ends_the_launch_wait_once_it_finished_launching() {
        let far = Instant::now() + Duration::from_secs(60);
        let polls = std::cell::Cell::new(0);
        let windowless = || {
            polls.set(polls.get() + 1);
            (polls.get() > 1, false)
        };
        assert_eq!(await_window(windowless, far, || false, |_| {}), FirstWindow::None);
        assert_eq!(polls.get(), 3, "launching, then launched twice in a row (one grace poll)");
        polls.set(0);
        let late_window = || {
            polls.set(polls.get() + 1);
            (true, polls.get() == 2)
        };
        assert_eq!(await_window(late_window, far, || false, |_| {}), FirstWindow::Shown, "a window just after launching still counts");
        assert_eq!(await_window(|| (false, false), Instant::now(), || false, |_| {}), FirstWindow::Waited, "still launching at the deadline");
        assert_eq!(await_window(|| (false, false), far, || true, |_| panic!("no sleep after a stop")), FirstWindow::Waited);
    }

    #[test]
    fn a_launch_carries_its_first_snapshot_or_says_why_not() {
        assert_eq!(with_tree("Notes is running.".into(), Ok("Window: Notes\ne1 button New\n".into())), "Notes is running.\nWindow: Notes\ne1 button New\n");
        assert_eq!(with_tree("Notes is running.".into(), Err("Not done: stopped".into())), "Notes is running.\nNo snapshot yet (Not done: stopped); take one with pandacode_computer_snapshot.");
    }

    #[test]
    fn the_app_list_is_one_line_per_app_with_a_pid_only_for_shared_names() {
        let app = |name: &str, bundle_id: &str, pid| App { name: name.into(), bundle_id: bundle_id.into(), pid, active: false, hidden: false };
        let apps = [app("Safari", "com.apple.Safari", 10), app("Code", "com.microsoft.VSCode", 11), app("Code", "com.microsoft.VSCodeInsiders", 12)];
        assert_eq!(list_text(&apps), "Safari (com.apple.Safari)\nCode (com.microsoft.VSCode) pid 11\nCode (com.microsoft.VSCodeInsiders) pid 12\n");
        assert_eq!(list_text(&[]), "No app that computer use may drive is running.");
    }
}
