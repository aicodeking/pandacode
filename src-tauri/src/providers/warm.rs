//! Warm agents: while the user types in an idle Claude task, its next turn's process starts in
//! the background (`prewarm_claude`), so pressing Enter skips the CLI's own startup. Nothing
//! is kept warm after a turn ends: at rest no idle `claude` process exists. A warm agent is
//! adopted only when everything on its command line and in its tool catalog still matches;
//! otherwise it is discarded and the turn starts cold as before. A spare sends Claude's
//! `initialize` at spawn (`prime`), so on Enter its reply is already buffered and the prompt is
//! written the moment it is read: no round trip to the CLI stands between Enter and the request.
//!
//! The page asks again on every typing or dwell pause. A repeat for the same launch while its
//! spare is alive only touches it (its expiry moves to `IDLE` from now), so a long message keeps
//! one process instead of spawning a throwaway one per pause. Wasted spawns are capped natively
//! (`SpawnBudget`): each costs the CLI's startup and its MCP servers, so whatever
//! the page asks, processes cannot churn. The cap is a safety net, not a throttle on a reader:
//! a spare a turn adopts, and a reservation that never spawned, refund their slot; a spare
//! dropped by the reader's own move (another thread warmed, a page cancel, superseded before it
//! was ready) or after `SETTLED_AGE` (expired) counts only toward the wide `SPAWN_CEILING`,
//! while the rest (a task's spare replaced young by another launch of it, a miss at Enter:
//! machine-paced churn) are held to `SPAWN_CAP`. So opening a project and a thread, quick repeated sends and browsing
//! a few threads never leave the typed message without its spare.
use super::*;
use std::{ops::ControlFlow, sync::LazyLock};

/// A warm agent waits at most this long for the message being typed.
const IDLE: Duration = Duration::from_secs(15);
/// Only the task being typed in keeps one.
const LIMIT: usize = 1;
/// At most this many spares dropped unused as churn (see the module notes), or still starting
/// or waiting, per `SPAWN_WINDOW` (rolling); further requests that would spawn are refused before any
/// blocking work. Touching a live spare is never capped, and an adopted spare gives its slot
/// back (`SpawnBudget::refund`).
const SPAWN_CAP: usize = 3;
/// At most this many spawns not adopted, of any age, per `SPAWN_WINDOW`: the ceiling on spares
/// a reader's pace starts (browsing one thread every `PREWARM_SETTLED_DWELL_MS`, 5 s, in
/// src/prewarm-policy.ts, would start 12 a minute).
const SPAWN_CEILING: usize = 10;
const SPAWN_WINDOW: Duration = Duration::from_secs(60);
/// A spare dropped unused at least this old (an expiry, a late replacement) was not churned: its
/// slot leaves `SPAWN_CAP` and stays in `SPAWN_CEILING`, as `retire_settled` spares do.
const SETTLED_AGE: Duration = Duration::from_secs(5);

pub(super) struct Spare {
    key: String,
    pub(super) child: Child,
    pub(super) group: ProcessGroup,
    pub(super) server: Option<mcp_host::Server>,
    pub(super) connection: Option<crate::connections::Launch>,
    /// When it was spawned: its identity for the reaper and the eviction order.
    born: std::time::Instant,
    /// When it was spawned or last touched by a matching prewarm; it expires `IDLE` after this.
    touched: std::time::Instant,
}

impl Spare {
    fn remaining(&self) -> Duration {
        IDLE.saturating_sub(self.touched.elapsed())
    }

    fn remaining_ms(&self) -> u64 {
        self.remaining().as_millis() as u64
    }
}

#[path = "warm_budget.rs"]
mod budget;
use budget::{Reservation, SpawnBudget};

static WARM_POOL: LazyLock<Mutex<WarmPool>> = LazyLock::new(|| Mutex::new(WarmPool::default()));

