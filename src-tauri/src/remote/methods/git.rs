//! PandaConnect methods for the `git` feature group: the task's checkout status, staging,
//! committing and pushing, branches, the task's worktree, opening a pull request, and the
//! per-turn change summaries. See `methods/mod.rs` and docs/remote-access.md, "Adding a method".
//!
//! Every call is task-scoped: the checkout is the task's own (its worktree when it has one),
//! found through `task_root`/`workspace_task` (bot workspaces refused, Round 19), and the work is done by the desktop's own commands
//! in `lib.rs` (which run `git`/`gh` through `workspace::run_process`).
use super::super::host::{workspace_session_from, workspace_task};
use super::{allow_task_mode, id_param, name_param, path_param, task_root, Access, Ctx, Method, Reply, Run, PAGE_BUDGET};
use crate::workspace::Trust;
use crate::Result;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tauri::Emitter;

/// Files one `git.stage` call may name.
const MAX_STAGE_PATHS: usize = 500;
/// A commit message's limit, as `workspace::git_commit` enforces.
const MAX_COMMIT_MESSAGE: usize = 16 * 1024;
/// A pull request title's limit, as `github::create_pull_request_as` enforces (characters).
const MAX_PULL_TITLE: usize = 256;
const MAX_PULL_BODY: usize = 64 * 1024;
/// A turn diff's patch budget, leaving room for the envelope.
const TURN_PATCH_BUDGET: usize = PAGE_BUDGET - 4 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);
const RUNNING: &str = "Wait for the agent to finish first.";

pub(crate) const METHODS: &[Method] = &[
    Method { name: "git.status", access: Access::View, read_only: true, parse: parse_status },
    Method { name: "git.stage", access: Access::Control, read_only: false, parse: parse_stage },
    Method { name: "git.discard", access: Access::Control, read_only: false, parse: parse_discard },
    Method { name: "git.commit", access: Access::Full, read_only: false, parse: parse_commit },
    Method { name: "git.push", access: Access::Full, read_only: false, parse: parse_push },
    Method { name: "git.branches", access: Access::View, read_only: true, parse: parse_branches },
    Method { name: "git.switchBranch", access: Access::Full, read_only: false, parse: parse_switch },
    Method { name: "worktree.status", access: Access::View, read_only: true, parse: parse_worktree_status },
    Method { name: "worktree.merge", access: Access::Full, read_only: false, parse: parse_worktree_merge },
    Method { name: "worktree.remove", access: Access::Full, read_only: false, parse: parse_worktree_remove },
    Method { name: "worktree.create", access: Access::Full, read_only: false, parse: parse_worktree_create },
    Method { name: "pull.create", access: Access::Full, read_only: false, parse: parse_pull_create },
    Method { name: "turn.summary", access: Access::View, read_only: true, parse: parse_turn_summary },
    Method { name: "turn.diff", access: Access::View, read_only: true, parse: parse_turn_diff },
];

// ---- params ----

fn session(params: &Value) -> Result<String> {
    id_param(params, "sessionId")
}

fn bool_param(params: &Value, key: &str) -> Result<bool> {
    match params.get(key).filter(|value| !value.is_null()) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| format!("Invalid {key}.")),
    }
}

/// A local branch name: printable, never read as an option or a range.
fn branch_param(params: &Value, key: &str) -> Result<Option<String>> {
    let Some(branch) = name_param(params, key)? else { return Ok(None) };
    if branch.starts_with('-') || branch.contains("..") {
        return Err(format!("Invalid {key}."));
    }
    Ok(Some(branch))
}

/// Free text with a byte limit; trimmed; `required` refuses an empty value.
fn bounded_param(params: &Value, key: &str, max: usize, required: bool) -> Result<String> {
    let text = match params.get(key).filter(|value| !value.is_null()) {
        None => "",
        Some(value) => value.as_str().ok_or_else(|| format!("Invalid {key}."))?,
    };
    let text = text.trim();
    if text.contains('\0') || text.len() > max {
        return Err(format!("Invalid {key}."));
    }
    if required && text.is_empty() {
        return Err(format!("Missing {key}."));
    }
    Ok(text.to_owned())
}

/// The repository-relative files to stage; each passes `path_param` (no `..`, no `.git`).
fn paths_param(params: &Value) -> Result<Vec<String>> {
    let list = params.get("paths").and_then(Value::as_array).ok_or("Missing paths.")?;
    if list.is_empty() || list.len() > MAX_STAGE_PATHS {
        return Err(format!("Select 1 to {MAX_STAGE_PATHS} files."));
    }
    list.iter().map(|path| path_param(&json!({ "path": path }), "path")?.ok_or_else(|| "Invalid paths.".to_owned())).collect()
}

fn message_id_param(params: &Value) -> Result<i64> {
    params.get("messageId").and_then(Value::as_i64).filter(|id| *id > 0).ok_or_else(|| "Invalid messageId.".into())
}

#[path = "git_checkout.rs"]
mod checkout;
use checkout::*;

