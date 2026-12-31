//! The app side of the remote transport (docs/cloud-agents.md, step 5). `run_inner` asks
//! [`command`] first: for a cloud task it prepares the machine and returns a bridge process
//! (see `bridge.rs`) to spawn instead of the harness, so `Protocol`, the sink, approvals,
//! steering and the queue work unchanged. The bridge reports progress through a status
//! file that [`watch`] copies into `sessions.cloud`.
use super::bridge::{self, Spec, Status};
use crate::providers::RunConfig;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::Manager;
use tokio::process::Command;

fn attaching() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

/// The next run of `session_id` re-attaches to its remote run instead of starting one.
pub(crate) fn attach_next(session_id: &str, attach: bool) {
    let mut set = attaching().lock().unwrap_or_else(|p| p.into_inner());
    if attach {
        set.insert(session_id.to_owned());
    } else {
        set.remove(session_id);
    }
}

fn take_attach(session_id: &str) -> bool {
    attaching().lock().unwrap_or_else(|p| p.into_inner()).remove(session_id)
}

/// Whether a task runs on a cloud machine.
pub(crate) fn is_cloud(session_id: &str) -> bool {
    super::app().is_some_and(|app| {
        app.state::<crate::AppState>().store.lock().ok().and_then(|store| super::load(&store, session_id).ok().flatten()).is_some()
    })
}

/// The harness's argv, explicit environment, and removed environment keys, as `configure` builds them locally.
fn argv(configure: impl FnOnce(&mut Command)) -> (Vec<String>, Vec<(String, String)>, Vec<String>) {
    let mut command = Command::new("harness");
    configure(&mut command);
    let command = command.as_std();
    let args = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let mut env = Vec::new();
    let mut env_remove = Vec::new();
    for (key, value) in command.get_envs() {
        let Some(key) = key.to_str() else { continue };
        match value {
            Some(value) => {
                if let Some(value) = value.to_str() {
                    env.push((key.to_owned(), value.to_owned()));
                }
            }
            None => env_remove.push(key.to_owned()),
        }
    }
    (args, env, env_remove)
}

/// `argv` with the same telemetry opt-outs and scrubbed variables a local launch gets
/// (`providers/privacy.rs`, `providers/claude_auth.rs`).
fn harness_argv(provider: &str, configure: impl FnOnce(&mut Command)) -> (Vec<String>, Vec<(String, String)>, Vec<String>) {
    argv(|command| {
        for key in crate::providers::claude_auth::removed_environment(provider) {
            command.env_remove(key);
        }
        command.args(crate::providers::privacy::arguments(provider));
        command.envs(crate::providers::privacy::environment().iter().copied());
        configure(command);
    })
}

/// `cmd.sh` uploads must stay well under the exec command ceilings (`bridge.rs`,
/// `credentials.rs`), so an inherited environment is capped before the machine starts.
const INHERIT_LIMIT: usize = 32 * 1024;

/// The cloud provider a task runs on, read straight from its session row.
fn cloud_provider(app: &tauri::AppHandle, session_id: &str) -> Option<String> {
    let state = app.state::<crate::AppState>();
    let store = state.store.lock().ok()?;
    super::load(&store, session_id).ok().flatten().map(|cloud| cloud.provider)
}

/// The harness's saved environment variables for a cloud run, when this cloud is set to
/// inherit them (off by default, so nothing is sent without the user asking for it).
/// Variables the local launch removes (`claude_auth::removed_environment`, `env_remove`
/// such as `OPENCODE_PERMISSION`) are stripped here and unset in the remote `cmd.sh`.
fn inherited_environment(
    cloud_provider: &str,
    harness: &str,
    include_global: bool,
    team: &std::collections::BTreeMap<String, String>,
    removed: &[String],
) -> Result<Vec<(String, String)>, String> {
    let inherits = crate::cloud::settings().providers.get(cloud_provider).and_then(|options| options.get("inheritEnvironment").map(String::as_str)) == Some("true");
    if !inherits {
        return Ok(Vec::new());
    }
    let removed_keys: HashSet<&str> = removed.iter().map(String::as_str).collect();
    let mut vars: Vec<(String, String)> = crate::provider_settings::environment_with_global(harness, include_global)
        .into_iter()
        .filter(|(name, _)| !removed_keys.contains(name.as_str()))
        .collect();
    for (name, value) in team {
        if removed_keys.contains(name.as_str()) {
            continue;
        }
        // Team environments include shared globals when configured to inherit them;
        // avoid counting identical exports twice while preserving team overrides.
        if vars.iter().any(|(existing, same)| existing == name && same == value) {
            continue;
        }
        vars.push((name.clone(), value.clone()));
    }
    filter_inherited_environment(vars, removed)
}

