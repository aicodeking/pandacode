//! PandaConnect methods that sign this computer's own Claude Code, Codex and GitHub CLI (`gh`) in
//! from another computer (its Settings → Connections → Remote access → Agent sign-in), so a server
//! never needs a terminal for it: `agents.signIn.status` (read) and `agents.signIn.start`, `.code`,
//! `.cancel` and `.signOut` (GitHub only).
//!
//! GitHub signs in with gh's device flow (`gh auth login --web`, which prints a one-time code and
//! GitHub's device page when it has no terminal), as the OS user PandaCode runs as, the one whose
//! `gh repo clone` a remote start runs; then `gh auth setup-git`. Its status is `gh auth status`,
//! of which only the account's login is kept.
//!
//! All of them are Full only (no entry in `grants.rs`'s lists): a sign-in writes the credentials
//! every agent here uses. They are deliberately not gated on the host's "Full access for remote
//! tasks" switch (not in `SWITCH_METHODS`): that switch limits what remote *tasks* may do without
//! approvals (shells, scripts, file writes, no-approval modes), while a sign-in runs no agent and
//! no project code, only the harness's own login, whose result the caller sees as a state. The
//! opt-in is the Full grant itself, given on this computer (its Settings, the desktop menu or
//! `panda-connect grant … full`; on a PandaOS server that already takes root); a computer that
//! doesn't want this grants Control instead.
//!
//! The login is account_sign_in.rs's, run for the harness's own setup (the one tasks launch
//! without a pool account) with the saved provider environment. PandaCode opens no browser here;
//! the caller polls `agents.signIn.status` and opens the link in its own. Codex signs in with its
//! device-code flow (`codex login --device-auth`): its default flow waits on a localhost callback
//! here, which the caller's browser cannot reach. Claude Code's page shows a code the caller
//! passes back with `agents.signIn.code`. Replies carry only the login state, the sign-in state,
//! the allowlisted link, Codex's one-time code and fixed reasons; the CLI's other output and the
//! saved credentials stay here.
mod handlers;
pub(crate) use handlers::METHODS;
// The relay-path tests drive shell-script CLIs, so they run on unix only.
#[cfg(all(test, unix))]
use handlers::{parse_call, serve, Host};
#[cfg(test)]
use super::{Access, Run};
use crate::account_sign_in::{drive_cli, prepare, Cli, valid_code, Control, Failure, Seen, CANCELLED, REMOTE, DEVICE_AUTH_OFF, TIMED_OUT, TIMEOUT};
use crate::Result;
use serde::Serialize;
use serde_json::{json, Value};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::{collections::BTreeMap, sync::Mutex, time::Duration};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// Harnesses that can be signed in from another computer, with their names.
const AGENTS: [(&str, &str); 3] = [("claude", "Claude Code"), ("codex", "Codex"), ("github", "GitHub")];
/// The GitHub host gh signs in to.
const GITHUB_HOST: &str = "github.com";
/// How long `gh auth setup-git` may take (it runs in the sign-in's own task, not a reply).
const GH_WAIT: Duration = Duration::from_secs(20);
/// How long one harness's status check may take in a reply (`gh auth status` asks GitHub's API):
/// the checks run at once, so a reply waits at most this, well under `client::TIMEOUT`.
pub(super) const STATUS_WAIT: Duration = Duration::from_secs(5);
/// How long a `gh auth status` answer is reused; a sign-in or sign-out asks afresh.
const GH_CACHE: Duration = Duration::from_secs(30);
/// How long an unknown `gh auth status` (timed out, failed) is reused, so polls from several
/// devices don't each start gh.
const GH_UNKNOWN_CACHE: Duration = Duration::from_secs(5);
/// Every gh call of a sign-out together (status, logout, a retried logout, status again): with the
/// reply's other status checks ([`STATUS_WAIT`]) a sign-out answers well within `client::TIMEOUT`.
const SIGN_OUT_BUDGET: Duration = Duration::from_secs(12);
/// GitHub signs in with a token in this computer's environment, which gh uses first.
const GITHUB_ENV: &str = "GitHub signs in on that computer with a token in its environment (GH_TOKEN or GITHUB_TOKEN). Remove it there to sign in or out from here.";
/// A sign-out while a GitHub sign-in runs.
const SIGNING_IN: &str = "GitHub is signing in on that computer. Wait for it to end or cancel it, then sign out.";
/// `agents.signIn.signOut` for anything but GitHub.
const ONLY_GITHUB_SIGN_OUT: &str = "Only GitHub can be signed out from another computer.";
/// `gh auth logout` failed.
const SIGN_OUT_FAILED: &str = "Could not sign GitHub out on that computer.";
/// A GitHub sign-in start, or a second sign-out, while a sign-out runs.
const SIGNING_OUT: &str = "GitHub is signing out on that computer. Wait for it to end, then try again.";
/// Shown with `needs-code` again when Claude Code refused a pasted code and waits for another.
const PASTE_AGAIN: &str = "Claude didn't accept that code. Paste the code again.";
/// A sign-in stopped because a watched device lost Full access or was re-keyed there.
const ACCESS_CHANGED: &str = "Device access on that computer changed, so the sign-in was stopped. Start it again if you still have Full access.";
/// A sign-in stopped because remote control was turned off there.
const HOSTING_OFF: &str = "Remote control was turned off on that computer, so the sign-in was stopped.";
/// Sign-ins stopped because this computer signed out of PandaCode Connect (or into another account).
pub(crate) const SIGNED_OUT: &str = "That computer signed out of PandaCode Connect, so the sign-in was stopped.";
/// The reasons above when the stop came only after the CLI had finished (exit 0): its login may
/// already be saved. PandaCode keeps no copy of the old credentials to put back (a known limit).
const ACCESS_CHANGED_SAVED: &str = "The sign-in on that computer was stopped because device access there changed, but it may already have been saved. Check that computer's sign-in state and sign out there if needed.";
const HOSTING_OFF_SAVED: &str = "The sign-in on that computer was stopped because remote control was turned off there, but it may already have been saved. Check that computer's sign-in state and sign out there if needed.";
const SIGNED_OUT_SAVED: &str = "The sign-in on that computer was stopped because it signed out of PandaCode Connect, but it may already have been saved. Check that computer's sign-in state and sign out there if needed.";
/// The CLI exited successfully, but the login check found nothing saved.
const NO_SAVED_LOGIN: &str = "The sign-in finished, but no saved login was found on that computer.";
/// A second code while the last one waits for Claude's answer.
const STILL_CHECKING: &str = "Claude Code is still checking the last code.";
/// How long a code waits for Claude's answer before another is taken: shorter than the other
/// computer's 15 s, after which it gives the code field back, since its clock starts first.
const CODE_ANSWER: Duration = Duration::from_secs(12);
/// A code or cancel for a run that is no longer the current one (another device's newer start).
const ALREADY_ENDED: &str = "That sign-in already ended.";
/// A code while Claude Code's sign-in isn't asking for one.
const NOT_WAITING: &str = "Claude Code isn't waiting for a code on that computer yet. Paste the code once its sign-in page shows one.";
/// A parameter that names neither harness.
const UNKNOWN_HARNESS: &str = "Sign-in from another computer is available for Claude Code, Codex and GitHub.";
/// A pasted code for GitHub.
const GITHUB_NO_CODE: &str = "GitHub takes no pasted code. Enter its one-time code on GitHub's device page.";
/// A pasted code for Codex.
const CODEX_NO_CODE: &str = "Only Claude Code takes a pasted code. Enter Codex's one-time code on its sign-in page.";
/// Longest device name in the log and notices.
const MAX_LABEL: usize = 64;
/// Every failure, for [`known_reason`].
const FAILURES: [Failure; 8] = [Failure::Rejected, Failure::DeviceAuthOff, Failure::InUse, Failure::Unfinished, Failure::CodeNotPassed, Failure::Cancelled, Failure::TimedOut, Failure::Outdated];
/// How often a running sign-in checks the devices with Full access and the hosting switch.
const GRANT_CHECK: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(3) };