#[derive(Default)]
struct WarmPool {
    spares: HashMap<String, Spare>,
    last_ticket: u64,
    last_caller_seq: Option<u64>,
    active: Option<ActivePrewarm>,
    budget: SpawnBudget,
}

struct ActivePrewarm {
    session_id: String,
    ticket: u64,
    /// Only a live matching spare may be touched; nothing spawns (`PrewarmRequest::touch_only`).
    touch_only: bool,
}

impl WarmPool {
    fn is_current(&self, ticket: u64) -> bool {
        self.active.as_ref().is_some_and(|active| active.ticket == ticket)
    }

    fn claim_ticket(&mut self, session_id: &str) -> PrewarmRequest {
        self.last_ticket += 1;
        let ticket = self.last_ticket;
        self.active = Some(ActivePrewarm { session_id: session_id.to_owned(), ticket, touch_only: false });
        PrewarmRequest { ticket }
    }

    fn remove_task(&mut self, session_id: &str) -> Option<Spare> {
        if self.active.as_ref().is_some_and(|active| active.session_id == session_id) {
            self.active = None;
        }
        self.spares.remove(session_id)
    }
}

/// Only the most recent request is eligible to warm the cache. The pool keeps its task ID
/// so a turn or task cancellation can invalidate it without tracking epochs for idle tasks.
pub struct PrewarmRequest {
    ticket: u64,
}

impl Drop for PrewarmRequest {
    fn drop(&mut self) {
        let mut pool = pool();
        if pool.is_current(self.ticket) {
            pool.active = None;
        }
    }
}

impl PrewarmRequest {
    /// This request may extend a live matching spare but never spawn one (Low Power Mode dwell).
    pub fn touch_only(self) -> Self {
        if let Some(active) = pool().active.as_mut().filter(|active| active.ticket == self.ticket) {
            active.touch_only = true;
        }
        self
    }
}

/// Whether the task has a spare in the pool now (alive or not yet reaped): a cheap check before
/// a touch-only request does any work.
pub fn has_spare(session_id: &str) -> bool {
    pool().spares.contains_key(session_id)
}

/// Claim the ticket before prewarm does any blocking work.
pub fn epoch(session_id: &str) -> PrewarmRequest {
    pool().claim_ticket(session_id)
}

impl crate::AppState {
    pub(crate) fn claim_sequenced_prewarm(&self, session_id: &str, seq: u64) -> Option<PrewarmRequest> {
        claim(session_id, seq)
    }

    pub(crate) fn cancel_sequenced_prewarm(&self, session_id: Option<&str>, seq: u64) {
        cancel(session_id, Some(seq));
    }
}

fn claim(session_id: &str, seq: u64) -> Option<PrewarmRequest> {
    let mut pool = pool();
    if pool.last_caller_seq.is_some_and(|last| seq <= last) {
        return None;
    }
    pool.last_caller_seq = Some(seq);
    Some(pool.claim_ticket(session_id))
}

fn pool() -> std::sync::MutexGuard<'static, WarmPool> {
    WARM_POOL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only plain Claude Code: key-based relays carry per-launch credentials.
pub fn supported(config: &RunConfig) -> bool {
    config.provider == "claude" && config.goal.is_none() && config.skill.is_none()
}

/// Everything that shapes the launch: the command line, the folder and the tool catalog.
#[cfg(test)]
pub(super) fn key(config: &RunConfig, tools: &[Value]) -> String {
    key_with(config, tools, &crate::connections::warm_key(&config.session_id, &config.provider))
}

#[cfg(test)]
impl RunConfig {
    pub(crate) fn test_warm_key_with_tools(&self, tools: &[Value]) -> String {
        key(self, tools)
    }
}

/// `connection` is the task's named connection and its revision, or empty for the global setup.
#[cfg(test)]
fn key_with(config: &RunConfig, tools: &[Value], connection: &str) -> String {
    let disabled = crate::skill_manager::disabled_for(&config.session_id);
    let path = launch_executable(config);
    key_with_disabled(config, tools, connection, &disabled, &local_stdio(), path.as_deref().map(stamped_executable))
}

