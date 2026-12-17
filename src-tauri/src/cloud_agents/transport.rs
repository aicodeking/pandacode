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
}
