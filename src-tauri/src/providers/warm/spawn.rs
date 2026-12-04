//! Starting warm spares: the process for a launch, its registration in the pool, and a team
//! lead's renewals when its spare expires.
use super::*;
use super::key::{key_fields_with_disabled, prepared, without_git_status};
use super::memory::allows_spare_off_runtime;
use super::stats::{discarded_note_locked, expired_note, not_renewed_note, record_memory_skip, record_reserved_skip, record_unkeyed_skip, record_unused_expiry, status_backoff_key};
use std::time::{Instant, SystemTime};

pub(super) fn claude() -> Lifecycle {
    Lifecycle { idle: IDLE, spawn: spawn_claude, current: still_current, pool: &SPARES }
}

/// Start the next turn's agent for a task. `tools` is the catalog its last turn used; the
/// placeholder server answers the agent's startup listing and is rebound on adoption.
/// `renew` marks a team lead waiting on its workers: its spare joins the lead pool and, if
/// `renew` holds at the moment it expires and no turn has launched, starts once more (see
/// `Renew`: a "no" at an expiry ends the chain). `inputs` reads what the launch was built from
/// outside `config` (`Inputs`); it is called only for a lead's spare.
pub async fn prewarm(config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, renew: Option<Renew>, inputs: impl Fn() -> String + Send + Sync + 'static) -> Result<(), String> {
    if !enabled_off_runtime().await {
        return Ok(());
    }
    start(claude(), config, tools, approval_tools, launch,
        renew.map(|renew| (until_discarded(&SPARES, renew), Arc::new(inputs) as Inputs)), 0).await.map(|_| ())
}

/// A switch-off ends this chain permanently, even if spares are re-enabled before an expiry
/// check finishes and its bounded `gone` note has already been evicted.
pub(super) fn until_discarded(pool: &'static Pool, renew: Renew) -> Renew {
    let epoch = spares(pool).discard_epoch;
    Arc::new(move || {
        let current = spares(pool).discard_epoch == epoch;
        current && renew()
    })
}

/// Whether an expired spare starts again: only a lead's, while its team still waits, before
/// its wake launched, while its launch inputs are unchanged (`current` is false once a setting
/// in its warm key changed, so it could never be adopted), and at most `MAX_RENEWALS` times.
/// Called once per expiry, never again for the same chain.
pub(super) fn renews(renew: Option<&Renew>, launch: u64, epoch: u64, renewals: u32, current: bool) -> bool {
    renewals < MAX_RENEWALS && epoch == launch && current && renew.is_some_and(|waiting| waiting())
}

/// Whether a renewal chain started at `born_wall` has lasted, on the wall clock, the whole
/// `(1 + MAX_RENEWALS) × idle` it may hold an idle CLI: one that slept through it stops.
pub(super) fn chain_expired(born_wall: SystemTime, idle: Duration) -> bool {
    born_wall.elapsed().ok().is_some_and(|wall| wall >= idle.saturating_mul(1 + MAX_RENEWALS))
}

/// Whether a renewal would start with the same launch settings as the spare that expired: the
/// settings read at spawn (environment, login, telemetry, named connection, config files, git
/// head, executable) are read again, and so are the explorer switch and agent-made tools behind
/// its instructions and catalog (`inputs`, compared with `spawned`, what it read at the spare's
/// spawn). A lead's `gitStatus` is left out: the renewal reads the working tree again right
/// before it spawns (`spawn_claude_keyed`), so an edit since, or a status that timed out here,
/// changes no launch setting. Spares switched off are never current.
pub(super) fn still_current(spare_key: &str, config: &RunConfig, tools: &[Value], spawned: &str, inputs: &Inputs) -> bool {
    if !enabled_now() {
        return false;
    }
    let Some(spare_fields) = without_git_status(spare_key) else { return false };
    let mut config = config.clone();
    config.cwd = external_path(&config.cwd);
    // The spawn keyed the config as a cold launch prepares it (skill reminder applied).
    let disabled = crate::skill_manager::disabled_for(&config.session_id);
    let config = prepared(config, &disabled);
    let stdio = mcp_host::stdio_servers(&config.session_id);
    let connection = crate::connections::warm_key(&config.session_id, &config.provider);
    key_fields_with_disabled(&config, tools, &connection, &disabled, &stdio).is_some_and(|fields| fields == spare_fields)
        && inputs() == spawned
}

/// A lead's renewal check with the inputs its spare was started on.
pub(super) type Lead = (Renew, Inputs);

/// Where a spare stands in its renewal chain: how many times it was started again, and when (on
/// the wall clock) the chain's first spare started.
#[derive(Clone, Copy)]
struct Chain {
    renewals: u32,
    born_wall: SystemTime,
}