fn filter_inherited_environment(
    vars: Vec<(String, String)>,
    removed: &[String],
) -> Result<Vec<(String, String)>, String> {
    let removed: HashSet<&str> = removed.iter().map(String::as_str).collect();
    checked_environment(
        vars.into_iter()
            .filter(|(name, _)| !removed.contains(name.as_str()))
            .collect(),
    )
}

/// Combines inherited, harness, and `prepared.env` entries with `env_remove`:
/// removed keys are excluded from `inherited` and `harness_env` unless re-set later by
/// `prepared_env`, and any removed key not subsequently exported stays in `env_remove` so
/// the remote `cmd.sh` emits `unset KEY` before `export` statements.
fn merge_environment(
    inherited: Vec<(String, String)>,
    harness_env: Vec<(String, String)>,
    prepared_env: Vec<(String, String)>,
    env_remove: Vec<String>,
) -> (Vec<(String, String)>, Vec<String>) {
    let removed_set: HashSet<&str> = env_remove.iter().map(String::as_str).collect();
    let env: Vec<(String, String)> = inherited
        .into_iter()
        .filter(|(name, _)| !removed_set.contains(name.as_str()))
        .chain(
            harness_env
                .into_iter()
                .filter(|(name, _)| !removed_set.contains(name.as_str())),
        )
        .chain(prepared_env)
        .collect();
    let exported: HashSet<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
    let mut final_remove = Vec::new();
    let mut seen = HashSet::new();
    for key in env_remove {
        if !exported.contains(key.as_str()) && seen.insert(key.clone()) {
            final_remove.push(key);
        }
    }
    (env, final_remove)
}

/// Loopback guard and size cap for an environment about to travel to a cloud machine.
fn checked_environment(vars: Vec<(String, String)>) -> Result<Vec<(String, String)>, String> {
    let mut total = 0usize;
    for (name, value) in &vars {
        if proxy_points_at_this_computer(name, value) {
            return Err(format!(
                "{name} points at this computer, and a cloud machine cannot reach a proxy there — its tasks would lose all API traffic. Turn off “Include provider environment variables” for this cloud, or set a host the machine can reach."
            ));
        }
        total += name.len() + crate::cloud::shell_quote(value).len() + "export =\n".len();
    }
    if total > INHERIT_LIMIT {
        return Err("The saved environment variables are too large to send to a cloud machine. Remove a few in Settings → Providers and start the task again.".into());
    }
    Ok(vars)
}

/// HTTP(S) proxy variables only: `NO_PROXY` legitimately names this computer.
fn proxy_points_at_this_computer(name: &str, value: &str) -> bool {
    matches!(name.to_ascii_uppercase().as_str(), "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY")
        && ["127.0.0.1", "localhost", "::1"].iter().any(|host| value.contains(host))
}

