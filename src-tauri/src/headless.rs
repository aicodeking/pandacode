//! Headless host mode: `pandacode serve` (docs/headless.md) runs the desktop runtime with
//! no window and no webview on an always-on server, hosting PandaCode Connect clients —
//! the mobile app and other computers' PandaCode see it as a computer and can start,
//! watch, steer and approve tasks on it. The window's few real jobs for a server (queue
//! drain, pull-request links, limit resumes) run natively here instead; see start_services.

use crate::{message_queue, AppState};
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use tauri::{Emitter, Manager};

static SERVE: AtomicBool = AtomicBool::new(false);

/// True inside a `pandacode serve` process. Native hooks key off this instead of a window.
pub(crate) fn active() -> bool {
    SERVE.load(Ordering::Relaxed)
}

/// What this `serve` invocation does. One per process.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Serve,
    /// With `code_file`, enrolls at a PandaOS relay with the code in that file; with `token_file`,
    /// signs in with the `{token, account}` the relay's admin `sign-in-host` printed (remote/host_enroll.rs).
    SignIn { name: Option<String>, code_file: Option<PathBuf>, token_file: Option<PathBuf> },
    /// Prints this computer as `sign-in-host` takes it, `{"id","name","platform","publicKey"}`, and exits.
    DeviceJson { name: Option<String> },
    SignOut,
    FullAccess { enabled: bool },
    ExportBots { path: PathBuf },
    Version,
    /// `--devices`, `--grant`, `--revoke` (headless_grants.rs): run before the app is built.
    Grants { op: crate::headless_grants::Op, json: bool },
}

/// Flags that ride along with serving (or a first-run sign-in) rather than being an op.
#[derive(Debug, Default, PartialEq, Eq)]
struct Modifiers {
    import: Option<PathBuf>,
    /// `--port`: also serve the web UI (web_server.rs) on this port; 0 picks a free one.
    web_port: Option<u16>,
    /// `--host`: the web UI's address (default 127.0.0.1).
    web_host: Option<IpAddr>,
    /// `--allowed-host` (repeatable): extra `Host` names the web UI answers to, for a TLS
    /// terminator such as Tailscale Serve in front of a loopback bind.
    web_allowed_hosts: Vec<String>,
}

/// `pandacode … serve …`: true when the argument was handled; the process then serves
/// until it is stopped (or exits after a settings command). Everything else is the desktop
/// app. `serve` may sit anywhere in argv, so `pandacode --port 8787 serve` is a host launch
/// and not a desktop one.
pub fn handle() -> bool {
    // A crash guard relaunch adds its mark (crash_guard.rs); no command takes it.
    let args: Vec<String> = std::env::args().skip(1).filter(|arg| !crate::crash_guard::is_restart_flag(arg)).collect();
    if !is_serve(&args) {
        return false;
    }
    match parse(&serve_args(&args)) {
        // Only the grants file: no app, display or relay connection next to a running serve.
        Ok((Command::Grants { op, json }, _)) => std::process::exit(crate::headless_grants::run(op, json)),
        Ok((Command::Version, _)) => {
            print_version();
            std::process::exit(0)
        }
        Ok((command, modifiers)) => {
            SERVE.store(true, Ordering::Relaxed);
            // A server has no Secret Service agent: the 0600 file backend is serve's default.
            // Set PANDACODE_SECRETS_FILE=0 to use the OS store anyway.
            if std::env::var_os("PANDACODE_SECRETS_FILE").is_none() {
                std::env::set_var("PANDACODE_SECRETS_FILE", "1");
            }
            serve(command, modifiers)
        }
        Err(help) => {
            eprintln!("{help}");
            std::process::exit(2)
        }
    }
}

/// The args that belong to `serve`: everything but the `serve` token itself, wherever it
/// sits. Flags before `serve` count too, so `pandacode --port 8787 serve` hosts with the
/// web UI instead of silently dropping `--port`.
fn serve_args(args: &[String]) -> Vec<String> {
    args.iter().filter(|arg| arg.as_str() != "serve").cloned().collect()
}

/// Whether this launch is a `serve` one at all.
fn is_serve(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "serve")
}

/// `serve --version`/`-V`: the host prints its version and exits instead of starting.
fn print_version() {
    println!("pandacode {}", env!("CARGO_PKG_VERSION"));
}

/// `pandacode --version`/`-V` as the whole command line: true when it was handled, so a
/// server can be asked what it runs over SSH without starting a GUI or needing a display.
pub fn handle_version() -> bool {
    let args: Vec<String> = std::env::args().skip(1).filter(|arg| !crate::crash_guard::is_restart_flag(arg)).collect();
    if args.len() != 1 || !matches!(args[0].as_str(), "--version" | "-V") {
        return false;
    }
    print_version();
    true
}

/// Builds the app with no window and runs it until an explicit exit. Never returns.
fn serve(command: Command, modifiers: Modifiers) -> ! {
    let Modifiers { import, web_port, web_host, web_allowed_hosts } = modifiers;
    #[allow(unused_mut)]
    let mut context = crate::app_context();
    if web_port.is_some() {
        keep_hidden_main(&mut context);
    }
    // Only a host is guarded; settings commands exit on their own.
    let host = matches!(command, Command::Serve | Command::SignIn { .. });
    let builder = tauri::Builder::default();
    // Recovery of the web host's hidden main may need the native restart dialog.
    #[cfg(any(windows, target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_dialog::init());
    let built = builder
        .setup(move |app| {
            // Tauri panics on a setup error, which the crash guard would take for a crash,
            // relaunch into the same failure and pause.
            let dir = crate::setup_common(app).unwrap_or_else(|error| startup_failed(&error));
            match web_port {
                // The web UI's calls run through the main webview, so it stays: hidden, blank.
                Some(port) => start_web(app.handle(), port, web_host, web_allowed_hosts),
                // No window on a server: close the one from tauri.conf.json right away; the
                // run loop keeps the process alive (see on_run_event). Users watch from their
                // devices, never from here.
                None => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.hide();
                        let _ = window.close();
                    }
                }
            }
            start(app.handle(), &dir, command, import, web_port.is_some());
            Ok(())
        })
        .invoke_handler(|invoke: tauri::ipc::Invoke<tauri::Wry>| {
            if invoke.message.webview_ref().label() != "main" {
                invoke.resolver.reject("Browser content has no application access.");
                return true;
            }
            crate::main_invoke_handler(invoke)
        })
        .build(context);
    let app = built.unwrap_or_else(|error| startup_failed(&error));
    // After a successful build, before the run loop: setup and everything the host does run
    // inside `run`, so nothing of the running host goes unguarded.
    if host {
        crate::crash_guard::start(crate::crash_guard::Mode::Serve);
    }
    app.run(crate::on_run_event);
    std::process::exit(0)
}