/// A sign-in's progress as the caller sees it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    /// `starting`, `waiting`, `needs-code`, `done` or `failed`.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'static str>,
    /// Pasted codes the CLI refused while it kept waiting: a rise answers the caller's last code.
    #[serde(skip_serializing_if = "is_zero")]
    code_rejections: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Progress {
    fn state(state: &'static str) -> Self {
        Self { state, url: None, user_code: None, message: None, code_rejections: 0 }
    }

    /// A running sign-in as the CLI shows it.
    fn seen(seen: Seen<'_>) -> Self {
        let message = (seen.rejected > 0 && seen.state == "needs-code").then_some(PASTE_AGAIN);
        Self { state: seen.state, url: seen.url.map(Into::into), user_code: seen.user_code.map(Into::into), message, code_rejections: seen.rejected }
    }

    fn failed(message: &'static str) -> Self {
        Self { message: Some(message), ..Self::state("failed") }
    }
}

/// The last sign-in per harness.
struct Login {
    /// Which start this is: a sign-in that ends later leaves a newer one alone.
    run: u64,
    /// Set until the sign-in ends; closed once its CLI has exited.
    control: Option<UnboundedSender<Control>>,
    /// Why it was stopped (cancelled, access changed, signed out); the CLI may still be exiting. Its
    /// task keeps a copy, so the reason survives a newer start replacing this entry.
    stopped: Arc<OnceLock<&'static str>>,
    /// The CLI's process id, which leads its process group (killed when PandaCode quits).
    pid: Option<u32>,
    /// Its grants check ([`Hooks::check`]), also run at once by every agents call ([`check_all_now`]).
    check: Check,
    progress: Progress,
    /// The last code passed and Claude's refusal count then: until it answers (a refusal raises the
    /// count; done or failed ends the sign-in) or [`CODE_ANSWER`] passes, no other code is taken,
    /// so a refusal of one code is never counted against the next.
    awaiting: Option<(std::time::Instant, u32)>,
}

/// A running sign-in's grants check: why it must stop now, if it must.
type Check = Arc<Mutex<dyn FnMut() -> Option<&'static str> + Send>>;