/// The [`Trust`] every workspace Git helper gets for this phone call: hooks run and the
/// checkout's config is read as the desktop reads it only while the host's "Full access for
/// remote tasks" switch is on (docs/remote-access.md, Round-9 gates).
fn trust_of(ctx: &Ctx<'_>) -> Trust {
    Trust::phone(ctx.full_access)
}

/// Staging runs the checkout's clean filters and a branch switch its smudge filters, so with the
/// switch off they refuse a repository whose own config is not all on the allowlist
/// (`workspace::refuse_repo_config_programs`). Commits, pushes, merges and pull requests check
/// the same inside `workspace` / `push_and_open_pull` whenever hooks are skipped.
/// `action` names the request in the refusal ("stage files", "switch branches").
async fn refuse_config_programs(root: &Path, trust: Trust, action: &'static str) -> Result<()> {
    if !trust.untrusted() {
        return Ok(());
    }
    let root = root.to_owned();
    crate::blocking(move || crate::workspace::refuse_repo_config_programs_for(&root, action)).await
}

fn changed(ctx: &Ctx<'_>) {
    let _ = ctx.app.emit("sessions-changed", ());
}

/// A read-only Git call through `workspace::git_inspect`: hooks skipped and, with the switch
/// off, the checkout's filters, lazy fetches, credential helpers and askpass switched off.
fn git(root: &Path, args: &[&str], trust: Trust) -> Result<Option<String>> {
    let output = crate::workspace::git_inspect(root, args, 8192, GIT_TIMEOUT, trust)?;
    if !output.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&crate::workspace::checked(output)?.bytes).trim().to_owned()))
}

/// The branch's upstream and how far apart they are, or None without an upstream.
fn upstream(root: &Path, trust: Trust) -> Result<Option<(String, u64, u64)>> {
    let Some(name) = git(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], trust)?.filter(|name| !name.is_empty()) else { return Ok(None) };
    let counts = git(root, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"], trust)?.unwrap_or_default();
    let (ahead, behind) = parse_counts(&counts).unwrap_or((0, 0));
    Ok(Some((name, ahead, behind)))
}

fn parse_counts(text: &str) -> Option<(u64, u64)> {
    let mut parts = text.split_whitespace();
    let counts = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(counts)
}

/// Splits porcelain entries into staged, unstaged and untracked lists.
fn classify(files: Vec<crate::workspace::GitFile>) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let (mut staged, mut unstaged, mut untracked) = (Vec::new(), Vec::new(), Vec::new());
    for file in files {
        if file.index == "?" {
            untracked.push(json!(file.path));
            continue;
        }
        if file.index != " " && file.index != "!" {
            let mut entry = json!({"path": file.path, "status": file.index});
            if let (Some(orig), "R" | "C") = (&file.orig_path, file.index.as_str()) {
                // A staged rename's source: discarding the new path restores it.
                entry["origPath"] = json!(orig);
            }
            staged.push(entry);
        }
        if file.working != " " && file.working != "!" {
            unstaged.push(json!({"path": file.path, "status": file.working}));
        }
    }
    (staged, unstaged, untracked)
}

/// Every list cut to a third of the page budget; `truncated` says so.
fn fit_lists(lists: [&mut Vec<Value>; 3]) -> bool {
    let mut truncated = false;
    for list in lists {
        let before = list.len();
        super::super::host::fit_list(list, PAGE_BUDGET / 3 - 2048);
        truncated |= list.len() < before;
    }
    truncated
}

fn link_json(link: &crate::storage::TaskLink) -> Value {
    json!({"number": link.number, "url": link.url, "title": link.title, "state": link.state})
}

// ---- git.status ----

#[derive(Debug, PartialEq)]
struct Status {
    session_id: String,
}

impl Run for Status {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let task = workspace_task(&ctx.state(), &self.session_id).await?;
            let root = task_root(&ctx.state(), &self.session_id).await?;
            let running = running_for_status(&ctx.state(), &self.session_id).await?;
            let trust = trust_of(&ctx);
            let mut reply = crate::blocking(move || {
                let status = status_for(&root, trust)?;
                if !status.is_repo {
                    return Ok(json!({"isRepo": false, "branch": "", "upstream": null, "ahead": 0, "behind": 0, "staged": [], "unstaged": [], "untracked": [], "truncated": false}));
                }
                let upstream = upstream(&root, trust)?;
                let (mut staged, mut unstaged, mut untracked) = classify(status.files);
                let truncated = fit_lists([&mut staged, &mut unstaged, &mut untracked]);
                let (name, ahead, behind) = upstream.map_or((None, 0, 0), |(name, ahead, behind)| (Some(name), ahead, behind));
                Ok(json!({
                    "isRepo": true, "branch": status.branch, "upstream": name, "ahead": ahead, "behind": behind,
                    "staged": staged, "unstaged": unstaged, "untracked": untracked, "truncated": truncated,
                }))
            })
            .await?;
            reply["running"] = json!(running);
            reply["title"] = json!(task.title);
            reply["worktree"] = json!(task.worktree_path.is_some());
            reply["pull"] = task.pull_request.as_ref().map_or(Value::Null, link_json);
            Ok(reply)
        })
    }
}

/// The checkout's status for a phone (`workspace::git_status` with the phone's [`Trust`]).
fn status_for(root: &Path, trust: Trust) -> Result<crate::workspace::GitStatus> {
    crate::workspace::git_status(root, trust)
}