/// With the web UI on, the main window from tauri.conf.json is still created (web calls
/// are replayed through its webview) but never shown and never loads the desktop page.
fn keep_hidden_main(context: &mut tauri::Context<tauri::Wry>) {
    for window in &mut context.config_mut().app.windows {
        if window.label == "main" {
            window.visible = false;
            window.url = tauri::WebviewUrl::External("about:blank".parse().expect("static URL"));
        }
    }
}

/// Starts the web UI for this run, or exits: a host asked to serve it must not run without it.
fn start_web(app: &tauri::AppHandle, port: u16, host: Option<IpAddr>, allowed_hosts: Vec<String>) {
    let status = crate::web_server::start_from_cli(app, port, host, &allowed_hosts).unwrap_or_else(|error| startup_failed(&error));
    crate::web_server::print_start_notice(&status, host);
}

/// A `serve` that cannot start says why and exits with status 1. It is a deliberate exit for
/// the crash guard: a relaunch would only fail the same way.
fn startup_failed(error: &dyn std::fmt::Display) -> ! {
    eprintln!("pandacode serve could not start: {error}");
    crate::crash_guard::notify_exit();
    std::process::exit(1)
}

/// Per-command startup, run from setup.
/// `web`: the web UI is serving, so a plain `serve` runs even without Connect.
fn start(app: &tauri::AppHandle, dir: &std::path::Path, command: Command, import: Option<PathBuf>, web: bool) {
    match command {
        // `handle` prints the version and exits before the app is built.
        Command::Version => unreachable!("serve --version exits before the app starts"),
        // `handle` runs these before building the app.
        Command::Grants { op, json } => std::process::exit(crate::headless_grants::run(op, json)),
        Command::ExportBots { path } => match crate::headless_bots::run_export(app, &path) {
            Ok(()) => {
                println!("Bot configuration written to {}.", path.display());
                std::process::exit(0)
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1)
            }
        },
        Command::SignOut => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::remote::headless_sign_out(&app).await;
                println!("Signed out of PandaCode Connect.");
                std::process::exit(0)
            });
        }
        Command::FullAccess { enabled } => match crate::remote::headless_set_full_access(dir, enabled) {
            Ok(()) => {
                println!("Full access for remote tasks is {}.", if enabled { "on" } else { "off" });
                std::process::exit(0)
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1)
            }
        },
        Command::DeviceJson { name } => match crate::remote::host_enroll::device_json(dir, name) {
            Ok(device) => {
                println!("{device}");
                std::process::exit(0)
            }
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1)
            }
        },
        Command::SignIn { name, code_file, token_file } => {
            let (app, dir) = (app.clone(), dir.to_owned());
            tauri::async_runtime::spawn(async move {
                if let Err(error) = crate::remote::headless_sign_in(&dir, name, code_file, token_file).await {
                    eprintln!("Sign-in failed: {error}");
                    std::process::exit(1)
                }
                crate::remote::headless_reload(&app, &dir);
                if let Some(path) = import {
                    crate::headless_bots::run_import(&app, &path);
                }
                start_services(app);
            });
        }
        Command::Serve => {
            // (why Connect can't host, what a web-only serve says instead)
            let unavailable = if !crate::remote::configured() {
                Some((
                    "Remote access is not configured in this build (PANDACODE_RELAY_URL with PANDACODE_GITHUB_CLIENT_ID, or PANDACODE_RELAY_AUTH=pairing for a PandaOS relay).",
                    "PandaCode Connect is not configured in this build; serving the web UI only.",
                ))
            } else if !crate::remote::signed_in(dir) {
                Some((
                    "This server is not signed in to PandaCode Connect. Run: pandacode serve --sign-in",
                    "Not signed in to PandaCode Connect (pandacode serve --sign-in); serving the web UI only.",
                ))
            } else {
                None
            };
            // Without the web UI, a serve that can't host exits before touching any bots.
            if let (Some((error, _)), false) = (unavailable, web) {
                eprintln!("{error}");
                std::process::exit(1)
            }
            if let Some(path) = import {
                crate::headless_bots::run_import(app, &path);
            }
            if let Some((_, note)) = unavailable {
                println!("{note}");
                start_services(app.clone());
                return;
            }
            // serve exists to host: flip the host switch if a saved sign-in left it off.
            if !crate::remote::host_enabled(dir) {
                if let Err(error) = crate::remote::headless_set_host_enabled(dir, true) {
                    eprintln!("Could not enable hosting: {error}");
                    std::process::exit(1)
                }
                crate::remote::headless_reload(app, dir);
                println!("Hosting was off in the saved sign-in; turned it on.");
            }
            start_services(app.clone());
        }
    }
}

/// The serve-only services: Ctrl-C/SIGTERM, one status line for journald, native limit
/// resumes, and the queue the previous run left behind.
fn start_services(app: tauri::AppHandle) {
    let signals = app.clone();
    tauri::async_runtime::spawn(async move {
        #[cfg(unix)]
        {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = term.recv() => {},
            }
        }
        #[cfg(not(unix))]
        let _ = tokio::signal::ctrl_c().await;
        println!("Shutting down; waiting for running agents (up to 12s)…");
        signals.exit(0);
    });
    let status = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut last = String::new();
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let line = crate::remote::headless_status(&status);
            if line != last {
                println!("{line}");
                last = line;
            }
        }
    });
    let limits = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let state = limits.state::<AppState>();
            if state.shutdown.load(Ordering::SeqCst) != 0 {
                break;
            }
            let due = state
                .store
                .lock()
                .ok()
                .and_then(|store| store.due_limit_resumes(crate::storage::now() + 1000).ok())
                .unwrap_or_default();
            for session_id in due {
                if crate::run_requests::lock_agents(&state.agents).map(|agents| agents.contains_key(&session_id)).unwrap_or(true) {
                    continue;
                }
                println!("serve: resuming {session_id} at its usage-limit reset");
                // A follow-up: it takes the task's last run origin.
                let origin = crate::turn_origin::Origin::from_unattended(crate::turn_origin::follow_up_unattended(&session_id));
                let send = crate::send_message(
                    limits.clone(),
                    limits.state::<AppState>(),
                    session_id.clone(),
                    "Continue where you left off.".into(),
                    None,
                    None,
                    origin,
                );
                match finish_limit_resume(&session_id, send, |id, reason, seq| emit_queue_hold(&limits, id, reason, seq)).await {
                    Ok(Some(seq)) => {
                        let _ = limits.emit("queue-changed", serde_json::json!({ "sessionId": session_id, "held": false, "holdSeq": seq }));
                        drain_queue(limits.clone(), session_id);
                    }
                    Ok(None) => {}
                    Err(error) => eprintln!("serve: the limit resume could not be sent: {error}"),
                }
            }
        }
    });
    // Queued messages from before the restart: remote clients have no Resume button, so
    // serve delivers them once the resumed cloud runs have had a moment to re-attach.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        let state = app.state::<AppState>();
        let queued: Vec<String> = state
            .store
            .lock()
            .ok()
            .and_then(|store| message_queue::list(&store, None).ok())
            .map(|entries| entries.into_iter().map(|entry| entry.session_id).collect())
            .unwrap_or_default();
        for session_id in queued.into_iter().collect::<BTreeSet<_>>() {
            drain_queue(app.clone(), session_id);
        }
    });
}