fn run_check(check: &Mutex<dyn FnMut() -> Option<&'static str> + Send>) -> Option<&'static str> {
    (check.lock().unwrap_or_else(|e| e.into_inner()))()
}

impl Login {
    /// Its CLI runs and was not stopped: a start leaves it alone and a code goes to it.
    fn live(&self) -> bool {
        self.stopped.get().is_none() && self.running()
    }

    /// Its CLI has not exited yet.
    fn running(&self) -> bool {
        self.control.as_ref().is_some_and(|control| !control.is_closed())
    }

    /// Stops it with `reason`, which shows at once, unless it was stopped or its task has recorded
    /// how it ended. A stop after the CLI exited but before that still counts: its task then reports
    /// that the login may already be saved (a security stop) or done (a Cancel).
    fn stop(&mut self, reason: &'static str) {
        if self.stopped.get().is_some() || self.control.is_none() {
            return;
        }
        if let Some(control) = &self.control {
            let _ = control.send(Control::Cancel);
        }
        let _ = self.stopped.set(reason);
        self.progress = Progress::failed(reason);
    }
}

static LOGINS: Mutex<BTreeMap<&'static str, Login>> = Mutex::new(BTreeMap::new());
/// Run ids start at a random point in 1..=2^52, so a restarted host doesn't hand a caller an id it
/// saw before the restart; 2^52 more starts still fit under 2^53 - 1 (callers read a JavaScript number).
static NEXT_RUN: LazyLock<AtomicU64> = LazyLock::new(|| {
    use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
    AtomicU64::new(first_run(OsRng.next_u64()))
});

fn first_run(random: u64) -> u64 {
    random % (1 << 52) + 1
}

fn logins() -> std::sync::MutexGuard<'static, BTreeMap<&'static str, Login>> {
    LOGINS.lock().unwrap_or_else(|e| e.into_inner())
}

fn name_of(provider: &str) -> &'static str {
    AGENTS.iter().find(|(id, _)| *id == provider).map_or("The agent", |(_, name)| name)
}

/// The login command's arguments: Codex's device-code flow, Claude Code's subscription login.
fn login_args(provider: &str) -> &'static [&'static str] {
    match provider {
        "codex" => &["login", "--device-auth"],
        // Without a terminal gh prints its one-time code and device page instead of opening a browser.
        "github" => &["auth", "login", "--hostname", GITHUB_HOST, "--git-protocol", "https", "--web"],
        _ => &["auth", "login", "--claudeai"],
    }
}

/// `gh` with `args`, as PandaCode runs it for a remote start (start.rs, `github::gh_env`).
/// `None` when gh isn't installed.
fn gh(args: &[&str]) -> Option<tokio::process::Command> {
    #[cfg(test)]
    let path = FAKE_GH.lock().unwrap_or_else(|e| e.into_inner()).clone().or_else(|| crate::providers::tool_path("gh"))?;
    #[cfg(not(test))]
    let path = crate::providers::tool_path("gh")?;
    let mut command = tokio::process::Command::new(path);
    command.args(args);
    crate::github::gh_env(command.as_std_mut());
    crate::child_env::sanitize(&mut command);
    Some(command)
}

/// Test seam: the gh [`gh`] runs instead of the one on PATH (a fake script). Setting PATH itself
/// would reach every other test running in this process.
#[cfg(test)]
pub(super) static FAKE_GH: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Runs `gh args` to the end with nothing on stdin, bounded by `wait`: its exit status and its
/// output (stdout then stderr), `None` when it couldn't run or took too long.
async fn gh_output(args: &[&str], wait: Duration) -> Option<(bool, String)> {
    let mut command = gh(args)?;
    command.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(wait, command.output()).await.ok()?.ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    Some((output.status.success(), crate::account_sign_in::strip_ansi(&text)))
}

/// gh signs in with a token from its environment first (`GH_TOKEN`, then `GITHUB_TOKEN`), and then
/// refuses `gh auth login` and `logout`: whether `var` (the process environment) has one.
fn github_env_token(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    ["GH_TOKEN", "GITHUB_TOKEN"].iter().any(|name| var(name).is_some_and(|value| !value.is_empty()))
}

/// The kept `gh auth status` answer and its generation, bumped by a finished sign-in or sign-out:
/// a status read stores its answer only if no bump came while it ran, so a slow read started
/// before a sign-out never puts the old state back.
struct GithubCache {
    generation: u64,
    kept: Option<(std::time::Instant, GithubState)>,
}
static GITHUB_STATUS: Mutex<GithubCache> = Mutex::new(GithubCache { generation: 0, kept: None });
type GithubState = (Option<bool>, Option<String>);

fn github_cache() -> std::sync::MutexGuard<'static, GithubCache> {
    GITHUB_STATUS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Until when `state` is reused: an unknown one only briefly.
fn kept_until(state: &GithubState) -> std::time::Instant {
    std::time::Instant::now() + if state.0.is_some() { GH_CACHE } else { GH_UNKNOWN_CACHE }
}

/// `gh auth status` read within `wait`: its state, and whether gh printed the 2.40+ format
/// (`Active account:`), whose `logout` takes `--user`. `None` when gh didn't answer.
async fn read_github_status(wait: Duration) -> Option<(GithubState, bool)> {
    let (ok, text) = gh_output(&["auth", "status", "--hostname", GITHUB_HOST], wait).await?;
    Some((crate::github::auth_status(ok, &text), text.contains("Active account:")))
}

/// GitHub's sign-in here, as `github::auth_status` reads `gh auth status`, asked afresh (and kept
/// for [`cached_github_status`] unless a sign-in or sign-out finished meanwhile). `None` when gh
/// didn't answer within [`STATUS_WAIT`].
async fn github_status() -> GithubState {
    let generation = github_cache().generation;
    let state = read_github_status(STATUS_WAIT).await.map_or((None, None), |(state, _)| state);
    let mut cache = github_cache();
    if cache.generation == generation {
        cache.kept = Some((kept_until(&state), state.clone()));
    }
    state
}