fn parse_status(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Status { session_id: session(params)? }))
}

// ---- git.stage ----

#[derive(Debug, PartialEq)]
struct Stage {
    session_id: String,
    /// None: every file that can move the requested way.
    paths: Option<Vec<String>>,
    unstage: bool,
}

/// The files `git.stage {all}` moves: unstaged and untracked ones to stage, staged ones to unstage.
fn all_paths(files: Vec<crate::workspace::GitFile>, unstage: bool) -> Vec<String> {
    let mut paths: Vec<String> = files
        .into_iter()
        .filter(|file| if unstage { file.index != " " && file.index != "?" && file.index != "!" } else { file.index == "?" || (file.working != " " && file.working != "!") })
        .map(|file| file.path)
        .collect();
    paths.dedup();
    paths
}

impl Run for Stage {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move { self.stage(&ctx.state(), trust_of(&ctx)).await })
    }
}

impl Stage {
    async fn stage(self, state: &crate::AppState, trust: Trust) -> Result<Value> {
        let budget = ExitBudget::new();
        let root = task_root(state, &self.session_id).await?;
        refuse_running_here_within(state, &root, &budget).await?;
        // Ordered lane: never queue behind a background commit or push.
        let (checkout, reservation, root) =
            lock_and_reserve_current_task_checkout_within(state, &self.session_id, CheckoutWait::Try, RUNNING, &budget)
                .await?;
        // Before any status too: listing the files to stage can run the checkout's filters.
        refuse_config_programs(&root, trust, "stage files").await?;
        crate::blocking(move || {
            let _checkout = checkout;
            let _reservation = reservation;
            let Some(paths) = self.paths else {
                let (count, skipped) = stage_all_in(&root, self.unstage, trust)?;
                return Ok(json!({"count": count, "skipped": skipped}));
            };
            let count = paths.len();
            crate::workspace::git_stage(&root, paths, !self.unstage, trust)?;
            Ok(json!({"count": count}))
        })
        .await
    }
}

/// `git.stage {all}`: every file that can move, without the folder and gitlink rows Git
/// cannot stage one file at a time (counted as skipped), in chunks. Answers (moved, skipped).
fn stage_all_in(root: &Path, unstage: bool, trust: Trust) -> Result<(usize, usize)> {
    let listed = all_paths(crate::workspace::git_status_all(root, trust)?.files, unstage);
    let (paths, skipped) = crate::workspace::folder_free(root, listed);
    // Never a hard link into Git: the whole call is refused, naming the file.
    if !unstage {
        refuse_linked_in_all(root, &paths)?;
    }
    if paths.is_empty() {
        return Ok((0, skipped));
    }
    let count = paths.len();
    crate::workspace::git_stage_all(root, paths, !unstage, trust)?;
    Ok((count, skipped))
}

/// Refuses a `git.stage {all}` that would stage a hard-linked file, naming it
/// (`workspace::git_stage` refuses named ones with `HARD_LINK_REFUSED`).
fn refuse_linked_in_all(root: &Path, paths: &[String]) -> Result<()> {
    match paths.iter().find(|path| crate::workspace::hard_linked(&root.join(path))) {
        Some(path) => Err(crate::workspace::hard_link_refused_named(path, "stage")),
        None => Ok(()),
    }
}

fn parse_stage(params: &Value) -> Result<Box<dyn Run>> {
    let all = bool_param(params, "all")?;
    let paths = match (all, params.get("paths").filter(|value| !value.is_null())) {
        (true, None) => None,
        (false, Some(_)) => Some(paths_param(params)?),
        (true, Some(_)) => return Err("Use paths or all, not both.".into()),
        (false, None) => return Err("Missing paths.".into()),
    };
    Ok(Box::new(Stage { session_id: session(params)?, paths, unstage: bool_param(params, "unstage")? }))
}

// ---- git.discard ----

/// `git.discard { sessionId, paths, skipFolders? }`: restores tracked files from HEAD and deletes
/// the untracked files it names (`workspace::git_discard`). Idempotent: a retry finds nothing left
/// to discard. `skipFolders` (Discard all) leaves folder and gitlink rows out, counted in
/// `skipped`, instead of refusing the batch; without it a named folder is refused.
#[derive(Debug, PartialEq)]
struct Discard {
    session_id: String,
    paths: Vec<String>,
    skip_folders: bool,
}

impl Run for Discard {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let task = workspace_task(&ctx.state(), &self.session_id).await?;
            allow_task_mode(&task.mode, None, ctx.full_access)?;
            let budget = ExitBudget::new();
            let root = task_root(&ctx.state(), &self.session_id).await?;
            // Any agent working in this checkout (another task sharing a main checkout too), as
            // `files.write` refuses.
            refuse_running_here_within(&ctx.state(), &root, &budget).await?;
            // Ordered lane: never queue behind a background commit or push.
            let (checkout, reservation, root) = lock_and_reserve_current_task_checkout_within(
                &ctx.state(),
                &self.session_id,
                CheckoutWait::Try,
                RUNNING,
                &budget,
            )
            .await?;
            let (paths, skip_folders, trust) = (self.paths, self.skip_folders, trust_of(&ctx));
            let (count, skipped) = crate::blocking(move || {
                let _checkout = checkout;
                let _reservation = reservation;
                discard_batch_in(&root, paths, skip_folders, trust)
            })
            .await?;
            changed(&ctx);
            Ok(json!({"count": count, "skipped": skipped}))
        })
    }
}