fn local_stdio() -> Vec<mcp_host::Stdio> {
    crate::cloud::colab::colab_mcp_command()
        .map(|(command, args)| mcp_host::Stdio::new(mcp_host::COLAB_MCP, command, args))
        .into_iter()
        .collect()
}

fn launch_key(
    config: &RunConfig,
    tools: &[Value],
    disabled: &std::collections::BTreeSet<String>,
    stdio: &[mcp_host::Stdio],
    path: Option<&Path>,
) -> Option<String> {
    launch_key_stamped(config, tools, disabled, stdio, path.map(stamped_executable))
}

fn launch_key_stamped(
    config: &RunConfig,
    tools: &[Value],
    disabled: &std::collections::BTreeSet<String>,
    stdio: &[mcp_host::Stdio],
    executable: Option<(&Path, Option<cli_versions::BinaryStamp>)>,
) -> Option<String> {
    // The shim can change the selected CLI without changing its own file stamp.
    if executable.as_ref().is_some_and(|(_, stamp)| {
        stamp.as_ref().is_some_and(cli_versions::BinaryStamp::shim)
    }) {
        return None;
    }
    let connection = crate::connections::warm_key(&config.session_id, &config.provider);
    Some(key_with_disabled(config, tools, &connection, disabled, stdio, executable))
}

fn launch_executable(config: &RunConfig) -> Option<PathBuf> {
    crate::connections::for_task(&config.session_id, &config.provider)
        .and_then(|connection| connection.executable.map(PathBuf::from))
        .or_else(|| executable(&config.provider))
}

fn stamped_executable(path: &Path) -> (&Path, Option<cli_versions::BinaryStamp>) {
    #[cfg(windows)]
    let wrapper = command(path).ok();
    #[cfg(windows)]
    let binary = wrapper.as_ref().map_or(path, |command| claude_binary_path(command.as_std()));
    #[cfg(not(windows))]
    let binary = path;
    (path, cli_versions::BinaryStamp::of(binary))
}

/// Project files the Claude CLI reads at startup.
const PROJECT_CONFIG_FILES: [&str; 4] = ["CLAUDE.md", ".claude/settings.json", ".claude/settings.local.json", ".mcp.json"];

/// `(mtime ns, len)` of each project config file (`null` when absent): one `stat` apiece.
fn project_config_stamps(cwd: &Path) -> Vec<Option<(u64, u64)>> {
    PROJECT_CONFIG_FILES
        .iter()
        .map(|name| {
            let metadata = std::fs::metadata(cwd.join(name)).ok()?;
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|since| u64::try_from(since.as_nanos()).ok())
                .unwrap_or(0);
            Some((modified, metadata.len()))
        })
        .collect()
}