/// A spare's first start (`renewals == 0`) begins its chain now. `Ok(true)` only once a spare
/// registered in the pool; `Ok(false)` when none did (see `spawn_spare`).
pub(super) fn start(life: Lifecycle, config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, renew: Option<Lead>, renewals: u32) -> Starting {
    start_chain(life, config, tools, approval_tools, launch, renew, Chain { renewals, born_wall: SystemTime::now() })
}

/// Boxed so the expiry timer can start the next spare (async recursion).
fn start_chain(life: Lifecycle, config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, renew: Option<Lead>, chain: Chain) -> Starting {
    Box::pin(async move {
        let result = spawn_spare(life, config, tools, approval_tools, launch, renew, chain).await;
        if let Err(error) = &result {
            eprintln!("{}", failure_note(chain.renewals, error));
        }
        result
    })
}

/// What a failed start logs; a lead's renewal says which one, so a lost spare can be traced.
pub(super) fn failure_note(renewals: u32, error: &str) -> String {
    if renewals == 0 {
        format!("Could not prepare a warm Claude agent: {error}")
    } else {
        format!("Could not renew the team lead's warm Claude agent (renewal {renewals} of {MAX_RENEWALS}): {error}")
    }
}

/// Starts a spare's process and keeps it until it is adopted, replaced or expires; an expired
/// lead spare may start again (`renews`). `Ok(true)` only when `register` pooled the spare;
/// `Ok(false)` when it was skipped (launch moved on, starts in flight at the cap, churn backoff,
/// spares off, quitting, an alive spare of the same kind already pooled for this launch, low memory,
/// no warm key, an unreadable git status) or its registration was refused.
async fn spawn_spare(life: Lifecycle, config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, renew: Option<Lead>, chain: Chain) -> Result<bool, String> {
    let session_id = config.session_id.clone();
    let cwd_path = external_path(&config.cwd);
    let lead = renew.is_some();
    let inflight = {
        let mut pool = spares(life.pool);
        // SPARES -> LAUNCHES, matching folder discard: a cancelled renewal cannot insert
        // a stale token after quiescence, read inputs or invoke the spawn callback.
        if launch == 0 || epoch(&session_id) != launch {
            return Ok(false);
        }
        // An alive, unexpired spare of the same kind is already pooled for this exact launch: a
        // duplicate prewarm for the same launch would only replace it with an identical one.
        if pool.spares.get_mut(&session_id).is_some_and(|existing| {
            existing.launch == launch
                && existing.lead == lead
                && matches!(existing.child.try_wait(), Ok(None))
                && !age_expired(existing.born.elapsed(), existing.born_wall.elapsed().ok(), existing.idle)
        }) {
            return Ok(false);
        }
        // A burst of turns ending together never starts more processes (and `SessionStart`
        // hooks) than the pool keeps. The task's own entries are not counted: a renewal holds
        // its expiry token through this start, and a newer start replaces its spare anyway.
        let limit = if lead { LEAD_LIMIT } else { LIMIT };
        if in_flight(&pool, &session_id, lead) >= limit {
            return Ok(false);
        }
        // Tasks taking turns round-robin each evict the next one's spare unused: after `limit`
        // evictions in a row the pool starts none until `CHURN_COOLDOWN` passes or one is adopted.
        if pool.churn_mut(lead).cooling(Instant::now(), SystemTime::now()) {
            pool.stats_mut(lead).churn_skipped += 1;
            return Ok(false);
        }
        InFlight::enter_locked(life.pool, &mut pool, session_id.clone(), cwd_path.clone(), lead)
    };
    // What a renewal starts again with, unchanged: no turn launched in between.
    // `inputs` reads files, so on a blocking thread.
    let renewal = match renew {
        Some((renew, inputs)) => {
            let read = inputs.clone();
            let spawned = tokio::task::spawn_blocking(move || read()).await.map_err(|error| format!("Could not read the launch inputs: {error}"))?;
            Some((renew, inputs, spawned, config.clone(), tools.clone(), approval_tools.clone()))
        }
        None => None,
    };
    if launch == 0 || epoch(&session_id) != launch {
        return Ok(false);
    }
    let cwd = Some(cwd_path);
    let Some(Spawned { key, child, group, server, starting }) = (life.spawn)(config, tools, approval_tools, launch, lead).await? else { return Ok(false) };
    let spare_key = key.clone();
    let (born, born_wall) = (Instant::now(), SystemTime::now());
    // A lead spare with renewals left would start again at its expiry (`renews`).
    let renewal_due = lead && chain.renewals < MAX_RENEWALS;
    let spare = Spare { key, child, group, server, launch, born, born_wall, idle: life.idle, lead, renewal_due, cwd };
    let registered = register(life.pool, &session_id, launch, spare);
    drop(inflight);
    // The spare is now pooled, or killed with its own exit registered (`retire`).
    drop(starting);
    if !registered {
        return Ok(false);
    }
    tokio::spawn(async move {
        idle_until_expired(life, &session_id, born, born_wall).await;
        // Retired outside the lock: killed, and same-session launches wait for its exit.
        let Some((expired, pending, renewing)) = take_expired_for_renewal(life.pool, &session_id, born, renewal.is_some()) else { return };
        let lead = expired.lead;
        retire(&session_id, expired, pending);
        // Its removal counted it as expired; only with spares on does it also join the pool's
        // expiry streak and log its line.
        let Some((renew, inputs, spawned, config, tools, approvals)) = renewal else {
            if let Some(note) = settle_expiry(life.pool, lead, enabled_off_runtime().await) {
                eprintln!("{note}");
            }
            return;
        };
        let session = session_id.clone();
        // The check reads files (agent-made tools, the off marker) and takes the store lock
        // (`renew`), so it runs on a blocking thread, never on the timer's runtime worker.
        // Nothing is logged in here: whether to log depends on a launch superseding it meanwhile.
        let check = tokio::task::spawn_blocking(move || {
            // Spares switched off: no renewal, and no line blaming launch settings (`Expiry::Off`).
            if !enabled_now() {
                return (Expiry::Off, None);
            }
            let current = (life.current)(&spare_key, &config, &tools, &spawned, &inputs);
            // A chain that outlived its windows on the wall clock (the machine slept) ends too.
            let again = !chain_expired(chain.born_wall, life.idle) && renews(Some(&renew), launch, epoch(&session_id), chain.renewals, current);
            let expiry = if current { Expiry::Current } else { Expiry::Changed };
            (expiry, again.then_some((renew, inputs, config, tools, approvals)))
        });
        let (expiry, again) = check.await.unwrap_or_else(|error| {
            eprintln!("Could not check the team lead's warm Claude agent renewal: {error}");
            (Expiry::Current, None)
        });
        let renewed = match again {
            Some((renew, inputs, config, tools, approvals)) if launch != 0 && epoch(&config.session_id) == launch => {
                // `start` logs a failure with the renewal's number. Renewed only if the next spare
                // really pooled: a skipped or refused one leaves the lead with none.
                let next = Chain { renewals: chain.renewals + 1, ..chain };
                matches!(start_chain(life, config, tools, approvals, launch, Some((renew, inputs)), next).await, Ok(true))
            }
            _ => false,
        };
        if let Some(note) = settle_lead_expiry(life.pool, renewed, launch, epoch(&session), expiry) {
            eprintln!("{note}");
        }
        // The old token overlaps `start`'s own guard through its entire handoff.
        drop(renewing);
    });
    Ok(true)
}