/// Both host modes hold ordinary queues at an unclean run end. The bot gateway
/// waits for the next clean bot turn and separately honors explicit holds.
pub(crate) fn run_end_hold_reason(successful: bool, stopped: bool, limited: bool, is_bot: bool) -> Option<&'static str> {
    if is_bot {
        None
    } else if limited {
        Some("limited")
    } else if stopped {
        Some("stopped")
    } else if !successful {
        Some("failed")
    } else {
        None
    }
}

async fn finish_limit_resume(
    session_id: &str,
    send: impl Future<Output = crate::Result<()>>,
    notify: impl FnOnce(&str, &str, u64),
) -> crate::Result<Option<u64>> {
    // Keep the hold until the continuation takes its place ahead of any queued follow-up.
    match send.await {
        Ok(()) => Ok(message_queue::clear_queue_hold_if(session_id, &["limited", "reset", "restart"])),
        Err(error) => {
            if let Some(seq) = message_queue::hold_queue_if_unheld(session_id, "failed") {
                notify(session_id, "failed", seq);
            }
            Err(error)
        }
    }
}

pub(crate) fn release_limited_hold_to_reset(session_id: &str, notify: impl FnOnce(&str, &str, u64)) -> bool {
    let Some(seq) = message_queue::transition_queue_hold_reason(session_id, "limited", "reset") else {
        return false;
    };
    notify(session_id, "reset", seq);
    true
}

pub(crate) fn emit_queue_hold(app: &tauri::AppHandle, session_id: &str, reason: &str, hold_seq: u64) {
    let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id, "held": true, "reason": reason, "holdSeq": hold_seq }));
}

pub(crate) fn hold_queue(app: &tauri::AppHandle, session_id: &str, reason: &str) {
    let seq = message_queue::set_queue_hold_state(session_id, true, Some(reason));
    emit_queue_hold(app, session_id, reason, seq);
}

static DRAINING: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);

struct DrainGuard<'a> {
    session_id: &'a str,
    finished: bool,
}

impl DrainGuard<'_> {
    fn finish_or_continue(&mut self) -> bool {
        let mut draining = DRAINING.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pending) = draining.get_mut(self.session_id) {
            if std::mem::take(pending) {
                return true;
            }
        }
        draining.remove(self.session_id);
        self.finished = true;
        false
    }
}

impl Drop for DrainGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            DRAINING.lock().unwrap_or_else(PoisonError::into_inner).remove(self.session_id);
        }
    }
}

fn try_begin_drain(session_id: &str) -> Option<DrainGuard<'_>> {
    let mut draining = DRAINING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pending) = draining.get_mut(session_id) {
        *pending = true;
        return None;
    }
    draining.insert(session_id.to_owned(), false);
    Some(DrainGuard { session_id, finished: false })
}

/// Sends the next queued message of a finished task — the window's dispatchQueue (main.ts)
/// and the bot gateway's native drain, for tasks that have neither. Holds the queue like
/// the desktop does: archived or still-limited tasks wait (the limit-resume send ends a
/// run, which then drains), and bot conversations are the gateway's. Sync: spawns the
/// send itself, so callers can chain it after their own run-end work.
pub(crate) fn drain_queue(app: tauri::AppHandle, session_id: String) {
    tauri::async_runtime::spawn(async move {
        let Some(mut draining) = try_begin_drain(&session_id) else { return };
        loop {
            let starting = crate::remote::mirror::starts::starting(&app, &session_id);
            if let Some(entry) = claim_next_queued(&app.state::<AppState>(), &session_id, starting) {
                let _ = app.emit("queue-changed", serde_json::json!({ "sessionId": session_id }));
                let (context, image_ids) = crate::bots::gateway::queued_prompt(&entry.attachments);
                let images = (!image_ids.is_empty()).then_some(image_ids);
                println!("serve: sending the next queued message to {session_id}");
                if let Err(error) = crate::send_message_from(
                    app.clone(),
                    app.state::<AppState>(),
                    session_id.clone(),
                    format!("{}{context}", entry.text),
                    images,
                    None,
                    crate::turn_origin::Origin::from_unattended(entry.unattended),
                    Some(message_queue::entry_send_id(&entry)),
                )
                .await
                {
                    // A failed launch puts the entry back first; no run ends, so the queue holds.
                    let state = app.state::<AppState>();
                    if let Ok(store) = state.store.lock() {
                        if let Err(lost) = message_queue::restore(&store, &entry) {
                            // The id, never the text: after a crash restart this goes to serve-restart.log.
                            eprintln!("serve: queued message {} for {session_id} lost after a failed launch: {lost}", entry.id);
                        }
                    }
                    hold_queue(&app, &session_id, "failed");
                    eprintln!("serve: couldn't send the next queued message: {error}");
                }
            }
            if !draining.finish_or_continue() {
                break;
            }
        }
    });
}

/// `starting`: a start of this task, or of the draft it is, on another computer is pending. Its
/// follow-ups are for that computer: they move to its task or are held, and never run here. So are those
/// a finished or failed start left ([`crate::storage::Store::queue_elsewhere`]), also after a restart.
pub(crate) fn claim_next_queued(state: &AppState, session_id: &str, starting: bool) -> Option<message_queue::QueuedMessage> {
    if starting || crate::architect::busy_task(state, session_id).ok()? {
        return None;
    }
    let store = state.store.lock().ok()?;
    // Bot conversations drain through the bot gateway.
    if crate::bots::owner_of(&store, session_id).ok().flatten().is_some() {
        return None;
    }
    if store.queue_elsewhere(session_id).ok()? {
        return None;
    }
    let task = store.session(session_id).ok()?;
    if !can_drain(session_id, task.archived, task.limited_at, task.limited_until, crate::storage::now()) {
        return None;
    }
    let entry = message_queue::list(&store, Some(session_id)).ok()?.into_iter().next()?;
    if message_queue::is_queue_held(session_id) {
        return None;
    }
    let entry = message_queue::take(&store, &entry.id).map_err(|error| {
        eprintln!("serve: could not take the next queued message: {error}");
    }).ok()?;
    // Launched here, never by the webview: no origin record to keep.
    crate::turn_origin::delivered(Some(&entry.id));
    Some(entry)
}

/// A task may take its next queued message when it is live and not inside a usage limit —
/// limitActive in src/usage-limit.ts: a limit without a known reset holds indefinitely.
fn can_drain(session_id: &str, archived: bool, limited_at: Option<i64>, limited_until: Option<i64>, now: i64) -> bool {
    !archived
        && limited_at.is_none_or(|_at| limited_until.is_some_and(|until| until <= now))
        && !message_queue::is_queue_held(session_id)
}