fn key_with_disabled(
    config: &RunConfig,
    tools: &[Value],
    connection: &str,
    disabled: &std::collections::BTreeSet<String>,
    stdio: &[mcp_host::Stdio],
    executable: Option<(&Path, Option<cli_versions::BinaryStamp>)>,
) -> String {
    // The `--settings` value the launch carries: the opt-in changes it, so the next turn starts cold.
    let settings = super::claude_settings(config, crate::provider_settings::claude_code_mode());
    json!({
        "namedConnection": connection,
        "provider": config.provider, "model": config.model, "effort": config.reasoning_effort,
        "mode": config.mode, "cwd": external_path(&config.cwd), "resume": config.resume_id,
        "instructions": config.instructions, "tools": tools,
        // Claude's fast mode rides `--settings` on the command line.
        "serviceTier": config.codex_settings.as_ref().map(|settings| settings["serviceTier"].clone()),
        "disabledSkills": disabled,
        "launchSettings": settings,
        // The login a process starts with (API key or subscription) is fixed at spawn.
        "connection": format!("{:?}", crate::provider_settings::claude_connection_mode()),
        // A saved environment variable change starts the next turn cold.
        "environment": crate::provider_settings::environment_fingerprint(&config.provider),
        // So does an exported value that overrides one of Claude Code's trims.
        "inheritedTrims": super::claude_trim_inheritance(),
        // So does a team environment: one team's warm agent is never adopted by a
        // run with another team's variables, and a changed global-inheritance
        // choice starts cold too.
        "teamEnvironment": serde_json::to_string(&config.team_environment).unwrap_or_default(),
        "teamUseGlobalEnvironment": config.team_use_global_environment,
        // So do the telemetry opt-outs (`privacy.rs`).
        "telemetryOff": super::privacy::telemetry_off(),
        // Both selecting another executable and replacing this binary start cold.
        "executable": executable,
        // So does turning Colab's MCP on or off: its server rides `--mcp-config`.
        // An edited CLAUDE.md, settings or MCP file must never adopt a spare that already read it.
        "projectConfig": project_config_stamps(&config.cwd),
        "stdioMcp": stdio.iter().map(|server| json!([server.name, server.command, server.args])).collect::<Vec<_>>(),
        // Isolation is fixed at spawn: a spare started before Isolate agents was turned on
        // must never be adopted unisolated.
        "isolated": crate::disclaim::active(),
    })
    .to_string()
}

/// The spare launches with the instructions a cold launch would use (`run_inner` applies the
/// skill reminder before keying), so its key and its `--append-system-prompt` both match.
fn prepared(mut config: RunConfig, disabled: &std::collections::BTreeSet<String>) -> RunConfig {
    crate::skill_manager::apply_instructions(&mut config, disabled);
    config
}

/// The warm agent for this turn, if one exists, is still running and was started for
/// exactly this launch. Any other warm agent for the task is discarded.
/// A pending prewarm for this task is cancelled even when there is no spare to adopt.
fn begin_run(session_id: &str) -> Option<Spare> {
    pool().remove_task(session_id)
}

/// Whether a spare can take this prompt. Every spare sent `initialize` at spawn (`prime`), and
/// the reply it got then is what the turn validates against; any leading `/` prompt may invoke
/// a typed command or skill checked against a catalog read after Enter, so it starts cold.
pub(super) fn adoptable(prompt: &str) -> bool {
    !prompt.trim_start().starts_with('/')
}

/// Sends `initialize` as soon as the spare is spawned, so the CLI answers it while the user
/// is still typing; the adopting run writes the prompt the moment it reads that reply.
async fn prime(child: &mut Child) -> Result<(), String> {
    let stdin = child.stdin.as_mut().ok_or("Claude Code stdin unavailable")?;
    write_json(stdin, &claude_initialize()).await
}

/// Validates the current launch without rebuilding the command. Only check the settings when
/// there's a spare to adopt. The current skill switches still have to match its permissions.
pub(super) fn take_for_run(config: &RunConfig, host: Option<&ToolHost>) -> Option<Spare> {
    take(&config.session_id, || {
        if !may_adopt(config) {
            return None;
        }
        let disabled = crate::skill_manager::disabled_for(&config.session_id);
        let config = prepared(config.clone(), &disabled);
        let catalog = host.map_or(&[][..], |host| host.tools.as_slice());
        launch_key(&config, catalog, &disabled, &local_stdio(), launch_executable(&config).as_deref())
    })
}

/// Whether this launch may take a spare at all. An attached skill is refused here on its own
/// (not only through `supported`): adopting skips `run_inner`'s cold path, where the per-turn
/// skill checks (`begin_launch_at`, `prepare_turn`'s switched-off refusal) run.
fn may_adopt(config: &RunConfig) -> bool {
    config.skill.is_none()
        && supported(config)
        && adoptable(&config.prompt)
        && !is_worker_run(&config.session_id)
        && !crate::cloud_agents::transport::is_cloud(&config.session_id)
}

