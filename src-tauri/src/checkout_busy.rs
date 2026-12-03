//! Whether a checkout is busy, and how worktree merge, removal and recreation quiesce it: which
//! sessions (running, in a harness console, or exiting in the background) hold a checkout, the refusals that keep a
//! worktree operation or a checks run from racing an agent, and the shared idle guard. A Turn
//! check runs the project's declared check command (which can write files, as documented in
//! `docs/settings.md`): its reservation keeps worktree operations out, while still allowing
//! launches, warm spare starts and other Turn checks, and never quiesces spares. A refusal caused
//! only by Turn checks says so ([`CHECKS_RUNNING`]) instead of asking to wait for an agent.
use crate::path_match::{path_in_folder, resolve_path};
use crate::storage::{Session, Store};
use crate::{blocking, lock_agents, providers, terminal, worktree_paths, Agents, AppState, Result, RunningAgent};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

static RESERVATIONS: LazyLock<Mutex<Reservations>> =
    LazyLock::new(|| Mutex::new(Reservations::default()));

/// The refusal when only Turn checks (Settings: "Project checks after turns") hold the checkout:
/// no agent runs, so "wait for the agent" would send the user looking for one.
pub(crate) const CHECKS_RUNNING: &str = "Wait for the project checks to finish first.";
/// The refusal when a worktree operation or Connect write reserves the checkout.
pub(crate) const OPERATION_RUNNING: &str = "Wait for the active operation in this folder to finish first.";
pub(crate) const RUN_SHUTTING_DOWN: &str = "A previous run in this folder is still shutting down. Try again.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReservationOwner {
    Agents(usize),
    #[cfg(test)]
    Test(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReservationScope {
    Checkout,
    Subtree,
}

impl ReservationScope {
    fn any_busy_path(self, root: &Path, others: &[PathBuf]) -> bool {
        match self {
            Self::Checkout => any_same_checkout(root, others),
            Self::Subtree => {
                let resolved = resolve_path(root);
                others.iter().any(|other| path_in_folder(other, root, &resolved))
            }
        }
    }
}

/// What holds a reservation. An operation excludes every other reservation of the same
/// checkout; Turn checks share it among themselves (each holds its own entry, released when its
/// guard drops), and still exclude operations both ways.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReservationKind {
    /// A worktree operation (merge, removal, recreation, branch switch, Connect writes): it
    /// changes the checkout, so launches and warm spare starts there are refused meanwhile.
    Operation,
    /// A Turn check: it can write files, but launches, spare starts and other Turn checks still
    /// go ahead beside it (the frontend drops a result that arrives after the task moved on,
    /// leaving any writes in place, and a spare's adoption compares `gitStatus` anyway).
    Check,
}

/// What keeps a checkout from a change, so a refusal can name it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Blocker {
    /// An agent run or a harness console works in the checkout.
    Agent,
    /// A previous run is still exiting.
    Exiting,
    /// A worktree operation or Connect write reserves it.
    Operation,
    /// Only Turn checks reserve it.
    Checks,
}