/// [`github_status`], or its kept answer.
async fn cached_github_status() -> GithubState {
    let kept = github_cache().kept.clone().filter(|(until, _)| std::time::Instant::now() < *until);
    match kept {
        Some((_, state)) => state,
        None => github_status().await,
    }
}

/// After a sign-in or sign-out finished: reads in flight keep nothing; `state`, when known, is kept.
fn bump_github_status(state: Option<GithubState>) {
    let mut cache = github_cache();
    cache.generation += 1;
    cache.kept = state.filter(|state| state.0.is_some()).map(|state| (kept_until(&state), state));
}

/// Set for the whole of a GitHub sign-out; changed only under the `logins()` lock, where a GitHub
/// sign-in start checks it, so the two never overlap.
static GITHUB_SIGNING_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Holds [`GITHUB_SIGNING_OUT`] until dropped.
pub(super) struct SignOutHold(());

impl SignOutHold {
    /// Refused while a GitHub sign-in is still running (until its task recorded how it ended:
    /// its CLI, its check or `setup-git` may still run) or another sign-out holds it.
    pub(super) fn take() -> Result<Self> {
        let logins = logins();
        if logins.get("github").is_some_and(|login| login.control.is_some()) {
            return Err(SIGNING_IN.into());
        }
        if GITHUB_SIGNING_OUT.swap(true, Ordering::SeqCst) {
            return Err(SIGNING_OUT.into());
        }
        Ok(SignOutHold(()))
    }
}

impl Drop for SignOutHold {
    fn drop(&mut self) {
        let _logins = logins();
        GITHUB_SIGNING_OUT.store(false, Ordering::SeqCst);
    }
}

/// The error when gh, after logging the active account out, switched to another one.
fn still_signed_in(account: Option<&str>) -> String {
    format!("GitHub on that computer is now signed in as {}. Press Sign out again to remove it too.", account.unwrap_or("another account"))
}

/// After a GitHub sign-in: git uses gh's login for github.com too (`gh auth setup-git`), so agents
/// can push. A failure only goes to the log: gh's own clones work without it.
async fn setup_git() {
    if !matches!(gh_output(&["auth", "setup-git", "--hostname", GITHUB_HOST], GH_WAIT).await, Some((true, _))) {
        eprintln!("agents.signIn: gh auth setup-git did not finish; git may still ask for GitHub credentials.");
    }
}

/// Signs gh's active github.com account out here, from a fresh status (never the kept one). gh 2.40+
/// (its status shows `Active account:`) is told the account (`--user`); an older gh refusing the
/// flag is asked again without it. Already signed out is done. If gh then switched to another
/// account, says so. The status after the logout is kept for the reply. Its output stays here.
/// `admit` checks the caller's access again right before the logout.
async fn github_sign_out(admit: impl Fn() -> Result<()>) -> Result<()> {
    let deadline = tokio::time::Instant::now() + SIGN_OUT_BUDGET;
    let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
    let before = read_github_status(left()).await;
    if let Some(((Some(false), _), _)) = &before {
        bump_github_status(before.map(|(state, _)| state));
        return Ok(());
    }
    admit()?;
    let mut args = vec!["auth", "logout", "--hostname", GITHUB_HOST];
    if let Some(((_, Some(account)), true)) = &before {
        args.extend(["--user", account.as_str()]);
    }
    let mut out = gh_output(&args, left()).await;
    if args.len() > 4 && matches!(&out, Some((false, text)) if text.contains("unknown flag")) {
        out = gh_output(&args[..4], left()).await;
    }
    let logged_out = matches!(&out, Some((true, _))) || matches!(&out, Some((false, text)) if text.contains("not logged in"));
    if !logged_out {
        bump_github_status(None);
        return Err(SIGN_OUT_FAILED.into());
    }
    let after = read_github_status(left()).await.map(|(state, _)| state);
    bump_github_status(after.clone());
    match after {
        Some((Some(true), account)) => Err(still_signed_in(account.as_deref())),
        _ => Ok(()),
    }
}

