//! Panda Router for teams: `profileId: "auto"` in dispatch_workers and the route_models tool.
//! Routing runs before the team state is locked; named agent teams route only within their roster.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::Manager;

use rusqlite::{params, OptionalExtension};

use super::{active, load, model_efforts, text, Assignment, TeamConfig, TeamSnapshot, WorkerProfile, HARNESSES, PAGE_BYTES};
use crate::model_routing::{self, Job};
use crate::model_health;
use crate::panda_router::{Mode, PoolModel, Route, Routed, TaskContext};
use crate::{storage, AppState, Result};

pub(super) const AUTO: &str = "auto";
/// What the profiler reads of a task; longer text is cut for it, never refused.
const MAX_TASK_TEXT: usize = 8192;

/// The registry's custom ACP clients (the app reads the process-wide registry file;
/// tests inject a list instead, the same seam `model_routing::with_tiers` uses).
pub(super) fn custom_clients() -> Vec<crate::acp_registry::AcpClient> {
    #[cfg(test)]
    if let Some(clients) = TEST_CLIENTS.with(|slot| slot.borrow().clone()) {
        return clients;
    }
    crate::acp_registry::list()
}
/// The registry entry for an `acp:<uuid>` provider id, or None when removed.
pub(super) fn custom_client(provider: &str) -> Option<crate::acp_registry::AcpClient> {
    #[cfg(test)]
    {
        let injected = TEST_CLIENTS.with(|slot| slot.borrow().clone());
        if let Some(clients) = injected {
            return clients.into_iter().find(|client| client.id == provider);
        }
    }
    crate::acp_registry::client(provider)
}
/// Why a dispatch to this custom provider is refused, when it is: switched off, or
/// removed from the registry. Neither names the agent.
pub(super) fn custom_dispatch_error(provider: &str) -> String {
    if custom_client(provider).is_some() {
        super::CUSTOM_AGENT_DISABLED.to_owned()
    } else {
        crate::acp_registry::REMOVED.to_owned()
    }
}
#[cfg(test)]
thread_local!(static TEST_CLIENTS: std::cell::RefCell<Option<Vec<crate::acp_registry::AcpClient>>> = const { std::cell::RefCell::new(None) });
#[cfg(test)]
pub(super) fn with_clients<T>(clients: Vec<crate::acp_registry::AcpClient>, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<Vec<crate::acp_registry::AcpClient>>);
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_CLIENTS.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let _reset = Reset(TEST_CLIENTS.with(|slot| slot.replace(Some(clients))));
    f()
}

#[derive(Clone, Debug)]
pub(crate) struct AutoRoute {
    /// The policy's choice.
    pick: Option<Routed>,
    /// Try in order, escalating on failure; a fresh Cheap or Balanced assignment opens on its first rung.
    ladder: Vec<Routed>,
    mode: Mode,
    decided_by: String,
    /// Models that failed this assignment before (escalation input).
    failed: Vec<PoolModel>,
    /// The ladder entry diversity chose in place of the usual opener.
    pinned: Option<Routed>,
    /// The policy enforces a visual preference (Astra, else Opus) and put it first on the ladder:
    /// a fresh route opens on it in every mode, Cheap's minimum included.
    visual: bool,
    /// Usable unrated roster profile chosen for Design Mode diversity on a named team (`roster_only`)
    /// when all rated roster models are already taken.
    roster_pin: Option<WorkerProfile>,
    difficulty: u8,
    category: String,
    profiler: &'static str,
}
/// Assignment key -> route, or why there is none.
pub(crate) type AutoRoutes = HashMap<String, std::result::Result<AutoRoute, &'static str>>;

/// Failed attempts at one assignment after which `auto` stops escalating: the first try plus two retries.
pub(super) const MAX_ATTEMPTS: usize = 3;

/// The models `auto` may pick: a named team's own models, else every installed model
/// (`catalog`), else the roster — plus, for auto teams only, one entry per custom ACP
/// client that is enabled and opted into the team pool (named teams route only their
/// own roster).
pub(super) fn pool(config: &TeamConfig) -> Vec<PoolModel> {
    let source = if config.roster_only || config.catalog.is_empty() { &config.workers } else { &config.catalog };
    let mut models = model_routing::pool_from(source.iter().filter(|p| model_routing::allowed(&p.provider, &p.model)).map(|p| (p.provider.as_str(), p.model.as_str(), p.name.as_str())));
    if config.auto && !config.roster_only {
        models.extend(pool_clients());
    }
    models
}
/// Custom ACP clients as pool entries: one `default` entry each (the agent's own model
/// until a concrete one is dispatched), named by display name. Only entries the user
/// enabled AND opted into the team pool in Settings join at all — `team_pool` gates
/// auto-pool membership alone, never explicit dispatch, a roster profile, or the
/// failure ladder. An unranked entry has no card, so `Rated::new` leaves it unpickable;
/// ranking `acp:<id>/default` in the tier list is what makes one routable.
pub(super) fn pool_clients() -> Vec<PoolModel> {
    model_routing::pool_from(custom_clients().iter().filter(|client| client.enabled && client.team_pool).map(|client| (client.id.as_str(), "default", client.display_name.as_str())))
}

/// Healthy, rated models in `pool(config)` that Panda Router can actually select.
pub(super) fn routable_models(config: &TeamConfig) -> Vec<PoolModel> {
    let tiers = model_routing::tiers();
    let mut cards = HashSet::new();
    model_health::healthy(pool(config))
        .into_iter()
        .filter(|m| {
            let (key, rated) = crate::panda_router::tier_key(&m.provider, &m.model, &m.name);
            (rated.is_some() || tiers.contains_key(&key)) && cards.insert(key)
        })
        .collect()
}

/// Rated models in the pool that are not paused after failures.
fn rated(config: &TeamConfig) -> usize {
    model_routing::rated_count(&model_health::healthy(pool(config)))
}

/// Whether an assignment without profileId, provider or model is routed like `profileId: "auto"`.
pub(super) fn by_default(config: &TeamConfig) -> bool {
    model_routing::enabled() && rated(config) > 0
}

/// Whether this assignment asks for routing: `profileId: "auto"`, or nothing chosen while routing is the default.
fn routes(a: &Value, default: bool) -> bool {
    a["profileId"] == AUTO || (default && a["profileId"].is_null() && a["provider"].is_null() && a["model"].is_null())
}

/// The routing part of the lead's team rules; empty while routing is off or nothing is rated.
pub(super) fn prompt_note(config: &TeamConfig, enabled: bool) -> String {
    if !enabled {
        return String::new();
    }
    let n = rated(config);
    if n == 0 {
        return String::new();
    }
    let scope = if config.roster_only { format!("this team's {n} rated models") } else { format!("{n} rated models") };
    let start = if model_routing::mode() == Mode::Quality { "starting on the strongest fit" } else { "starting on the cheapest model likely to pass" };
    format!(" Router first: give every assignment profileId \"auto\" (or omit profileId, provider and model) and Panda Router picks its model from {scope}, {start}; route_models previews picks. Pick a model yourself only when the user names models or harnesses. Verify each result (tests, typecheck or review). When a routed worker errors, refuses or fails review, dispatch a replacement with replaces set to it and profileId \"auto\": a failed run drops that model and the router tries the same model on another harness first; a bad result escalates to a stronger model. At most 2 retries, then report the failure to the user. Only when routing has nothing left, use your own model.")
}

/// Failed worker ID -> the models that failed its assignment, oldest first, for `replaces`.
pub(crate) type Chains = HashMap<String, Vec<PoolModel>>;

/// Whether a worker can be replaced: it failed, or it completed and the lead found the result wrong
/// (tests, typecheck, review). A stopped or unfinished worker is no verdict on its model.
pub(super) fn replaceable(status: &str) -> bool {
    matches!(status, "failed" | "completed")
}

/// One assignment's history through its replacements.
pub(super) struct Chain {
    /// Models whose completed results failed the lead's check, oldest first: the router escalates past them.
    pub failed: Vec<PoolModel>,
    /// Every attempt, failed runs and failovers included, for the retry cap.
    pub attempts: usize,
}