impl Blocker {
    /// A message for the specific blocker, with caller wording for a live agent.
    pub(crate) fn refusal(self, agent_message: &'static str) -> &'static str {
        match self {
            Self::Checks => CHECKS_RUNNING,
            Self::Operation => OPERATION_RUNNING,
            Self::Agent => agent_message,
            Self::Exiting => RUN_SHUTTING_DOWN,
        }
    }
}

impl From<ReservationKind> for Blocker {
    fn from(kind: ReservationKind) -> Self {
        match kind {
            ReservationKind::Operation => Self::Operation,
            ReservationKind::Check => Self::Checks,
        }
    }
}

#[derive(Clone)]
struct Entry {
    owner: ReservationOwner,
    token: u64,
    scope: ReservationScope,
    kind: ReservationKind,
    roots: Vec<PathBuf>,
}

#[derive(Default)]
struct Reservations {
    next: u64,
    active: Vec<Entry>,
}

impl Reservations {
    fn release(&mut self, token: u64) {
        self.active.retain(|entry| entry.token != token);
    }
}

/// The active reservations and the generation (`next`) they were read at. Overlap matching
/// canonicalizes paths and walks `.git` files, so it runs on this copy, never under the lock.
fn snapshot() -> Option<(u64, Vec<Entry>)> {
    RESERVATIONS.lock().ok().map(|reservations| (reservations.next, reservations.active.clone()))
}

fn entry_overlaps(entry: &Entry, checkout: &Path, scope: ReservationScope) -> bool {
    entry.roots.iter().any(|root| match (entry.scope, scope) {
        (ReservationScope::Checkout, ReservationScope::Checkout) => checkout_overlaps(root, checkout),
        _ => folder_overlaps(root, checkout),
    })
}

/// The strongest reservation kind among `entries` overlapping `checkout`: an operation over a
/// Turn check. `owner: None` counts every owner's.
fn strongest_overlap(
    entries: &[Entry],
    owner: Option<ReservationOwner>,
    checkout: &Path,
    scope: ReservationScope,
) -> Option<ReservationKind> {
    let mut found = None;
    for entry in entries.iter().filter(|entry| owner.is_none_or(|owner| entry.owner == owner)) {
        if found == Some(entry.kind) {
            continue;
        }
        if entry_overlaps(entry, checkout, scope) {
            if entry.kind == ReservationKind::Operation {
                return Some(ReservationKind::Operation);
            }
            found = Some(entry.kind);
        }
    }
    found
}

/// The strongest reservation overlapping `checkout`; a poisoned lock reads as an operation.
fn reserved_kind(owner: Option<ReservationOwner>, checkout: &Path, scope: ReservationScope) -> Option<ReservationKind> {
    match snapshot() {
        Some((_, entries)) => strongest_overlap(&entries, owner, checkout, scope),
        None => Some(ReservationKind::Operation),
    }
}

/// Reserve `roots` for `owner`, or refuse with [`OPERATION_RUNNING`] / [`CHECKS_RUNNING`] when
/// an overlapping reservation stands in the way. A Turn check is refused by operations only.
/// The overlap match runs on a snapshot; the entry goes in only if no reservation was added
/// since (released ones only remove conflicts), otherwise it matches again.
fn reserve_entry(
    owner: ReservationOwner,
    roots: Vec<PathBuf>,
    scope: ReservationScope,
    kind: ReservationKind,
    busy_message: &'static str,
) -> Result<u64> {
    loop {
        let (generation, entries) = snapshot().ok_or("Checkout reservations are unavailable. Try again.")?;
        let blocking = roots
            .iter()
            .filter_map(|root| strongest_overlap(&entries, Some(owner), root, scope))
            .filter(|blocker| kind == ReservationKind::Operation || *blocker == ReservationKind::Operation)
            .max_by_key(|blocker| *blocker == ReservationKind::Operation);
        if let Some(blocker) = blocking {
            return Err(Blocker::from(blocker).refusal(busy_message).into());
        }
        let mut reservations = RESERVATIONS.lock().map_err(|e| e.to_string())?;
        if reservations.next != generation {
            continue;
        }
        let token = reservations.next;
        reservations.next += 1;
        reservations.active.push(Entry { owner, token, scope, kind, roots });
        return Ok(token);
    }
}

pub(crate) struct Reservation {
    token: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVATIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).release(self.token);
    }
}

fn agents_owner(agents: &Agents) -> ReservationOwner {
    ReservationOwner::Agents(Arc::as_ptr(agents) as usize)
}

#[cfg(test)]
fn reserved_in_scope(agents: &Agents, root: &Path, scope: ReservationScope) -> bool {
    reserved_kind(Some(agents_owner(agents)), root, scope).is_some()
}

#[cfg(test)]
/// Whether any reservation, a Turn check's included, overlaps `checkout`.
pub(crate) fn checkout_reserved(agents: &Agents, checkout: &Path) -> bool {
    reserved_in_scope(agents, checkout, ReservationScope::Checkout)
}

/// Whether a worktree operation reserves `checkout`, which refuses a launch there. Called with the
/// agents lock held during admission. A Turn check's reservation never refuses a launch: its late
/// result is dropped once the task runs again (leaving any files the check wrote in place).
pub(crate) fn operation_reserved(agents: &Agents, checkout: &Path) -> bool {
    reserved_kind(Some(agents_owner(agents)), checkout, ReservationScope::Checkout) == Some(ReservationKind::Operation)
}