/// The phone's discard, always through the change gate with the phone's [`Trust`].
fn discard_in(root: &Path, paths: Vec<String>, trust: Trust) -> Result<usize> {
    crate::workspace::git_discard(root, paths, trust)
}

/// [`discard_in`], first leaving folder and gitlink rows out when `skip_folders`. Answers
/// (discarded, skipped).
fn discard_batch_in(root: &Path, paths: Vec<String>, skip_folders: bool, trust: Trust) -> Result<(usize, usize)> {
    let (paths, skipped) = if skip_folders { crate::workspace::folder_free(root, paths) } else { (paths, 0) };
    if paths.is_empty() {
        return Ok((0, skipped));
    }
    Ok((discard_in(root, paths, trust)?, skipped))
}

fn parse_discard(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Discard { session_id: session(params)?, paths: paths_param(params)?, skip_folders: bool_param(params, "skipFolders")? }))
}

// ---- git.commit ----

#[derive(Debug, PartialEq)]
struct Commit {
    session_id: String,
    message: String,
    push: bool,
    /// A retry with the same id answers the first commit (`once_per_action`).
    send_id: Option<String>,
}

impl Run for Commit {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (send_id, target) = (self.send_id.clone(), self.session_id.clone());
            let committed = async {
                let reply = commit(&ctx.state(), trust_of(&ctx), *self).await?;
                changed(&ctx);
                Ok(reply)
            };
            super::once_per_action(ctx.from, "git.commit", &target, send_id.as_deref(), committed).await
        })
    }
}

/// `git.commit` itself (the caller announces the change).
async fn commit(state: &crate::AppState, trust: Trust, this: Commit) -> Result<Value> {
    let budget = ExitBudget::new();
    let root = task_root(state, &this.session_id).await?;
    // Any agent working in this checkout (another task sharing a main checkout too).
    refuse_running_here_within(state, &root, &budget).await?;
    let (checkout, reservation, root) =
        lock_and_reserve_current_task_checkout_within(state, &this.session_id, CheckoutWait::Wait, RUNNING, &budget)
            .await?;
    let message = this.message;
    let push = this.push;
    let (output, pushed) = crate::blocking(move || {
        let _checkout = checkout;
        let _reservation = reservation;
        let output = crate::workspace::git_commit(&root, message, trust)?;
        // The commit stands even when the push fails; the phone shows both.
        let pushed = push.then(|| crate::workspace::git_push(&root, trust));
        Ok((output, pushed))
    })
    .await?;
    let mut reply = json!({"output": super::bounded_text(&output, 4096), "pushed": false});
    match pushed {
        Some(Ok(pushed)) => {
            // The pull's "ahead" and checks are stale now: the Pull screen reads it again.
            super::invalidate_pull_cache(&this.session_id);
            reply["pushed"] = json!(true);
            reply["pushOutput"] = json!(super::bounded_text(&pushed, 4096));
        }
        Some(Err(error)) => reply["pushError"] = json!(error),
        None => {}
    }
    Ok(reply)
}

fn parse_commit(params: &Value) -> Result<Box<dyn Run>> {
    let message = bounded_param(params, "message", MAX_COMMIT_MESSAGE, true).map_err(|_| "Write a commit message (up to 16 KB).".to_owned())?;
    Ok(Box::new(Commit { session_id: session(params)?, message, push: bool_param(params, "push")?, send_id: super::send_id_param(params)? }))
}

// ---- git.push ----

#[derive(Debug, PartialEq)]
struct Push {
    session_id: String,
}

impl Run for Push {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let output = self.push(&ctx.state(), trust_of(&ctx)).await?;
            super::invalidate_pull_cache(&self.session_id);
            changed(&ctx);
            Ok(json!({"output": super::bounded_text(&output, 4096)}))
        })
    }
}

impl Push {
    async fn push(&self, state: &crate::AppState, trust: Trust) -> Result<String> {
        let budget = ExitBudget::new();
        let root = task_root(state, &self.session_id).await?;
        refuse_running_here_within(state, &root, &budget).await?;
        let (checkout, reservation, root) =
            lock_and_reserve_current_task_checkout_within(state, &self.session_id, CheckoutWait::Wait, RUNNING, &budget)
                .await?;
        crate::blocking(move || {
            let _checkout = checkout;
            let _reservation = reservation;
            crate::workspace::git_push(&root, trust)
        })
        .await
    }
}

fn parse_push(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Push { session_id: session(params)? }))
}

// ---- git.branches / git.switchBranch ----

#[derive(Debug, PartialEq)]
struct Branches {
    session_id: String,
}

fn branches_reply(list: crate::workspace::BranchList, worktree: bool, running: bool) -> Result<Value> {
    let mut reply = serde_json::to_value(list).map_err(|e| e.to_string())?;
    reply["worktree"] = json!(worktree);
    reply["running"] = json!(running);
    Ok(reply)
}