/// An agent tool or a remote client queued (or removed) a message. The run-end hook drains
/// finished tasks; this covers a message queued while the task sits idle.
/// The desktop's webview answers `queue-changed` itself, so only `serve` drains here (no
/// double send), and drain_queue still skips a task whose agent is running.
pub(crate) fn queue_changed(app: &tauri::AppHandle, session_id: &str) {
    if !drains_natively(active()) {
        return;
    }
    drain_queue(app.clone(), session_id.to_owned());
}

/// Whether a queue change drains natively: only on a headless host, which has no webview.
fn drains_natively(headless: bool) -> bool {
    headless
}

fn parse(args: &[String]) -> Result<(Command, Modifiers), String> {
    let mut name: Option<String> = None;
    let mut modifiers = Modifiers::default();
    let mut code_file: Option<PathBuf> = None;
    let mut token_file: Option<PathBuf> = None;
    let mut device_json = false;
    let mut sign_in = false;
    let mut command = Command::Serve;
    let mut ops = 0;
    let mut json = false;
    let mut grants: Option<crate::headless_grants::Op> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" => return Err(help()),
            "--version" | "-V" => {
                command = Command::Version;
                ops += 1;
            }
            "--sign-in" => {
                sign_in = true;
                ops += 1;
            }
            "--sign-out" => {
                command = Command::SignOut;
                ops += 1;
            }
            "--full-access" => {
                command = Command::FullAccess { enabled: true };
                ops += 1;
            }
            "--no-full-access" => {
                command = Command::FullAccess { enabled: false };
                ops += 1;
            }
            "--export-bots" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--export-bots needs a file path.\n\n{}", help()))?;
                command = Command::ExportBots { path: PathBuf::from(value) };
                ops += 1;
                index += 1;
            }
            "--import-bots" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--import-bots needs a file path.\n\n{}", help()))?;
                modifiers.import = Some(PathBuf::from(value));
                index += 1;
            }
            "--port" | "-p" => {
                let value = args.get(index + 1).ok_or_else(|| format!("--port needs a port number.\n\n{}", help()))?;
                modifiers.web_port = Some(crate::web_server::parse_port(value).map_err(|error| format!("{error}\n\n{}", help()))?);
                index += 1;
            }
            "--host" => {
                let value = args.get(index + 1).ok_or_else(|| format!("--host needs an IP address.\n\n{}", help()))?;
                modifiers.web_host = Some(crate::web_server::parse_host(value).map_err(|error| format!("{error}\n\n{}", help()))?);
                index += 1;
            }
            "--allowed-host" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--allowed-host needs a host name.\n\n{}", help()))?;
                modifiers.web_allowed_hosts.push(value.clone());
                index += 1;
            }
            "--device-json" => {
                device_json = true;
                ops += 1;
            }
            "--devices" => {
                grants = Some(crate::headless_grants::Op::List);
                ops += 1;
            }
            "--grant" => {
                let (Some(device), Some(level)) = (args.get(index + 1), args.get(index + 2)) else {
                    return Err(format!("--grant needs a device id and a level: --grant <device-id> <view|control|full>.\n\n{}", help()));
                };
                let device = crate::remote::grants::admin::device_id(device)?;
                let scope = crate::remote::grants::admin::grant_level(level)?;
                grants = Some(crate::headless_grants::Op::Grant { device, scope });
                ops += 1;
                index += 2;
            }
            "--revoke" => {
                let device = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--revoke needs a device id.\n\n{}", help()))?;
                grants = Some(crate::headless_grants::Op::Revoke { device: crate::remote::grants::admin::device_id(device)? });
                ops += 1;
                index += 1;
            }
            "--json" => json = true,
            "--relay-token-file" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--relay-token-file needs a file path.\n\n{}", help()))?;
                token_file = Some(PathBuf::from(value));
                index += 1;
            }
            "--pair-code-file" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--pair-code-file needs a file path.\n\n{}", help()))?;
                code_file = Some(PathBuf::from(value));
                index += 1;
            }
            "--device-name" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| format!("--device-name needs a name.\n\n{}", help()))?;
                name = Some(value.clone());
                index += 1;
            }
            other => return Err(format!("Unknown flag `{other}`.\n\n{}", help())),
        }
        index += 1;
    }
    if ops > 1 {
        return Err(format!(
            "Choose one: --sign-in, --sign-out, --full-access, --no-full-access, --export-bots, --version, --device-json, --devices, --grant, --revoke.\n\n{}",
            help()
        ));
    }
    if let Some(op) = grants {
        if modifiers != Modifiers::default() || name.is_some() || code_file.is_some() || token_file.is_some() {
            return Err(format!("--devices, --grant and --revoke take only --json.\n\n{}", help()));
        }
        return Ok((Command::Grants { op, json }, Modifiers::default()));
    }
    if json {
        return Err(format!("--json only works with --devices, --grant or --revoke.\n\n{}", help()));
    }
    if code_file.is_some() && token_file.is_some() {
        return Err(format!("Choose one: --pair-code-file or --relay-token-file.\n\n{}", help()));
    }
    if token_file.is_some() && name.is_some() {
        return Err(format!("--device-name does not apply with --relay-token-file: the name was set when the token was made (--device-json --device-name).\n\n{}", help()));
    }
    // Built at the end, so flags work in any order.
    if sign_in {
        command = Command::SignIn { name, code_file, token_file };
    } else if device_json {
        command = Command::DeviceJson { name };
    } else if code_file.is_some() {
        return Err(format!("--pair-code-file only works with --sign-in.\n\n{}", help()));
    } else if token_file.is_some() {
        return Err(format!("--relay-token-file only works with --sign-in.\n\n{}", help()));
    }
    // An import composes only with serving (or a first-run sign-in): the exiting ops
    // would silently ignore the file.
    let serving = matches!(command, Command::Serve | Command::SignIn { .. });
    if modifiers.import.is_some() && !serving {
        return Err(format!("--import-bots only works with serve or --sign-in.\n\n{}", help()));
    }
    if (modifiers.web_port.is_some() || modifiers.web_host.is_some() || !modifiers.web_allowed_hosts.is_empty()) && !serving {
        return Err(format!("--port, --host and --allowed-host only work with serve or --sign-in.\n\n{}", help()));
    }
    if modifiers.web_host.is_some() && modifiers.web_port.is_none() {
        return Err(format!("--host needs --port.\n\n{}", help()));
    }
    if !modifiers.web_allowed_hosts.is_empty() && modifiers.web_port.is_none() {
        return Err(format!("--allowed-host needs --port.\n\n{}", help()));
    }
    modifiers.web_allowed_hosts = crate::web_server::validate_allowed_hosts(&modifiers.web_allowed_hosts)
        .map_err(|error| format!("{error}\n\n{}", help()))?;
    Ok((command, modifiers))
}