fn take(session_id: &str, key: impl FnOnce() -> Option<String>) -> Option<Spare> {
    let mut spare = begin_run(session_id)?;
    let alive = matches!(spare.child.try_wait(), Ok(None));
    let remaining = spare.remaining();
    let reason = if !alive || remaining.is_zero() {
        miss(alive, "", "", remaining)
    } else if let Some(key) = key() {
        // Settings can wait on disk. Recheck the child and its expiry after that wait.
        let alive = matches!(spare.child.try_wait(), Ok(None));
        miss(alive, &spare.key, &key, spare.remaining())
    } else {
        retire(spare);
        return None;
    };
    match reason {
        None => {
            // Adopted, so not a wasted spawn: its slot goes back to the cap.
            let mut pool = pool();
            let now = std::time::Instant::now();
            pool.budget.prune(now);
            pool.budget.refund(spare.born);
            Some(spare)
        }
        Some(reason) => {
            // A miss costs the CLI's whole startup; say why so slow turns can be traced.
            eprintln!("Warm Claude agent not used ({reason}); starting cold.");
            retire(spare);
            None
        }
    }
}

/// Ends a spare now: its MCP placeholder stops, its process group is killed and the child is
/// reaped in the background, so no idle or zombie process outlives it. One that lived
/// `SETTLED_AGE` was dropped at a reader's pace: its slot leaves the churn cap. Never called
/// with the pool locked.
fn retire(spare: Spare) {
    if spare.born.elapsed() >= SETTLED_AGE {
        pool().budget.settle(spare.born);
    }
    end(spare);
}

/// A spare dropped by the reader's own move, however young: superseded by a newer request
/// before it was ready, evicted because another thread was warmed, or cancelled by the page (a
/// thread left, a command typed, the composer cleared). It counts only toward the ceiling.
/// Never called with the pool locked.
fn retire_settled(spare: Spare) {
    pool().budget.settle(spare.born);
    end(spare);
}

fn end(spare: Spare) {
    let Spare { mut child, group, server, .. } = spare;
    if let Some(server) = server {
        server.stop();
    }
    let _ = child.start_kill();
    drop(group);
    tauri::async_runtime::spawn(async move {
        let _ = child.wait().await;
    });
}

/// What a prewarm request does once its launch key is known.
#[derive(Debug, PartialEq, Eq)]
enum Reuse {
    /// The matching live spare was touched: its expiry is `IDLE` from now (the ms returned).
    Touched(u64),
    /// Superseded by a newer request, or refused by the spawn cap: nothing to do.
    Nothing,
    /// No matching live spare and the cap allowed it: a spawn slot is taken, spawn one.
    Spawn(Reservation),
}

/// A matching live spare is touched (its expiry extended) instead of spawning another; one
/// for a different launch, or an expired or exited one, does not count. A spawn takes a slot
/// from the rolling cap under the same lock, so concurrent requests cannot exceed it; the slot
/// is given back if a turn adopts the spare.
fn reuse_or_reserve(session_id: &str, key: &str, ticket: u64) -> Reuse {
    let now = std::time::Instant::now();
    let stale = {
        let mut pool = pool();
        if !pool.is_current(ticket) {
            return Reuse::Nothing;
        }
        let live = pool.spares.get_mut(session_id).map(|spare| {
            let alive = !spare.remaining().is_zero() && matches!(spare.child.try_wait(), Ok(None));
            if alive && spare.key == key {
                spare.touched = now;
            }
            (alive, spare.key == key, spare.remaining_ms())
        });
        let stale = match live {
            Some((true, true, remaining)) => return Reuse::Touched(remaining),
            Some((true, false, _)) | None => None,
            Some((false, _, _)) => pool.spares.remove(session_id),
        };
        if pool.active.as_ref().is_some_and(|active| active.touch_only) {
            drop(pool);
            if let Some(spare) = stale {
                retire(spare);
            }
            return Reuse::Nothing;
        }
        if !pool.budget.take(now) {
            drop(pool);
            if let Some(spare) = stale {
                retire(spare);
            }
            eprintln!("Warm Claude agent not started: too many unused spawns in the last {}s.", SPAWN_WINDOW.as_secs());
            return Reuse::Nothing;
        }
        stale
    };
    if let Some(spare) = stale {
        retire(spare);
    }
    Reuse::Spawn(Reservation(Some(now)))
}