/// What an expired lead spare's renewal check found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Expiry {
    /// Its launch settings are unchanged (`still_current`).
    Current,
    /// A launch setting in its warm key, or a launch input, changed since its spawn.
    Changed,
    /// Spares are switched off: nothing renews and nothing is logged.
    Off,
}

/// An ordinary spare that expired unused: with spares on (`enabled`), one more toward its pool's
/// expiry backoff and its line; switched off (a headless host's marker), it counts and says nothing.
pub(super) fn settle_expiry(pool: &Pool, lead: bool, enabled: bool) -> Option<String> {
    if !enabled {
        return None;
    }
    record_unused_expiry(pool, lead);
    Some(expired_note(pool, lead))
}

/// Whether an expired lead spare ended its renewal chain unused: no renewal pooled, spares are on,
/// and no launch superseded it (`epoch` still `launch`). Renewals in between never count, so a
/// whole unadopted chain is one expiry toward the lead pool's backoff.
pub(super) fn chain_ended_unused(renewed: bool, launch: u64, epoch: u64, expiry: Expiry) -> bool {
    !renewed && expiry != Expiry::Off && launch != 0 && epoch == launch
}

/// An expired lead spare once its renewal check is done: a chain that ended unused
/// (`chain_ended_unused`) counts once toward the lead pool's expiry backoff, then `expiry_note`.
pub(super) fn settle_lead_expiry(pool: &Pool, renewed: bool, launch: u64, epoch: u64, expiry: Expiry) -> Option<String> {
    if chain_ended_unused(renewed, launch, epoch, expiry) {
        record_unused_expiry(pool, true);
    }
    expiry_note(pool, renewed, launch, epoch, expiry)
}

/// What an expired lead spare logs once its renewal check is done. Nothing when its renewal
/// pooled (`renewed`), when a launch superseded it (`epoch` moved on from `launch`; that
/// launch's own log reports `it expired`), or when spares are switched off. Otherwise, also when
/// its renewal was skipped or refused, the spare simply expired idle: say so (and why) even if
/// the wake never comes.
pub(super) fn expiry_note(pool: &Pool, renewed: bool, launch: u64, epoch: u64, expiry: Expiry) -> Option<String> {
    if !chain_ended_unused(renewed, launch, epoch, expiry) {
        return None;
    }
    match expiry {
        Expiry::Current => Some(expired_note(pool, true)),
        Expiry::Changed => Some(not_renewed_note(pool, "its launch settings changed")),
        Expiry::Off => None,
    }
}