impl Run for Branches {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let task = workspace_task(&ctx.state(), &self.session_id).await?;
            let running = is_running(&ctx, &self.session_id)?;
            let list = crate::task_branches(&ctx.state(), &task.project_id, Some(&self.session_id), trust_of(&ctx)).await?;
            branches_reply(list, task.worktree_path.is_some(), running)
        })
    }
}

fn parse_branches(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Branches { session_id: session(params)? }))
}

#[derive(Debug, PartialEq)]
struct SwitchBranch {
    session_id: String,
    branch: String,
}

impl Run for SwitchBranch {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let list = self.switch(&ctx.state(), trust_of(&ctx), crate::workspace::git_switch).await?;
            changed(&ctx);
            branches_reply(list, false, false)
        })
    }
}

impl SwitchBranch {
    async fn switch(
        self,
        state: &crate::AppState,
        trust: Trust,
        switch: impl FnOnce(&Path, &str, Trust) -> Result<crate::workspace::BranchList> + Send + 'static,
    ) -> Result<crate::workspace::BranchList> {
        let budget = ExitBudget::new();
        let root = task_root(state, &self.session_id).await?;
        refuse_running_here_within(state, &root, &budget).await?;
        // Ordered lane: never queue behind a background commit, push or merge.
        let (checkout, reservation, root) =
            lock_and_reserve_current_task_checkout_within(state, &self.session_id, CheckoutWait::Try, RUNNING, &budget)
                .await?;
        let task = workspace_task(state, &self.session_id).await?;
        // A checkout runs the repository's smudge filters.
        refuse_config_programs(&root, trust, "switch branches").await?;
        if task.worktree_path.is_some() {
            return Err("This task works in its own worktree; its branch stays as it is.".into());
        }
        crate::providers::end_lingering_in_checkout(&root).await;
        crate::providers::quiesce_spares_in_checkout(&root).await?;
        crate::checkout_busy::ensure_checkouts_idle(state, std::slice::from_ref(&root), RUNNING).await?;
        crate::blocking(move || {
            let _checkout = checkout;
            let _reservation = reservation;
            switch(&root, &self.branch, trust)
        }).await
    }
}

fn parse_switch(params: &Value) -> Result<Box<dyn Run>> {
    let branch = branch_param(params, "branch")?.ok_or("Missing branch.")?;
    Ok(Box::new(SwitchBranch { session_id: session(params)?, branch }))
}

// ---- worktree.* ----

#[derive(Debug, PartialEq)]
struct WorktreeStatus {
    session_id: String,
}

impl Run for WorktreeStatus {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let task = workspace_task(&ctx.state(), &self.session_id).await?;
            if task.worktree_path.is_none() {
                return Ok(json!({"worktree": false}));
            }
            let running = is_running(&ctx, &self.session_id)?;
            let status = crate::task_worktree_status(&ctx.state(), self.session_id, trust_of(&ctx)).await?;
            let mut reply = serde_json::to_value(status).map_err(|e| e.to_string())?;
            reply["worktree"] = json!(true);
            reply["running"] = json!(running);
            Ok(reply)
        })
    }
}

fn parse_worktree_status(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(WorktreeStatus { session_id: session(params)? }))
}

#[derive(Debug, PartialEq)]
struct WorktreeMerge {
    session_id: String,
}

impl Run for WorktreeMerge {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            workspace_task(&ctx.state(), &self.session_id).await?;
            crate::refuse_worktree_merge_busy(&ctx.state(), &self.session_id).await?;
            let _checkout = lock_current_worktree_checkouts(&ctx.state(), &self.session_id).await?;
            // Again under the lock: an agent or background exit may have started while this call waited for it.
            crate::refuse_worktree_merge_busy(&ctx.state(), &self.session_id).await?;
            // The desktop's merge_worktree, with hooks only while the switch is on.
            let merged = crate::merge_task_worktree(&ctx.state(), self.session_id, trust_of(&ctx)).await?;
            changed(&ctx);
            serde_json::to_value(merged).map_err(|e| e.to_string())
        })
    }
}

fn parse_worktree_merge(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(WorktreeMerge { session_id: session(params)? }))
}

#[derive(Debug, PartialEq)]
struct WorktreeRemove {
    session_id: String,
    delete_branch: bool,
}

impl Run for WorktreeRemove {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            workspace_task(&ctx.state(), &self.session_id).await?;
            crate::refuse_worktree_remove_busy(&ctx.state(), &self.session_id).await?;
            let _checkout = lock_current_worktree_checkouts(&ctx.state(), &self.session_id).await?;
            crate::refuse_worktree_remove_busy(&ctx.state(), &self.session_id).await?;
            // `worktree remove` runs a status in the checkout and `branch -d` reads commits.
            let removed = crate::remove_task_worktree(&ctx.state(), self.session_id, self.delete_branch, trust_of(&ctx)).await?;
            changed(&ctx);
            serde_json::to_value(removed).map_err(|e| e.to_string())
        })
    }
}