#[cfg(test)]
/// Whether an active reservation overlaps `root` or any nested checkout inside it.
pub(crate) fn subtree_reserved(agents: &Agents, root: &Path) -> bool {
    reserved_in_scope(agents, root, ReservationScope::Subtree)
}

/// Whether any owner's reservation, a Turn check's included, overlaps `checkout`.
#[cfg(test)]
pub(crate) fn any_checkout_reserved(checkout: &Path) -> bool {
    reserved_kind(None, checkout, ReservationScope::Checkout).is_some()
}

/// Warm spares have no app-state owner, so they respect every owner's worktree operation; a Turn
/// check never makes a spare start skip (a spare's adoption compares `gitStatus` anyway).
pub(crate) fn any_operation_reserved(checkout: &Path) -> bool {
    reserved_kind(None, checkout, ReservationScope::Checkout) == Some(ReservationKind::Operation)
}

#[cfg(test)]
static TEST_OWNERS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
fn reserve_kind_for_test(roots: Vec<PathBuf>, kind: ReservationKind) -> Reservation {
    let owner = ReservationOwner::Test(TEST_OWNERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let token = reserve_entry(owner, roots, ReservationScope::Checkout, kind, "checkout busy").unwrap();
    Reservation { token }
}

#[cfg(test)]
pub(crate) fn reserve_for_test(roots: Vec<PathBuf>) -> Reservation {
    reserve_kind_for_test(roots, ReservationKind::Operation)
}

#[cfg(test)]
pub(crate) fn reserve_check_for_test(roots: Vec<PathBuf>) -> Reservation {
    reserve_kind_for_test(roots, ReservationKind::Check)
}

/// Check and reserve under the same agents lock used to admit local runs.
pub(crate) async fn reserve_idle_checkouts(
    state: &AppState,
    roots: Vec<PathBuf>,
    busy_message: &'static str,
) -> Result<Reservation> {
    reserve_idle(state, roots, ReservationScope::Checkout, ReservationKind::Operation, busy_message).await
}

/// Destructive operations also reserve nested checkouts inside the affected folders.
pub(crate) async fn reserve_idle_subtrees(
    state: &AppState,
    roots: Vec<PathBuf>,
    busy_message: &'static str,
) -> Result<Reservation> {
    reserve_idle(state, roots, ReservationScope::Subtree, ReservationKind::Operation, busy_message).await
}

async fn reserve_idle(
    state: &AppState,
    roots: Vec<PathBuf>,
    scope: ReservationScope,
    kind: ReservationKind,
    busy_message: &'static str,
) -> Result<Reservation> {
    let agents = state.agents.clone();
    let terminals = state.terminals.clone();
    let store = state.store.clone();
    blocking(move || {
        let agents_guard = lock_agents(&agents).map_err(|e| e.to_string())?;
        let activity = busy_checkout_paths(&agents_guard, &terminals, &store, None, true)?;
        if let Some(blocker) = activity.blocker(&roots, scope) {
            return Err(blocker.refusal(busy_message).into());
        }
        let token = reserve_entry(agents_owner(&agents), roots, scope, kind, busy_message)?;
        Ok(Reservation { token })
    })
    .await
}

/// Bounds an exit wait (every exit a change must see gone before it touches a checkout) with
/// one `providers::EXIT_HARD_CAP`: an exit still going at the cap refuses with
/// [`RUN_SHUTTING_DOWN`], the one answer of every exit wait on the desktop and Connect alike,
/// never a caller's busy or running message, which would send the user looking for an agent that
/// has already finished. The exit waits inside (`providers::await_exit`, `await_exits_in_checkout`,
/// ...) carry the same cap and the same answer, so whichever timer fires first, the refusal is
/// the same.
pub(crate) async fn await_exits_within_hard_cap(wait: impl std::future::Future<Output = Result<()>>) -> Result<()> {
    tokio::time::timeout(providers::EXIT_HARD_CAP, wait)
        .await
        .map_err(|_| RUN_SHUTTING_DOWN.to_owned())?
}

/// Recheck after quiescing spares while the caller holds its checkout reservation: refuses with
/// `busy_message` while a run or a harness console still works in any checkout of `roots`, and
/// with [`RUN_SHUTTING_DOWN`] while only an exit is left (the run is over, so the agent message
/// would send the user looking for one). Reservations are not consulted, so the caller's own
/// never refuses it.
pub(crate) async fn ensure_checkouts_idle(state: &AppState, roots: &[PathBuf], busy_message: &'static str) -> Result<()> {
    refuse_activity(blocker_in_state(state, roots, None, true, false, ReservationScope::Checkout).await?, busy_message)
}

/// [`ensure_checkouts_idle`] counting activity anywhere inside each root, nested checkouts included.
pub(crate) async fn ensure_subtrees_idle(state: &AppState, roots: &[PathBuf], busy_message: &'static str) -> Result<()> {
    refuse_activity(blocker_in_state(state, roots, None, true, false, ReservationScope::Subtree).await?, busy_message)
}

fn refuse_activity(blocker: Option<Blocker>, busy_message: &'static str) -> Result<()> {
    blocker.map_or(Ok(()), |blocker| Err(blocker.refusal(busy_message).into()))
}

#[derive(Default)]
struct CheckoutActivity {
    active: Vec<PathBuf>,
    exiting: Vec<PathBuf>,
}

impl CheckoutActivity {
    fn blocker(&self, roots: &[PathBuf], scope: ReservationScope) -> Option<Blocker> {
        if roots.iter().any(|root| scope.any_busy_path(root, &self.active)) {
            Some(Blocker::Agent)
        } else if roots.iter().any(|root| scope.any_busy_path(root, &self.exiting)) {
            Some(Blocker::Exiting)
        } else {
            None
        }
    }
}

/// The caller holds the agents lock. Snapshot pending exits after the runners and consoles
/// so a turn handing off to background reaping cannot slip between.
fn busy_checkout_paths(
    running: &HashMap<String, RunningAgent>,
    terminals: &terminal::Terminals,
    store: &Mutex<Store>,
    exclude_session: Option<&str>,
    include_exits: bool,
) -> Result<CheckoutActivity> {
    let consoles = terminal::active_harness_sessions(terminals)?;
    let exiting = if include_exits { providers::pending_exits() } else { Vec::new() };
    let mut active = running.keys().chain(&consoles).filter(|id| exclude_session != Some(id.as_str())).peekable();
    let mut exiting = exiting.into_iter().filter(|(id, _)| exclude_session != Some(id.as_str())).peekable();
    if active.peek().is_none() && exiting.peek().is_none() {
        return Ok(CheckoutActivity::default());
    }
    let store = store.lock().map_err(|e| e.to_string())?;
    Ok(CheckoutActivity {
        active: active.filter_map(|id| session_checkout_root(&store, id)).collect(),
        exiting: exiting.flat_map(|(id, cwd)| cwd.into_iter().chain(session_checkout_root(&store, &id))).collect(),
    })
}

fn session_checkout_root(store: &Store, session_id: &str) -> Option<PathBuf> {
    let task = store.session(session_id).ok()?;
    if task.remote_device.is_some() {
        return None;
    }
    if let Some(worktree) = task.worktree_path {
        return Some(PathBuf::from(worktree));
    }
    store.project(&task.project_id).ok().map(|project| PathBuf::from(project.path))
}

/// Existing Git paths share the identity of their checkout root. Keep missing paths at their
/// own canonical spelling so a deleted worktree never inherits the parent repository's identity.
pub(crate) fn checkout_identity(path: &Path) -> PathBuf {
    let resolved = resolve_path(path);
    if !resolved.exists() {
        return resolved;
    }
    crate::claude_roots::git_checkout_root(&resolved).map_or(resolved, |root| resolve_path(&root))
}

/// Whether any of `others` can be working in the same checkout as `root`.
pub(crate) fn any_same_checkout(root: &Path, others: &[PathBuf]) -> bool {
    if others.is_empty() {
        return false;
    }
    let root_id = checkout_identity(root);
    others
        .iter()
        .any(|other| path_in_checkout_identity(other, &root_id))
}

/// Matches activity against a precomputed checkout identity. An enclosing Git checkout can
/// write to its submodules and vendored repositories. Independent linked worktrees stay separate.
pub(crate) fn path_in_checkout_identity(other: &Path, root_id: &Path) -> bool {
    if path_in_folder(other, root_id, root_id) {
        return !in_nested_checkout(other, root_id);
    }
    let other_resolved = resolve_path(other);
    if !other_resolved.exists() {
        return false;
    }
    let Some(other_root) = crate::claude_roots::git_checkout_root(&other_resolved) else {
        return false;
    };
    let other_id = resolve_path(&other_root);
    path_in_folder(root_id, &other_id, &other_id) && !in_nested_checkout(root_id, &other_id)
}

fn checkout_overlaps(a: &Path, b: &Path) -> bool {
    let a_id = checkout_identity(a);
    let b_id = checkout_identity(b);
    path_in_checkout_identity(&b_id, &a_id) || path_in_checkout_identity(&a_id, &b_id)
}

fn folder_overlaps(a: &Path, b: &Path) -> bool {
    path_in_folder(b, a, &resolve_path(a)) || path_in_folder(a, b, &resolve_path(b))
}

/// Whether `other` (inside `root`) belongs to a linked worktree strictly below `root`'s own
/// checkout. Only when `root` is itself in a checkout: a plain folder still counts every
/// repository inside it. Submodules and vendored `.git` folders are part of `root`'s working tree
/// (their writes touch it), so keep walking past them to find any enclosing linked worktree.
/// `other` is resolved first: the checkout walk
/// is lexical, so `root/.claude/worktrees/x/..` would otherwise pass through `x` and be taken
/// for that worktree although it names a folder of `root`'s own checkout.
fn in_nested_checkout(other: &Path, root_id: &Path) -> bool {
    if root_id.join(".git").symlink_metadata().is_err() {
        return false;
    }
    let other_resolved = resolve_path(other);
    other_resolved
        .ancestors()
        .take_while(|&ancestor| ancestor != root_id && ancestor.starts_with(root_id))
        .any(crate::claude_roots::is_linked_worktree_root)
}

/// Whether a run, harness console or pending exit (except for `exclude_session`) holds any
/// checkout in `roots`, literally or canonically.
#[cfg(test)]
pub(crate) async fn any_checkout_busy_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<bool> {
    Ok(blocker_in_state(state, roots, exclude_session, true, false, ReservationScope::Checkout).await?.is_some())
}

/// Like [`any_checkout_busy_excluding`], and also reports active reservations overlapping any
/// checkout in `roots` (evaluated off the Tokio runtime inside `blocking`).
#[cfg(test)]
pub(crate) async fn any_checkout_busy_or_reserved_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<bool> {
    Ok(checkout_blocker_excluding(state, roots, exclude_session).await?.is_some())
}

/// What [`any_checkout_busy_or_reserved_excluding`] finds, so the refusal can name it.
pub(crate) async fn checkout_blocker_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<Option<Blocker>> {
    blocker_in_state(state, roots, exclude_session, true, true, ReservationScope::Checkout).await
}

/// Counts activity anywhere inside each root, including independent nested checkouts.
#[cfg(test)]
pub(crate) async fn any_subtree_busy_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<bool> {
    Ok(blocker_in_state(state, roots, exclude_session, true, false, ReservationScope::Subtree).await?.is_some())
}

/// Like [`any_subtree_busy_excluding`], and also reports active reservations overlapping any
/// folder or nested checkout inside `roots` (evaluated off the Tokio runtime inside `blocking`).
#[cfg(test)]
pub(crate) async fn any_subtree_busy_or_reserved_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<bool> {
    Ok(subtree_blocker_excluding(state, roots, exclude_session).await?.is_some())
}

/// What [`any_subtree_busy_or_reserved_excluding`] finds, so the refusal can name it.
pub(crate) async fn subtree_blocker_excluding(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
) -> Result<Option<Blocker>> {
    blocker_in_state(state, roots, exclude_session, true, true, ReservationScope::Subtree).await
}

/// Whether a run, harness console or reservation holds `root`, excluding pending exits.
#[cfg(test)]
pub(crate) async fn active_agent_or_reserved_in_state(state: &AppState, root: &Path) -> Result<bool> {
    Ok(active_agent_or_reserved_blocker(state, root).await?.is_some())
}

/// What [`active_agent_or_reserved_in_state`] finds, so the refusal can name it.
pub(crate) async fn active_agent_or_reserved_blocker(state: &AppState, root: &Path) -> Result<Option<Blocker>> {
    active_agents_or_reserved_blocker(state, &[root.to_path_buf()]).await
}

/// Like [`active_agent_or_reserved_blocker`], across multiple checkouts at once.
pub(crate) async fn active_agents_or_reserved_blocker(state: &AppState, roots: &[PathBuf]) -> Result<Option<Blocker>> {
    blocker_in_state(state, roots, None, false, true, ReservationScope::Checkout).await
}

/// An operation's reservation first, then a live agent, then a pending exit, then Turn checks.
async fn blocker_in_state(
    state: &AppState,
    roots: &[PathBuf],
    exclude_session: Option<&str>,
    include_exits: bool,
    include_reservations: bool,
    scope: ReservationScope,
) -> Result<Option<Blocker>> {
    if roots.is_empty() {
        return Ok(None);
    }
    let agents = state.agents.clone();
    let terminals = state.terminals.clone();
    let store = state.store.clone();
    let roots = roots.to_vec();
    let exclude_session = exclude_session.map(str::to_owned);
    blocking(move || {
        let active = lock_agents(&agents).map_err(|e| e.to_string())?;
        let reserved = if include_reservations {
            let owner = Some(agents_owner(&agents));
            roots.iter().filter_map(|root| reserved_kind(owner, root, scope)).max_by_key(|kind| *kind == ReservationKind::Operation)
        } else {
            None
        };
        if reserved == Some(ReservationKind::Operation) {
            return Ok(Some(Blocker::Operation));
        }
        let activity = busy_checkout_paths(&active, &terminals, &store, exclude_session.as_deref(), include_exits)?;
        drop(active);
        Ok(activity.blocker(&roots, scope).or_else(|| reserved.map(Blocker::from)))
    })
    .await
}

pub(crate) fn session_holds_checkout(state: &AppState, session_id: &str) -> Result<bool> {
    let agents = lock_agents(&state.agents).map_err(|e| e.to_string())?;
    Ok(agents.contains_key(session_id) || terminal::harness_running(&state.terminals, session_id)?)
}

/// Distinct session IDs in `providers::pending_exits()` whose recorded `cwd` or persisted workspace
/// root matches `root`, literally or canonically, in the order of the first matching exit.
pub(crate) async fn pending_exit_sessions_in_state(state: &AppState, root: &Path) -> Result<Vec<String>> {
    let exiting = providers::pending_exits();
    if exiting.is_empty() {
        return Ok(Vec::new());
    }
    let store = state.store.clone();
    let root = root.to_path_buf();
    blocking(move || {
        let resolved: Vec<(String, Vec<PathBuf>)> = {
            let store = store.lock().map_err(|e| e.to_string())?;
            exiting
                .into_iter()
                .map(|(session_id, cwd)| {
                    let mut paths = Vec::with_capacity(2);
                    if let Some(dir) = cwd {
                        paths.push(dir);
                    }
                    if let Some(other) = session_checkout_root(&store, &session_id) {
                        paths.push(other);
                    }
                    (session_id, paths)
                })
                .collect()
        };
        let root_id = checkout_identity(&root);
        let mut seen = std::collections::HashSet::new();
        Ok(resolved
            .into_iter()
            .filter_map(|(session_id, paths)| {
                (paths
                    .iter()
                    .any(|path| path_in_checkout_identity(path, &root_id))
                    && seen.insert(session_id.clone()))
                .then_some(session_id)
            })
            .collect())
    })
    .await
}

/// Refuses checks while an agent works in the checkout or a worktree operation reserves it,
/// patiently waits for exit, then holds a Turn check reservation (shared with other Turn checks)
/// for the script. Sibling exits match by recorded cwd or persisted
/// workspace root. A check can write files, so its reservation keeps worktree operations out,
/// while leaving pooled and starting warm spares alone and never refusing a launch.
pub(crate) async fn prepare_checkout_for_checks(state: &AppState, session_id: &str, root: &Path) -> Result<Reservation> {
    const BUSY: &str = "Wait for the agent to finish first.";
    // Another Turn check running in the same checkout (a sibling task's, or this task's previous
    // one still running) shares it; only an agent or a worktree operation refuses.
    let refuse = |blocker| match blocker {
        None | Some(Blocker::Checks) => Ok(()),
        Some(blocker) => Err(blocker.refusal(BUSY).to_owned()),
    };
    refuse(active_agent_or_reserved_blocker(state, root).await?)?;
    let wait = async {
        providers::await_exit_patiently(session_id).await?;
        providers::await_exits_in_checkout_patiently(root).await?;
        exits_settled_patiently(state, &[root.to_path_buf()], None).await
    };
    await_exits_within_hard_cap(wait).await?;
    let root_path = root.to_path_buf();
    let reservation =
        reserve_idle(state, vec![root_path.clone()], ReservationScope::Checkout, ReservationKind::Check, BUSY).await?;
    providers::end_lingering_in_checkout(root).await;
    refuse(checkout_blocker_excluding(state, std::slice::from_ref(&root_path), None).await?)?;
    Ok(reservation)
}

/// Non-waiting check for a late pending exit of `session_id` or in `root`'s checkout (excluding
/// independent linked worktrees). Used by `checks::turn_report_after_exit_guarded` after
/// `prepare_checkout_for_checks` already performed the single bounded exit wait.
pub(crate) fn has_pending_exit_in_checkout(session_id: &str, root: &Path) -> bool {
    let exiting = providers::pending_exits();
    if exiting.is_empty() {
        return false;
    }
    if exiting.iter().any(|(id, _)| id == session_id) {
        return true;
    }
    let root_id = checkout_identity(root);
    exiting
        .iter()
        .filter_map(|(_, cwd)| cwd.as_deref())
        .any(|cwd| path_in_checkout_identity(cwd, &root_id))
}

#[derive(Debug)]
pub(crate) enum TaskChecksError {
    Resolve(String),
    Prepare(String),
}

impl TaskChecksError {
    pub(crate) fn into_reason(self) -> String {
        match self {
            Self::Resolve(reason) | Self::Prepare(reason) => reason,
        }
    }
}

/// Resolve using the caller's task access rules, including during post-reservation validation.
pub(crate) async fn prepare_task_checkout_for_checks(
    state: &AppState,
    session_id: &str,
    read_session: fn(&Store, &str) -> Result<Session>,
) -> std::result::Result<(PathBuf, Reservation), TaskChecksError> {
    prepare_task_checkout_for_checks_with(state, session_id, || {
        let store = state.store.clone();
        let session_id = session_id.to_owned();
        blocking(move || {
            let store = store.lock().map_err(|e| e.to_string())?;
            let task = read_session(&store, &session_id)?;
            store.workspace_root(&task.project_id, Some(&session_id))
        })
    })
    .await
}

async fn prepare_task_checkout_for_checks_with<F>(
    state: &AppState,
    session_id: &str,
    mut read_root: impl FnMut() -> F,
) -> std::result::Result<(PathBuf, Reservation), TaskChecksError>
where
    F: std::future::Future<Output = Result<PathBuf>>,
{
    for _ in 0..4 {
        let root = read_root().await.map_err(TaskChecksError::Resolve)?;
        let reservation = prepare_checkout_for_checks(state, session_id, &root)
            .await
            .map_err(TaskChecksError::Prepare)?;
        if read_root().await.map_err(TaskChecksError::Resolve)? == root {
            return Ok((root, reservation));
        }
        drop(reservation);
    }
    Err(TaskChecksError::Prepare("This task's checkout changed while preparing checks. Try again.".into()))
}

/// Every pending exit (other than `exclude_session`'s) in any checkout of `roots`, by recorded
/// cwd or persisted workspace root, awaited without hurrying, until none is left. Bound it with
/// [`await_exits_within_hard_cap`].
pub(crate) async fn exits_settled_patiently(state: &AppState, roots: &[PathBuf], exclude_session: Option<&str>) -> Result<()> {
    loop {
        let mut exiting = Vec::new();
        for root in roots {
            exiting.extend(pending_exit_sessions_in_state(state, root).await?);
        }
        exiting.retain(|id| exclude_session != Some(id.as_str()));
        if exiting.is_empty() {
            return Ok(());
        }
        for id in exiting {
            providers::await_exit_patiently(&id).await?;
        }
    }
}

/// Refuses a worktree merge at once while `session_id` is actively running or any OTHER session
/// runs (or has a harness console) in the main checkout or the worktree, or a reservation holds
/// either (operations and Turn checks get their own messages). Other sessions' pending exits
/// and starting or retiring warm spares are awaited patiently instead, as a branch switch and
/// Turn checks do, within one `providers::EXIT_HARD_CAP`; one still going at the cap refuses
/// with [`RUN_SHUTTING_DOWN`] like every exit wait. Then everything is checked again.
/// `session_id`'s own pending exit is left to `merge_task_worktree`, which awaits it.
pub(crate) async fn refuse_worktree_merge_busy(state: &AppState, session_id: &str) -> Result<()> {
    const BUSY: &str = "Wait for the agent to finish before merging its worktree.";
    if session_holds_checkout(state, session_id)? {
        return Err(BUSY.into());
    }
    let store = state.store.clone();
    let sid = session_id.to_owned();
    let roots = blocking(move || Ok(worktree_paths(&store, &sid).ok().map(|(main, path, _)| vec![main, path]))).await?;
    let Some(roots) = roots else { return Ok(()) };
    let refuse = |blocker: Option<Blocker>| blocker.map_or(Ok(()), |blocker| Err(blocker.refusal(BUSY).to_owned()));
    refuse(blocker_in_state(state, &roots, Some(session_id), false, true, ReservationScope::Checkout).await?)?;
    await_exits_within_hard_cap(exits_settled_patiently(state, &roots, Some(session_id))).await?;
    refuse(checkout_blocker_excluding(state, &roots, Some(session_id)).await?)
}

/// Refuses a worktree removal while `session_id` is actively running or any OTHER session (a
/// forked task or team worker sharing `worktree_path`, or an unpersisted worker/spare with
/// matching `cwd`) is actively running or exiting in the worktree, or an active reservation
/// overlaps its subtree. Allows `session_id`'s own pending exit so `remove_task_worktree`
/// quiesces it cleanly.
pub(crate) async fn refuse_worktree_remove_busy(state: &AppState, session_id: &str) -> Result<()> {
    const BUSY: &str = "Stop the agent before removing its worktree.";
    if session_holds_checkout(state, session_id)? {
        return Err(BUSY.into());
    }
    let store = state.store.clone();
    let sid = session_id.to_owned();
    let path = blocking(move || Ok(worktree_paths(&store, &sid).ok().map(|(_, path, _)| path))).await?;
    if let Some(path) = path {
        if let Some(blocker) = subtree_blocker_excluding(state, std::slice::from_ref(&path), Some(session_id)).await? {
            return Err(blocker.refusal(BUSY).into());
        }
    }
    Ok(())
}

/// Refuse while `busy()`, wait for `wait` (the session's CLI exits), then refuse again: a run may
/// have started meanwhile. The one guard of worktree merge and removal.
pub(crate) async fn guard_idle(
    busy: impl Fn() -> bool,
    wait: impl std::future::Future<Output = Result<()>>,
    message: &str,
) -> Result<()> {
    if busy() {
        return Err(message.into());
    }
    wait.await?;
    if busy() {
        return Err(message.into());
    }
    Ok(())
}

/// Refuse other activity before and after retiring this task's CLI. Folder-wide retirement
/// happens after the caller reserves the checkout.
pub(crate) async fn quiesce_worktree<F: std::future::Future<Output = Result<()>>>(
    state: &AppState,
    session_id: &str,
    message: &str,
    refuse_busy: impl Fn() -> F,
) -> Result<()> {
    refuse_busy().await?;
    guard_idle(
        || session_holds_checkout(state, session_id).unwrap_or(true),
        providers::quiesce(session_id),
        message,
    )
    .await?;
    refuse_busy().await
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;

    pub(crate) struct Checkout {
        pub(crate) root: PathBuf,
        pub(crate) pkg_a: PathBuf,
        pub(crate) pkg_b: PathBuf,
        pub(crate) nested: PathBuf,
    }

    impl Checkout {
        pub(crate) fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "pandacode-test-checkout-{}",
                uuid::Uuid::new_v4().simple()
            ));
            let pkg_a = root.join("pkg-a");
            let pkg_b = root.join("pkg-b");
            let nested = root.join(".claude/worktrees/x");
            let admin = root.join(".git/worktrees/x");
            for dir in [&pkg_a, &pkg_b, &nested, &admin] {
                std::fs::create_dir_all(dir).unwrap();
            }
            std::fs::write(admin.join("commondir"), "../..\n").unwrap();
            std::fs::write(nested.join(".git"), "gitdir: ../../../.git/worktrees/x\n").unwrap();
            Self {
                root,
                pkg_a,
                pkg_b,
                nested,
            }
        }
    }

    impl Drop for Checkout {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
#[path = "checkout_busy_tests.rs"]
mod tests;