/// A security stop (`reason`) that won only after the CLI had finished: the login may be saved.
fn saved_after(reason: &'static str) -> &'static str {
    match reason {
        r if r == ACCESS_CHANGED => ACCESS_CHANGED_SAVED,
        r if r == HOSTING_OFF => HOSTING_OFF_SAVED,
        r if r == SIGNED_OUT => SIGNED_OUT_SAVED,
        other => other,
    }
}

/// Whether `text` is a reason a sign-in's `message` can carry: the other computer
/// (`agent_login.rs`) passes on only these, so a host can't put words of its own on screen there.
pub(crate) fn known_reason(text: &str) -> bool {
    [PASTE_AGAIN, ACCESS_CHANGED, HOSTING_OFF, SIGNED_OUT, ACCESS_CHANGED_SAVED, HOSTING_OFF_SAVED, SIGNED_OUT_SAVED, NO_SAVED_LOGIN].contains(&text)
        || AGENTS.iter().any(|(provider, _)| FAILURES.iter().any(|failure| remote_reason(provider, *failure) == text))
}

fn not_installed(name: &str) -> String {
    format!("{name} is not installed on that computer.")
}

fn still_ending(name: &str) -> String {
    format!("{name} is still ending its last sign-in on that computer. Try again in a moment.")
}

fn could_not_start(name: &str) -> String {
    format!("Could not start {name} on that computer.")
}

fn not_signing_in(name: &str) -> String {
    format!("{name} isn't signing in on that computer any more. Start the sign-in again.")
}

/// Whether `text` is an error these methods answer with (`agent_login.rs` shows only these, the
/// grant refusals and this computer's own transport errors; anything else as a generic line).
pub(crate) fn known_error(text: &str) -> bool {
    [ALREADY_ENDED, NOT_WAITING, STILL_CHECKING, UNKNOWN_HARNESS, CODEX_NO_CODE, GITHUB_NO_CODE, ONLY_GITHUB_SIGN_OUT, SIGN_OUT_FAILED, GITHUB_ENV, SIGNING_IN, SIGNING_OUT, crate::account_sign_in::BAD_CODE].contains(&text)
        || still_signed_in_login(text).is_some()
        || AGENTS.iter().any(|(_, name)| [not_installed(name), still_ending(name), could_not_start(name), not_signing_in(name)].iter().any(|known| known == text))
}

/// The login a [`still_signed_in`] error names, when `text` is one: only a login-shaped name.
fn still_signed_in_login(text: &str) -> Option<&str> {
    let login = text.strip_prefix("GitHub on that computer is now signed in as ")?.strip_suffix(". Press Sign out again to remove it too.")?;
    let shaped = (1..=39).contains(&login.len()) && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !login.starts_with('-');
    (shaped || login == "another account").then_some(login)
}

/// A device name from the relay as the log and notices show it: one line, without control or
/// direction-changing characters, at most [`MAX_LABEL`] characters, so it can't forge a log line.
fn safe_label(label: &str) -> String {
    let flat = crate::remote::agent_login::flat(label);
    match flat.chars().count() {
        0 => "another computer".into(),
        n if n > MAX_LABEL => format!("{}…", flat.chars().take(MAX_LABEL - 1).collect::<String>()),
        _ => flat,
    }
}

/// A failed sign-in's reason as the other computer shows it: nothing to run in a terminal here.
fn remote_reason(provider: &str, failure: Failure) -> &'static str {
    match failure {
        Failure::Rejected if provider == "claude" => "Claude didn't accept that code. Start again and paste the new code.",
        Failure::Rejected => "The sign-in wasn't accepted. Start again to get a new code.",
        Failure::DeviceAuthOff => DEVICE_AUTH_OFF,
        Failure::InUse => "Another sign-in is already running on that computer. Wait for it to end, then start again.",
        Failure::Unfinished => "The sign-in didn't finish. Start it again.",
        Failure::CodeNotPassed => "Could not pass the code to the sign-in. Start it again.",
        Failure::Cancelled => CANCELLED,
        Failure::TimedOut => TIMED_OUT,
        Failure::Outdated if provider == "github" => "Update the GitHub CLI (gh) on that computer (on PandaOS: `sudo panda-update run`), then try again.",
        Failure::Outdated if provider == "codex" => "Update Codex on that computer (on PandaOS: `sudo panda-update run`; on T3 boxes, update it in `/etc/pandaos/agents.nix` instead, see the PandaOS guide), then try again.",
        Failure::Outdated => "Update Claude Code on that computer (on PandaOS: `sudo panda-update run`; on T3 boxes, update it in `/etc/pandaos/agents.nix` instead, see the PandaOS guide), then try again.",
    }
}

/// Whether the harness's own setup is signed in (`None` when that cannot be told), and whether
/// that is through credentials in its environment (Claude Code: an API key or token its connection
/// mode uses), which keep taking precedence over a login a sign-in here saves.
async fn login_state(provider: &str) -> (Option<bool>, bool) {
    if provider == "github" {
        return (github_status().await.0, github_env_token(|name| std::env::var_os(name)));
    }
    if provider == "codex" {
        return (crate::account_pool::default_signed_in("codex"), false);
    }
    let Some(status) = crate::providers::claude_auth::provider_claude_status().await.ok().and_then(|s| serde_json::to_value(s).ok()) else { return (None, false) };
    claude_login(status["source"].as_str().unwrap_or_default())
}

/// Claude Code's login from claude_auth's `source`, the credentials its tasks use in the saved
/// connection mode: an API key or token in its environment (only in the mode that keeps them;
/// Subscription strips them), else the saved login. A base URL, custom headers or an organization
/// id alone sign nothing in. A cloud provider or a profile can't be told (`None`).
fn claude_login(source: &str) -> (Option<bool>, bool) {
    match source {
        "Environment API key" | "Environment auth token" | "Environment OAuth token" => (Some(true), true),
        "Saved Claude login" | "Saved API credentials" => (Some(true), false),
        "Claude is not signed in" => (Some(false), false),
        _ => (None, false),
    }
}

/// A sign-in's progress with its run id, so a caller can tell its own run from a newer one, and
/// `settled`: its task has recorded how it ended. A stop shows as failed at once, before the CLI has
/// exited, and may still end done (a Cancel that crossed it finishing), so a caller keeps reading
/// until it is settled.
fn progress_json(login: &Login) -> Value {
    let mut progress = serde_json::to_value(&login.progress).unwrap_or(Value::Null);
    progress["run"] = json!(login.run);
    progress["settled"] = json!(login.control.is_none());
    progress
}

#[cfg(test)]
pub(super) static CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<u64>> = std::sync::LazyLock::new(|| tokio::sync::watch::channel(0).0);