fn help() -> String {
    "PandaCode headless host (docs/headless.md)

Usage: pandacode serve [--sign-in [--device-name <name>] [--pair-code-file <file> | --relay-token-file <file>]] [--device-json [--device-name <name>]] [--sign-out] [--full-access | --no-full-access] [--export-bots <file>] [--import-bots <file>] [--port|-p <port> [--host <addr>] [--allowed-host <name>]...] [--version]
       pandacode serve --devices [--json]
       pandacode serve --grant <device-id> <view|control|full> [--json]
       pandacode serve --revoke <device-id> [--json]

Runs this computer as an always-on PandaCode Connect host: your devices see it as a
computer; what each may do on it (watch, steer, approve, start tasks) is the grant this host
gives it. A new device starts pending until you grant it with --grant (docs/headless.md,
Device grants). Linux servers run it under `xvfb-run -a pandacode serve …` (a display is
required to start, none is used; --devices, --grant and --revoke need none).

  --sign-in              First run: sign in with the GitHub device flow, enable hosting, then serve.
  --sign-out             Forget the Connect sign-in on this server and exit.
  --full-access          Let remote devices pick Full access (no approvals); exits after saving.
  --no-full-access       Require approvals again (the default); exits after saving.
  --device-name <name>   Name shown to your devices when signing in (default: the hostname).
  --pair-code-file <file>
                         With --sign-in on a PandaOS relay (PANDACODE_RELAY_URL plus
                         PANDACODE_RELAY_AUTH=pairing): enroll with the code from
                         `pandaos-relay enroll-host` saved in <file>, instead of GitHub.
  --relay-token-file <file>
                         With --sign-in on a PandaOS relay: sign in with the {\"token\",\"account\"}
                         JSON that `pandaos-relay sign-in-host <device-json>` printed into <file>
                         (the server's own host: no code, no rate limit). Checks the token is for
                         this computer and its key, then serves. Delete <file> afterwards.
  --device-json          Print this computer as sign-in-host takes it,
                         {\"id\",\"name\",\"platform\",\"publicKey\"}, and exit. Creates and saves its key
                         and id on first use; --device-name sets the name.
  --device-name <name>   Name shown to your devices when signing in (default: the hostname).
  --import-bots <file>   Create/update bots, channels, schedules and rules from a JSON file
                         (docs/headless.md), then serve. Re-applying a file converges.
  --export-bots <file>   Write every bot's configuration (no secrets) to a JSON file and exit.
  --port, -p <port>      Also serve the PandaCode web UI on this port (0 picks a free one) and
                         print its link with the access token. Works without a Connect sign-in.
  --host <addr>          The web UI's address (default 127.0.0.1). Anything but loopback is
                         plain HTTP: prefer 127.0.0.1 with SSH port forwarding
                         (ssh -L <port>:127.0.0.1:<port> <server>), or bind a private
                         Tailscale/WireGuard interface IP.
  --allowed-host <name>  Also answer requests whose Host is this name (repeatable; needs
                         --port). Use it for a name in front of a loopback bind, such as
                         Tailscale Serve, which terminates HTTPS. The bearer token is still
                         required and Origin must still match Host.
  --version, -V          Print `pandacode <version>` and exit 0 without starting the host.
  --devices              List the devices that asked this host for access, with their grant
                         (pending, view, control, full, blocked), and exit.
  --grant <device-id> <view|control|full>
                         Give a listed device that access here (a pending one becomes usable)
                         and exit. A running serve applies it on the device's next request.
  --revoke <device-id>   Take a device's grant back (it is pending again) and exit.
  --json                 With --devices, --grant or --revoke: print one JSON line instead.
                         Run these as the user that runs serve; they only touch its
                         connect-grants.json."
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued_task(team_status: Option<&str>) -> (AppState, String) {
        let store = crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let session = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        message_queue::add(&store, &session.id, "queued prompt", &serde_json::json!([])).unwrap();
        if let Some(status) = team_status {
            let config = serde_json::from_value(serde_json::json!({"workers":[],"maxParallel":3,"maxRounds":5,"maxAssignments":10,"workspace":"shared","summaryLimit":2000})).unwrap();
            let mut team = crate::architect::new_team(session.id.clone(), config);
            team.status = status.into();
            crate::architect::save(&store, &mut team).unwrap();
        }
        let state = AppState {
            store: std::sync::Arc::new(std::sync::Mutex::new(store)),
            agents: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            terminals: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
            shutdown: std::sync::atomic::AtomicU8::new(0),
        };
        (state, session.id)
    }

    fn argv(flags: &str) -> Vec<String> {
        flags.split_whitespace().map(str::to_owned).collect()
    }

    /// The command half of a parse, for tests that don't care about the import path.
    fn parsed(flags: &str) -> Result<Command, String> {
        parse(&argv(flags)).map(|(command, _)| command)
    }

    fn modifiers(flags: &str) -> Modifiers {
        parse(&argv(flags)).unwrap().1
    }

    #[test]
    fn flags_parse_in_any_order() {
        assert_eq!(parsed(""), Ok(Command::Serve));
        assert_eq!(parsed("--sign-in"), Ok(Command::SignIn { name: None, code_file: None, token_file: None }));
        assert_eq!(
            parsed("--sign-in --device-name build-server"),
            Ok(Command::SignIn { name: Some("build-server".into()), code_file: None, token_file: None })
        );
        assert_eq!(
            parsed("--device-name build-server --sign-in"),
            Ok(Command::SignIn { name: Some("build-server".into()), code_file: None, token_file: None })
        );
        assert_eq!(parsed("--full-access"), Ok(Command::FullAccess { enabled: true }));
        assert_eq!(parsed("--no-full-access"), Ok(Command::FullAccess { enabled: false }));
        assert_eq!(parsed("--sign-out"), Ok(Command::SignOut));
        assert_eq!(
            parsed("--export-bots bots.json"),
            Ok(Command::ExportBots { path: PathBuf::from("bots.json") })
        );
        assert_eq!(parsed("--version"), Ok(Command::Version));
        assert_eq!(parsed("-V"), Ok(Command::Version));
        assert_eq!(
            parsed("--pair-code-file /etc/pandacode/code --sign-in"),
            Ok(Command::SignIn { name: None, code_file: Some(PathBuf::from("/etc/pandacode/code")), token_file: None })
        );
        assert!(parsed("--pair-code-file code").is_err(), "a code file needs --sign-in");
        assert_eq!(
            parsed("--relay-token-file /run/pandacode/token.json --sign-in"),
            Ok(Command::SignIn { name: None, code_file: None, token_file: Some(PathBuf::from("/run/pandacode/token.json")) })
        );
        assert!(parsed("--relay-token-file t.json").is_err(), "a token file needs --sign-in");
        assert!(parsed("--sign-in --relay-token-file").is_err());
        assert!(parsed("--sign-in --relay-token-file t.json --pair-code-file c").is_err(), "one credential");
        assert!(parsed("--sign-in --relay-token-file t.json --device-name x").is_err(), "the name was set when the token was made");
        assert_eq!(parsed("--device-json"), Ok(Command::DeviceJson { name: None }));
        assert_eq!(parsed("--device-name rack-1 --device-json"), Ok(Command::DeviceJson { name: Some("rack-1".into()) }));
        assert!(parsed("--device-json --sign-in").is_err(), "one op at a time");
        assert!(parsed("--device-json --import-bots b.json").is_err(), "an import only with serve or --sign-in");
        assert!(parsed("--sign-in --pair-code-file").is_err());
        assert!(parsed("--wat").is_err());
        assert!(parsed("--device-name").is_err());
        assert!(parsed("--export-bots").is_err());
        assert!(parsed("--version --port 1").is_err());
        assert!(parsed("--sign-in --version").is_err());
    }

    #[test]
    fn headless_grant_flags_parse_and_validate() {
        use crate::headless_grants::Op;
        use crate::remote::grants::Scope;
        let id = "3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f";
        assert_eq!(parsed("--devices"), Ok(Command::Grants { op: Op::List, json: false }));
        assert_eq!(parsed("--json --devices"), Ok(Command::Grants { op: Op::List, json: true }));
        assert_eq!(parsed(&format!("--grant {id} control")), Ok(Command::Grants { op: Op::Grant { device: id.into(), scope: Scope::Control }, json: false }));
        assert_eq!(parsed(&format!("--grant {id} FULL --json")), Ok(Command::Grants { op: Op::Grant { device: id.into(), scope: Scope::Full }, json: true }));
        assert_eq!(parsed(&format!("--grant {id} view")), Ok(Command::Grants { op: Op::Grant { device: id.into(), scope: Scope::View }, json: false }));
        assert_eq!(parsed(&format!("--revoke {id} --json")), Ok(Command::Grants { op: Op::Revoke { device: id.into() }, json: true }));
        // Invalid level, invalid or missing id.
        assert!(parsed(&format!("--grant {id} admin")).unwrap_err().contains("not an access level"));
        assert!(parsed(&format!("--grant {id} pending")).unwrap_err().contains("--revoke"));
        assert!(parsed(&format!("--grant {id} blocked")).is_err());
        assert!(parsed("--grant bad;id view").unwrap_err().contains("not a device id"));
        assert!(parsed("--grant --json view").unwrap_err().contains("not a device id"));
        assert!(parsed(&format!("--grant {id}")).is_err(), "a level is required");
        assert!(parsed("--grant").is_err());
        assert!(parsed("--revoke").is_err());
        assert!(parsed("--revoke ../x").is_err());
        // One op at a time, and --json only with a grants op.
        assert!(parsed(&format!("--devices --revoke {id}")).is_err());
        assert!(parsed("--devices --sign-out").is_err());
        assert!(parsed("--devices --device-name x").is_err());
        assert!(parse(&argv("--devices --import-bots b.json")).is_err());
        assert!(parsed("--json").is_err());
        assert!(parsed("--sign-in --json").is_err());
    }

    #[test]
    fn serve_may_appear_anywhere_in_the_arguments() {
        assert!(is_serve(&argv("serve")));
        // A flag before `serve` still belongs to serve, so it is parsed rather than dropped.
        assert_eq!(serve_args(&argv("--port 1 serve")), argv("--port 1"));
        assert_eq!(serve_args(&argv("serve --port 1")), argv("--port 1"));
        assert_eq!(serve_args(&argv("--port 1 serve --host 127.0.0.1")), argv("--port 1 --host 127.0.0.1"));
        // No serve token at all: the desktop app gets this launch.
        assert!(!is_serve(&argv("--port 1")));
        assert!(!is_serve(&argv("")));
    }

    #[test]
    fn import_bots_is_a_modifier_not_an_op() {
        assert_eq!(modifiers("--import-bots bots.json").import, Some(PathBuf::from("bots.json")));
        assert_eq!(modifiers("--sign-in --import-bots bots.json --device-name s").import, Some(PathBuf::from("bots.json")));
        assert_eq!(parse(&argv("--import-bots bots.json")).unwrap().0, Command::Serve);
        // It still conflicts with the exclusive ops, which exit after saving.
        assert!(parse(&argv("--sign-out --import-bots bots.json")).is_err());
    }

    #[test]
    fn help_mentions_every_flag() {
        let text = help();
        for flag in [
            "--sign-in",
            "--sign-out",
            "--full-access",
            "--no-full-access",
            "--device-name",
            "--pair-code-file",
            "--relay-token-file",
            "--device-json",
            "--import-bots",
            "--export-bots",
            "--port",
            "-p",
            "--host",
            "--allowed-host",
            "--version",
            "-V",
            "--devices",
            "--grant <device-id> <view|control|full>",
            "--revoke <device-id>",
            "--json",
            "xvfb-run",
        ] {
            assert!(text.contains(flag), "{flag}");
        }
    }

    #[test]
    fn only_live_unlimited_tasks_take_their_queue() {
        let session_id = crate::storage::id();
        assert!(can_drain(&session_id, false, None, None, 1000));
        assert!(can_drain(&session_id, false, None, Some(1000), 1000));
        assert!(can_drain(&session_id, false, Some(500), Some(1000), 1000));
        // Inside a limit (with or without a known reset), or archived: hold. limitActive
        // holds a limit with an unknown reset indefinitely; the resume send ends a run,
        // which then delivers the queue.
        assert!(!can_drain(&session_id, false, Some(500), Some(1001), 1000));
        assert!(!can_drain(&session_id, false, Some(500), None, 1000));
        assert!(!can_drain(&session_id, true, None, None, 1000));
        assert!(!can_drain(&session_id, true, None, Some(999), 1000));
        assert!(!can_drain(&session_id, true, Some(500), Some(999), 1000));
    }

    #[test]
    fn queue_changes_drain_only_headless() {
        assert!(drains_natively(true));
        assert!(!drains_natively(false));
        assert!(!active(), "a desktop (test) process is not headless");
    }

    #[test]
    fn queue_drain_waits_for_saved_team_and_worker_agents() {
        let (state, session) = queued_task(Some("running"));
        assert!(claim_next_queued(&state, &session, false).is_none());
        {
            let store = state.store.lock().unwrap();
            let mut team = crate::architect::load(&store, &session).unwrap().unwrap();
            team.status = "completed".into();
            crate::architect::save(&store, &mut team).unwrap();
        }
        let entry = claim_next_queued(&state, &session, false).unwrap();
        assert!(message_queue::list(&state.store.lock().unwrap(), Some(&session)).unwrap().is_empty());
        assert_eq!(entry.text, "queued prompt");

        let (state, session) = queued_task(Some("completed"));
        state.agents.lock().unwrap().insert(session.clone(), crate::RunningAgent::new(tokio::sync::mpsc::unbounded_channel().0, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))));
        assert!(claim_next_queued(&state, &session, false).is_none());

        let (state, session) = queued_task(None);
        assert!(claim_next_queued(&state, &session, false).is_some());
    }

    /// A follow-up queued under a draft just after its start linked waits for the move to the mirror row.
    #[test]
    fn a_draft_whose_start_linked_is_never_drained_here() {
        let (state, project) = crate::concurrent_task_tests::test_state();
        let (draft, local) = {
            let store = state.store.lock().unwrap();
            let ids = [(); 2].map(|()| store.create_session(&project, "claude", "sonnet", "full").unwrap().id);
            store.db.execute("UPDATE sessions SET draft=1", []).unwrap();
            store.db.execute("UPDATE sessions SET remote_device='host',status='running',draft=0 WHERE id=?1", [&ids[1]]).unwrap();
            ids.into()
        };
        let queue = |session: &str, text: &str| message_queue::add(&state.store.lock().unwrap(), session, text, &serde_json::json!([])).unwrap();
        let queued = |session: &str| message_queue::list(&state.store.lock().unwrap(), Some(session)).unwrap().into_iter().map(|entry| entry.text).collect::<Vec<_>>();
        // An ordinary draft of this computer drains.
        queue(&draft, "here");
        assert_eq!(claim_next_queued(&state, &draft, false).unwrap().text, "here");

        crate::remote::mirror::attach(&state, &local, "h1", Some(&draft)).unwrap();
        queue(&draft, "late");
        assert!(claim_next_queued(&state, &draft, false).is_none());
        assert_eq!(queued(&draft), ["late"], "it stays queued");
        message_queue::move_to_mirror(&state.store.lock().unwrap(), &draft, &local).unwrap();
        assert!(queued(&draft).is_empty() && claim_next_queued(&state, &draft, false).is_none());
        assert_eq!(queued(&local), ["late"]);

        // Sent to another computer again, its queue is for that one; used here after all, it is an ordinary task.
        state.store.lock().unwrap().mark_unstarted(&draft).unwrap();
        queue(&draft, "again");
        assert!(claim_next_queued(&state, &draft, false).is_none());
        state.store.lock().unwrap().run_queue_here(&draft).unwrap();
        assert_eq!(claim_next_queued(&state, &draft, false).unwrap().text, "again");
        crate::remote::mirror::attach(&state, &local, "h1", Some(&draft)).unwrap();
        state.store.lock().unwrap().message(&draft, "user", "Run it here").unwrap();
        queue(&draft, "next");
        assert_eq!(claim_next_queued(&state, &draft, false).unwrap().text, "next");
    }

    #[test]
    fn nothing_is_claimed_while_a_start_is_pending() {
        let (state, session) = queued_task(None);
        assert!(claim_next_queued(&state, &session, true).is_none());
        assert_eq!(message_queue::list(&state.store.lock().unwrap(), Some(&session)).unwrap().len(), 1, "it stays queued");
        assert!(claim_next_queued(&state, &session, false).is_some());
        // Both drainers ask the pending starts first.
        let drain = include_str!("headless.rs");
        assert!(drain.contains("starts::starting(&app, &session_id);\n            if let Some(entry) = claim_next_queued"));
        let queue = include_str!("message_queue.rs");
        let take = &queue[queue.find("pub async fn queue_take(").unwrap()..];
        let take = &take[..take.find("\n}\n").unwrap()];
        assert!(take.contains("starts::with_viewer(&app, |viewer|") && take.contains("take_here_if(&store, &id,") && take.contains("viewer.starting(session_id)"));
        let steered = &queue[queue.find("pub async fn queue_take_steered(").unwrap()..];
        let steered = &steered[..steered.find("\n}\n").unwrap()];
        assert!(steered.contains("starts::with_viewer(&app, |viewer|") && steered.contains("remove_steered_here(&store, &id,") && steered.contains("viewer.starting(session_id)"));
        // Nor does a Resume meanwhile unmark what is queued for it.
        assert!(include_str!("lib.rs").contains("if !held && resume == Some(true) && !remote::mirror::starts::starting(&app, &session_id) {"));
    }

    #[test]
    fn drain_guard_coalesces_wakes_and_releases_the_session() {
        let session_id = crate::storage::id();
        let other_session = crate::storage::id();
        let mut guard = try_begin_drain(&session_id).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert!(try_begin_drain(&session_id).is_none());
                assert!(try_begin_drain(&session_id).is_none());
                assert!(try_begin_drain(&other_session).is_some());
            }).join().unwrap();
        });
        assert!(guard.finish_or_continue());
        assert!(!guard.finish_or_continue());

        let mut replacement = try_begin_drain(&session_id).unwrap();
        drop(guard);
        assert!(try_begin_drain(&session_id).is_none());
        assert!(replacement.finish_or_continue());
        drop(replacement);
        assert!(try_begin_drain(&session_id).is_some());
    }

    #[test]
    fn run_end_holds_failed_stopped_and_limited_queues() {
        for (successful, stopped, limited, reason) in [
            (true, false, false, None),
            (false, false, false, Some("failed")),
            (false, true, false, Some("stopped")),
            (true, false, true, Some("limited")),
            (false, false, true, Some("limited")),
            (false, true, true, Some("limited")),
        ] {
            assert_eq!(run_end_hold_reason(successful, stopped, limited, false), reason);
            assert_eq!(run_end_hold_reason(successful, stopped, limited, true), None);
        }
    }

    #[tokio::test]
    async fn limit_resume_keeps_the_queue_held_until_send_succeeds() {
        let session_id = crate::storage::id();
        for (reason, cleared) in [
            ("limited", true),
            ("reset", true),
            ("restart", true),
            ("stopped", false),
            ("failed", false),
        ] {
            let hold_seq = message_queue::set_queue_hold_state(&session_id, true, Some(reason));
            let mut notified = Vec::new();
            let send = async {
                assert_eq!(message_queue::queue_hold_reason(&session_id).as_deref(), Some(reason));
                assert!(!can_drain(&session_id, false, Some(500), Some(1000), 1000));
                Ok(())
            };
            let clear_seq = finish_limit_resume(&session_id, send, |id, reason, seq| {
                notified.push((id.to_owned(), reason.to_owned(), seq));
            })
            .await
            .unwrap();
            assert_eq!(clear_seq.is_some(), cleared);
            assert!(clear_seq.is_none_or(|seq| seq > hold_seq));
            assert!(notified.is_empty());
            assert_eq!(message_queue::queue_hold_reason(&session_id).as_deref(), (!cleared).then_some(reason));
        }
        message_queue::set_queue_hold_state(&session_id, false, None);
        let mut notified = Vec::new();
        assert_eq!(
            finish_limit_resume(&session_id, async { Ok(()) }, |id, reason, seq| {
                notified.push((id.to_owned(), reason.to_owned(), seq));
            })
            .await,
            Ok(None)
        );
        assert!(notified.is_empty());
    }

    #[tokio::test]
    async fn failed_limit_resume_sets_a_hold_only_if_unheld() {
        let session_id = crate::storage::id();
        for reason in [None, Some("limited"), Some("reset"), Some("restart"), Some("stopped"), Some("failed")] {
            let prior_seq = message_queue::set_queue_hold_state(&session_id, reason.is_some(), reason);
            let mut notified = Vec::new();
            let send = async { Err("send failed".to_owned()) };
            let result = finish_limit_resume(&session_id, send, |id, reason, seq| {
                assert!(seq > prior_seq);
                assert_eq!(message_queue::queue_hold_reason(id).as_deref(), Some(reason));
                notified.push((id.to_owned(), reason.to_owned()));
            })
            .await;
            assert_eq!(result, Err("send failed".to_owned()));
            assert_eq!(
                notified,
                if reason.is_none() {
                    vec![(session_id.clone(), "failed".to_owned())]
                } else {
                    Vec::new()
                }
            );
            assert_eq!(message_queue::queue_hold_reason(&session_id).as_deref(), reason.or(Some("failed")));
        }
        message_queue::set_queue_hold_state(&session_id, false, None);
    }

    #[test]
    fn dismissing_a_usage_limit_changes_only_a_limited_hold_to_reset() {
        let session_id = crate::storage::id();
        for (before, after) in [
            (Some("limited"), Some("reset")),
            (Some("reset"), Some("reset")),
            (Some("restart"), Some("restart")),
            (Some("stopped"), Some("stopped")),
            (Some("failed"), Some("failed")),
            (None, None),
        ] {
            let prior_seq = message_queue::set_queue_hold_state(&session_id, before.is_some(), before);
            let mut notified = Vec::new();
            let transitioned = release_limited_hold_to_reset(&session_id, |id, reason, seq| {
                assert!(seq > prior_seq);
                assert_eq!(message_queue::queue_hold_reason(id).as_deref(), Some(reason));
                notified.push((id.to_owned(), reason.to_owned()));
            });
            assert_eq!(transitioned, before != after);
            assert_eq!(
                notified,
                if before != after {
                    vec![(session_id.clone(), "reset".to_owned())]
                } else {
                    Vec::new()
                }
            );
            assert_eq!(message_queue::queue_hold_reason(&session_id).as_deref(), after);
            assert_eq!(can_drain(&session_id, false, None, None, 1000), after.is_none());
        }
        message_queue::set_queue_hold_state(&session_id, false, None);
    }

    #[test]
    fn queue_hold_blocks_an_eligible_task_until_cleared() {
        let session_id = crate::storage::id();
        assert!(can_drain(&session_id, false, None, None, 1000));
        message_queue::set_queue_hold_state(&session_id, true, Some("failed"));
        assert!(!can_drain(&session_id, false, None, None, 1000));
        message_queue::set_queue_hold_state(&session_id, false, None);
        assert!(can_drain(&session_id, false, None, None, 1000));
        assert!(!can_drain(&session_id, true, None, None, 1000));
    }

    #[test]
    fn web_port_and_host_are_modifiers() {
        let parsed = modifiers("--port 8080");
        assert_eq!((parsed.web_port, parsed.web_host), (Some(8080), None));
        assert_eq!(modifiers("-p 0").web_port, Some(0));
        let parsed = modifiers("--host 0.0.0.0 --port 9000 --import-bots b.json");
        assert_eq!(parsed.web_port, Some(9000));
        assert_eq!(parsed.web_host, Some("0.0.0.0".parse().unwrap()));
        assert_eq!(parsed.import, Some(PathBuf::from("b.json")));
        assert_eq!(modifiers("--host ::1 --port 1").web_host, Some("::1".parse().unwrap()));
        assert_eq!(parse(&argv("--port 8080")).unwrap().0, Command::Serve);
        assert_eq!(parse(&argv("--sign-in --port 8080")).unwrap().0, Command::SignIn { name: None, code_file: None, token_file: None });
        assert_eq!(modifiers("").web_port, None);
        // Trusted names are repeatable modifiers that need the port, in any order.
        let parsed = modifiers("--allowed-host My-Mac.Tail.ts.net --port 8080 --allowed-host box.local");
        assert_eq!(parsed.web_allowed_hosts, ["my-mac.tail.ts.net", "box.local"]);
        assert_eq!(modifiers("--allowed-host box.local -p 0").web_allowed_hosts, ["box.local"]);
        assert_eq!(parse(&argv("--allowed-host box.local --port 1")).unwrap().0, Command::Serve);
        // Bad values, missing values, a host or trusted name alone, and the exiting ops all refuse.
        for flags in [
            "--port",
            "--port abc",
            "--port 70000",
            "--port -1",
            "--host",
            "--host nope --port 1",
            "--host 127.0.0.1",
            "--allowed-host",
            "--allowed-host box.local",
            "--allowed-host bad/name --port 1",
            "--port 1 --allowed-host a.ts.net --allowed-host A.ts.net",
            "--sign-out --port 8080",
            "--full-access --port 8080",
            "--no-full-access -p 1",
            "--export-bots x.json --port 1",
            "--sign-out --allowed-host box.local",
        ] {
            assert!(parse(&argv(flags)).is_err(), "{flags}");
        }
    }

    #[test]
    fn plain_serve_checks_connect_before_importing_bots() {
        let source = include_str!("headless.rs");
        let serve = &source[source.find("        Command::Serve => {").unwrap()..];
        let exit = serve.find("std::process::exit(1)").unwrap();
        let import = serve.find("crate::headless_bots::run_import(app, &path)").unwrap();
        assert!(serve.find("crate::remote::configured()").unwrap() < exit);
        assert!(serve.find("crate::remote::signed_in(dir)").unwrap() < exit);
        assert!(exit < import, "a serve without Connect must exit before importing bots");
        assert!(help().contains("ssh -L") && help().contains("Tailscale/WireGuard") && !help().contains("TLS proxy"));
    }

    #[test]
    fn web_serve_keeps_the_main_webview_hidden_and_blank() {
        let source = include_str!("headless.rs");
        let keep = &source[source.find("fn keep_hidden_main").unwrap()..];
        let keep = &keep[..keep.find("\n}\n").unwrap()];
        assert!(keep.contains("window.visible = false"));
        assert!(keep.contains("about:blank"));
        let serve = &source[source.find("fn serve(command").unwrap()..];
        let serve = &serve[..serve.find("\n}\n").unwrap()];
        assert!(serve.contains("Some(port) => start_web("));
        assert!(serve.contains("crate::main_invoke_handler(invoke)"));
    }

    #[test]
    fn ops_conflict() {
        assert!(parse(&argv("--sign-in --sign-out")).is_err());
        assert!(parse(&argv("--full-access --no-full-access")).is_err());
        assert!(parse(&argv("--sign-out --full-access")).is_err());
        // A name with a lone op is fine, in either order.
        assert!(parse(&argv("--sign-in --device-name x")).is_ok());
    }
}