/// Cheap early refusal, before any blocking work: the cap is full and there is no spare this
/// request could touch. Authoritative accounting stays in `reuse_or_reserve`.
fn spawn_refused(session_id: &str) -> bool {
    let mut pool = pool();
    !pool.spares.contains_key(session_id) && !pool.budget.allows(std::time::Instant::now())
}

/// Why a warm agent cannot take this launch, if it cannot. `remaining`: until it expires.
fn miss(alive: bool, spare_key: &str, key: &str, remaining: Duration) -> Option<String> {
    if !alive {
        return Some("its process exited".into());
    }
    if remaining.is_zero() {
        return Some("it expired".into());
    }
    if spare_key == key {
        return None;
    }
    let (Ok(Value::Object(spare)), Ok(Value::Object(next))) = (serde_json::from_str::<Value>(spare_key), serde_json::from_str::<Value>(key)) else {
        return Some("its launch changed".into());
    };
    let changed: Vec<&str> = next.iter().filter(|(field, value)| spare.get(*field) != Some(value)).map(|(field, _)| field.as_str()).collect();
    Some(format!("changed: {}", changed.join(", ")))
}

/// Drop a task's warm agent (its settings changed, or it was deleted).
pub fn discard(session_id: &str) {
    discard_for_session(session_id);
}

/// Discard a cached spare and invalidate a pending launch without changing the caller sequence.
pub(crate) fn discard_for_session(session_id: &str) {
    if let Some(spare) = begin_run(session_id) {
        retire(spare);
    }
}

/// Drop every warm agent (the composer was cleared, or the app is quitting).
pub fn discard_all() {
    cancel(None, None);
}

fn cancel(session_id: Option<&str>, seq: Option<u64>) {
    let all: Vec<Spare> = {
        let mut pool = pool();
        if let Some(seq) = seq {
            if pool.last_caller_seq.is_some_and(|last| seq < last) {
                return;
            }
            pool.last_caller_seq = Some(seq);
        }
        match session_id {
            Some(session_id) => pool.remove_task(session_id).into_iter().collect(),
            None => {
                pool.active = None;
                pool.spares.drain().map(|(_, spare)| spare).collect()
            }
        }
    };
    for spare in all {
        // A sequenced cancel is the page's: the reader left the thread, typed a command or cleared
        // the composer. Unsequenced ones (settings changed, task deleted, quitting) count by age.
        if seq.is_some() { retire_settled(spare) } else { retire(spare) }
    }
}

/// Start the next turn's agent for a task. `tools` is the catalog that turn will use; the
/// placeholder server answers the agent's startup listing and is rebound on adoption.
/// A newer request, a live turn for this task, or cancellation invalidates `request`.
pub async fn prewarm(config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, request: PrewarmRequest) -> Result<u64, String> {
    let values = super::team_secret_values(&config);
    let result = start(config, tools, approval_tools, &request).await
        .map_err(|error| super::redact_team_text(&error, &values));
    if let Err(error) = &result {
        eprintln!("Could not prepare a warm Claude agent: {error}");
    }
    result
}