fn parse_worktree_remove(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(WorktreeRemove { session_id: session(params)?, delete_branch: bool_param(params, "deleteBranch")? }))
}

/// `worktree.create`: gives a task that uses the main checkout its own worktree. An unstarted
/// task moves into it (the desktop's `attach_worktree`); one that already has a conversation
/// gets a new task in the worktree with its harness and model (`create_worktree`). The reply
/// names the task that now owns the worktree and whether it is the same one.
#[derive(Debug, PartialEq)]
struct WorktreeCreate {
    session_id: String,
    branch: Option<String>,
    /// A retry with the same id answers the first worktree instead of making another.
    send_id: Option<String>,
}

/// A branch suggestion from the task's issue or title, as the desktop's `suggestBranch`:
/// whole lowercase words joined by hyphens, up to 40 characters; `task-<id>` when none.
fn suggested_branch(task: &crate::storage::Session) -> String {
    let source = match &task.issue {
        Some(issue) => format!("{} {}", issue.number, issue.title),
        None if task.title != "New conversation" => task.title.clone(),
        None => String::new(),
    };
    let lower = source.to_lowercase();
    let words = lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let mut slug = String::new();
    for word in words {
        if slug.is_empty() {
            slug = word.chars().take(40).collect();
        } else if slug.len() + 1 + word.len() > 40 {
            break;
        } else {
            slug = format!("{slug}-{word}");
        }
    }
    if slug.is_empty() {
        let short: String = task.id.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        format!("task-{short}")
    } else {
        slug
    }
}

/// Moves `session_id` into a new worktree when it has not started, else creates a worktree
/// task from it. Blocking; the caller holds the project's checkout lock.
fn create_task_worktree(
    store: &Arc<StdMutex<crate::storage::Store>>,
    session_id: &str,
    root: &Path,
    branch: &str,
    trust: Trust,
) -> Result<(crate::storage::Session, bool)> {
    let (source, attach) = {
        let store = store.lock().map_err(|e| e.to_string())?;
        let source = workspace_session_from(&store, session_id)?;
        if source.worktree_path.is_some() {
            return Err("This task already has a worktree.".into());
        }
        if store.workspace_root(&source.project_id, None)? != root {
            return Err(CHECKOUT_BUSY.into());
        }
        let attach = store.worktree_attachable(session_id)?;
        (source, attach)
    };
    // `git worktree add` never runs hooks here, but its checkout runs the repository's filters
    // (and a submodule's own config).
    crate::workspace::refuse_untrusted_programs_for(root, trust, "create a worktree")?;
    let worktree = crate::workspace::create_worktree_for(root, branch, None, false, trust)?;
    let store = store.lock().map_err(|e| e.to_string())?;
    if attach {
        let task = store.attach_worktree(&source.id, &worktree.path, &worktree.branch).map_err(|error| format!("Worktree created at {}, but the task could not be updated: {error}", worktree.path.display()))?;
        return Ok((task, true));
    }
    let transaction = store.db.unchecked_transaction().map_err(|e| e.to_string())?;
    let created = (|| {
        let mut source = source.clone();
        source.mode = crate::storage::DEFAULT_PERMISSION_MODE.into();
        let task = store.create_worktree_session_on(&source, &worktree.path, Some(&worktree.branch))?;
        // The default team's workers run in full access: only with the switch, as task.start.
        if !trust.untrusted() {
            crate::architect::profiles::apply_default(&store, &task.id)?;
        }
        store.session(&task.id)
    })()
    .map_err(|error| format!("Worktree created at {}, but the task could not be saved: {error}", worktree.path.display()))?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok((created, false))
}

impl Run for WorktreeCreate {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (send_id, target) = (self.send_id.clone(), self.session_id.clone());
            let created = async {
                let reply = create_worktree(&ctx.state(), trust_of(&ctx), *self).await?;
                changed(&ctx);
                Ok(reply)
            };
            super::once_per_action(ctx.from, "worktree.create", &target, send_id.as_deref(), created).await
        })
    }
}

/// `worktree.create` itself (the caller announces the change).
async fn create_worktree(state: &crate::AppState, trust: Trust, this: WorktreeCreate) -> Result<Value> {
    let task = workspace_task(state, &this.session_id).await?;
    if task.worktree_path.is_some() {
        return Err("This task already has a worktree.".into());
    }
    let budget = ExitBudget::new();
    let root = task_root(state, &this.session_id).await?;
    refuse_worktree_create_busy_in_state_within(state, &this.session_id, &root, &budget).await?;
    // An eligible task uses the project checkout, so its task lock also locks the project.
    let (checkout, reservation, root) = lock_and_reserve_current_task_checkout_for(
        state,
        &this.session_id,
        Some(&this.session_id),
        CheckoutWait::Wait,
        WORKTREE_CREATE_BUSY,
        &budget,
    )
    .await?;
    let task = workspace_task(state, &this.session_id).await?;
    if task.worktree_path.is_some() {
        return Err("This task already has a worktree.".into());
    }
    while let Some(blocker) = session_blocker_in_state(state, &this.session_id)? {
        if blocker != crate::checkout_busy::Blocker::Exiting {
            refuse_blocked_with(Some(blocker), WORKTREE_CREATE_BUSY)?;
        }
        await_exits_here_for(state, &root, Some(&this.session_id), &budget).await?;
    }
    let branch = this.branch.unwrap_or_else(|| suggested_branch(&task));
    let (store, session_id) = (state.store.clone(), this.session_id);
    let created = crate::blocking(move || {
        let _checkout = checkout;
        let _reservation = reservation;
        create_task_worktree(&store, &session_id, &root, &branch, trust)
    })
    .await;
    // As on the desktop: a new worktree changes which folders the skill switches resolve to.
    crate::skill_manager::projects_changed();
    let (saved, moved) = created?;
    // No `path`: the phone never reads it, and an absolute path names the user (Round 20).
    Ok(json!({ "sessionId": saved.id, "moved": moved, "branch": saved.worktree_branch }))
}