/// Most a spare's idle timer sleeps at once (`idle_until_expired`).
const IDLE_STEP: Duration = Duration::from_secs(60);

/// Returns once the spare born at `born` has waited `life.idle` on either clock, or has left the
/// pool. A timer may stop while the machine sleeps and the wall clock does not, so it wakes in
/// slices of at most `IDLE_STEP`: a spare idle overnight is retired within a minute of waking
/// (and `take_since` refuses it at once).
async fn idle_until_expired(life: Lifecycle, session_id: &str, born: Instant, born_wall: SystemTime) {
    let step = life.idle.min(IDLE_STEP);
    loop {
        tokio::time::sleep(step).await;
        let pooled = spares(life.pool).spares.get(session_id).is_some_and(|spare| spare.born == born);
        if !pooled || age_expired(born.elapsed(), born_wall.elapsed().ok(), life.idle) {
            return;
        }
    }
}

/// Other tasks with a start (or lead renewal check) in flight for the ordinary or lead pool,
/// cancelled ones included: their tasks run until their guards drop. Each task counts once: a
/// lead's renewal holds its expiry token through its own start, still one process starting, so
/// two teams whose spares expire together never cut each other's chains short.
pub(super) fn in_flight(pool: &Spares, session_id: &str, lead: bool) -> usize {
    pool.starting
        .values()
        .filter(|entry| entry.lead == lead && entry.session_id != session_id)
        .map(|entry| entry.session_id.as_str())
        .collect::<HashSet<_>>()
        .len()
}

/// Claude Code's process for a spare, with a placeholder tool server; `None` for a launch
/// that takes no spare (`supported`).
pub(super) fn spawn_claude(config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, lead: bool) -> Spawning {
    Box::pin(spawn_claude_process(config, tools, approval_tools, launch, lead))
}

/// Every spare (ordinary and `lead`) is keyed by its working tree's `gitStatus` as well (Claude
/// Code snapshots it at spawn), and none starts while that cannot be read.
pub(super) async fn spawn_claude_process(config: RunConfig, tools: Vec<Value>, approval_tools: HashSet<String>, launch: u64, lead: bool) -> Result<Option<Spawned>, String> {
    if !supported(&config) || launch == 0 || epoch(&config.session_id) != launch || quitting() || !enabled_off_runtime().await {
        return Ok(None);
    }
    // Probe after the previous turn has released its memory.
    if await_exit_patiently(&config.session_id).await.is_err()
        || epoch(&config.session_id) != launch
        || quitting()
        || !enabled_off_runtime().await
    {
        eprintln!("{NOT_PREPARED}");
        return Ok(None);
    }
    if !allows_spare_off_runtime().await {
        record_memory_skip(&SPARES, lead);
        return Ok(None);
    }
    spawn_claude_keyed(config, tools, approval_tools, launch, lead, |config, catalog, disabled, stdio| {
        let connection = crate::connections::warm_key(&config.session_id, &config.provider);
        key_fields_with_disabled(config, catalog, &connection, disabled, stdio)
    })
    .await
}

/// The spare's process once `key_for` has given its prepared launch's warm-key fields. A checkout
/// cooling down after unreadable `git status` probes returns first, before any config walk, secret
/// read, executable search, tool server or process. A launch with no key (its Claude config
/// cannot be fingerprinted, `key_fields_with_disabled`) is declined next, likewise before reading secrets,
/// searching for executables, or binding a tool server. Every spare's `gitStatus` (ordinary and
/// `lead`) is read once the previous turn has exited (`spawn_claude_process`), right before the
/// spawn; an unreadable status starts none.
pub(super) async fn spawn_claude_keyed(
    mut config: RunConfig,
    tools: Vec<Value>,
    approval_tools: HashSet<String>,
    launch: u64,
    lead: bool,
    key_for: impl FnOnce(&RunConfig, &[Value], &std::collections::BTreeSet<String>, &[mcp_host::Stdio]) -> Option<Value> + Send + 'static,
) -> Result<Option<Spawned>, String> {
    config.cwd = external_path(&config.cwd);
    // Read before the switch is: a switch-off after that read moves it (`disable_all`).
    let discard_epoch = spares(&SPARES).discard_epoch;
    let status_key = {
        let cwd = config.cwd.clone();
        crate::blocking(move || Ok(status_backoff_key(&cwd))).await?
    };
    if discarded_or_status_cooling(discard_epoch, &status_key, lead) {
        return Ok(None);
    }
    // Switches, settings, skill scan, connection secrets and executable lookup run off the runtime.
    let catalog = tools.clone();
    let prepared_launch = crate::blocking(move || prepare_keyed_launch(config, catalog, key_for)).await?;
    let Some((config, fields, stdio, mut command)) = prepared_launch else {
        record_unkeyed_skip();
        eprintln!("No warm Claude agent: its config cannot be fingerprinted (too large or unreadable).");
        return Ok(None);
    };
    // Re-check before spawning `git status`: a switch-off, quit, newer launch or concurrent
    // checkout status backoff while preparing cancels before probing Git or binding a port.
    if launch == 0
        || epoch(&config.session_id) != launch
        || quitting()
        || !enabled_off_runtime().await
    {
        eprintln!("{NOT_PREPARED}");
        return Ok(None);
    }
    if discarded_or_status_cooling(discard_epoch, &status_key, lead) {
        return Ok(None);
    }
    let Some(git_status) = spare_git_status(&config.cwd, discard_epoch, &status_key, lead).await else {
        return Ok(None);
    };
    let server = placeholder_server(tools, approval_tools, &config).await?;
    configure_spare_command(&mut command, server.as_ref(), &stdio, &config.cwd);
    let key = with_git_status(fields, Some(&git_status));
    spawn_keyed_spare(&config.session_id, launch, discard_epoch, &mut command, key, server).await
}