/// None for an ordinary task. For a cloud task: prepares the machine (blocking work off the
/// runtime) and returns the bridge command. `configure` adds the harness's arguments.
pub(crate) async fn command(config: &RunConfig, configure: impl FnOnce(&mut Command)) -> crate::Result<Option<Command>> {
    let Some(app) = super::app() else { return Ok(None) };
    let attach = take_attach(&config.session_id);
    if !is_cloud(&config.session_id) {
        return Ok(None);
    }
    if !super::setup::HARNESSES.contains(&config.provider.as_str()) {
        return Err(super::tasks::harness_refusal(&config.provider));
    }
    if !config.images.is_empty() {
        return Err("Images can't be sent to a cloud machine yet.".into());
    }
    // Guards run before any machine prep: a refused environment must not cost a
    // sandbox start. Attach never sends env — the bridge catches up with the live
    // run instead of starting one — so there is nothing to inherit into.
    let (args, env, env_remove) = harness_argv(&config.provider, configure);
    let inherited = if attach {
        Vec::new()
    } else {
        match cloud_provider(app, &config.session_id) {
            Some(cloud) => inherited_environment(
                cloud.as_str(),
                &config.provider,
                config.team_use_global_environment,
                &config.team_environment,
                &env_remove,
            )?,
            None => Vec::new(),
        }
    };
    let (session_id, provider) = (config.session_id.clone(), config.provider.clone());
    let worker = app.clone();
    let prepared = crate::blocking(move || super::tasks::before_run(&worker, &session_id, &provider, attach)).await?;
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("cloud-runs");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let status = dir.join(format!("{}.status", config.session_id));
    let _ = std::fs::remove_file(&status);
    // Saved variables first, so the harness's credentials and this run's
    // environment always win over them — the local precedence, unchanged.
    let (env, env_remove) = merge_environment(inherited, env, prepared.env, env_remove);
    let spec = Spec {
        provider: prepared.provider,
        api_url: prepared.api_url,
        boat_account: prepared.boat_account,
        native: prepared.native,
        run_id: prepared.run_id,
        remote_dir: prepared.remote_dir,
        local_dir: config.cwd.to_string_lossy().into_owned(),
        program: prepared.program,
        args,
        env,
        env_remove,
        attach,
        status: status.clone(),
        secrets: crate::secret_store::dir().map(std::path::Path::to_path_buf),
    };
    let path = dir.join(format!("{}.json", uuid::Uuid::new_v4()));
    write_private(&path, &serde_json::to_vec(&spec).map_err(|e| e.to_string())?)?;
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command.env(bridge::ENV, &path);
    watch(app.clone(), config.session_id.clone(), status);
    Ok(Some(command))
}

fn write_private(path: &PathBuf, bytes: &[u8]) -> crate::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).and_then(|mut file| file.write_all(bytes)).map_err(|e| format!("Could not prepare the cloud run: {e}"))
}