fn parse_worktree_create(params: &Value) -> Result<Box<dyn Run>> {
    let branch = branch_param(params, "branch")?;
    if let Some(branch) = &branch {
        crate::workspace::worktree_branch_name(branch).map_err(|_| "Use a branch name with letters, numbers, hyphens, underscores and slashes.".to_owned())?;
    }
    Ok(Box::new(WorktreeCreate { session_id: session(params)?, branch, send_id: super::send_id_param(params)? }))
}

// ---- pull.create ----

#[derive(Debug, PartialEq)]
struct PullCreate {
    session_id: String,
    title: String,
    body: String,
    base: Option<String>,
    draft: bool,
    /// A retry with the same id answers the first pull request instead of opening another.
    send_id: Option<String>,
}

impl Run for PullCreate {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        Box::pin(async move {
            let (send_id, target) = (self.send_id.clone(), self.session_id.clone());
            super::once_per_action(ctx.from, "pull.create", &target, send_id.as_deref(), open_pull(ctx, *self)).await
        })
    }
}

/// `pull.create` itself.
async fn open_pull(ctx: Ctx<'_>, this: PullCreate) -> Result<Value> {
    let budget = ExitBudget::new();
    let root = task_root(&ctx.state(), &this.session_id).await?;
    // Any agent working in this checkout (another task sharing a main checkout too).
    refuse_running_here_within(&ctx.state(), &root, &budget).await?;
    // Opening a pull request pushes the task's branch from its checkout.
    let (checkout, reservation, root) = lock_and_reserve_current_task_checkout_within(
        &ctx.state(),
        &this.session_id,
        CheckoutWait::Wait,
        RUNNING,
        &budget,
    )
    .await?;
    let task = workspace_task(&ctx.state(), &this.session_id).await?;
    if task.pull_request.as_ref().is_some_and(|link| link.state == "open" || link.state == "draft") {
        return Err("This task already has an open pull request.".into());
    }
    let trust = trust_of(&ctx);
    let (pin_root, base, title, body, draft) = (root, this.base, this.title, this.body, this.draft);
    let link = crate::blocking(move || {
        let _checkout = checkout;
        let _reservation = reservation;
        let base = match base {
            Some(base) => base,
            None => {
                // Round 24: the default branch of the remote the pull request opens in (a fork's
                // `upstream`), else origin's as before.
                if let Some(base) = crate::workspace::pull_base_default(&pin_root, trust) {
                    base
                } else {
                    // Through the phone's trust: sorting branches reads commits a partial clone fetches lazily.
                    let list = crate::workspace::git_branches(&pin_root, trust)?;
                    Some(list.default_branch)
                        .filter(|base| !base.is_empty())
                        .ok_or("Choose a base branch.")?
                }
            }
        };
        // Opened in the project's `origin` (`--repo=…`, Round 21): refused before anything is pushed.
        crate::github::pull_create_repo(&pin_root, trust)?;
        crate::push_and_open_pull(&pin_root, &title, &body, &base, draft, trust)
    })
    .await?;
    let store = ctx.state().store.clone();
    let session_id = this.session_id;
    let saved = link.clone();
    crate::blocking(move || store.lock().map_err(|e| e.to_string())?.set_task_link(&session_id, "pull", Some(&saved)).map(|_| ())).await?;
    changed(&ctx);
    Ok(json!({"pull": link_json(&link), "note": null}))
}

fn parse_pull_create(params: &Value) -> Result<Box<dyn Run>> {
    let title = bounded_param(params, "title", MAX_PULL_TITLE * 4, true).map_err(|_| "Give the pull request a title of up to 256 characters.".to_owned())?;
    if title.chars().count() > MAX_PULL_TITLE {
        return Err("Give the pull request a title of up to 256 characters.".into());
    }
    let body = bounded_param(params, "body", MAX_PULL_BODY, false).map_err(|_| "Shorten the pull request description.".to_owned())?;
    Ok(Box::new(PullCreate { session_id: session(params)?, title, body, base: branch_param(params, "base")?, draft: bool_param(params, "draft")?, send_id: super::send_id_param(params)? }))
}

// ---- turn.summary / turn.diff ----