/// A prepared launch: its config, warm-key fields, stdio servers and the command to spawn.
type PreparedLaunch = (RunConfig, Value, Vec<mcp_host::Stdio>, tokio::process::Command);

/// Whether a switch-off moved `discard_epoch` since it was read, or `status_key`'s checkout is
/// cooling down after unreadable `git status` probes (counted as a skip): either starts none.
fn discarded_or_status_cooling(discard_epoch: u64, status_key: &Path, lead: bool) -> bool {
    let mut pool = spares(&SPARES);
    if pool.discard_epoch != discard_epoch {
        return true;
    }
    pool.record_status_cooling_skip(status_key, lead, Instant::now(), SystemTime::now())
}

/// The launch as a cold one prepares it, keyed by `key_for`, with its command built; `None`
/// when it has no warm key. Blocking: switches, settings, skill scan, connection secrets and
/// executable lookup.
fn prepare_keyed_launch(
    config: RunConfig,
    catalog: Vec<Value>,
    key_for: impl FnOnce(&RunConfig, &[Value], &std::collections::BTreeSet<String>, &[mcp_host::Stdio]) -> Option<Value>,
) -> Result<Option<PreparedLaunch>, String> {
    let disabled = crate::skill_manager::disabled_for(&config.session_id);
    let config = prepared(config, &disabled);
    let stdio = mcp_host::stdio_servers(&config.session_id);
    let Some(fields) = key_for(&config, &catalog, &disabled, &stdio) else {
        return Ok(None);
    };
    let connection = crate::connections::for_task(&config.session_id, &config.provider)
        .map(|connection| crate::connections::launch(&connection))
        .transpose()?;
    let path = connection
        .as_ref()
        .and_then(|connection| connection.executable.clone())
        .or_else(|| executable(&config.provider))
        .ok_or_else(|| "Claude Code is not installed".to_string())?;
    let mut command = command(&path)?;
    crate::provider_settings::apply_environment(&config.provider, &mut command);
    configure_command_with_skills(&mut command, &config, &disabled);
    if let Some(connection) = &connection {
        connection.apply(&mut command);
    }
    Ok(Some((config, fields, stdio, command)))
}

/// The spare's `gitStatus` digest, or `None` (logged) when spares were switched off or it could
/// not be read. Claude Code snapshots `gitStatus` at spawn, so every spare's is read now, after the
/// exit wait in `spawn_claude_process` during which the exiting turn or the user may still have
/// changed the working tree. The opt-in is read again once the status is in: removing
/// `warm-spares-on` on a headless host while `git status` runs moves no `discard_epoch`, so it
/// is caught here, before binding a tool server or calling `spawn_when_current`.
async fn spare_git_status(cwd: &Path, discard_epoch: u64, status_key: &Path, lead: bool) -> Option<String> {
    let status = gate_git_status(git_status_digest(cwd), enabled_off_runtime).await;
    {
        let mut pool = spares(&SPARES);
        // A read still in flight when spares were switched off cannot restore its backoff.
        if pool.discard_epoch != discard_epoch {
            return None;
        }
        match &status {
            StatusGate::Ready(_) => { pool.status_backoff.remove(status_key); }
            StatusGate::Unreadable => pool.record_unreadable_status(status_key, lead, Instant::now(), SystemTime::now()),
            StatusGate::Disabled => {}
        }
    }
    match status {
        StatusGate::Ready(git_status) => Some(git_status),
        StatusGate::Disabled => {
            eprintln!("{NOT_PREPARED}");
            None
        }
        StatusGate::Unreadable => {
            if lead {
                eprintln!("No warm Claude agent for the team lead: its git status cannot be read.");
            } else {
                eprintln!("No warm Claude agent: its git status cannot be read.");
            }
            None
        }
    }
}