/// Updates run `run`'s progress unless a newer start or a cancel replaced it.
fn set(provider: &'static str, run: u64, progress: Progress) {
    if let Some(login) = logins().get_mut(provider).filter(|login| login.run == run && login.stopped.get().is_none()) {
        login.progress = progress;
    }
    #[cfg(test)]
    CHANGED.send_modify(|n| *n += 1);
}

/// The notice when `device` starts a sign-in here; `replacing` when the harness was signed in.
fn started_text(name: &str, device: &str, replacing: bool) -> String {
    if replacing {
        format!("{device} started signing {name} in again on this computer. If it finishes, it replaces the account {name} is signed in with.")
    } else {
        format!("{device} started signing {name} in on this computer.")
    }
}

/// The notice (and Diagnostics) when a security stop won after the CLI had finished.
fn saved_text(name: &str, device: &str, because: &str) -> String {
    format!("Signing {name} in from {device} was stopped because {because}, but it may already have been saved. Check {name}'s sign-in state here and sign out if needed.")
}

/// What ended a sign-in, as the notice on this computer says it.
fn ended_text(name: &str, device: &str, progress: &Progress, replacing: bool) -> String {
    match progress.state {
        "done" if replacing => format!("{name} was signed in from {device}, replacing the account it was signed in with."),
        "done" => format!("{name} was signed in from {device}."),
        _ if progress.message == Some(CANCELLED) => format!("{device} cancelled signing {name} in on this computer."),
        _ if progress.message == Some(ACCESS_CHANGED) => format!("Device access on this computer changed, so signing {name} in from {device} was stopped."),
        _ if progress.message == Some(HOSTING_OFF) => format!("Remote control was turned off on this computer, so signing {name} in from {device} was stopped."),
        _ if progress.message == Some(SIGNED_OUT) => format!("This computer signed out of PandaCode Connect, so signing {name} in from {device} was stopped."),
        _ if progress.message == Some(ACCESS_CHANGED_SAVED) => saved_text(name, device, "device access on this computer changed"),
        _ if progress.message == Some(HOSTING_OFF_SAVED) => saved_text(name, device, "remote control was turned off on this computer"),
        _ if progress.message == Some(SIGNED_OUT_SAVED) => saved_text(name, device, "this computer signed out of PandaCode Connect"),
        _ => format!("Signing {name} in from {device} didn't finish."),
    }
}

/// No browser opens on this computer: the sign-in page opens on the other one. The CLIs open it
/// through `BROWSER` where they honour it (unix; gh reads `GH_BROWSER` first); `true` does nothing.
fn quiet_browser(command: &mut tokio::process::Command) {
    #[cfg(unix)]
    command.env("BROWSER", "true").env("GH_BROWSER", "true");
    #[cfg(not(unix))]
    let _ = command;
}

/// Linux: the CLI gets SIGKILL if PandaCode dies without its exit handler running (a crash or
/// SIGKILL), which would otherwise leave it signing in for nobody. One whose parent died before
/// this took effect doesn't start. The signal follows the thread that started the CLI, which is
/// [`spawn_kept`]'s own, kept until the sign-in ends. Limit: it reaches only the CLI, not what it
/// started. macOS has no such switch; there [`kill_all`] on exit covers a clean quit only.
fn die_with_parent(command: &mut tokio::process::Command) {
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: between fork and exec, only async-signal-safe calls (prctl, getppid).
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// Why a grants check stops a running sign-in, if it does.
fn stop_reason(watch: crate::remote::grants::Watch) -> Option<&'static str> {
    use crate::remote::grants::Watch;
    match watch {
        Watch::Kept => None,
        Watch::AccessChanged => Some(ACCESS_CHANGED),
        Watch::HostingOff => Some(HOSTING_OFF),
    }
}

/// How a sign-in is bounded: it ends after `timeout`, and is stopped with the reason `check`
/// (called every `every`, [`GRANT_CHECK`] here, and at once by every agents call) gives.
struct Hooks<C> {
    timeout: Duration,
    every: Duration,
    check: C,
}

/// Stops run `run` with `reason`, unless it already ended or was replaced.
fn revoke(provider: &str, run: u64, reason: &'static str) {
    if let Some(login) = logins().get_mut(provider).filter(|login| login.run == run) {
        login.stop(reason);
    }
    #[cfg(test)]
    CHANGED.send_modify(|n| *n += 1);
}

/// Stops every running sign-in with `reason`: this computer signed out of PandaCode Connect or into
/// another account (`Inner::clear_sign_in`), so no device there may follow them any more. In tests,
/// only the sign-ins the calling test thread named in [`STOP_SCOPE`]: tests run in parallel.
pub(crate) fn stop_all(reason: &'static str) {
    #[cfg(not(test))]
    stop_where(reason, |_| true);
    #[cfg(test)]
    stop_where(reason, |provider| STOP_SCOPE.with(|scope| scope.borrow().contains(&provider.to_owned())));
}