/// The turn change id recorded for a message of this task.
fn turn_change_id(store: &crate::storage::Store, session_id: &str, message_id: i64) -> Result<String> {
    use rusqlite::OptionalExtension;
    store
        .db
        .query_row("SELECT id FROM turn_changes WHERE message_id=?1 AND session_id=?2", rusqlite::params![message_id, session_id], |row| row.get(0))
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This message has no recorded changes.".into())
}

#[derive(Debug, PartialEq)]
struct TurnSummary {
    session_id: String,
    message_id: i64,
}

impl Run for TurnSummary {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        let store = ctx.state().store.clone();
        Box::pin(async move {
            crate::blocking(move || {
                let store = store.lock().map_err(|e| e.to_string())?;
                workspace_session_from(&store, &self.session_id)?;
                let id = turn_change_id(&store, &self.session_id, self.message_id)?;
                let summary = crate::turn_changes::summary(&store, &self.session_id, &id)?;
                let mut reply = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                fit_summary(&mut reply);
                Ok(reply)
            })
            .await
        })
    }
}

/// Cuts a summary's file list to the page budget and marks it truncated.
fn fit_summary(reply: &mut Value) {
    if let Some(files) = reply["files"].as_array_mut() {
        let before = files.len();
        super::super::host::fit_list(files, PAGE_BUDGET - 4096);
        if files.len() < before {
            reply["truncated"] = json!(true);
        }
    }
}

fn parse_turn_summary(params: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(TurnSummary { session_id: session(params)?, message_id: message_id_param(params)? }))
}

#[derive(Debug, PartialEq)]
struct TurnDiff {
    session_id: String,
    message_id: i64,
    path: String,
}

/// Cuts a turn diff's patch to [`TURN_PATCH_BUDGET`].
fn fit_patch(reply: &mut Value) {
    let Some(patch) = reply["patch"].as_str() else { return };
    if patch.len() > TURN_PATCH_BUDGET {
        reply["patch"] = json!(super::bounded_text(patch, TURN_PATCH_BUDGET));
        reply["truncated"] = json!(true);
    }
}

/// Refuses a turn diff of a secret file (by its path or, for a rename, its old path) to a
/// device below Full, as `files.read` does: by name, and (when the checkout is there) by
/// where a symlink at that path resolves, as `files::is_secret` does.
fn allow_secret_diff(root: Option<&Path>, paths: &[Option<&str>], full: bool) -> Result<()> {
    let secret = |path: &str| {
        super::files::is_secret_path(Path::new(path)) || root.is_some_and(|root| root.join(path).canonicalize().is_ok_and(|resolved| super::files::is_secret_path(&resolved)))
    };
    if !full && paths.iter().flatten().any(|path| secret(path)) {
        return Err(super::files::SECRET_REFUSED.into());
    }
    Ok(())
}

/// Refuses a turn diff captured from a hard-linked file (`turn_changes` kept no patch for it).
fn allow_captured(detail: &crate::turn_changes::TurnChangeDiff) -> Result<()> {
    if detail.hard_linked() {
        return Err(super::files::HARD_LINK_REFUSED.into());
    }
    Ok(())
}

/// Refuses a turn diff of a file that is hard-linked in the checkout now, for every device,
/// as `files.read` and `task.diff` do (Round 12; `workspace::hard_linked`).
fn allow_unlinked(root: &Path, paths: &[Option<&str>]) -> Result<()> {
    if paths.iter().flatten().any(|path| crate::workspace::hard_linked(&root.join(path))) {
        return Err(super::files::HARD_LINK_REFUSED.into());
    }
    Ok(())
}

impl Run for TurnDiff {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        let store = ctx.state().store.clone();
        let full = super::files::device_has_full(&ctx);
        Box::pin(async move {
            allow_secret_diff(None, &[Some(&self.path)], full)?;
            // A saved turn diff stays readable when its checkout is gone (nothing to link then).
            let root = task_root(&ctx.state(), &self.session_id).await.ok();
            crate::blocking(move || {
                let detail = {
                    let store = store.lock().map_err(|e| e.to_string())?;
                    workspace_session_from(&store, &self.session_id)?;
                    let id = turn_change_id(&store, &self.session_id, self.message_id)?;
                    crate::turn_changes::detail(&store, &self.session_id, &id, &self.path)?
                };
                if let Some(root) = &root {
                    // Round 22: a project rooted at the home folder (or above) is Full-only.
                    super::files::allow_root(root, full)?;
                }
                allow_captured(&detail)?;
                allow_secret_diff(root.as_deref(), &[Some(&detail.path), detail.old_path.as_deref()], full)?;
                if let Some(root) = &root {
                    allow_unlinked(root, &[Some(&detail.path), detail.old_path.as_deref()])?;
                }
                let mut reply = serde_json::to_value(detail).map_err(|e| e.to_string())?;
                fit_patch(&mut reply);
                Ok(reply)
            })
            .await
        })
    }
}

fn parse_turn_diff(params: &Value) -> Result<Box<dyn Run>> {
    let path = path_param(params, "path")?.ok_or("Missing path.")?;
    Ok(Box::new(TurnDiff { session_id: session(params)?, message_id: message_id_param(params)?, path }))
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod checks_and_hurry_tests;

#[cfg(test)]
#[path = "git_source_tests.rs"]
mod tests;