/// The placeholder tool server that answers the agent's startup listing until adoption rebinds
/// it; none without tools.
async fn placeholder_server(tools: Vec<Value>, approval_tools: HashSet<String>, config: &RunConfig) -> Result<Option<mcp_host::Server>, String> {
    if tools.is_empty() {
        return Ok(None);
    }
    let placeholder = ToolHost {
        tools,
        approval_tools,
        handler: Arc::new(|_, _| Box::pin(async { Err("This turn has not started yet.".to_string()) })),
    };
    let sink: Sink = Arc::new(|_| {});
    let server = mcp_host::Server::start_with_approvals(placeholder, config.session_id.clone(), sink, &config.mode).await?;
    Ok(Some(server))
}

/// The same `--mcp-config` a cold launch builds (Colab's MCP included), piped stdio and the
/// spare's own process group.
fn configure_spare_command(command: &mut tokio::process::Command, server: Option<&mcp_host::Server>, stdio: &[mcp_host::Stdio], cwd: &Path) {
    if let Some(servers) = mcp_host::claude_mcp_config(server.map(mcp_host::Server::claude_config), stdio) {
        command.args(["--mcp-config", &servers.to_string()]);
    }
    command
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
}

/// Spawns the spare's process through the pool's gate. Launch, switch-off and quit are checked
/// again after the status read, as the spawn registers.
async fn spawn_keyed_spare(session_id: &str, launch: u64, discard_epoch: u64, command: &mut tokio::process::Command, key: String, server: Option<mcp_host::Server>) -> Result<Option<Spawned>, String> {
    let stopped = || quitting() || spares(&SPARES).discard_epoch != discard_epoch;
    let (child, starting) = match spawn_gated_in(&SPARES, session_id, launch, std::future::ready(Ok(())), command, stopped).await? {
        SpawnGate::Spawned(spawned) => *spawned,
        SpawnGate::Reserved => {
            eprintln!("{RESERVED}");
            return Ok(None);
        }
        SpawnGate::NotCurrent => {
            eprintln!("{NOT_PREPARED}");
            return Ok(None);
        }
    };
    let group = ProcessGroup::register(child.id());
    Ok(Some(Spawned { key, child, group, server, starting }))
}

/// What a spare that waited on its turn's exit and was then not spawned logs.
const NOT_PREPARED: &str = "No warm Claude agent prepared: its launch changed or the previous turn did not exit.";
/// What a spare skipped for a worktree operation in its checkout logs (a Turn check never skips one).
const RESERVED: &str = "No warm Claude agent prepared: a worktree operation is in progress in its checkout.";

/// What a spare's working-tree status read settled to, with the opt-in read again after it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StatusGate {
    /// Spares are still on and the status was read: its digest.
    Ready(String),
    /// Spares were switched off (the opt-in marker removed) by the time the read finished.
    Disabled,
    /// Spares are still on but the status could not be read.
    Unreadable,
}

/// Read the working tree's `gitStatus` digest and re-check the opt-in switch after it
/// completes, so removing `warm-spares-on` on a headless host while `git status` runs
/// still stops the spawn even without `disable_all` bumping `discard_epoch`.
pub(super) async fn gate_git_status<S, E, EFut>(status: S, enabled: E) -> StatusGate
where
    S: std::future::Future<Output = Option<String>>,
    E: FnOnce() -> EFut,
    EFut: std::future::Future<Output = bool>,
{
    let digest = status.await;
    if !enabled().await {
        return StatusGate::Disabled;
    }
    match digest {
        Some(digest) => StatusGate::Ready(digest),
        None => StatusGate::Unreadable,
    }
}

/// Spawn once the previous process has exited, unless the task launched again meanwhile: that
/// follow-up missed the pool and waits on the same exit, so spawning now would overlap it on one
/// session. The returned `Pending` is registered before the spawn: until the caller drops it
/// (after `register`), `await_exit` waits for this spare, so a launch or the harness console
/// landing between the spawn and the pool never resumes the session beside it. `Ok(None)`
/// means nothing was spawned, also once the app is quitting (`quitting`, read at the last moment).
/// Production calls `spawn_gated_in`, which also says why nothing was spawned.
#[cfg(test)]
pub(super) async fn spawn_when_current(
    session_id: &str,
    launch: u64,
    exit: impl std::future::Future<Output = Result<(), String>>,
    command: &mut Command,
    quitting: impl Fn() -> bool,
) -> Result<Option<(tokio::process::Child, Pending)>, String> {
    spawn_when_current_in(&SPARES, session_id, launch, exit, command, quitting).await
}