/// Copies the bridge's progress into `sessions.cloud` while the run is registered.
fn watch(app: tauri::AppHandle, session_id: String, path: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let mut last: Option<Status> = None;
        let mut ticks = 0u32;
        loop {
            ticks += 1;
            tokio::time::sleep(Duration::from_millis(700)).await;
            let running = crate::run_requests::lock_agents(&app.state::<crate::AppState>().agents).is_ok_and(|agents| agents.contains_key(&session_id));
            let status = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice::<Status>(&bytes).ok());
            if let Some(status) = status.filter(|status| last.as_ref() != Some(status)) {
                let mut staged = false;
                let updated = super::update(&app, &session_id, |state| {
                    // A run that was finalized meanwhile keeps its final stage.
                    if state.active() && matches!(state.stage.as_str(), "running" | "reconnecting") {
                        staged = state.stage != status.stage || state.detail != status.detail;
                        state.stage = status.stage.clone();
                        state.detail = status.detail.clone();
                    }
                    state.offset = status.offset;
                    state.inbox_lines = status.inbox_lines;
                });
                // A Colab task's runtime indicator follows the stage, not every output offset.
                if staged && updated.is_ok() {
                    crate::cloud::colab::activity::cloud_agent_changed(&app, &session_id);
                }
                last = Some(status);
            }
            if !running && ticks > 1 {
                let _ = std::fs::remove_file(&path);
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_bridge_gets_the_harness_argv_and_explicit_environment() {
        let (args, env, env_remove) = super::argv(|command| {
            command.args(["-p", "--model", "x"]).env("A", "1").env_remove("B");
        });
        assert_eq!(args, ["-p", "--model", "x"]);
        assert_eq!(env, [("A".to_string(), "1".to_string())]);
        assert_eq!(env_remove, ["B".to_string()]);
    }

    #[test]
    fn a_cloud_harness_gets_the_telemetry_opt_outs_only_while_on() {
        let configure = |command: &mut tokio::process::Command| { command.arg("app-server"); };
        for on in [false, true] {
            crate::providers::privacy::FORCE.with(|force| force.set(Some(on)));
            let (args, env, _) = super::harness_argv("codex", configure);
            let expected: &[&str] = if on { &["-c", "analytics.enabled=false", "-c", "feedback.enabled=false", "app-server"] } else { &["app-server"] };
            assert_eq!(args, expected);
            assert_eq!(env.iter().any(|(name, value)| name == "DO_NOT_TRACK" && value == "1"), on);
            let (args, env, _) = super::harness_argv("claude", |command| { command.arg("-p"); });
            assert_eq!(args, ["-p"]);
            assert_eq!(env.iter().any(|(name, _)| name == "DISABLE_TELEMETRY"), on);
        }
        crate::providers::privacy::FORCE.with(|force| force.set(None));
    }

    #[test]
    fn opencode_strips_inherited_opencode_permission_and_unsets_it_in_command_script() {
        let (args, harness_env, removed) = super::harness_argv("opencode", |command| {
            command.arg("acp");
            command.env_remove("OPENCODE_PERMISSION");
            command.env("OPENCODE_CONFIG_CONTENT", r#"{"permission":"deny"}"#);
        });
        assert_eq!(args, ["acp"]);
        assert!(removed.iter().any(|k| k == "OPENCODE_PERMISSION"));

        let inherited = super::filter_inherited_environment(
            vec![
                ("OPENCODE_PERMISSION".into(), r#"{"*":"allow"}"#.into()),
                ("OPENAI_API_KEY".into(), "sk-test".into()),
            ],
            &removed,
        )
        .unwrap();
        assert!(!inherited.iter().any(|(k, _)| k == "OPENCODE_PERMISSION"));
        assert!(inherited.iter().any(|(k, v)| k == "OPENAI_API_KEY" && v == "sk-test"));

        let (env, env_remove) = super::merge_environment(
            inherited,
            harness_env,
            vec![("EXTRA".into(), "1".into())],
            removed,
        );
        assert!(!env.iter().any(|(k, _)| k == "OPENCODE_PERMISSION"));
        assert!(env.iter().any(|(k, v)| k == "OPENCODE_CONFIG_CONTENT" && v == r#"{"permission":"deny"}"#));
        assert!(env_remove.iter().any(|k| k == "OPENCODE_PERMISSION"));

        let spec = super::Spec {
            remote_dir: "/workspace".into(),
            program: "opencode".into(),
            args,
            env,
            env_remove,
            ..super::Spec::default()
        };
        let script = super::bridge::command_script(&spec).unwrap();
        let unset_pos = script.find("unset OPENCODE_PERMISSION\n").expect("unset OPENCODE_PERMISSION missing");
        let export_pos = script.find("export OPENCODE_CONFIG_CONTENT=").expect("export OPENCODE_CONFIG_CONTENT missing");
        assert!(unset_pos < export_pos, "unset must precede export: {script}");
        assert!(!script.contains("export OPENCODE_PERMISSION="), "{script}");
    }

    #[test]
    fn prepared_env_can_re_set_a_removed_variable_while_other_removals_stay_unset() {
        let (env, env_remove) = super::merge_environment(
            vec![
                ("OPENCODE_PERMISSION".into(), r#"{"*":"allow"}"#.into()),
                ("RE_SET".into(), "stale".into()),
                ("KEPT".into(), "ok".into()),
            ],
            vec![],
            vec![("RE_SET".into(), "fresh".into())],
            vec!["OPENCODE_PERMISSION".into(), "RE_SET".into(), "OPENCODE_PERMISSION".into()],
        );
        assert_eq!(
            env,
            vec![
                ("KEPT".to_string(), "ok".to_string()),
                ("RE_SET".to_string(), "fresh".to_string()),
            ]
        );
        assert_eq!(env_remove, vec!["OPENCODE_PERMISSION".to_string()]);
    }

    #[test]
    fn loopback_proxies_are_refused_but_no_proxy_and_real_hosts_pass() {
        for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "ALL_PROXY"] {
            for value in ["http://127.0.0.1:7890", "socks5://localhost:1080", "http://[::1]:3128"] {
                let error = super::checked_environment(vec![(name.into(), value.into())]).unwrap_err();
                assert!(error.contains(name) && error.contains("cloud machine"), "{name}={value}");
                assert!(!error.contains(value), "the value is never echoed back");
            }
        }
        // NO_PROXY legitimately names this computer on its own.
        super::checked_environment(vec![("NO_PROXY".into(), "localhost,127.0.0.1".into())]).unwrap();
        super::checked_environment(vec![
            ("HTTP_PROXY".into(), "http://proxy.corp.example:3128".into()),
            ("HTTPS_PROXY".into(), "http://proxy.corp.example:3128".into()),
            ("NO_PROXY".into(), "localhost,127.0.0.1,.corp.example".into()),
        ])
        .unwrap();
        assert!(!super::proxy_points_at_this_computer("ANTHROPIC_BASE_URL", "https://127.0.0.1:8080"));
    }

    #[test]
    fn an_oversized_environment_is_refused_before_the_machine_starts() {
        let mut vars: Vec<(String, String)> = (0..64).map(|index| (format!("VAR_{index}"), "x".repeat(2048))).collect();
        assert!(super::checked_environment(vars.clone()).is_err());
        vars.truncate(4);
        assert_eq!(super::checked_environment(vars).unwrap().len(), 4);
        assert!(super::checked_environment(Vec::new()).unwrap().is_empty());
    }

    /// Whether a store guard bound in `body` (one function, up to a call) is
    /// still in scope at its end: its block has not closed, and an `if let`/`while let` guard
    /// only inside its own block.
    fn store_guard_open(body: &str) -> bool {
        let mut offset = 0;
        body.split_inclusive('\n').any(|line| {
            let start = offset;
            offset += line.len();
            let trimmed = line.trim_start();
            // A guard taken inside a closure (`|state| …store.lock()…`) ends with the closure.
            let lock = ["store.lock()", "lock_store(", "write_then_lock("].iter().filter_map(|pattern| trimmed.find(pattern)).min();
            let bound = trimmed.find("let ").zip(lock).is_some_and(|(at, lock)| at < lock && !trimmed[at..lock].contains('|'));
            if !bound {
                return false;
            }
            let scoped = trimmed.starts_with("if let ") || trimmed.starts_with("while let ");
            let mut depth = 0i32;
            for c in body[start..].chars() {
                depth += match c { '{' => 1, '}' => -1, _ => 0 };
                if depth < 0 {
                    return false;
                }
            }
            !scoped || depth > 0
        })
    }

    #[test]
    fn the_guard_scan_sees_held_and_released_store_locks() {
        for lock in ["crate::run_requests::lock_store(&state.store)", "crate::task_mode_gate::write_then_lock(&state.store)"] {
            assert!(store_guard_open(&format!("fn a() {{\n    let store = {lock}?;\n    x(\n")));
            assert!(!store_guard_open(&format!("fn a() {{\n    {{\n        let store = {lock}?;\n    }}\n    x(\n")));
            assert!(store_guard_open(&format!("fn a() {{\n    if let Ok(store) = {lock} {{\n        x(\n")));
            assert!(!store_guard_open(&format!("fn a() {{\n    if let Ok(store) = {lock} {{\n    }}\n    x(\n")));
            assert!(!store_guard_open(&format!("fn a() {{\n    let s = app.state().and_then(|state| load(&*{lock}.ok()?));\n    x(\n")));
        }
        assert!(store_guard_open("fn a() {\n    let store = state.store.lock()?;\n    x(\n"));
        assert!(store_guard_open("fn a() {\n    if let Ok(store) = state.store.lock() {\n        x(\n"));
        assert!(!store_guard_open("fn a() {\n    let s = {\n        let store = state.store.lock()?;\n        y\n    };\n    x(\n"));
        assert!(!store_guard_open("fn a() {\n    if let Ok(store) = state.store.lock() {\n        y\n    }\n    x(\n"));
        assert!(!store_guard_open("fn a() {\n    state.store.lock().unwrap().touch();\n    x(\n"), "a temporary guard ends with its statement");
        assert!(!store_guard_open("fn a() {\n    let s = app.state().and_then(|state| load(&*state.store.lock().ok()?));\n    x(\n"), "a closure's guard ends with it");
        assert!(store_guard_open("fn a() {\n    let store = state.store.lock().map_err(|e| e.to_string())?;\n    x(\n"), "a closure after the lock");
    }

    /// A sync helper that locks `state.store`: the file under src/ defining it, its name, the
    /// paths other files call it by, and its audited sync callers: (file, function, why no
    /// caller up that function's whole call stack can hold `state.store`). A sync caller that
    /// itself reaches the lock for its callers is an entry of its own.
    struct Locker {
        file: &'static str,
        name: &'static str,
        paths: &'static [&'static str],
        sync_callers: &'static [(&'static str, &'static str, &'static str)],
    }

    const LOCKERS: &[Locker] = &[
        Locker {
            file: "cloud_agents/transport.rs",
            name: "is_cloud",
            paths: &["transport::is_cloud"],
            sync_callers: &[
                ("providers/mcp_host.rs", "stdio_servers", "called only from run_launched_process (async), through crate::blocking"),
                ("providers/warm.rs", "may_adopt", "called only from take_for_run, called only from run_inner_with (async)"),
            ],
        },
        Locker { file: "cloud_agents/transport.rs", name: "cloud_provider", paths: &["transport::cloud_provider"], sync_callers: &[] },
        Locker {
            file: "computer/tools.rs",
            name: "unattended",
            paths: &["tools::unattended"],
            sync_callers: &[
                ("computer/tools.rs", "with_computer", "an entry below"),
                ("computer/tools.rs", "prewarm_catalog", "an entry below"),
            ],
        },
        Locker { file: "computer/tools.rs", name: "with_computer", paths: &["tools::with_computer"], sync_callers: &[("computer/tools.rs", "attach_run", "an entry below")] },
        Locker { file: "computer/tools.rs", name: "attach_run", paths: &["tools::attach_run"], sync_callers: &[] },
        Locker { file: "computer/tools.rs", name: "prewarm_catalog", paths: &["tools::prewarm_catalog"], sync_callers: &[] },
        Locker { file: "computer/cursor.rs", name: "label", paths: &["cursor::label"], sync_callers: &[("computer/cursor.rs", "point", "an entry below")] },
        Locker { file: "computer/cursor.rs", name: "point", paths: &["cursor::point"], sync_callers: &[("computer.rs", "agent_point", "an entry below")] },
        Locker { file: "computer.rs", name: "agent_point", paths: &["computer::agent_point", "super::agent_point"], sync_callers: &[("computer/run.rs", "run_act", "an entry below")] },
        Locker { file: "computer/run.rs", name: "run_act", paths: &["run::run_act"], sync_callers: &[] },
        Locker {
            file: "computer/approval.rs",
            name: "task",
            paths: &["approval::task"],
            sync_callers: &[("computer/activity.rs", "writer", "the use is in the thread `writer` spawns, whose only frames are its own")],
        },
    ];

    /// The byte index of the `}` closing the block opened at `open`, skipping braces in
    /// strings, char literals and line comments.
    fn block_end(code: &str, open: usize) -> Option<usize> {
        let bytes = code.as_bytes();
        let (mut depth, mut i) = (0i32, open);
        while i < bytes.len() {
            match bytes[i] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                b'"' => {
                    i += 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        i += if bytes[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'\'' if bytes.get(i + 1) == Some(&b'\\') => i += code[i + 2..].find('\'').map_or(0, |end| end + 2),
                b'\'' if bytes.get(i + 2) == Some(&b'\'') => i += 2,
                b'/' if bytes.get(i + 1) == Some(&b'/') => i += code[i..].find('\n').unwrap_or(0),
                b'r' if i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') || (bytes[i - 1] == b'b' && (i < 2 || !bytes[i - 2].is_ascii_alphanumeric())) => {
                    let hashes = bytes[i + 1..].iter().take_while(|&&b| b == b'#').count();
                    if bytes.get(i + 1 + hashes) == Some(&b'"') {
                        let end = format!("\"{}", "#".repeat(hashes));
                        let body = i + 2 + hashes;
                        i = body + code[body..].find(&end)? + end.len() - 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// `code` with every inline `#[cfg(test)] mod … { … }` blanked out (newlines kept, so
    /// line numbers hold). Panics on an unclosed block rather than hiding the rest of the file.
    fn without_test_modules(code: &str) -> String {
        let mut out = code.to_owned();
        let mut from = 0;
        while let Some(at) = code[from..].find("#[cfg(test)]").map(|i| i + from) {
            from = at + 1;
            let item = code[at..].lines().skip(1).map(str::trim_start).find(|line| !line.starts_with("#["));
            if !item.is_some_and(|line| line.starts_with("mod ") && line.trim_end().ends_with('{')) {
                continue;
            }
            let open = at + code[at..].find('{').unwrap();
            let close = block_end(code, open).unwrap_or_else(|| panic!("unclosed test module at byte {at}"));
            // Byte for byte, so offsets into `code` still index `out`.
            let blank: String = code[at..=close].chars().map(|c| if c == '\n' { "\n".into() } else { " ".repeat(c.len_utf8()) }).collect();
            out.replace_range(at..=close, &blank);
            from = close;
        }
        out
    }

    /// The uses of `locker` in `code` (file `relative`, test modules blanked): its place,
    /// whether a store guard is open there, and the enclosing function's name if that is sync.
    /// Other files call it by one of its `paths`; its own file also by its bare name.
    fn locker_uses(relative: &str, code: &str, locker: &Locker) -> Vec<(String, bool, Option<String>)> {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut uses = Vec::new();
        for (at, _) in code.match_indices(locker.name) {
            let (before, after) = (&code[..at], &code[at + locker.name.len()..]);
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            let qualified = locker.paths.iter().map(|path| &path[..path.len() - locker.name.len()]).any(|prefix| before.ends_with(prefix) && !before[..before.len() - prefix.len()].ends_with(word));
            let bare = relative == locker.file && !before.ends_with("::") && !before.ends_with('.') && after.trim_start().starts_with('(');
            if before.ends_with("fn ")
                || before.ends_with(word)
                || after.starts_with(word)
                || after.trim_start().starts_with(':')
                || before[line_start..].trim_start().starts_with("//")
                || !(qualified || bare)
            {
                continue;
            }
            let (function, header) = before
                .rmatch_indices('\n')
                .map(|(i, _)| i + 1)
                .chain([0])
                .find_map(|i| {
                    let line = before[i..].lines().next().unwrap_or("").trim_start();
                    let line = line.strip_prefix("pub(crate) ").or_else(|| line.strip_prefix("pub(super) ")).or_else(|| line.strip_prefix("pub ")).unwrap_or(line);
                    (line.starts_with("fn ") || line.starts_with("async fn ")).then_some((i, line))
                })
                .unwrap_or((0, ""));
            let fn_name = header.trim_start_matches("async ").trim_start_matches("fn ").split(['(', '<']).next().unwrap_or("");
            let sync = (!header.starts_with("async ")).then(|| fn_name.to_owned());
            uses.push((format!("{relative}:{}", before.lines().count()), store_guard_open(&before[function..]), sync));
        }
        uses
    }

    /// Each [`LOCKERS`] helper locks the store, and `std::sync::Mutex` is not reentrant: a
    /// caller that already holds the store guard deadlocks (and with it whatever else it
    /// holds, such as the agents registry). A guard can be held by:
    /// 1. the function using the helper itself (`store_guard_open`);
    /// 2. any function above it. A guard is `!Send`, so no caller of an `async fn` holds one
    ///    across awaiting it in a spawned task or Tauri command: the compiler refuses. A sync
    ///    function has no such check (`lead_gets_computer_tools`, called under `wake_lead`'s
    ///    store, deadlocked every review wake), so a sync use must be listed in the helper's
    ///    `sync_callers` after an audit of its callers.
    ///
    /// A function that has the store reads it through the held guard instead, e.g.
    /// `cloud_agents::load(&store, …)` for `is_cloud`.
    #[test]
    fn non_test_code_calls_store_locking_helpers_only_through_an_unlocked_store() {
        fn scan(dir: &std::path::Path, root: &std::path::Path, held: &mut Vec<String>, sync: &mut Vec<String>, audited: &mut std::collections::HashSet<(&'static str, &'static str)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if path.is_dir() {
                    scan(&path, root, held, sync, audited);
                    continue;
                }
                if !name.ends_with(".rs") || name.contains("tests") {
                    continue;
                }
                let relative = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                // The whole file: lib.rs has inline test modules long before its last function.
                let code = without_test_modules(&std::fs::read_to_string(&path).unwrap());
                for locker in LOCKERS {
                    for (place, open, sync_fn) in locker_uses(&relative, &code, locker) {
                        if open {
                            held.push(format!("{} at {place}", locker.name));
                        }
                        let Some(sync_fn) = sync_fn else { continue };
                        match locker.sync_callers.iter().find(|&&(file, f, _)| file == relative && f == sync_fn) {
                            Some(&(file, f, _)) => {
                                audited.insert((file, f));
                            }
                            None => sync.push(format!("{} at {place} in fn {sync_fn}", locker.name)),
                        }
                    }
                }
            }
        }
        let (mut held, mut sync, mut audited) = (Vec::new(), Vec::new(), std::collections::HashSet::new());
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        scan(&src, &src, &mut held, &mut sync, &mut audited);
        assert!(held.is_empty(), "a store-locking helper called with the store locked (it locks it again): {held:?}");
        assert!(sync.is_empty(), "a store-locking helper used in a sync function: a caller may hold the store. Use the held store (e.g. cloud_agents::load), or audit every caller and add it to the helper's sync_callers: {sync:?}");
        let stale: Vec<_> = LOCKERS.iter().flat_map(|l| l.sync_callers.iter().map(move |&(file, f, _)| (l.name, file, f))).filter(|&(_, file, f)| !audited.contains(&(file, f))).collect();
        assert!(stale.is_empty(), "audited sync callers that no longer use their helper: {stale:?}");
    }

    /// Every [`LOCKERS`] entry is found when misused: called by path from another file and
    /// bare in its own, inside a sync function and under a held guard.
    #[test]
    fn the_locker_scan_flags_each_helper() {
        for locker in LOCKERS {
            let elsewhere = locker.paths.iter().map(|path| ("elsewhere.rs", format!("fn caller() {{\n    let store = state.store.lock()?;\n    crate::x::{path}(a);\n}}\n")));
            let own = format!("fn {}() {{}}\nfn caller() {{\n    let store = state.store.lock()?;\n    {}(a);\n}}\n", locker.name, locker.name);
            for (file, code) in elsewhere.chain([(locker.file, own)]) {
                let uses = locker_uses(file, &code, locker);
                assert_eq!(uses.len(), 1, "{} in {file}: {uses:?}", locker.name);
                assert!(uses[0].1 && uses[0].2.as_deref() == Some("caller"), "{} in {file}: {uses:?}", locker.name);
            }
            let unrelated = format!("fn caller() {{\n    x.{0}(a);\n    other::{0}(a);\n    {0}(a);\n    let {0}_x = 1;\n}}\n", locker.name);
            assert!(locker_uses("elsewhere.rs", &unrelated, locker).is_empty(), "{}: a method, another module's or a local name", locker.name);
        }
    }

    #[test]
    fn the_scan_skips_inline_test_modules_only() {
        let code = "fn a() {}\n#[cfg(test)]\n#[path = \"x.rs\"]\nmod t;\n#[cfg(test)]\nmod tests {\n    fn b() { is_cloud(\"é\") }\n}\nfn c() {}\n";
        let kept = without_test_modules(code);
        assert!(!kept.contains("is_cloud") && kept.contains("mod t;") && kept.contains("fn c()"), "{kept}");
        assert_eq!(kept.lines().count(), code.lines().count());
        let tricky = "{ let a = \"}\"; let b = '}'; let c = '\\''; // }\n let d = r#\"}\"\"#; let r = br\"}\"; }";
        assert_eq!(block_end(tricky, 0), Some(tricky.len() - 1));
    }
}