/// Worker `id`'s assignment if it is replaced: each worker its dispatch `replaced` (recursively, from
/// the saved requests), then its own. None unless `replaceable`. A failed run or launch is the
/// harness's, not the model's: health already pauses that entry, and listing it as failed would
/// exclude the model on every harness, so only completed results escalate.
pub(super) fn failed_chain(store: &storage::Store, team: &TeamSnapshot, id: &str) -> Result<Option<Chain>> {
    if !team.workers.iter().any(|w| w.id == id && replaceable(&w.status)) {
        return Ok(None);
    }
    let pool = pool(&team.config);
    let mut chain = Vec::new();
    let (mut links, mut attempts) = (0, 0);
    let mut next = team.workers.iter().find(|w| w.id == id);
    // Bounded by the team's size, so a malformed record cannot loop.
    while let Some(w) = next.filter(|_| links < team.workers.len()) {
        links += 1;
        // Each dispatch is one attempt, and each harness failover another; follow-ups are not.
        attempts += 1 + w.failovers;
        if w.status == "completed" {
            let name = pool.iter().find(|m| m.provider == w.provider && m.model == w.model).map_or_else(|| w.model.clone(), |m| m.name.clone());
            chain.push(PoolModel { provider: w.provider.clone(), model: w.model.clone(), name });
        }
        let request: Option<String> = store
            .db
            .query_row("SELECT content FROM architect_requests WHERE parent_session_id=?1 AND worker_id=?2 AND kind='dispatch'", params![team.session_id, w.id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let replaced = request.and_then(|c| serde_json::from_str::<Value>(&c).ok()).and_then(|v| v["replaces"].as_str().map(String::from));
        next = replaced.and_then(|r| team.workers.iter().find(|x| x.id == r));
    }
    chain.reverse();
    Ok(Some(Chain { failed: chain, attempts }))
}

/// `failed_chain` for the workers this dispatch replaces (its `replaces` IDs), not the whole team.
pub(super) fn chains(store: &storage::Store, team: &TeamSnapshot, args: &Value) -> Result<Chains> {
    let mut chains = Chains::new();
    for id in args["assignments"].as_array().into_iter().flatten().filter_map(|a| a["replaces"].as_str()) {
        if let Some(chain) = failed_chain(store, team, id)? {
            chains.insert(id.to_string(), chain.failed);
        }
    }
    Ok(chains)
}

/// A dispatch's Council reviewers and Design Mode diversified seats, for `diversify` /
/// `diversify_design`: routed keys in order (replacements that inherit their seat included),
/// explicitly staffed models in the same batch (`taken`), and completed Design Mode models
/// from all previous rounds and from the immediately preceding round.
#[derive(Default)]
pub(crate) struct Reviewers {
    keys: Vec<String>,
    taken: Vec<(String, String)>,
    design_keys: Vec<String>,
    design_taken: Vec<(String, String)>,
    design_prior: Vec<(String, String)>,
    design_last_round: Vec<(String, String)>,
    /// Keys of design work: an explicit `designPhase`, a replacement inheriting a Design Mode seat,
    /// or a visual assignment name. The policy prefers its visual pick for them.
    pub(super) design_work: HashSet<String>,
}
pub(super) fn reviewers(team: &TeamSnapshot, args: &Value) -> Reviewers {
    let mut out = Reviewers::default();
    let default = by_default(&team.config);
    let design_on = team.config.design_mode.is_some();
    for a in args["assignments"].as_array().into_iter().flatten() {
        let inherits = a["replaces"].as_str().is_some_and(|id| team.workers.iter().any(|w| w.id == id && w.design.is_some()));
        if a["designPhase"].is_string() || inherits || a["name"].as_str().is_some_and(crate::panda_router::is_visual_work) {
            out.design_work.extend(a["key"].as_str().map(String::from));
        }
    }
    if let Some(config) = team.config.design_mode.as_ref() {
        let current_round = super::design_mode::active_diversity_round(team, config);
        for w in &team.workers {
            if !w.abandoned
                && w.created_at >= team.design_since
                && team
                    .design_checkout_token
                    .as_deref()
                    .is_none_or(|tok| w.admitted_checkout_token.as_deref() == Some(tok))
            {
                let Some(seat) = w.design.as_ref().filter(|s| s.phase.is_diversified()) else {
                    continue;
                };
                if seat.round == current_round && (w.status == "completed" || super::unsettled(&w.status)) {
                    out.design_taken.push((w.provider.clone(), w.model.clone()));
                } else if (1..current_round).contains(&seat.round) && w.status == "completed" {
                    let model = (w.provider.clone(), w.model.clone());
                    if seat.round == current_round - 1 {
                        out.design_last_round.push(model.clone());
                    }
                    out.design_prior.push(model);
                }
            }
        }
    }
    for a in args["assignments"].as_array().into_iter().flatten() {
        let inherits_council = a["replaces"]
            .as_str()
            .is_some_and(|id| team.workers.iter().any(|w| w.id == id && w.council.is_some()));
        if team.config.council.is_some() && (a["councilLens"].is_string() || inherits_council) {
            if routes(a, default) {
                out.keys.extend(a["key"].as_str().map(String::from));
            } else if let (Some(provider), Some(model)) = (a["provider"].as_str(), a["model"].as_str()) {
                out.taken.push((provider.into(), model.into()));
            } else if let Some(profile) = a["profileId"].as_str().and_then(|id| team.config.workers.iter().find(|p| p.id == id)) {
                out.taken.push((profile.provider.clone(), profile.model.clone()));
            }
            continue;
        }
        if design_on {
            let phase_diversified = matches!(
                a["designPhase"].as_str(),
                Some("variation" | "system" | "critique")
            );
            let inherits_design = a["designPhase"].is_null()
                && a["replaces"].as_str().is_some_and(|id| {
                    team.workers.iter().any(|w| {
                        w.id == id && w.design.as_ref().is_some_and(|s| s.phase.is_diversified())
                    })
                });
            if phase_diversified || inherits_design {
                if routes(a, default) {
                    out.design_keys.extend(a["key"].as_str().map(String::from));
                } else if let (Some(provider), Some(model)) = (a["provider"].as_str(), a["model"].as_str()) {
                    out.design_taken.push((provider.into(), model.into()));
                } else if let Some(profile) = a["profileId"].as_str().and_then(|id| team.config.workers.iter().find(|p| p.id == id)) {
                    out.design_taken.push((profile.provider.clone(), profile.model.clone()));
                }
            }
        }
    }
    out
}

/// The team's config, its checkout's main languages (cached per checkout), failed workers' chains and
/// the dispatch's reviewers, for routing.
pub(super) async fn team_context(app: &tauri::AppHandle, sid: &str, generation: u64, args: &Value) -> Result<(TeamConfig, Vec<String>, Chains, Reviewers)> {
    team_context_state(&app.state::<AppState>(), sid, generation, args).await
}

pub(super) async fn team_context_state(
    state: &AppState,
    sid: &str,
    generation: u64,
    args: &Value,
) -> Result<(TeamConfig, Vec<String>, Chains, Reviewers)> {
    let (config, workspace_paths, chains, reviewers) = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let team = load(&store, sid)?.ok_or("Team unavailable.")?;
        if !active(&team.status) || team.generation != generation {
            return Err("Team is no longer active.".into());
        }
        let lead = store.session(sid)?;
        let chains = chains(&store, &team, args)?;
        let reviewers = reviewers(&team, args);
        (team.config, store.workspace_paths(&lead.project_id, Some(sid)).ok(), chains, reviewers)
    };
    let langs = match workspace_paths {
        Some(paths) => tokio::task::spawn_blocking(move || {
            storage::Store::resolve_workspace_paths(paths)
                .ok()
                .map(|root| model_routing::repo_languages(&root))
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok((config, langs, chains, reviewers))
}

/// Worker assignments run as tool-using coding agents in the team's checkout.
fn job(text: &str, files: usize, langs: &[String], failed: Vec<PoolModel>, design_work: bool) -> Job {
    let text: String = text.chars().take(MAX_TASK_TEXT).collect();
    let files_in_scope = (files > 0).then(|| files.min(u32::MAX as usize) as u32);
    Job { text, ctx: TaskContext { files_in_scope, repo_languages: langs.to_vec(), requires_tools: true, design_work }, failed }
}

/// Whether a dispatch may ask for any routed worker (`default`: routing is on), so plain dispatches
/// skip the routing context.
pub(super) fn has_auto(args: &Value, default: bool) -> bool {
    args["assignments"].as_array().is_some_and(|a| a.iter().any(|a| routes(a, default)))
}

/// Keys and jobs for this dispatch's routed assignments (`by_default`: unchosen ones too); one that
/// `replaces` a worker escalates past every model whose result failed that assignment. `design` holds
/// the design-work keys (`Reviewers::design_work`).
pub(super) fn auto_jobs(args: &Value, langs: &[String], chains: &Chains, default: bool, design: &HashSet<String>) -> (Vec<String>, Vec<Job>) {
    args["assignments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| routes(a, default))
        .filter_map(|a| {
            let files = a["files"].as_array().map_or(0, Vec::len);
            let failed = a["replaces"].as_str().and_then(|id| chains.get(id)).cloned().unwrap_or_default();
            let key = a["key"].as_str()?;
            Some((key.to_string(), job(a["prompt"].as_str()?, files, langs, failed, design.contains(key))))
        })
        .unzip()
}

pub(super) fn auto_from(keys: Vec<String>, routes: Option<std::result::Result<Vec<Route>, String>>, mode: Mode) -> AutoRoutes {
    match routes {
        Some(Ok(routes)) => keys
            .into_iter()
            .zip(routes)
            .map(|(key, r)| {
                let route = AutoRoute { pick: r.pick, ladder: r.ladder, mode, decided_by: r.decided_by, failed: r.failed, pinned: None, visual: r.visual_preference, roster_pin: None, difficulty: r.difficulty, category: r.category, profiler: r.profiler };
                (key, Ok(route))
            })
            .collect(),
        Some(Err(error)) => {
            eprintln!("Model routing failed: {error}");
            keys.into_iter().map(|key| (key, Err("routing failed"))).collect()
        }
        None => keys.into_iter().map(|key| (key, Err("routing is off"))).collect(),
    }
}

pub(super) async fn auto_routes(config: &TeamConfig, langs: &[String], chains: &Chains, reviewers: &Reviewers, args: &Value) -> AutoRoutes {
    // One mode for routing and staffing, even if Settings changes it meanwhile.
    let mode = model_routing::mode();
    auto_routes_with(config, langs, chains, reviewers, args, mode, |pool, jobs| async move {
        model_routing::route_jobs(pool, jobs, Some(mode)).await
    })
    .await
}

pub(super) async fn auto_routes_with<F, Fut>(
    config: &TeamConfig,
    langs: &[String],
    chains: &Chains,
    reviewers: &Reviewers,
    args: &Value,
    mode: Mode,
    mut route_jobs: F,
) -> AutoRoutes
where
    F: FnMut(Vec<PoolModel>, Vec<Job>) -> Fut,
    Fut: std::future::Future<Output = Option<std::result::Result<Vec<Route>, String>>>,
{
    let (keys, jobs) = auto_jobs(args, langs, chains, by_default(config), &reviewers.design_work);
    if keys.is_empty() {
        return AutoRoutes::default();
    }
    let mut routes = auto_from(keys, route_jobs(pool(config), jobs).await, mode);
    diversify(&reviewers.keys, reviewers.taken.clone(), &mut routes);
    let mut taken = reviewers.design_taken.clone();
    for key in &reviewers.design_keys {
        let prior_count = taken.len();
        diversify_design(
            std::slice::from_ref(key), &mut taken, &reviewers.design_prior,
            &reviewers.design_last_round, &mut routes,
        );
        let Some(assignment) = args["assignments"].as_array().into_iter().flatten()
            .find(|assignment| assignment["key"].as_str() == Some(key.as_str()))
        else { continue };
        if assignment["replaces"]
            .as_str()
            .is_some_and(|id| chains.get(id).is_some_and(|failed| !failed.is_empty()))
        {
            continue;
        }
        let priority_of = |earlier: &[(String, String)], provider: &str, model: &str| {
            let contains = |rows: &[(String, String)]| {
                rows.iter().any(|(p, m)| p.eq_ignore_ascii_case(provider) && m.eq_ignore_ascii_case(model))
            };
            if contains(earlier) {
                3
            } else if contains(&reviewers.design_last_round) {
                2
            } else if contains(&reviewers.design_prior) {
                1
            } else {
                0
            }
        };
        if taken.len() == prior_count {
            // No rated pick existed for this key (e.g. a roster_only team with no rated models
            // left in the pool); fall back directly to an unused usable roster profile.
            if config.roster_only
                && matches!(routes.get(key), Some(Ok(route)) if route.pick.is_none())
            {
                if let Some(profile) = config
                    .workers
                    .iter()
                    .filter(|p| usable(p))
                    .min_by_key(|p| priority_of(&taken, &p.provider, &p.model))
                    .cloned()
                {
                    if let Some(Ok(route)) = routes.get_mut(key) {
                        taken.push((profile.provider.clone(), profile.model.clone()));
                        route.roster_pin = Some(profile);
                    }
                }
            }
            continue;
        }
        let (earlier, chosen) = taken.split_at_mut(prior_count);
        let [chosen] = chosen else { continue };
        let current = priority_of(earlier, &chosen.0, &chosen.1);
        // The visual pick opens each round once, even if an earlier round used it.
        let visual_kept = matches!(routes.get(key), Some(Ok(r)) if r.visual && r.failed.is_empty()
            && r.ladder.first().is_some_and(|m| m.provider == chosen.0 && m.model == chosen.1));
        if current == 0 || (visual_kept && current < 3) {
            continue;
        }
        // The ordinary ladder only holds three rungs. Prefer a fresh model from the rated
        // pool, then one outside the previous round, then another model for this round.
        let pool = routable_models(config);
        let best_rated = pool.iter().map(|model| priority_of(earlier, &model.provider, &model.model)).min();
        if let Some(best) = best_rated.filter(|&best| best < current) {
            let unused = pool.into_iter()
                .filter(|model| priority_of(earlier, &model.provider, &model.model) == best)
                .collect();
            let Some(prompt) = assignment["prompt"].as_str() else { continue };
            let files = assignment["files"].as_array().map_or(0, Vec::len);
            let fallback = route_jobs(unused, vec![job(prompt, files, langs, vec![], reviewers.design_work.contains(key))]).await;
            if let Some(Ok(route)) = auto_from(vec![key.clone()], fallback, mode).remove(key) {
                if let Some(pick) = opener(&route).or(route.pick.as_ref()) {
                    *chosen = (pick.provider.clone(), pick.model.clone());
                    routes.insert(key.clone(), Ok(route));
                    continue;
                }
            }
        }
        // Named teams (`roster_only`) may list usable unrated roster profiles alongside rated
        // ones. When no rated model improves diversity (e.g. 3 roster models with only 1 rated),
        // fall back to the highest-priority usable roster profile so `profileId: "auto"` can
        // satisfy multi-model diversity instead of deadlocking.
        if config.roster_only {
            if let Some(profile) = config
                .workers
                .iter()
                .filter(|p| usable(p))
                .filter(|p| priority_of(earlier, &p.provider, &p.model) < current)
                .min_by_key(|p| priority_of(earlier, &p.provider, &p.model))
                .cloned()
            {
                if let Some(Ok(route)) = routes.get_mut(key) {
                    *chosen = (profile.provider.clone(), profile.model.clone());
                    route.roster_pin = Some(profile);
                }
            }
        }
    }
    routes
}

/// The rung a route opens on: an enforced visual preference opens on its first rung in every mode;
/// Cheap keeps its contract (it must clear the minimum lower bound, else the policy pick), Best and
/// escalations take the policy's pick, and others take the first rung.
fn opening_rung<'a>(pinned: Option<&'a Routed>, failed: &[PoolModel], mode: Mode, ladder: &'a [Routed], visual: bool) -> Option<&'a Routed> {
    match mode {
        _ if pinned.is_some() => pinned,
        _ if !failed.is_empty() => None,
        _ if visual => ladder.first(),
        Mode::Quality => None,
        Mode::Cheapest => ladder.iter().find(|m| m.p_success_lower >= model_routing::min_p()),
        _ => ladder.first(),
    }
}

/// A council of one model is weak: a reviewer whose pick repeats a provider and model an earlier
/// reviewer in this batch took moves to the next unused entry of its ladder, and keeps the duplicate
/// if there is none. Weaker rungs come last. A fresh visual round uses an unused rung below
/// Cheap's minimum only if no unused qualifying rung remains. `reviewers` are the batch's Council keys in order;
/// other routes are untouched.
pub(super) fn diversify(reviewers: &[String], mut taken: Vec<(String, String)>, routes: &mut AutoRoutes) {
    for key in reviewers {
        let Some(Ok(route)) = routes.get_mut(key) else { continue };
        let Some(current) = opening_rung(None, &route.failed, route.mode, &route.ladder, route.visual).or(route.pick.as_ref()).cloned() else { continue };
        let free = |m: &&Routed| !taken.iter().any(|(provider, model)| *provider == m.provider && *model == m.model);
        let mut chosen = current.clone();
        if !free(&&current) {
            let at = route.ladder.iter().position(|m| m.card_id == current.card_id).map_or(0, |i| i + 1);
            let earlier = if route.failed.is_empty() { &route.ladder[..at] } else { &[] };
            let opens = |m: &&Routed| route.mode != Mode::Cheapest || m.p_success_lower >= model_routing::min_p();
            let candidates = || route.ladder[at..].iter().chain(earlier);
            let next = candidates().filter(opens).find(free).or_else(|| {
                if route.visual && route.failed.is_empty() { candidates().find(free) } else { None }
            });
            if let Some(next) = next {
                chosen = next.clone();
                route.pinned = Some(next.clone());
            }
        }
        taken.push((chosen.provider, chosen.model));
    }
}

/// Favor distinct model IDs, then distinct harness/model pairs within each round. For each,
/// prefer models unused across all earlier rounds, then models absent from the last round.
/// Cheap tries every unused rung that clears its threshold before reaching for weaker ones.
pub(super) fn diversify_design(
    keys: &[String],
    taken: &mut Vec<(String, String)>,
    prior: &[(String, String)],
    last_round: &[(String, String)],
    routes: &mut AutoRoutes,
) {
    let same_pair = |list: &[(String, String)], m: &Routed| {
        list.iter().any(|(p, model)| {
            p.eq_ignore_ascii_case(&m.provider) && model.eq_ignore_ascii_case(&m.model)
        })
    };
    let same_model = |list: &[(String, String)], m: &Routed| {
        list.iter()
            .any(|(_, model)| model.eq_ignore_ascii_case(&m.model))
    };
    for key in keys {
        let Some(Ok(route)) = routes.get_mut(key) else {
            continue;
        };
        let Some(current) = opening_rung(None, &route.failed, route.mode, &route.ladder, route.visual)
            .or(route.pick.as_ref())
            .cloned()
        else {
            continue;
        };
        let at = route
            .ladder
            .iter()
            .position(|m| m.card_id == current.card_id)
            .map_or(0, |i| i + 1);
        let earlier = if route.failed.is_empty() {
            &route.ladder[..at.saturating_sub(1)]
        } else {
            &[]
        };
        let candidates = || std::iter::once(&current)
            .chain(route.ladder[at..].iter())
            .chain(earlier.iter());
        // An enforced visual pick takes the round's first free seat, whatever earlier rounds used.
        let visual = route.visual && route.failed.is_empty();
        let preferred = |m: &Routed| visual && m.card_id == current.card_id && !same_model(taken, m);
        let preference = |m: &Routed| {
            if preferred(m) {
                return Some(0);
            }
            if !same_model(taken, m) {
                return Some(if !same_model(prior, m) { 0 } else if !same_model(last_round, m) { 1 } else { 2 });
            }
            if !same_pair(taken, m) {
                return Some(if !same_pair(prior, m) { 3 } else if !same_pair(last_round, m) { 4 } else { 5 });
            }
            None
        };
        let cheapest = route.mode == Mode::Cheapest;
        let min_p = model_routing::min_p();
        let pick = candidates()
            .filter(|m| !cheapest || m.p_success_lower >= min_p || preferred(m))
            .filter_map(|m| Some((preference(m)?, m)))
            .min_by_key(|(priority, _)| *priority)
            .map(|(_, m)| m)
            .or_else(|| {
                if !cheapest {
                    return None;
                }
                candidates()
                    .filter_map(|m| Some((preference(m)?, m)))
                    .min_by(|(a_priority, a), (b_priority, b)| {
                        a_priority.cmp(b_priority)
                            .then_with(|| b.p_success_lower.total_cmp(&a.p_success_lower))
                            .then_with(|| b.p_success.total_cmp(&a.p_success))
                    })
                    .map(|(_, m)| m)
            })
            .cloned()
            .unwrap_or_else(|| current.clone());
        if pick.card_id != current.card_id {
            route.pinned = Some(pick.clone());
        }
        taken.push((pick.provider, pick.model));
    }
}

fn money(usd: f64) -> String {
    if usd < 0.01 { format!("${usd:.4}") } else { format!("${usd:.2}") }
}

/// A model the user has not switched off and that is not paused after failures. A
/// custom ACP client must also still exist in the registry and be enabled: a
/// disabled or removed one drops out of the roster and routing entirely.
pub(super) fn usable(profile: &WorkerProfile) -> bool {
    if crate::acp_registry::is_custom(&profile.provider)
        && !custom_client(&profile.provider).is_some_and(|client| client.enabled)
    {
        return false;
    }
    model_routing::allowed(&profile.provider, &profile.model) && crate::model_health::is_healthy(&profile.provider, &profile.model)
}

/// The model a route staffs (`opening_rung`): a Council pin first; Cheap keeps its contract (the
/// opener must clear the minimum lower bound, else the policy pick); Best mode and escalations take
/// the policy's pick.
fn opener(route: &AutoRoute) -> Option<&Routed> {
    opening_rung(route.pinned.as_ref(), &route.failed, route.mode, &route.ladder, route.visual)
}

/// The harness an assignment will run on, before staffing it, so only that catalog is looked up.
pub(super) fn planned_provider(config: &TeamConfig, lead: &storage::Session, key: &str, routes: &AutoRoutes) -> String {
    match routes.get(key) {
        Some(Ok(AutoRoute { roster_pin: Some(profile), .. })) => profile.provider.clone(),
        Some(Ok(route)) if route.pick.is_some() => opener(route).or(route.pick.as_ref()).map(|m| m.provider.clone()).unwrap_or_default(),
        _ => unrouted(config, lead).provider,
    }
}

/// An unrouted assignment's model: the lead's own in an open auto team; otherwise the lead's
/// entry, else the first usable one, else the lead's own model. Its effort is the default.
fn unrouted(config: &TeamConfig, lead: &storage::Session) -> WorkerProfile {
    let own = || WorkerProfile {
        id: AUTO.into(),
        name: lead.model.clone(),
        provider: lead.provider.clone(),
        model: lead.model.clone(),
        reasoning_effort: lead.reasoning_effort.clone(),
    };
    if config.auto && !config.roster_only {
        return own();
    }
    let entries = || config.workers.iter().filter(|p| usable(p));
    entries().find(|p| p.provider == lead.provider && p.model == lead.model).or_else(|| entries().next()).cloned().unwrap_or_else(own)
}

/// Staffs a `profileId: "auto"` assignment, or the lead's own model when unrouted (a configured or named
/// team without the lead's usable model uses its first usable entry, else the lead's own model), and says which in one line. A fresh assignment
/// in Cheap or Balanced mode opens on the ladder's first (cheapest safe) rung and escalates from there;
/// Best mode and escalations take the policy's pick.
/// Returns the profile, the routing note, and how the effort was fitted to the model.
pub(super) fn staff(config: &TeamConfig, lead: &storage::Session, assignment: &Assignment, routes: &AutoRoutes) -> Result<(WorkerProfile, String, Option<String>)> {
    if assignment.provider.is_some() || assignment.model.is_some() {
        return Err("Use either profileId or provider and model, not both.".into());
    }
    let wanted = assignment.reasoning_effort.as_ref();
    let route = routes.get(&assignment.key).cloned().unwrap_or(Err("routing is off"));
    let reason = match &route {
        Ok(AutoRoute { roster_pin: Some(profile), .. }) => {
            let (reasoning_effort, adjusted) = model_efforts::apply(
                &profile.provider,
                &profile.model,
                wanted,
                profile.reasoning_effort.as_ref(),
            );
            let label = if profile.name.contains('·') {
                profile.name.clone()
            } else {
                format!("{} · {}", profile.name, profile.provider)
            };
            let note = format!("routed: {label} (roster diversity fallback; unrated)");
            return Ok((WorkerProfile { reasoning_effort, ..profile.clone() }, note, adjusted));
        }
        Ok(routed @ AutoRoute { pick: Some(policy), ladder, decided_by, failed, difficulty, category, profiler, .. }) => {
            let opener = opener(routed);
            let pick = opener.cloned().unwrap_or_else(|| policy.clone());
            let roster = config.workers.iter().find(|p| p.provider == pick.provider && p.model == pick.model);
            if config.roster_only && roster.is_none() {
                return Err("Panda Router picked a model outside this team.".into());
            }
            let saved = roster.and_then(|p| p.reasoning_effort.as_ref());
            let (reasoning_effort, adjusted) = if wanted.is_some() || saved.is_some() {
                model_efforts::apply(&pick.provider, &pick.model, wanted, saved)
            } else {
                model_efforts::automatic(&pick.provider, &pick.model, *difficulty, routed.mode)
            };
            let label = if pick.name.contains('·') { pick.name.clone() } else { format!("{} · {}", pick.name, pick.provider) };
            // The keyword heuristic stands in while the profiler downloads; say so.
            let rough = if *profiler == "heuristic" { ", heuristic" } else { "" };
            // The rung the opener sits on (Cheap may skip rungs below min P).
            let rung = opener.and_then(|o| ladder.iter().position(|m| m.card_id == o.card_id)).map_or(1, |i| i + 1);
            let step = match opener {
                Some(first) if first.card_id != policy.card_id => format!("ladder {rung}/{}, opener; policy pick {}; ", ladder.len(), policy.name),
                Some(_) => format!("ladder {rung}/{}, opener; ", ladder.len()),
                None => String::new(),
            };
            let tier = pick.tier.map_or_else(String::new, |t| format!("tier {t:?}, "));
            let mut note = format!("routed: {label} ({step}{tier}P {:.2}, ~{}, difficulty {difficulty} {category}{rough})", pick.p_success, money(pick.est_cost_usd));
            if decided_by.starts_with("escalation") {
                let past: Vec<_> = failed.iter().map(|m| format!("{} · {}", m.name, m.provider)).collect();
                note.push_str(&format!(", {decided_by} past {}", past.join(", ")));
            }
            let profile = WorkerProfile {
                id: roster.map_or_else(|| AUTO.to_string(), |p| p.id.clone()),
                name: roster.map_or(pick.name, |p| p.name.clone()),
                provider: pick.provider,
                model: pick.model,
                reasoning_effort,
            };
            return Ok((profile, note, adjusted));
        }
        Ok(_) => "no rated model fits",
        Err(reason) => reason,
    };
    let profile = unrouted(config, lead);
    let (reasoning_effort, adjusted) = model_efforts::apply(&profile.provider, &profile.model, wanted, profile.reasoning_effort.as_ref());
    let note = format!("not routed ({reason}), using {} · {}", profile.name, profile.provider);
    Ok((WorkerProfile { reasoning_effort, ..profile }, note, adjusted))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteArgs {
    tasks: Vec<RouteTask>,
    #[serde(default)]
    mode: Option<Mode>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteTask {
    text: String,
    #[serde(default)]
    files: Option<u32>,
    #[serde(default)]
    failed: Vec<FailedModel>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FailedModel {
    provider: String,
    model: String,
}

/// The pool, jobs and mode of a route_models call.
pub(super) fn route_request(config: &TeamConfig, langs: &[String], args: Value) -> Result<(Vec<PoolModel>, Vec<Job>, Option<Mode>)> {
    let args: RouteArgs = serde_json::from_value(args).map_err(|e| format!("Invalid route_models arguments: {e}"))?;
    if args.tasks.is_empty() {
        return Err("Route at least one task.".into());
    }
    let pool = pool(config);
    let mut jobs = Vec::new();
    for task in args.tasks {
        text(&task.text, "Task text")?;
        for failed in &task.failed {
            // The ladder escalates past what failed it, so a custom agent must still be
            // a dispatchable one: disabled and removed entries are refused by name of
            // their state, and unknown harnesses keep the usual notice.
            let known = if crate::acp_registry::is_custom(&failed.provider) {
                match custom_client(&failed.provider) {
                    Some(client) if client.enabled => true,
                    Some(_) => return Err(super::CUSTOM_AGENT_DISABLED.to_owned()),
                    None => return Err(crate::acp_registry::REMOVED.to_owned()),
                }
            } else {
                HARNESSES.contains(&failed.provider.as_str())
            };
            if !known || failed.model.len() > 200 {
                return Err("Failed models need a known harness and a model ID under 200 bytes.".into());
            }
        }
        let failed = task
            .failed
            .into_iter()
            .map(|f| {
                let name = pool.iter().find(|m| m.provider == f.provider && m.model == f.model).map_or_else(|| f.model.clone(), |m| m.name.clone());
                PoolModel { provider: f.provider, model: f.model, name }
            })
            .collect();
        jobs.push(job(&task.text, task.files.unwrap_or(0) as usize, langs, failed, false));
    }
    Ok((pool, jobs, args.mode))
}

/// Compact route_models output: pick and why, up to 3 alternatives, the first 4 rungs of the
/// escalation ladder, difficulty, category, unrated count, and which profiler ran ("heuristic" while
/// the ONNX profiler downloads). Past `PAGE_BYTES` every task drops its alternatives and ladder
/// (`trimmed`), and tasks that still do not fit are left out, last first (`omittedTasks`).
pub(super) fn route_summary(config: &TeamConfig, routes: &[Route]) -> Value {
    let model = |m: &Routed| {
        let mut entry = json!({"provider":m.provider,"model":m.model,"name":m.name,"pSuccess":(m.p_success * 100.0).round() / 100.0,"estCostUsd":(m.est_cost_usd * 10000.0).round() / 10000.0});
        if let Some(p) = config.workers.iter().find(|p| p.provider == m.provider && p.model == m.model) {
            entry["profileId"] = json!(p.id);
        }
        if let Some(tier) = m.tier {
            entry["tier"] = json!(tier);
        }
        if let Some(p) = m.tier_p {
            entry["tierP"] = json!((p * 100.0).round() / 100.0);
        }
        entry
    };
    let mut tasks: Vec<Value> = routes
        .iter()
        .map(|r| {
            let picked = r.pick.as_ref().map(|p| p.card_id.as_str());
            let alternatives: Vec<Value> = r.ranking.iter().filter(|m| Some(m.card_id.as_str()) != picked).take(3).map(model).collect();
            let ladder: Vec<Value> = r.ladder.iter().take(4).map(model).collect();
            json!({"pick":r.pick.as_ref().map(model),"decidedBy":r.decided_by,"alternatives":alternatives,"ladder":ladder,"difficulty":r.difficulty,"category":r.category,"unrated":r.unrated.len()})
        })
        .collect();
    let profiler = routes.first().map_or("heuristic", |r| r.profiler);
    let size = |task: &Value| serde_json::to_vec(task).map_or(PAGE_BYTES, |b| b.len() + 1);
    // Room for the fields around the tasks.
    let budget = PAGE_BYTES - 256;
    if tasks.iter().map(size).sum::<usize>() <= budget {
        return json!({"tasks": tasks, "profiler": profiler});
    }
    for task in &mut tasks {
        if let Some(task) = task.as_object_mut() {
            task.remove("alternatives");
            task.remove("ladder");
        }
    }
    let mut bytes = 0;
    // At least one, so a call always makes progress.
    let kept = tasks.iter().take_while(|task| { bytes += size(task); bytes <= budget }).count().max(1);
    let omitted = tasks.len() - kept;
    tasks.truncate(kept);
    let mut out = json!({"tasks": tasks, "profiler": profiler, "trimmed": true});
    if omitted > 0 {
        out["omittedTasks"] = json!(omitted);
    }
    out
}

pub(super) async fn route_models(config: &TeamConfig, langs: &[String], args: Value) -> Result<Value> {
    let (pool, jobs, mode) = route_request(config, langs, args)?;
    let routes = model_routing::route_jobs(pool, jobs, mode)
        .await
        .ok_or_else(|| format!("{} Choose models yourself.", model_routing::OFF))??;
    Ok(route_summary(config, &routes))
}

#[cfg(test)]
mod council_diversity_tests {
    use super::*;

    fn rung(provider: &str, model: &str) -> Routed {
        Routed { provider: provider.into(), model: model.into(), name: model.into(), card_id: format!("{provider}/{model}"), p_success: 0.9, p_success_lower: 0.9, est_cost_usd: 0.0, expected_cost_usd: 0.0, est_latency_ms: 0.0, tier: None, tier_p: None }
    }
    fn route(mode: Mode, pick: Routed, ladder: Vec<Routed>) -> std::result::Result<AutoRoute, &'static str> {
        Ok(AutoRoute { pick: Some(pick), ladder, mode, decided_by: "policy".into(), failed: vec![], pinned: None, visual: false, roster_pin: None, difficulty: 1, category: "code".into(), profiler: "heuristic" })
    }
    fn pinned(routes: &AutoRoutes, key: &str) -> Option<String> {
        routes[key].as_ref().unwrap().pinned.as_ref().map(|m| m.card_id.clone())
    }
    fn diversify_all(keys: &[String], routes: &mut AutoRoutes) {
        diversify(keys, vec![], routes);
    }
    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn reviewers_move_up_their_ladder_past_taken_models() {
        let ladder = vec![rung("a", "1"), rung("b", "2"), rung("c", "3")];
        let mut routes = AutoRoutes::new();
        for key in ["r1", "r2", "r3", "r4", "writer"] {
            routes.insert(key.into(), route(Mode::Balanced, rung("c", "3"), ladder.clone()));
        }
        diversify_all(&keys(&["r1", "r2", "r3", "r4"]), &mut routes);
        assert_eq!(pinned(&routes, "r1"), None, "the first keeps its pick");
        assert_eq!(pinned(&routes, "r2").as_deref(), Some("b/2"));
        assert_eq!(pinned(&routes, "r3").as_deref(), Some("c/3"));
        assert_eq!(pinned(&routes, "r4"), None, "nothing left: it keeps the duplicate");
        assert_eq!(pinned(&routes, "writer"), None, "other assignments are untouched");
    }

    #[test]
    fn explicitly_staffed_reviewers_count_as_taken() {
        let mut routes = AutoRoutes::new();
        routes.insert("r1".to_string(), route(Mode::Balanced, rung("a", "1"), vec![rung("a", "1"), rung("b", "2")]));
        diversify(&keys(&["r1"]), vec![("a".into(), "1".into())], &mut routes);
        assert_eq!(pinned(&routes, "r1").as_deref(), Some("b/2"));
    }

    #[test]
    fn a_replacement_that_inherits_its_lens_is_a_reviewer_and_explicit_ones_are_taken() {
        let mut team = crate::architect::new_team("lead".into(), TeamConfig {
            auto: false, roster_only: false, name: None,
            workers: vec![WorkerProfile { id: "fast".into(), name: "Fast".into(), provider: "codex".into(), model: "m".into(), reasoning_effort: None }],
            catalog: vec![], max_parallel: 0, max_rounds: 0, max_assignments: 0, workspace: "shared".into(), summary_limit: 0, lead_guidance: None,
            council: Some(Default::default()),
            design_mode: None,
        });
        let mut old: crate::architect::Worker = serde_json::from_value(json!({"id":"old","sessionId":"s","name":"n","profileId":"auto","provider":"codex","model":"m","reasoningEffort":null,"status":"failed","assignment":"a","summary":"","error":null,"dependsOn":[],"files":[],"attempt":1,"createdAt":1,"updatedAt":1})).unwrap();
        old.council = Some(Default::default());
        team.workers.push(old);
        let args = json!({"assignments":[
            {"key":"again","profileId":"auto","replaces":"old"},
            {"key":"pinned","profileId":"fast","councilLens":"ux"},
            {"key":"direct","provider":"claude","model":"x","councilLens":"ux"},
            {"key":"writer","profileId":"auto"},
        ]});
        let found = reviewers(&team, &args);
        assert_eq!(found.keys, ["again"]);
        assert_eq!(found.taken, [("codex".to_string(), "m".to_string()), ("claude".to_string(), "x".to_string())]);
        team.config.council = None;
        assert!(reviewers(&team, &args).keys.is_empty());
    }

    #[test]
    fn the_same_model_on_another_harness_is_not_a_repeat() {
        let mut routes = AutoRoutes::new();
        routes.insert("r1".to_string(), route(Mode::Balanced, rung("a", "1"), vec![rung("a", "1")]));
        routes.insert("r2".to_string(), route(Mode::Balanced, rung("b", "1"), vec![rung("b", "1"), rung("c", "2")]));
        diversify_all(&keys(&["r1", "r2"]), &mut routes);
        assert_eq!(pinned(&routes, "r2"), None);
    }

    #[test]
    fn best_mode_falls_back_to_a_weaker_rung_but_an_escalation_does_not() {
        let ladder = vec![rung("a", "1"), rung("b", "2")];
        let mut routes = AutoRoutes::new();
        routes.insert("r1".to_string(), route(Mode::Quality, rung("b", "2"), ladder.clone()));
        routes.insert("r2".to_string(), route(Mode::Quality, rung("b", "2"), ladder.clone()));
        diversify_all(&keys(&["r1", "r2"]), &mut routes);
        assert_eq!(pinned(&routes, "r2").as_deref(), Some("a/1"));
        let mut routes = AutoRoutes::new();
        routes.insert("r1".to_string(), route(Mode::Quality, rung("b", "2"), ladder.clone()));
        let mut escalation = route(Mode::Quality, rung("b", "2"), ladder).unwrap();
        escalation.failed = vec![PoolModel { provider: "a".into(), model: "1".into(), name: "1".into() }];
        routes.insert("r2".to_string(), Ok(escalation));
        diversify_all(&keys(&["r1", "r2"]), &mut routes);
        assert_eq!(pinned(&routes, "r2"), None);
    }

    #[test]
    fn staffing_opens_on_the_pinned_rung() {
        let ladder = vec![rung("codex", "1"), rung("claude", "2")];
        let mut routes = AutoRoutes::new();
        routes.insert("r1".to_string(), route(Mode::Balanced, rung("codex", "1"), ladder.clone()));
        routes.insert("r2".to_string(), route(Mode::Balanced, rung("codex", "1"), ladder));
        diversify_all(&keys(&["r1", "r2"]), &mut routes);
        let route = routes["r2"].as_ref().unwrap();
        let open = opening_rung(route.pinned.as_ref(), &route.failed, route.mode, &route.ladder, route.visual).unwrap();
        assert_eq!((open.provider.as_str(), open.model.as_str()), ("claude", "2"));
    }

    /// A routed assignment's starting effort follows the difficulty the router already computed,
    /// and an explicit level from the lead still overrides it.
    #[test]
    fn a_routed_assignment_starts_on_the_effort_its_difficulty_implies() {
        let config = || TeamConfig {
            catalog: Vec::new(),
            auto: true,
            roster_only: false,
            name: None,
            workers: Vec::new(),
            max_parallel: 0,
            max_rounds: 0,
            max_assignments: 0,
            workspace: "shared".into(),
            summary_limit: 2000,
            lead_guidance: None,
            council: None,
            design_mode: None,
        };
        let store = storage::Store::open(std::path::Path::new(":memory:")).unwrap();
        let project = store.add_project(&std::env::temp_dir()).unwrap();
        let lead = store.create_session(&project.id, "claude", "default", "ask").unwrap();
        let staffing = |difficulty: u8, effort: Option<&str>, saved: Option<&str>| {
            let mut config = config();
            if let Some(saved) = saved {
                config.workers.push(WorkerProfile {
                    id: "saved".into(), name: "Saved".into(), provider: "codex".into(),
                    model: "difficulty-effort".into(), reasoning_effort: Some(saved.into()),
                });
            }
            let mut routes = AutoRoutes::new();
            let mut found = route(Mode::Balanced, rung("codex", "difficulty-effort"), vec![rung("codex", "difficulty-effort")]).unwrap();
            found.difficulty = difficulty;
            routes.insert("k".to_string(), Ok(found));
            let assignment: Assignment = serde_json::from_value(json!({
                "key":"k","name":"k","prompt":"p","files":["src/a"],
                "reasoningEffort": effort,
            }))
            .unwrap();
            let (profile, _note, adjusted) = staff(&config, &lead, &assignment, &routes).unwrap();
            (profile.reasoning_effort, adjusted)
        };
        model_efforts::reset(false);
        model_efforts::seed("codex", &[("difficulty-effort", &["low", "medium", "high"])]);
        assert_eq!(staffing(2, None, None).0.as_deref(), Some("low"));
        assert_eq!(staffing(5, None, None).0.as_deref(), Some("medium"));
        assert_eq!(staffing(9, None, None).0.as_deref(), Some("high"));
        assert_eq!(staffing(9, None, Some("low")).0.as_deref(), Some("low"));
        assert_eq!(staffing(9, Some("medium"), Some("low")).0.as_deref(), Some("medium"));
        // The lead's own choice is untouched by the derivation.
        assert_eq!(staffing(2, Some("high"), None).0.as_deref(), Some("high"));
        // A model that lacks the implied level is fitted down with a note, as any effort is.
        model_efforts::seed("codex", &[("difficulty-effort", &["low"])]);
        let (effort, adjusted) = staffing(9, None, None);
        assert_eq!(effort.as_deref(), Some("low"));
        assert!(adjusted.unwrap().contains("used low"));
        model_efforts::seed("codex", &[("difficulty-effort", &["xhigh", "max"])]);
        assert_eq!(staffing(9, None, None).0, None);
        model_efforts::reset(false);
    }
}

#[cfg(test)]
mod design_mode_diversity_tests {
    use super::*;
    use crate::architect::{DesignModeConfig, DesignPhase, DesignSeat};

    fn rung(provider: &str, model: &str, p_lower: f64) -> Routed {
        Routed {
            provider: provider.into(),
            model: model.into(),
            name: model.into(),
            card_id: format!("{provider}/{model}"),
            p_success: p_lower,
            p_success_lower: p_lower,
            est_cost_usd: 0.0,
            expected_cost_usd: 0.0,
            est_latency_ms: 0.0,
            tier: None,
            tier_p: None,
        }
    }
    fn route(mode: Mode, pick: Routed, ladder: Vec<Routed>) -> std::result::Result<AutoRoute, &'static str> {
        Ok(AutoRoute {
            pick: Some(pick),
            ladder,
            mode,
            decided_by: "policy".into(),
            failed: vec![],
            pinned: None,
            visual: false,
            roster_pin: None,
            difficulty: 1,
            category: "code".into(),
            profiler: "heuristic",
        })
    }
    fn effective(routes: &AutoRoutes, key: &str) -> String {
        let r = routes[key].as_ref().unwrap();
        opening_rung(r.pinned.as_ref(), &r.failed, r.mode, &r.ladder, r.visual)
            .or(r.pick.as_ref())
            .unwrap()
            .card_id
            .clone()
    }
    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn design_batch_prefers_distinct_model_ids_before_same_model_other_harness_or_duplicate() {
        let ladder = vec![
            rung("claude", "sonnet-4", 0.9),
            rung("opencode", "sonnet-4", 0.9),
            rung("codex", "gpt-5", 0.9),
            rung("kimi", "k2", 0.9),
        ];
        let mut routes = AutoRoutes::new();
        for k in ["v1", "v2", "v3", "v4", "v5", "plain"] {
            routes.insert(k.into(), route(Mode::Balanced, ladder[0].clone(), ladder.clone()));
        }
        diversify_design(&keys(&["v1", "v2", "v3", "v4", "v5"]), &mut vec![], &[], &[], &mut routes);
        assert_eq!(effective(&routes, "v1"), "claude/sonnet-4");
        assert_eq!(effective(&routes, "v2"), "codex/gpt-5", "skips opencode/sonnet-4 for a genuinely different model");
        assert_eq!(effective(&routes, "v3"), "kimi/k2");
        assert_eq!(effective(&routes, "v4"), "opencode/sonnet-4", "falls back to same-model-other-harness once distinct models are spent");
        assert_eq!(effective(&routes, "v5"), "claude/sonnet-4", "falls back to duplicate only when every pair is spent");
        assert_eq!(effective(&routes, "plain"), "claude/sonnet-4", "non-design assignments stay untouched");
    }

    #[test]
    fn cross_round_diversity_prefers_fresh_models_then_falls_back_to_batch_distinct() {
        let ladder = vec![
            rung("claude", "sonnet-4", 0.9),
            rung("codex", "gpt-5", 0.9),
            rung("kimi", "k2", 0.9),
            rung("glm", "glm-5", 0.9),
        ];
        let prior = vec![
            ("claude".into(), "sonnet-4".into()),
            ("codex".into(), "gpt-5".into()),
        ];
        let mut routes = AutoRoutes::new();
        for k in ["c1", "c2", "c3"] {
            routes.insert(k.into(), route(Mode::Balanced, ladder[0].clone(), ladder.clone()));
        }
        diversify_design(&keys(&["c1", "c2", "c3"]), &mut vec![], &prior, &prior, &mut routes);
        assert_eq!(effective(&routes, "c1"), "kimi/k2", "Round 2 picks fresh model not used in Round 1");
        assert_eq!(effective(&routes, "c2"), "glm/glm-5", "Round 2 picks second fresh model");
        assert_eq!(effective(&routes, "c3"), "claude/sonnet-4", "falls back to unused-in-batch model when all fresh models are spent");

        // When every rated model was already used in Round 1, Round 2 still diversifies across the batch.
        let small = vec![rung("claude", "sonnet-4", 0.9), rung("codex", "gpt-5", 0.9)];
        let mut routes2 = AutoRoutes::new();
        for k in ["c1", "c2"] {
            routes2.insert(k.into(), route(Mode::Balanced, small[0].clone(), small.clone()));
        }
        diversify_design(&keys(&["c1", "c2"]), &mut vec![], &prior, &prior, &mut routes2);
        assert_eq!(effective(&routes2, "c1"), "claude/sonnet-4");
        assert_eq!(effective(&routes2, "c2"), "codex/gpt-5");
    }

    #[test]
    fn cheapest_design_diversity_prefers_min_p_then_strongest_unused_rungs() {
        let min_p = model_routing::min_p();
        let low = rung("kimi", "weak", min_p * 0.5);
        let stronger = rung("glm", "stronger", min_p * 0.9);
        let mut stronger_mean = rung("gemini", "stronger-mean", stronger.p_success_lower);
        stronger_mean.p_success = (stronger.p_success_lower + min_p) * 0.5;
        let ok1 = rung("claude", "sonnet-4", min_p + 0.05);
        let ok2 = rung("codex", "gpt-5", min_p + 0.05);
        let ladder = vec![low, stronger, stronger_mean, ok1.clone(), ok2.clone()];
        let mut routes = AutoRoutes::new();
        for k in ["v1", "v2", "v3"] {
            routes.insert(k.into(), route(Mode::Cheapest, ok2.clone(), ladder.clone()));
        }
        diversify_design(&keys(&["v1", "v2", "v3"]), &mut vec![], &[], &[], &mut routes);
        assert_eq!(effective(&routes, "v1"), "claude/sonnet-4");
        assert_eq!(effective(&routes, "v2"), "codex/gpt-5");
        assert_eq!(effective(&routes, "v3"), "gemini/stronger-mean");
    }

    #[test]
    fn design_escalation_never_steps_down_to_a_weaker_rung() {
        let ok1 = rung("claude", "sonnet-4", 0.9);
        let ok2 = rung("codex", "gpt-5", 0.9);
        let ladder_q = vec![ok1.clone(), ok2.clone()];
        let mut routes_e = AutoRoutes::new();
        routes_e.insert("v1".into(), route(Mode::Quality, ok2.clone(), ladder_q.clone()));
        let mut esc = route(Mode::Quality, ok2.clone(), ladder_q).unwrap();
        esc.failed = vec![PoolModel { provider: "claude".into(), model: "sonnet-4".into(), name: "sonnet-4".into() }];
        routes_e.insert("v2".into(), Ok(esc));
        diversify_design(&keys(&["v1", "v2"]), &mut vec![], &[], &[], &mut routes_e);
        assert_eq!(effective(&routes_e, "v2"), "codex/gpt-5");
    }

    #[test]
    fn reviewers_collects_design_batch_taken_and_current_cycle_prior_models() {
        let mut team = crate::architect::new_team(
            "lead".into(),
            TeamConfig {
                auto: false,
                roster_only: false,
                name: None,
                workers: vec![WorkerProfile {
                    id: "fast".into(),
                    name: "Fast".into(),
                    provider: "codex".into(),
                    model: "gpt-5".into(),
                    reasoning_effort: None,
                }],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
                council: None,
                design_mode: Some(DesignModeConfig::default()),
            },
        );
        team.design_since = 100;
        let mk_worker = |id: &str, provider: &str, model: &str, status: &str, created: i64, phase: DesignPhase, abandoned: bool| {
            let mut w: crate::architect::Worker = serde_json::from_value(json!({
                "id": id, "sessionId": format!("s-{id}"), "name": id, "profileId": "auto",
                "provider": provider, "model": model, "reasoningEffort": null,
                "status": status, "assignment": "a", "summary": "", "error": null,
                "dependsOn": [], "files": [], "attempt": 1, "createdAt": created, "updatedAt": created,
                "abandoned": abandoned
            })).unwrap();
            w.design = Some(DesignSeat { phase, round: 1, label: None });
            w
        };
        // Counts as taken (current incomplete Round 1): completed variation in current round.
        team.workers.push(mk_worker("r1", "claude", "sonnet-4", "completed", 150, DesignPhase::Variation, false));
        // Foundation System seats in Round 0 are ignored.
        let mut sys0 = mk_worker("sys0", "gemini", "gemini-2.5", "completed", 140, DesignPhase::System, false);
        sys0.design = Some(DesignSeat { phase: DesignPhase::System, round: 0, label: None });
        team.workers.push(sys0);
        // Ignored: earlier cycle, abandoned, implement phase, or failed.
        team.workers.push(mk_worker("old", "kimi", "k2", "completed", 50, DesignPhase::Variation, false));
        team.workers.push(mk_worker("ab", "glm", "glm-5", "completed", 150, DesignPhase::Critique, true));
        team.workers.push(mk_worker("imp", "deepseek", "r1", "completed", 150, DesignPhase::Implement, false));
        team.workers.push(mk_worker("bad", "grok", "g3", "failed", 150, DesignPhase::Variation, false));

        let args = json!({"assignments":[
            {"key":"c1","profileId":"auto","designPhase":"critique"},
            {"key":"v_rep","profileId":"auto","replaces":"bad"},
            {"key":"explicit_prof","profileId":"fast","designPhase":"variation"},
            {"key":"explicit_direct","provider":"kimi","model":"k2","designPhase":"system"},
            {"key":"phil","profileId":"auto","designPhase":"philosophy"},
            {"key":"impl","profileId":"auto","designPhase":"implement"},
        ]});
        let found = reviewers(&team, &args);
        assert_eq!(found.design_keys, ["c1", "v_rep"]);
        assert_eq!(
            found.design_taken,
            [
                ("claude".to_string(), "sonnet-4".to_string()),
                ("codex".to_string(), "gpt-5".to_string()),
                ("kimi".to_string(), "k2".to_string()),
            ]
        );
        assert!(found.design_prior.is_empty());
        assert!(found.design_last_round.is_empty());
    }

    #[test]
    fn sequential_design_dispatches_diversify_against_inflight_unsettled_workers() {
        let mut team = crate::architect::new_team(
            "lead".into(),
            TeamConfig {
                auto: true,
                roster_only: false,
                name: None,
                workers: vec![],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
                council: None,
                design_mode: Some(DesignModeConfig::default()),
            },
        );
        team.design_since = 100;
        let mk_worker = |id: &str, provider: &str, model: &str, status: &str, created: i64, phase: DesignPhase, abandoned: bool| {
            let mut w: crate::architect::Worker = serde_json::from_value(json!({
                "id": id, "sessionId": format!("s-{id}"), "name": id, "profileId": "auto",
                "provider": provider, "model": model, "reasoningEffort": null,
                "status": status, "assignment": "a", "summary": "", "error": null,
                "dependsOn": [], "files": [], "attempt": 1, "createdAt": created, "updatedAt": created,
                "abandoned": abandoned
            })).unwrap();
            w.design = Some(DesignSeat { phase, round: 1, label: None });
            w
        };
        // In-flight unsettled diversified workers from earlier sequential dispatches in this round.
        team.workers.push(mk_worker("v1", "claude", "sonnet-4", "running", 120, DesignPhase::Variation, false));
        team.workers.push(mk_worker("v2", "codex", "gpt-5", "queued", 121, DesignPhase::Critique, false));
        // Ignored: abandoned, earlier cycle, or non-diversified phase.
        team.workers.push(mk_worker("ab", "kimi", "k2", "running", 122, DesignPhase::Variation, true));
        team.workers.push(mk_worker("old", "glm", "glm-5", "running", 50, DesignPhase::Variation, false));
        team.workers.push(mk_worker("imp", "deepseek", "r1", "running", 123, DesignPhase::Implement, false));

        let args = json!({"assignments":[
            {"key":"v3","profileId":"auto","designPhase":"variation"}
        ]});
        let mut found = reviewers(&team, &args);
        assert_eq!(found.design_keys, ["v3"]);
        assert_eq!(
            found.design_taken,
            [
                ("claude".to_string(), "sonnet-4".to_string()),
                ("codex".to_string(), "gpt-5".to_string()),
            ]
        );
        assert!(found.design_prior.is_empty());

        let ladder = vec![
            rung("claude", "sonnet-4", 0.9),
            rung("codex", "gpt-5", 0.9),
            rung("kimi", "k2", 0.9),
        ];
        let mut routes = AutoRoutes::new();
        routes.insert("v3".into(), route(Mode::Balanced, ladder[0].clone(), ladder));
        diversify_design(&found.design_keys, &mut found.design_taken, &found.design_prior, &found.design_last_round, &mut routes);
        assert_eq!(
            effective(&routes, "v3"),
            "kimi/k2",
            "sequential dispatch must pick a model distinct from running/queued design workers"
        );
    }

    #[test]
    fn sequential_round2_dispatches_in_two_model_pool_pick_distinct_models() {
        let mut team = crate::architect::new_team(
            "lead".into(),
            TeamConfig {
                auto: true,
                roster_only: false,
                name: None,
                workers: vec![],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
                council: None,
                design_mode: Some(DesignModeConfig {
                    variations: 2,
                    rounds: 2,
                    implement: false,
                }),
            },
        );
        team.design_since = 100;
        let mk = |id: &str, provider: &str, model: &str, phase: DesignPhase, round: usize, created: i64| {
            let mut w: crate::architect::Worker = serde_json::from_value(json!({
                "id": id, "sessionId": format!("s-{id}"), "name": id, "profileId": "auto",
                "provider": provider, "model": model, "reasoningEffort": null,
                "status": "completed", "assignment": "a", "summary": "", "error": null,
                "dependsOn": [], "files": [], "attempt": 1, "createdAt": created, "updatedAt": created,
                "abandoned": false
            })).unwrap();
            w.design = Some(DesignSeat { phase, round, label: None });
            w
        };
        // Round 1 completed with both models in a 2-model pool.
        team.workers.push(mk("r1a", "claude", "sonnet-4", DesignPhase::Variation, 1, 110));
        team.workers.push(mk("r1b", "codex", "gpt-5", DesignPhase::Variation, 1, 111));
        // A Model A critique settled Round 2 before the next sequential dispatch.
        team.workers.push(mk("r2a", "claude", "sonnet-4", DesignPhase::Critique, 2, 120));

        let args = json!({"assignments":[
            {"key":"r2b","profileId":"auto","designPhase":"critique"}
        ]});
        let mut found = reviewers(&team, &args);
        assert_eq!(found.design_keys, ["r2b"]);
        assert!(found.design_taken.is_empty());
        assert_eq!(found.design_last_round, [("claude".to_string(), "sonnet-4".to_string())]);
        assert_eq!(
            found.design_prior,
            [
                ("claude".to_string(), "sonnet-4".to_string()),
                ("codex".to_string(), "gpt-5".to_string()),
                ("claude".to_string(), "sonnet-4".to_string()),
            ],
            "completed seats from both previous rounds must populate design_prior"
        );

        let ladder = vec![
            rung("claude", "sonnet-4", 0.9),
            rung("codex", "gpt-5", 0.9),
        ];
        let mut routes = AutoRoutes::new();
        routes.insert("r2b".into(), route(Mode::Balanced, ladder[0].clone(), ladder));
        diversify_design(&found.design_keys, &mut found.design_taken, &found.design_prior, &found.design_last_round, &mut routes);
        assert_eq!(
            effective(&routes, "r2b"),
            "codex/gpt-5",
            "The next round must pick Model B instead of repeating Round 2's Model A"
        );
    }

    #[test]
    fn reviewers_excludes_design_workers_from_mismatched_checkout_token() {
        let mut team = crate::architect::new_team(
            "lead".into(),
            TeamConfig {
                auto: true,
                roster_only: false,
                name: None,
                workers: vec![],
                catalog: vec![],
                max_parallel: 0,
                max_rounds: 0,
                max_assignments: 0,
                workspace: "shared".into(),
                summary_limit: 0,
                lead_guidance: None,
                council: None,
                design_mode: Some(DesignModeConfig {
                    variations: 2,
                    rounds: 2,
                    implement: false,
                }),
            },
        );
        team.design_since = 100;
        team.design_checkout_token = Some("tok-current".into());
        let mk = |id: &str, provider: &str, model: &str, status: &str, phase: DesignPhase, round: usize, created: i64, token: Option<&str>| {
            let mut w: crate::architect::Worker = serde_json::from_value(json!({
                "id": id, "sessionId": format!("s-{id}"), "name": id, "profileId": "auto",
                "provider": provider, "model": model, "reasoningEffort": null,
                "status": status, "assignment": "a", "summary": "", "error": null,
                "dependsOn": [], "files": [], "attempt": 1, "createdAt": created, "updatedAt": created,
                "abandoned": false
            })).unwrap();
            w.design = Some(DesignSeat { phase, round, label: None });
            w.admitted_checkout_token = token.map(String::from);
            w
        };
        // Round 1 completed on current checkout -> advances active round to 2 and populates prior/last_round.
        team.workers.push(mk("r1a", "claude", "sonnet-4", "completed", DesignPhase::Variation, 1, 110, Some("tok-current")));
        team.workers.push(mk("r1b", "codex", "gpt-5", "completed", DesignPhase::Variation, 1, 111, Some("tok-current")));
        // Round 1 completed on a different checkout or without a token -> must be excluded.
        team.workers.push(mk("r1_old", "kimi", "k2", "completed", DesignPhase::Variation, 1, 112, Some("tok-old")));
        team.workers.push(mk("r1_none", "glm", "glm-5", "completed", DesignPhase::Variation, 1, 113, None));
        // Round 2 running on current checkout -> included in design_taken.
        team.workers.push(mk("r2_cur", "deepseek", "r1", "running", DesignPhase::Critique, 2, 120, Some("tok-current")));
        // Round 2 running on mismatched or missing checkout token -> excluded from design_taken.
        team.workers.push(mk("r2_old", "grok", "g3", "running", DesignPhase::Critique, 2, 121, Some("tok-old")));
        team.workers.push(mk("r2_none", "opencode", "sonnet-4", "running", DesignPhase::Critique, 2, 122, None));

        let args = json!({"assignments":[
            {"key":"r2_next","profileId":"auto","designPhase":"critique"}
        ]});
        let found = reviewers(&team, &args);
        assert_eq!(found.design_keys, ["r2_next"]);
        assert_eq!(found.design_taken, [("deepseek".to_string(), "r1".to_string())]);
        assert_eq!(
            found.design_last_round,
            [
                ("claude".to_string(), "sonnet-4".to_string()),
                ("codex".to_string(), "gpt-5".to_string()),
            ]
        );
        assert_eq!(found.design_prior, found.design_last_round);
    }

    #[test]
    fn design_replacement_escalation_preserves_chain_across_two_consecutive_replacements() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let config = TeamConfig {
            auto: true,
            roster_only: false,
            name: None,
            workers: vec![],
            catalog: vec![
                WorkerProfile { id: "haiku".into(), name: "Haiku · Claude Code".into(), provider: "claude".into(), model: "haiku".into(), reasoning_effort: None },
                WorkerProfile { id: "sonnet".into(), name: "Sonnet · Claude Code".into(), provider: "claude".into(), model: "sonnet".into(), reasoning_effort: None },
                WorkerProfile { id: "opus".into(), name: "Opus · Claude Code".into(), provider: "claude".into(), model: "opus".into(), reasoning_effort: None },
            ],
            max_parallel: 0,
            max_rounds: 0,
            max_assignments: 0,
            workspace: "shared".into(),
            summary_limit: 0,
            lead_guidance: None,
            council: None,
            design_mode: Some(DesignModeConfig::default()),
        };
        let router = crate::panda_router::Router::heuristic();
        let prefs = crate::panda_router::Preferences { mode: Mode::Balanced, ..Default::default() };
        let route_with_heuristic = |pool: Vec<PoolModel>, jobs: Vec<Job>| {
            let result = model_routing::route_with(&router, &prefs, &pool, jobs);
            async move { Some(result) }
        };
        let langs = vec!["rust".to_string()];
        let prompt = "Fix a typo in the artboard heading.";

        // Initial variation dispatch picks model 1 (cheapest likely to pass).
        let args1 = json!({"assignments":[
            {"key":"try1","profileId":"auto","prompt":prompt,"files":[".pandacode/design/v1.html"],"designPhase":"variation"}
        ]});
        let rev1 = Reviewers { design_keys: vec!["try1".into()], ..Default::default() };
        let routes1 = rt.block_on(auto_routes_with(
            &config, &langs, &Chains::new(), &rev1, &args1, Mode::Balanced, route_with_heuristic,
        ));
        let r1 = routes1["try1"].as_ref().unwrap();
        let p1 = opener(r1).or(r1.pick.as_ref()).unwrap().clone();

        // Replacement 1: fresh key "try2", replaces "w1", whose chain is [p1].
        // Mark every other model in the catalog as taken in design_taken so the fallback would
        // downgrade back to p1 if chains were wrongly looked up by assignment key ("try2")
        // instead of assignment["replaces"] ("w1").
        let mut chains1 = Chains::new();
        chains1.insert(
            "w1".into(),
            vec![PoolModel { provider: p1.provider.clone(), model: p1.model.clone(), name: p1.name.clone() }],
        );
        let taken_others_1: Vec<(String, String)> = config
            .catalog
            .iter()
            .filter(|m| !(m.provider == p1.provider && m.model == p1.model))
            .map(|m| (m.provider.clone(), m.model.clone()))
            .collect();
        let args2 = json!({"assignments":[
            {"key":"try2","replaces":"w1","profileId":"auto","prompt":prompt,"files":[".pandacode/design/v1.html"],"designPhase":"variation"}
        ]});
        let rev2 = Reviewers {
            design_keys: vec!["try2".into()],
            design_taken: taken_others_1,
            ..Default::default()
        };
        let routes2 = rt.block_on(auto_routes_with(
            &config, &langs, &chains1, &rev2, &args2, Mode::Balanced, route_with_heuristic,
        ));
        let r2 = routes2["try2"].as_ref().unwrap();
        let p2 = opener(r2).or(r2.pick.as_ref()).unwrap().clone();
        assert_eq!(r2.failed.len(), 1, "first replacement must keep failed chain");
        assert_ne!(
            (p2.provider.as_str(), p2.model.as_str()),
            (p1.provider.as_str(), p1.model.as_str()),
            "first replacement must escalate past failed model {}",
            p1.model
        );

        // Replacement 2: fresh key "try3", replaces "w2", whose chain is [p1, p2].
        // Mark the remaining stronger model as taken so the fallback would downgrade to p1/p2
        // if chains were keyed by "try3" instead of "w2".
        let mut chains2 = Chains::new();
        chains2.insert(
            "w2".into(),
            vec![
                PoolModel { provider: p1.provider.clone(), model: p1.model.clone(), name: p1.name.clone() },
                PoolModel { provider: p2.provider.clone(), model: p2.model.clone(), name: p2.name.clone() },
            ],
        );
        let taken_others_2: Vec<(String, String)> = config
            .catalog
            .iter()
            .filter(|m| {
                (m.provider.as_str(), m.model.as_str()) != (p1.provider.as_str(), p1.model.as_str())
                    && (m.provider.as_str(), m.model.as_str()) != (p2.provider.as_str(), p2.model.as_str())
            })
            .map(|m| (m.provider.clone(), m.model.clone()))
            .collect();
        let args3 = json!({"assignments":[
            {"key":"try3","replaces":"w2","profileId":"auto","prompt":prompt,"files":[".pandacode/design/v1.html"],"designPhase":"variation"}
        ]});
        let rev3 = Reviewers {
            design_keys: vec!["try3".into()],
            design_taken: taken_others_2,
            ..Default::default()
        };
        let routes3 = rt.block_on(auto_routes_with(
            &config, &langs, &chains2, &rev3, &args3, Mode::Balanced, route_with_heuristic,
        ));
        let r3 = routes3["try3"].as_ref().unwrap();
        let p3 = opener(r3).or(r3.pick.as_ref()).unwrap().clone();
        assert_eq!(r3.failed.len(), 2, "second replacement must keep both prior failed models");
        assert_ne!(
            (p3.provider.as_str(), p3.model.as_str()),
            (p1.provider.as_str(), p1.model.as_str()),
            "second replacement must escalate past first failed model {}",
            p1.model
        );
        assert_ne!(
            (p3.provider.as_str(), p3.model.as_str()),
            (p2.provider.as_str(), p2.model.as_str()),
            "second replacement must escalate past second failed model {}",
            p2.model
        );
    }

    #[test]
    fn design_replacement_with_empty_failed_chain_still_diversifies_from_rated_pool() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let config = TeamConfig {
            auto: true,
            roster_only: false,
            name: None,
            workers: vec![],
            catalog: vec![
                WorkerProfile { id: "m1".into(), name: "Haiku · Claude".into(), provider: "claude".into(), model: "haiku".into(), reasoning_effort: None },
                WorkerProfile { id: "m2".into(), name: "Sonnet · Claude".into(), provider: "claude".into(), model: "sonnet".into(), reasoning_effort: None },
                WorkerProfile { id: "m3".into(), name: "Opus · Claude".into(), provider: "claude".into(), model: "opus".into(), reasoning_effort: None },
                WorkerProfile { id: "m4".into(), name: "GPT-6 Luna · Codex".into(), provider: "codex".into(), model: "gpt-6-luna".into(), reasoning_effort: None },
            ],
            max_parallel: 0,
            max_rounds: 0,
            max_assignments: 0,
            workspace: "shared".into(),
            summary_limit: 0,
            lead_guidance: None,
            council: None,
            design_mode: Some(DesignModeConfig::default()),
        };
        let langs = vec!["rust".to_string()];
        // Error/timeout-failed worker has an entry in `chains` with an empty `Vec`.
        let mut chains = Chains::new();
        chains.insert("w_err".into(), Vec::new());

        let args = json!({"assignments":[
            {"key":"retry1","replaces":"w_err","profileId":"auto","prompt":"Design card","files":[".pandacode/design/v1.html"],"designPhase":"variation"}
        ]});
        let reviewers = Reviewers {
            design_keys: vec!["retry1".into()],
            design_taken: vec![
                ("claude".into(), "haiku".into()),
                ("claude".into(), "sonnet".into()),
                ("claude".into(), "opus".into()),
            ],
            ..Default::default()
        };

        // Initial 3-rung ladder only includes the three already-taken models;
        // fallback call receives the unused 4th model from the rated pool.
        let mut calls = 0usize;
        let routes = rt.block_on(auto_routes_with(
            &config,
            &langs,
            &chains,
            &reviewers,
            &args,
            Mode::Balanced,
            move |pool, jobs| {
                calls += 1;
                let call_index = calls;
                async move {
                    assert_eq!(jobs.len(), 1);
                    if call_index == 1 {
                        let ladder = vec![
                            rung("claude", "haiku", 0.9),
                            rung("claude", "sonnet", 0.92),
                            rung("claude", "opus", 0.95),
                        ];
                        Some(Ok(vec![Route {
                            pick: Some(ladder[0].clone()),
                            ranking: ladder.clone(),
                            ladder,
                            decided_by: "heuristic".into(),
                            failed: vec![],
                            distribution: vec![],
                            unrated: vec![],
                            difficulty: 3,
                            category: "ui".into(),
                            profiler: "heuristic",
                            latency_ms: 1.0,
                            visual_preference: false,
                        }]))
                    } else {
                        assert!(
                            pool.iter().any(|m| m.provider == "codex" && m.model == "gpt-6-luna"),
                            "fallback pool must contain the unused 4th rated model: {pool:?}"
                        );
                        let pick = rung("codex", "gpt-6-luna", 0.94);
                        Some(Ok(vec![Route {
                            pick: Some(pick.clone()),
                            ranking: vec![pick.clone()],
                            ladder: vec![pick],
                            decided_by: "heuristic".into(),
                            failed: vec![],
                            distribution: vec![],
                            unrated: vec![],
                            difficulty: 3,
                            category: "ui".into(),
                            profiler: "heuristic",
                            latency_ms: 1.0,
                            visual_preference: false,
                        }]))
                    }
                }
            },
        ));
        assert_eq!(
            effective(&routes, "retry1"),
            "codex/gpt-6-luna",
            "replacement of error/timeout-failed worker (empty chain) must diversify via rated-pool fallback"
        );
    }

    fn visual(mode: Mode, ladder: Vec<Routed>) -> std::result::Result<AutoRoute, &'static str> {
        let mut r = route(mode, ladder[0].clone(), ladder).unwrap();
        r.visual = true;
        Ok(r)
    }
    fn policy_route(ladder: Vec<Routed>, visual_preference: bool) -> Route {
        Route {
            pick: Some(ladder[0].clone()),
            ranking: ladder.clone(),
            ladder,
            decided_by: "policy:balanced".into(),
            failed: vec![],
            distribution: vec![],
            unrated: vec![],
            difficulty: 4,
            category: "ui_frontend".into(),
            profiler: "heuristic",
            latency_ms: 1.0,
            visual_preference,
        }
    }

    #[test]
    fn astra_visual_route_opens_on_its_first_rung_in_every_mode_but_not_on_escalation() {
        let min_p = model_routing::min_p();
        // Astra below Cheap's minimum still opens a visual route; the same ladder without the
        // preference keeps Cheap's contract.
        let ladder = vec![rung("codex", "gpt-6.3-astra", min_p * 0.5), rung("claude", "haiku", min_p + 0.1)];
        for mode in [Mode::Balanced, Mode::Cheapest, Mode::Quality] {
            let mut routes = AutoRoutes::new();
            routes.insert("v".into(), visual(mode, ladder.clone()));
            assert_eq!(effective(&routes, "v"), "codex/gpt-6.3-astra", "{mode:?}");
        }
        let mut plain = AutoRoutes::new();
        plain.insert("p".into(), route(Mode::Cheapest, ladder[0].clone(), ladder.clone()));
        assert_eq!(effective(&plain, "p"), "claude/haiku", "non-visual Cheap keeps its minimum");
        // An escalation takes the policy's pick (the failed model is already out of its ladder).
        let mut esc = visual(Mode::Cheapest, ladder.clone()).unwrap();
        esc.failed = vec![PoolModel { provider: "codex".into(), model: "gpt-6.3-astra".into(), name: "Astra".into() }];
        esc.pick = Some(ladder[1].clone());
        assert!(opener(&esc).is_none());
        // Council: the first seat takes the visual pick, the next one diversifies within Cheap's minimum.
        let council = [rung("codex", "gpt-6.3-astra", min_p * 0.5), rung("claude", "opus", min_p * 0.6), rung("claude", "haiku", min_p + 0.1)];
        let mut routes = AutoRoutes::new();
        for k in ["r1", "r2", "r3"] {
            routes.insert(k.into(), visual(Mode::Cheapest, council.to_vec()));
        }
        diversify(&keys(&["r1", "r2", "r3"]), vec![], &mut routes);
        assert_eq!(effective(&routes, "r1"), "codex/gpt-6.3-astra");
        assert_eq!(effective(&routes, "r2"), "claude/haiku");
        assert_eq!(effective(&routes, "r3"), "claude/opus");
    }

    #[test]
    fn astra_takes_the_first_design_seat_every_round_and_other_seats_stay_distinct() {
        let min_p = model_routing::min_p();
        let ladder = vec![
            rung("codex", "gpt-6.3-astra", min_p * 0.5),
            rung("claude", "opus", min_p + 0.2),
            rung("claude", "sonnet", min_p + 0.1),
            rung("codex", "gpt-6-luna", min_p + 0.1),
        ];
        // Round 2: Astra and Opus ran in round 1, yet Astra still opens this round; the other seats
        // prefer models no round used, then the one absent from the last round.
        let prior = vec![("codex".to_string(), "gpt-6.3-astra".to_string()), ("claude".to_string(), "opus".to_string())];
        for mode in [Mode::Balanced, Mode::Cheapest, Mode::Quality] {
            let mut routes = AutoRoutes::new();
            for k in ["v1", "v2", "v3", "v4"] {
                routes.insert(k.into(), visual(mode, ladder.clone()));
            }
            let mut taken = vec![];
            diversify_design(&keys(&["v1", "v2", "v3", "v4"]), &mut taken, &prior, &prior, &mut routes);
            let seats: Vec<_> = ["v1", "v2", "v3", "v4"].iter().map(|k| effective(&routes, k)).collect();
            assert_eq!(seats[0], "codex/gpt-6.3-astra", "{mode:?}");
            assert_eq!(seats.iter().collect::<HashSet<_>>().len(), 4, "{mode:?}: {seats:?}");
            assert_eq!(seats[3], "claude/opus", "{mode:?}: prior models come last");
        }
        // An Astra seat already running this round leaves the next seat to diversify.
        let mut routes = AutoRoutes::new();
        routes.insert("v5".into(), visual(Mode::Balanced, ladder.clone()));
        let mut taken = vec![("codex".to_string(), "gpt-6.3-astra".to_string())];
        diversify_design(&keys(&["v5"]), &mut taken, &[], &[], &mut routes);
        assert_eq!(effective(&routes, "v5"), "claude/opus");
    }

    #[test]
    fn auto_routes_keep_astra_for_a_generic_design_phase_without_a_fallback_reroute() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let config = TeamConfig {
            auto: true,
            catalog: vec![
                WorkerProfile { id: "a".into(), name: "GPT-6.3 Astra · Codex".into(), provider: "codex".into(), model: "gpt-6.3-astra".into(), reasoning_effort: None },
                WorkerProfile { id: "o".into(), name: "Opus · Claude".into(), provider: "claude".into(), model: "opus".into(), reasoning_effort: None },
                WorkerProfile { id: "h".into(), name: "Haiku · Claude".into(), provider: "claude".into(), model: "haiku".into(), reasoning_effort: None },
            ],
            roster_only: false,
            name: None,
            workers: vec![],
            max_parallel: 0,
            max_rounds: 0,
            max_assignments: 0,
            workspace: "shared".into(),
            summary_limit: 0,
            lead_guidance: None,
            council: None,
            design_mode: Some(DesignModeConfig::default()),
        };
        let args = json!({"assignments":[
            {"key":"v1","profileId":"auto","name":"Round two","prompt":"Continue the work.","files":[".pandacode/design/v1.html"],"designPhase":"variation"},
            {"key":"plain","profileId":"auto","name":"Notes","prompt":"Continue the work."}
        ]});
        let team = crate::architect::new_team("lead".into(), config.clone());
        let found = reviewers(&team, &args);
        assert!(found.design_work.contains("v1") && !found.design_work.contains("plain"));
        let mut reviewers = found;
        reviewers.design_keys = vec!["v1".into()];
        reviewers.design_prior = vec![("codex".into(), "gpt-6.3-astra".into())];
        reviewers.design_last_round = reviewers.design_prior.clone();
        let ladder = vec![rung("codex", "gpt-6.3-astra", 0.3), rung("claude", "haiku", 0.9)];
        let mut calls = 0;
        let routes = rt.block_on(auto_routes_with(&config, &[], &Chains::new(), &reviewers, &args, Mode::Cheapest, |_pool, jobs| {
            calls += 1;
            let design: Vec<bool> = jobs.iter().map(|j| j.ctx.design_work).collect();
            assert_eq!(design, [true, false], "only the design phase is design work");
            let routes: Vec<Route> = design.iter().map(|&d| policy_route(ladder.clone(), d)).collect();
            async move { Some(Ok(routes)) }
        }));
        assert_eq!(calls, 1, "a visual pick reused from an earlier round is kept, not re-routed");
        assert_eq!(effective(&routes, "v1"), "codex/gpt-6.3-astra");
        assert_eq!(effective(&routes, "plain"), "claude/haiku", "ordinary Cheap work keeps its minimum");
    }
}

/// Custom ACP clients in the team pool, dispatch validation and route_models.
#[cfg(test)]
mod custom_client_tests {
    use super::*;
    use crate::acp_registry::{AcpClient, PREFIX};

    fn client(id: &str, name: &str, enabled: bool) -> AcpClient {
        AcpClient { id: format!("{PREFIX}{id}"), display_name: name.into(), enabled, ..Default::default() }
    }
    /// The same client opted into the team pool in Settings.
    fn pooled(id: &str, name: &str, enabled: bool) -> AcpClient {
        AcpClient { team_pool: true, ..client(id, name, enabled) }
    }
    fn config() -> TeamConfig {
        serde_json::from_value(json!({
            "auto": true, "workers": [], "maxParallel": 0, "maxRounds": 0,
            "maxAssignments": 0, "workspace": "shared", "summaryLimit": 2000,
        }))
        .unwrap()
    }
    fn roster_config(provider: &str) -> TeamConfig {
        serde_json::from_value(json!({
            "auto": true, "rosterOnly": true,
            "workers": [{"id": "agent", "name": "Agent", "provider": provider, "model": "m"}],
            "maxParallel": 0, "maxRounds": 0, "maxAssignments": 0,
            "workspace": "shared", "summaryLimit": 2000,
        }))
        .unwrap()
    }

    #[test]
    fn pool_takes_enabled_custom_clients_that_opted_into_the_team_pool() {
        let joined = pooled("11111111-1111-4111-8111-111111111111", "Fixture Agent", true);
        let opted_out = client("22222222-2222-4222-8222-222222222222", "Opted Out", true);
        let disabled = pooled("33333333-3333-4333-8333-333333333333", "Disabled Agent", false);
        let contains = |pool: &[PoolModel], id: &str| pool.iter().any(|m| m.provider == id && m.model == "default" && m.name == "Fixture Agent");
        let auto = with_clients(vec![joined.clone(), opted_out.clone(), disabled.clone()], || pool(&config()));
        assert!(contains(&auto, &joined.id), "an enabled opt-in joins the auto pool as its display name");
        assert!(!contains(&auto, &opted_out.id), "enabled but not team-pool-enabled: excluded by default");
        assert!(!contains(&auto, &disabled.id), "a disabled custom client never joins, opt-in or not");
        // A tier rank is the pickability opt-in, not a pool-membership one: ranking an
        // opted-out client's key changes nothing about the pool.
        let mut tiers = crate::panda_router::Tiers::new();
        tiers.insert(format!("{}/default", opted_out.id), crate::panda_router::Tier::A);
        let ranked_pool = model_routing::with_tiers(tiers, || with_clients(vec![opted_out.clone()], || pool(&config())));
        assert!(!contains(&ranked_pool, &opted_out.id), "ranked but opted out: still absent");
        let without = with_clients(Vec::new(), || pool(&config()));
        assert!(!contains(&without, &joined.id), "a removed custom client never joins");
        // A named team routes only its roster, which carries custom entries as profiles.
        let named = with_clients(vec![joined.clone()], || pool(&roster_config(&joined.id)));
        assert_eq!(named.iter().filter(|m| m.provider == joined.id).count(), 1, "the roster entry only, no registry append");
    }

    #[test]
    fn a_roster_profile_on_a_disabled_or_removed_custom_client_is_not_usable() {
        let id = format!("{PREFIX}33333333-3333-4333-8333-333333333333");
        // `client` carries team_pool false: usability (explicit roster dispatch) never
        // consults the toggle, only the enabled state does.
        let profile = WorkerProfile {
            id: "agent".into(),
            name: "Agent".into(),
            provider: id.clone(),
            model: "default".into(),
            reasoning_effort: None,
        };
        assert!(!with_clients(Vec::new(), || usable(&profile)), "removed");
        assert!(with_clients(vec![client(&id[PREFIX.len()..], "Fixture Agent", true)], || usable(&profile)), "enabled");
        assert!(!with_clients(vec![client(&id[PREFIX.len()..], "Fixture Agent", false)], || usable(&profile)), "disabled");
    }

    #[test]
    fn route_models_tolerates_enabled_custom_failed_providers() {
        let enabled = client("44444444-4444-4444-8444-444444444444", "Fixture Agent", true);
        let disabled = client("55555555-5555-4555-8555-555555555555", "Disabled Agent", false);
        let request = |provider: &str| {
            json!({"tasks": [{"text": "Route this task", "failed": [{"provider": provider, "model": "m"}]}]})
        };
        // `Job` has no Debug, so rejections are unpacked without `unwrap_err`.
        let rejected = |clients: Vec<AcpClient>, args| match with_clients(clients, || route_request(&config(), &[], args)) {
            Err(error) => error,
            Ok(_) => panic!("expected the request to be rejected"),
        };
        assert!(with_clients(vec![enabled.clone()], || route_request(&config(), &[], request(&enabled.id))).is_ok());
        assert_eq!(
            rejected(vec![disabled.clone()], request(&disabled.id)),
            crate::architect::CUSTOM_AGENT_DISABLED
        );
        assert_eq!(rejected(Vec::new(), request(&enabled.id)), crate::acp_registry::REMOVED);
        // Built-in harness behavior unchanged.
        assert_eq!(
            rejected(vec![enabled], request("nosuchharness")),
            "Failed models need a known harness and a model ID under 200 bytes."
        );
    }

    /// The acceptance triple: an opted-out client stays out of the pool even with its
    /// `acp:<id>/default` key ranked; a pooled entry is excluded by default (never
    /// picked while unranked); ranking makes it pickable — nothing invented, the same
    /// `Rated::new` cardless rule every model follows.
    #[test]
    fn unrated_custom_clients_are_never_picked_and_ranking_makes_one_pickable() {
        let id = format!("{PREFIX}66666666-6666-4666-8666-666666666666");
        let prefs = model_routing::Settings::default().preferences(None);
        let route = |tiers: crate::panda_router::Tiers, pool: Vec<PoolModel>| {
            let job = model_routing::Job {
                text: "Fix the failing tests in src/app and verify with the test runner".into(),
                ctx: crate::panda_router::TaskContext { requires_tools: true, ..Default::default() },
                failed: Vec::new(),
            };
            model_routing::with_tiers(tiers, || model_routing::route_with(&crate::panda_router::Router::heuristic(), &prefs, &pool, vec![job]))
                .unwrap()
                .remove(0)
        };
        let mut ranked = crate::panda_router::Tiers::new();
        ranked.insert(format!("{id}/default"), crate::panda_router::Tier::A);
        // The toggle gates pool membership alone: enabled but team_pool false, its key
        // ranked in the tier list anyway — still absent, still never picked.
        let opted_out = vec![client(&id[PREFIX.len()..], "Fixture Agent", true)];
        assert!(
            with_clients(opted_out.clone(), || model_routing::with_tiers(ranked.clone(), pool_clients)).is_empty(),
            "ranked but opted out: never enters the pool"
        );
        assert!(with_clients(opted_out, || pool(&config())).is_empty());
        assert!(route(ranked.clone(), Vec::new()).pick.is_none());
        // Pooled but unranked: in the pool, never picked, reported as unrated.
        let pool = with_clients(vec![pooled(&id[PREFIX.len()..], "Fixture Agent", true)], pool_clients);
        let unrated = route(crate::panda_router::Tiers::new(), pool.clone());
        assert!(unrated.pick.is_none(), "an unranked custom entry is never picked");
        assert!(unrated.unrated.iter().any(|m| m.provider == id && m.name == "Fixture Agent"));
        assert_eq!(route_summary(&config(), &[unrated])["tasks"][0]["unrated"], 1);
        // Opted in by a tier rank: the synthetic card makes it a real pick, named by
        // its display name, and the route_models preview never trips on the id.
        let picked = route(ranked, pool);
        let pick = picked.pick.as_ref().expect("the ranked custom agent is picked");
        assert_eq!(pick.provider, id);
        assert_eq!(pick.name, "Fixture Agent");
        let summary = route_summary(&config(), &[picked]);
        assert_eq!(summary["tasks"][0]["pick"]["provider"], json!(id));
        assert_eq!(summary["tasks"][0]["pick"]["name"], "Fixture Agent");
    }
}