#[cfg(test)]
thread_local! {
    pub(super) static STOP_SCOPE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `provider`'s running sign-in's grants check now, before a reply carries its link or code:
/// every device with Full now, the caller among them, is watched from this moment, and lost access
/// stops it first.
fn check_now(provider: &str) {
    let Some((run, check)) = logins().get(provider).filter(|login| login.live()).map(|login| (login.run, login.check.clone())) else { return };
    if let Some(reason) = run_check(&check) {
        revoke(provider, run, reason);
    }
}

/// [`check_now`] for every harness.
fn check_all_now() {
    for (provider, _) in AGENTS {
        check_now(provider);
    }
}

fn stop_where(reason: &'static str, pick: impl Fn(&str) -> bool) {
    for (_, login) in logins().iter_mut().filter(|(provider, _)| pick(provider)) {
        login.stop(reason);
    }
    #[cfg(test)]
    CHANGED.send_modify(|n| *n += 1);
}

/// PandaCode is quitting: kills every running sign-in's process group at once. `kill_on_drop` stops
/// only the CLI, and what it started (its own process group) would outlive the app.
pub(crate) fn kill_all() {
    kill_where(|_| true);
}

fn kill_where(pick: impl Fn(&str) -> bool) {
    for (_, login) in logins().iter_mut().filter(|(provider, login)| pick(provider) && login.running()) {
        login.stop(CANCELLED);
        if let Some(pid) = login.pid {
            crate::providers::kill_group(pid);
        }
    }
}

/// The thread a sign-in's CLI was started from, kept until the sign-in ends (dropping this ends it).
/// On Linux the CLI's parent-death signal ([`die_with_parent`]) follows the thread that started it,
/// so that must not be a runtime worker, which the runtime may retire partway through a sign-in
/// (after `block_in_place`, say).
struct Keeper {
    _alive: std::sync::mpsc::Sender<()>,
    #[cfg(all(test, unix))]
    thread: std::thread::JoinHandle<()>,
}

/// Starts `command` from a thread of its own that lives until the returned [`Keeper`] is dropped.
/// Blocks only while the thread starts the CLI.
fn spawn_kept(mut command: tokio::process::Command) -> std::io::Result<(tokio::process::Child, Keeper)> {
    let runtime = tokio::runtime::Handle::current();
    let (started, child) = std::sync::mpsc::channel();
    let (alive, ended) = std::sync::mpsc::channel::<()>();
    let _thread = std::thread::Builder::new().name("agent-sign-in".into()).spawn(move || {
        let _runtime = runtime.enter();
        let _ = started.send(command.spawn());
        // Returns once the Keeper is dropped: the sign-in ended.
        let _ = ended.recv();
    })?;
    let child = child.recv().map_err(|_| std::io::Error::other("the sign-in thread ended"))??;
    Ok((child, Keeper { _alive: alive, #[cfg(all(test, unix))] thread: _thread }))
}

/// Kills the CLI's process group if the sign-in's task is dropped before the CLI ended (the runtime
/// shutting down): `kill_on_drop` stops only the CLI itself.
struct GroupGuard(Option<u32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            crate::providers::kill_group(pid);
        }
    }
}

/// Starts `provider`'s login with `command` (the CLI; a fake one in tests) and `verify` (whether a
/// login is saved once it exits successfully), bounded by `hooks`; `ended` gets its last
/// progress. A start while one runs leaves it alone (`None`); one while a cancelled CLI is still
/// exiting says at once to try again (it never waits: starts run on the device's ordered lane).
/// One whose CLI already exited (its login being checked) starts afresh at once. Returns the new
/// sign-in's run id and task.
///
/// Just before a finished sign-in is recorded as done, a stop reason already set (signed out, access
/// changed, hosting off; not a user's Cancel, which a finished sign-in outruns) wins, and
/// `hooks.check` runs once more: if access changed (or hosting went off) meanwhile, it ends as
/// failed with that reason, so a device that lost access isn't told it worked. The CLI may already
/// have saved its credentials here by then.
#[cfg(all(test, unix))]
async fn begin<V, C>(
    provider: &'static str,
    hooks: Hooks<C>,
    command: impl FnOnce() -> Result<tokio::process::Command>,
    verify: impl FnOnce() -> V + Send + 'static,
    ended: impl FnOnce(&Progress) + Send + 'static,
) -> Result<Option<(u64, tokio::task::JoinHandle<()>)>>
where
    V: Future<Output = Option<bool>> + Send,
    C: FnMut() -> Option<&'static str> + Send + 'static,
{
    begin_then(provider, hooks, command, verify, || async {}, ended).await
}

/// [`begin`], and `finish` runs once a finished sign-in passed every check (verified, no stop
/// reason, the last grants check clear), just before it is recorded as done; never otherwise.
async fn begin_then<V, F, C>(
    provider: &'static str,
    hooks: Hooks<C>,
    command: impl FnOnce() -> Result<tokio::process::Command>,
    verify: impl FnOnce() -> V + Send + 'static,
    finish: impl FnOnce() -> F + Send + 'static,
    ended: impl FnOnce(&Progress) + Send + 'static,
) -> Result<Option<(u64, tokio::task::JoinHandle<()>)>>
where
    V: Future<Output = Option<bool>> + Send,
    F: Future<Output = ()> + Send,
    C: FnMut() -> Option<&'static str> + Send + 'static,
{
    let Hooks { timeout, every, check } = hooks;
    // Shared by the watcher, the agents calls and the final check before `done`.
    let check: Check = Arc::new(Mutex::new(check));
    let name = name_of(provider);
    if logins().get(provider).is_some_and(Login::live) {
        return Ok(None);
    }
    let mut command = command()?;
    prepare(&mut command, REMOTE);
    let (sender, control) = unbounded_channel();
    let run = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
    let stopped = Arc::new(OnceLock::new());
    let (child, pid, keeper) = {
        let mut logins = logins();
        // Checked under the lock that the new sign-in is recorded under.
        match logins.get(provider) {
            Some(login) if login.live() => return Ok(None),
            Some(login) if login.running() => {
                return Err(still_ending(name));
            }
            _ => {}
        }
        if provider == "github" && GITHUB_SIGNING_OUT.load(Ordering::SeqCst) {
            return Err(SIGNING_OUT.into());
        }
        let (child, keeper) = spawn_kept(command).map_err(|_| could_not_start(name))?;
        let pid = child.id();
        logins.insert(provider, Login { run, control: Some(sender.clone()), stopped: stopped.clone(), pid, check: check.clone(), progress: Progress::state("starting"), awaiting: None });
        (child, pid, keeper)
    };
    // Ends with the sign-in: its control closes when the CLI has exited.
    let watcher = check.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = sender.closed() => break,
                () = tokio::time::sleep(every) => if let Some(reason) = run_check(&watcher) { revoke(provider, run, reason); break; },
            }
        }
    });
    let task = tokio::spawn(async move {
        let guard = GroupGuard(pid);
        // PandaCode opens no browser here: the caller opens the link.
        let emit = |seen: Seen<'_>| set(provider, run, Progress::seen(seen));
        let cli = if provider == "github" { Cli::Github } else { Cli::Agent };
        let driven = drive_cli(cli, child, control, timeout, REMOTE, emit, |_| {}).await;
        // The CLI has ended and drive stopped its group: nothing left for the guard or its thread.
        std::mem::forget(guard);
        drop(keeper);
        let outcome = match driven {
            Ok(()) if verify().await == Some(false) => Err(NO_SAVED_LOGIN),
            // A security stop that won after the CLI finished: say its login may be saved.
            Ok(()) => match stopped.get().copied().filter(|reason| *reason != CANCELLED).or_else(|| run_check(&check)) {
                Some(reason) => Err(saved_after(reason)),
                None => {
                    finish().await;
                    Ok(())
                }
            },
            // A stopped one keeps the reason it was stopped with, even once a newer start replaced it.
            Err(failure) => Err(stopped.get().copied().unwrap_or_else(|| remote_reason(provider, failure))),
        };
        // A Cancel that crossed the CLI finishing by itself doesn't undo the sign-in.
        let last = match outcome {
            Ok(()) => Progress::state("done"),
            Err(reason) => Progress::failed(reason),
        };
        if let Some(login) = logins().get_mut(provider).filter(|login| login.run == run) {
            login.control = None;
            login.progress = last.clone();
        }
        ended(&last);
        #[cfg(test)]
        CHANGED.send_modify(|n| *n += 1);
    });
    Ok(Some((run, task)))
}