async fn start(mut config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, request: &PrewarmRequest) -> Result<u64, String> {
    if !supported(&config) || spawn_refused(&config.session_id) {
        return Ok(0);
    }
    // Resolve settings, credentials and the executable while the user is typing.
    let catalog = tools.clone();
    let ticket = request.ticket;
    let launch = crate::blocking(move || {
        crate::skill_manager::begin_launch_at(&config.session_id, &config.cwd);
        let disabled = crate::skill_manager::disabled_for(&config.session_id);
        config = prepared(config, &disabled);
        config.cwd = external_path(&config.cwd);
        let stdio = local_stdio();
        let exe_path = launch_executable(&config);
        let stamped = exe_path.as_deref().map(stamped_executable);
        let Some(key) = launch_key_stamped(&config, &catalog, &disabled, &stdio, stamped.clone()) else {
            return Ok(ControlFlow::Break(0));
        };
        // Any return before the spawn below drops `reservation`, which gives its slot back.
        let reservation = match reuse_or_reserve(&config.session_id, &key, ticket) {
            Reuse::Touched(remaining) => return Ok(ControlFlow::Break(remaining)),
            Reuse::Nothing => return Ok(ControlFlow::Break(0)),
            Reuse::Spawn(reservation) => reservation,
        };
        let connection = crate::connections::for_task(&config.session_id, &config.provider)
            .map(|connection| crate::connections::launch(&connection))
            .transpose()?;
        let path = connection
            .as_ref()
            .and_then(|connection| connection.executable.clone())
            .or_else(|| executable(&config.provider))
            .ok_or("Claude Code is not installed")?;
        if exe_path.as_deref() != Some(path.as_path()) {
            return Ok(ControlFlow::Break(0));
        }
        let mut command = provider_command(&config.provider, &path, config.team_use_global_environment)?;
        // The team's own variables, after the provider's saved ones so they win.
        crate::provider_settings::apply_team_environment(&config.team_environment, &mut command);
        configure_command_with_skills(&mut command, &config, &disabled);
        if let Some(connection) = &connection {
            connection.apply(&mut command);
        }
        let stamp = stamped.as_ref().and_then(|(_, stamp)| stamp.as_ref());
        configure_claude_hook_events_with_stamp(&mut command, &config, stamp);
        // The argv must correspond to the same settings revision as the key.
        let connection_key = crate::connections::warm_key(&config.session_id, &config.provider);
        if launch_executable(&config) != exe_path
            || key_with_disabled(&config, &catalog, &connection_key, &disabled, &stdio, stamped) != key
        {
            return Ok(ControlFlow::Break(0));
        }
        Ok(ControlFlow::Continue((config, key, stdio, connection, command, reservation)))
    })
    .await?;
    let (config, key, stdio, connection, mut command, reservation) = match launch {
        ControlFlow::Continue(launch) => launch,
        ControlFlow::Break(remaining) => return Ok(remaining),
    };
    let server = if tools.is_empty() {
        None
    } else {
        let placeholder = ToolHost {
            tools,
            approval_tools,
            handler: Arc::new(|_, _| Box::pin(async { Err("This turn has not started yet.".to_string()) })),
        };
        let sink: Sink = Arc::new(|_| {});
        let server = mcp_host::Server::start_with_approvals(placeholder, config.session_id.clone(), sink, &config.mode).await?;
        Some(server)
    };
    // The same `--mcp-config` a cold launch builds, Colab's MCP included.
    if let Some(servers) = mcp_host::claude_mcp_config(server.as_ref().map(mcp_host::Server::claude_config), &stdio) {
        match &server {
            Some(server) => command.arg("--mcp-config").arg(server.claude_config_path(&servers)?),
            None => command.args(["--mcp-config", &servers.to_string()]),
        };
    }
    command
        .current_dir(&config.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    if !pool().is_current(request.ticket) {
        return Ok(0);
    }
    let child = command.spawn().map_err(|e| format!("Could not start Claude Code: {e}"))?;
    reservation.spawned();
    let born = std::time::Instant::now();
    let group = ProcessGroup::register(child.id());
    let mut spare = Spare { key, child, group, server, connection, born, touched: born };
    if !pool().is_current(request.ticket) {
        retire_settled(spare);
        return Ok(0);
    }

    let session_id = config.session_id.clone();
    // An unprimed spare would leave the adopting run waiting for a reply never asked for.
    if let Err(error) = prime(&mut spare.child).await {
        retire(spare);
        return Err(error);
    }
    let remaining = register(&session_id, request, spare);
    if remaining == 0 {
        return Ok(0);
    }
    tokio::spawn(reap_when_expired(session_id, born));
    Ok(remaining)
}

/// Retires the spare born at `born` once it expires; each touch moves the expiry, so it sleeps
/// again until the latest one. Ends early once that spare is gone (adopted or replaced).
async fn reap_when_expired(session_id: String, born: std::time::Instant) {
    loop {
        let deadline = {
            let mut pool = pool();
            let spares = &mut pool.spares;
            match spares.get(&session_id) {
                Some(spare) if spare.born == born && !spare.remaining().is_zero() => spare.touched + IDLE,
                Some(spare) if spare.born == born => {
                    let expired = spares.remove(&session_id);
                    drop(pool);
                    if let Some(spare) = expired {
                        retire(spare);
                    }
                    return;
                }
                _ => return,
            }
        };
        tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
    }
}

/// Check the ticket and replace the cached spare under the same lock as cancellation.
fn register(session_id: &str, request: &PrewarmRequest, spare: Spare) -> u64 {
    let (remaining, previous, others) = {
        let mut pool = pool();
        let remaining = spare.remaining_ms();
        if remaining == 0 || !pool.is_current(request.ticket) {
            drop(pool);
            retire_settled(spare);
            return 0;
        }
        pool.active = None;
        let previous = pool.spares.remove(session_id);
        (remaining, previous, keep(&mut pool.spares, session_id.to_owned(), spare))
    };
    // The task's own previous spare (another launch of it) counts by its age; another thread's
    // went because the reader moved on and warmed this one.
    if let Some(old) = previous {
        retire(old);
    }
    for old in others {
        retire_settled(old);
    }
    remaining
}

/// Stores a new spare and returns the ones it replaces: the task's previous one and, past
/// `LIMIT`, the oldest of the others.
fn keep(spares: &mut HashMap<String, Spare>, session_id: String, spare: Spare) -> Vec<Spare> {
    let mut gone: Vec<Spare> = spares.insert(session_id, spare).into_iter().collect();
    while spares.len() > LIMIT {
        let Some(oldest) = spares.iter().min_by_key(|(_, spare)| spare.born).map(|(id, _)| id.clone()) else { break };
        gone.extend(spares.remove(&oldest));
    }
    gone
}

#[cfg(test)]
pub(super) fn waiting(session_id: &str) -> bool {
    pool().spares.contains_key(session_id)
}

#[cfg(all(test, unix))]
pub(crate) async fn test_archive_discards_warm_spare(session_id: &str, archive: impl FnOnce()) {
    let _serial = super::concurrent_process_tests::process_test_lock().lock().await;
    let spare = Spare {
        key: "archive-fixture".into(),
        child: Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap(),
        group: ProcessGroup::register(None),
        server: None,
        connection: None,
        born: std::time::Instant::now(), touched: std::time::Instant::now(),
    };
    assert!(register(session_id, &epoch(session_id), spare) > 0);
    let pending = epoch(session_id);
    archive();
    let still_waiting = waiting(session_id);
    let still_pending = pool().is_current(pending.ticket);
    discard(session_id);
    assert!(!still_waiting, "archiving must discard the existing spare");
    assert!(!still_pending, "archiving must invalidate a pending prewarm");
}

#[cfg(test)]
#[path = "warm_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "warm_tests_more.rs"]
mod tests_more;
#[cfg(test)]
#[path = "warm_budget_tests.rs"]
mod budget_tests;