#[cfg(test)]
pub(super) async fn spawn_when_current_in(
    pool: &Pool,
    session_id: &str,
    launch: u64,
    exit: impl std::future::Future<Output = Result<(), String>>,
    command: &mut Command,
    quitting: impl Fn() -> bool,
) -> Result<Option<(tokio::process::Child, Pending)>, String> {
    Ok(match spawn_gated_in(pool, session_id, launch, exit, command, quitting).await? {
        SpawnGate::Spawned(spawned) => Some(*spawned),
        SpawnGate::NotCurrent | SpawnGate::Reserved => None,
    })
}

/// What the final check before a spare's spawn settled to.
pub(super) enum SpawnGate {
    Spawned(Box<(tokio::process::Child, Pending)>),
    /// The previous exit failed, the task launched again, or the app is quitting.
    NotCurrent,
    /// A worktree operation reserves the checkout (counted in `checkout_reserved` skips).
    Reserved,
}

/// `spawn_when_current_in` with the reason nothing was spawned, so the log and the skip counts
/// can say why.
pub(super) async fn spawn_gated_in(
    pool: &Pool,
    session_id: &str,
    launch: u64,
    exit: impl std::future::Future<Output = Result<(), String>>,
    command: &mut Command,
    quitting: impl Fn() -> bool,
) -> Result<SpawnGate, String> {
    if exit.await.is_err() {
        return Ok(SpawnGate::NotCurrent);
    }
    // Serialize the final check and spawn with switch-off and checkout quiescence.
    let _gate = pool.spawn_gate.lock().unwrap_or_else(|e| e.into_inner());
    let cwd = command.as_std().get_current_dir().map(Path::to_path_buf);
    let starting = pending_in_cwd(session_id, cwd.clone());
    // Checked after registering: a launch before this point moved the epoch and is refused here;
    // one after it waits for `starting`, and `register` kills the child (epoch moved).
    if launch == 0 || epoch(session_id) != launch || quitting() {
        return Ok(SpawnGate::NotCurrent);
    }
    // Only a worktree operation skips the start: a Turn check reads the checkout, and adoption
    // compares `gitStatus` anyway.
    if cwd.as_deref().is_some_and(crate::checkout_busy::any_operation_reserved) {
        record_reserved_skip();
        return Ok(SpawnGate::Reserved);
    }
    command.spawn().map(|child| SpawnGate::Spawned(Box::new((child, starting)))).map_err(|e| format!("Could not start Claude Code: {e}"))
}

/// Keep a started spare, unless the task launched again (a team review, a queued message) or
/// its spare was discarded (settings changed, team stopped) since `launch`: it would carry an
/// outdated conversation, or wait for a turn that is not coming. Displaced spares are retired
/// outside the lock with their exit registered: a refused spare and one replaced for the same
/// task are killed at once (`retire_now`), so overlap between two processes for one session is
/// bounded to the registration handoff and the old spare's `SessionEnd` hook never runs after the
/// new spare's `SessionStart`; a spare evicted for another task retires gracefully (`retire`).
/// A refused one already started (and ran its `SessionStart` hooks), so it counts as started and
/// discarded, keeping the ordinary pool's
/// `started == adopted + missed + expired + evicted + replaced + discarded` exact once no spare is
/// pooled or being adopted. On the lead pool `missed` overlaps the removal counters: a wake
/// arriving after its spare left the pool counts a miss (its `gone` reason) on top of the
/// `expired`, `evicted`, `replaced` or `discarded` its removal already counted.
pub(super) fn register(pool: &Pool, session_id: &str, launch: u64, spare: Spare) -> bool {
    let (replaced, evicted) = {
        let mut pool = spares(pool);
        // Launch 0 is a forgotten task (`discard`): a spare read from it is never current.
        if launch == 0 || epoch(session_id) != launch {
            let pending = pending_in_cwd(session_id, spare.cwd.clone());
            let stats = pool.stats_mut(spare.lead);
            stats.started += 1;
            stats.discarded += 1;
            let note = discarded_note_locked(&pool, spare.lead);
            drop(pool);
            // The launch that moved the epoch waits for this one: never a graceful exit.
            retire_now(session_id, spare, pending);
            eprintln!("{note}");
            return false;
        }
        admit_classified(&mut pool, session_id.to_owned(), spare)
    };
    // Same task: the new spare already runs, so the old one must not linger beside it.
    if let Some((old, pending)) = replaced {
        retire_now(session_id, old, pending);
    }
    for (id, spare, pending) in evicted {
        retire(&id, spare, pending);
    }
    true
}