/// Passes a code to run `run` (else the current run) once it can take one: it asks for a code, or
/// it has printed its sign-in link (Claude's page shows the code before its CLI's prompt may be
/// recognised). Refuses a run that isn't the current one (a stale device's), a sign-in that ended,
/// one that can't take a code yet and a second code while the last one waits for its answer.
fn pass_code(provider: &str, run: Option<u64>, code: String) -> Result<()> {
    let mut logins = logins();
    let name = name_of(provider);
    let Some(login) = logins.get_mut(provider) else { return Err(not_signing_in(name)) };
    if run.is_some_and(|run| run != login.run) {
        return Err(ALREADY_ENDED.into());
    }
    if !login.live() {
        return Err(not_signing_in(name));
    }
    if login.progress.state != "needs-code" && login.progress.url.is_none() {
        return Err(NOT_WAITING.into());
    }
    let rejections = login.progress.code_rejections;
    if login.awaiting.is_some_and(|(at, then)| at.elapsed() < CODE_ANSWER && rejections == then) {
        return Err(STILL_CHECKING.into());
    }
    let sent = login.control.as_ref().is_some_and(|control| control.send(Control::Code(code)).is_ok());
    if !sent {
        return Err(not_signing_in(name));
    }
    login.awaiting = Some((std::time::Instant::now(), rejections));
    Ok(())
}

/// Cancels run `run` (else the current run), which shows as cancelled at once; refuses a run that
/// isn't the current one and changes nothing. Until its CLI has exited, a start is refused with
/// "… is still ending its last sign-in" (see [`begin`]).
fn cancel(provider: &str, run: Option<u64>) -> Result<()> {
    if let Some(login) = logins().get_mut(provider) {
        if run.is_some_and(|run| run != login.run) {
            return Err(ALREADY_ENDED.into());
        }
        login.stop(CANCELLED);
    }
    Ok(())
}

fn provider_param(p: &Value) -> Result<&'static str> {
    let provider = p.get("provider").and_then(Value::as_str).unwrap_or_default();
    AGENTS.iter().map(|(id, _)| *id).find(|id| *id == provider).ok_or_else(|| UNKNOWN_HARNESS.into())
}

/// The run a code or cancel is for: absent (an older caller) means the current run. One that is no
/// run id can't be the current run.
fn run_param(p: &Value) -> Result<Option<u64>> {
    match p.get("run") {
        None | Some(Value::Null) => Ok(None),
        Some(run) => run.as_u64().filter(|n| (1..1 << 53).contains(n)).map(Some).ok_or_else(|| ALREADY_ENDED.into()),
    }
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