/// Add a spare, keeping only the newest few in its pool (ordinary or lead); returns the spares
/// it pushed out (a same-task replacement first, then other tasks' evictions) with their tasks
/// and `Pending` guards, which the caller retires after releasing the lock. `register` kills the
/// replaced one at once (`retire_now`) and retires evicted ones gracefully (`retire`).
/// Test-only: production goes through `register`, which needs the two apart.
#[cfg(test)]
pub(super) fn admit(pool: &mut Spares, session_id: String, spare: Spare) -> Vec<(String, Spare, Pending)> {
    let (replaced, evicted) = admit_classified(pool, session_id.clone(), spare);
    replaced.map(|(old, pending)| (session_id, old, pending)).into_iter().chain(evicted).collect()
}

/// A spare evicted for another task: its task, the spare and its `Pending` guard.
type Evicted = (String, Spare, Pending);

/// `admit`, keeping the spare it replaced for the same task apart from the spares it evicted
/// for other tasks.
fn admit_classified(pool: &mut Spares, session_id: String, spare: Spare) -> (Option<(Spare, Pending)>, Vec<Evicted>) {
    let lead = spare.lead;
    let limit = if lead { LEAD_LIMIT } else { LIMIT };
    let replaced = pool.remove(&session_id, Gone::Replaced);
    // After the replacement: a fresh spare never sits beside a stale `Gone::Replaced` note.
    pool.gone.remove(&session_id);
    pool.stats_mut(lead).started += 1;
    pool.spares.insert(session_id, spare);
    let mut evicted: Vec<Evicted> = Vec::new();
    while pool.spares.values().filter(|spare| spare.lead == lead).count() > limit {
        let Some(oldest) = pool.spares.iter().filter(|(_, spare)| spare.lead == lead).min_by_key(|(_, spare)| spare.born).map(|(id, _)| id.clone()) else { break };
        evicted.extend(pool.remove(&oldest, Gone::Evicted).map(|(old, pending)| (oldest, old, pending)));
    }
    (replaced, evicted)
}

/// Keep the renewal visible to folder discard from the moment its expired spare leaves the
/// pool. Both the exit and the renewal token are registered before releasing the pool lock.
pub(super) fn take_expired_for_renewal(
    pool: &'static Pool,
    session_id: &str,
    born: std::time::Instant,
    renewing: bool,
) -> Option<(Spare, Pending, Option<InFlight>)> {
    let mut locked = spares(pool);
    if locked.spares.get(session_id).is_none_or(|spare| spare.born != born) {
        return None;
    }
    let (spare, pending) = locked.remove(session_id, Gone::Expired)?;
    let inflight = if renewing {
        spare.cwd.clone().map(|cwd| InFlight::enter_locked(pool, &mut locked, session_id.to_owned(), cwd, spare.lead))
    } else {
        None
    };
    Some((spare, pending, inflight))
}

#[cfg(test)]
mod skip_tests {
    use super::super::stats::skip_counts;
    use super::super::test_support::TempDir;
    use super::*;

    /// A Turn check's reservation lets a starting spare through (here, as far as the spawn of an
    /// absent executable); a worktree operation's skips it, counted and named apart.
    #[tokio::test]
    async fn only_a_worktree_operation_skips_a_spare_start_and_it_is_counted() {
        let pool = Pool::default();
        let session = format!("warm-check-reserved-{}", uuid::Uuid::new_v4());
        let dir = std::env::temp_dir().join(&session);
        let _cleanup = TempDir(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        super::super::launched(&session);
        let launch = epoch(&session);
        let mut command = Command::new(dir.join("missing-executable"));
        command.current_dir(&dir);

        let check = crate::checkout_busy::reserve_check_for_test(vec![dir.clone()]);
        let beside_check = spawn_gated_in(&pool, &session, launch, async { Ok(()) }, &mut command, || false).await;
        assert!(matches!(beside_check, Err(error) if error.starts_with("Could not start Claude Code:")));
        drop(check);

        let operation = crate::checkout_busy::reserve_for_test(vec![dir.clone()]);
        let before = skip_counts().1;
        let skipped = spawn_gated_in(&pool, &session, launch, async { Ok(()) }, &mut command, || false).await;
        assert!(matches!(skipped, Ok(SpawnGate::Reserved)));
        assert!(skip_counts().1 > before, "the reserved skip is counted");
        drop(operation);
        await_exit(&session).await.unwrap();
        super::super::discard_from(&pool, &session);
    }

    #[test]
    fn an_unkeyed_config_skip_is_counted_and_reported() {
        let before = skip_counts().0;
        record_unkeyed_skip();
        assert!(skip_counts().0 > before);
        let stats = serde_json::to_value(super::super::stats::WarmStatsSnapshot::of(&spares(&Pool::default()))).unwrap();
        assert!(stats["skipped"]["configUnkeyed"].as_u64().unwrap() > before, "{stats}");
        assert!(stats["skipped"]["checkoutReserved"].is_u64(), "{stats}");
    }
}
