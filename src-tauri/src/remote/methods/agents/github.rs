//! gh's side of agent sign-in: its status (kept for a while), sign-out, and git's use of its login.
use super::*;

/// The GitHub host gh signs in to.
pub(super) const GITHUB_HOST: &str = "github.com";
/// How long `gh auth setup-git` may take (it runs in the sign-in's own task, not a reply).
const GH_WAIT: Duration = Duration::from_secs(20);
/// How long a `gh auth status` answer is reused; a sign-in or sign-out asks afresh.
const GH_CACHE: Duration = Duration::from_secs(30);
/// How long an unknown `gh auth status` (timed out, failed) is reused, so polls from several
/// devices don't each start gh.
const GH_UNKNOWN_CACHE: Duration = Duration::from_secs(5);
/// How long [`github_status`] waits for gh: less than [`STATUS_WAIT`], which drops the whole check, so
/// an answer that didn't come is still kept as unknown.
const GH_STATUS_WAIT: Duration = Duration::from_secs(4);
/// gh could not say which account is active, so a sign-out might remove another one.
pub(super) const WHICH_ACCOUNT: &str = "Could not tell which GitHub account is active on that computer, so nothing was signed out. Try again in a moment.";
/// Every gh call of a sign-out together (status, logout, a retried logout, status again): with the
/// reply's other status checks ([`STATUS_WAIT`]) a sign-out answers well within `client::TIMEOUT`.
pub(super) const SIGN_OUT_BUDGET: Duration = Duration::from_secs(12);
/// GitHub signs in with a token in this computer's environment, which gh uses first.
pub(super) const GITHUB_ENV: &str = "GitHub signs in on that computer with a token in its environment (GH_TOKEN or GITHUB_TOKEN). Remove it there to sign in or out from here.";
/// A sign-out while a GitHub sign-in runs.
pub(super) const SIGNING_IN: &str = "GitHub is signing in on that computer. Wait for it to end or cancel it, then sign out.";
/// `gh auth logout` failed.
pub(super) const SIGN_OUT_FAILED: &str = "Could not sign GitHub out on that computer.";
/// A GitHub sign-in start, or a second sign-out, while a sign-out runs.
pub(super) const SIGNING_OUT: &str = "GitHub is signing out on that computer. Wait for it to end, then try again.";

/// `gh` with `args`, as PandaCode runs it for a remote start (start.rs, `github::gh_env`).
/// `None` when gh isn't installed.
pub(super) fn gh(args: &[&str]) -> Option<tokio::process::Command> {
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
pub(super) fn github_env_token(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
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

/// One `gh auth status` answer.
struct GhStatus {
    state: GithubState,
    /// gh printed the 2.40+ format (`Active account:`), whose `logout` takes `--user`.
    modern: bool,
    /// Every github.com credential gh lists (`github::auth_accounts`).
    accounts: Vec<Option<String>>,
}

/// `gh auth status` read within `wait`; `None` when gh didn't answer.
async fn read_github_status(wait: Duration) -> Option<GhStatus> {
    let (ok, text) = gh_output(&["auth", "status", "--hostname", GITHUB_HOST], wait).await?;
    Some(GhStatus { state: crate::github::auth_status(ok, &text), modern: text.contains("Active account:"), accounts: crate::github::auth_accounts(&text) })
}

/// GitHub's sign-in here, as `github::auth_status` reads `gh auth status`, asked afresh (and kept
/// for [`cached_github_status`] unless a sign-in or sign-out finished meanwhile). `None` when gh
/// didn't answer within [`GH_STATUS_WAIT`].
pub(super) async fn github_status() -> GithubState {
    let generation = github_cache().generation;
    let state = read_github_status(GH_STATUS_WAIT).await.map_or((None, None), |status| status.state);
    let mut cache = github_cache();
    if cache.generation == generation {
        cache.kept = Some((kept_until(&state), state.clone()));
    }
    state
}

/// Whether gh is signed in here right now (`None`: it didn't say in time), for a start whose git found
/// no credentials. Nothing is kept, so the next status shown in Settings is fresh too.
pub(crate) async fn github_signed_in_now() -> Option<bool> {
    let status = read_github_status(GH_STATUS_WAIT).await;
    bump_github_status(None);
    status.and_then(|status| status.state.0)
}

/// [`github_status`], or its kept answer.
pub(super) async fn cached_github_status() -> GithubState {
    let kept = github_cache().kept.clone().filter(|(until, _)| std::time::Instant::now() < *until);
    match kept {
        Some((_, state)) => state,
        None => github_status().await,
    }
}

/// After a sign-in or sign-out finished: reads in flight keep nothing; `state`, when known, is kept.
pub(super) fn bump_github_status(state: Option<GithubState>) {
    let mut cache = github_cache();
    cache.generation += 1;
    cache.kept = state.filter(|state| state.0.is_some()).map(|state| (kept_until(&state), state));
}

/// Set for the whole of a GitHub sign-out; changed only under the `logins()` lock, where a GitHub
/// sign-in start checks it, so the two never overlap.
pub(super) static GITHUB_SIGNING_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Holds [`GITHUB_SIGNING_OUT`] until dropped.
pub(super) struct SignOutHold(());

impl SignOutHold {
    /// Refused while a GitHub sign-in is still running (until its task recorded how it ended:
    /// its CLI, its check or `setup-git` may still run) or another sign-out holds it.
    pub(super) fn take() -> Result<Self> {
        let logins = logins();
        if logins.iter().any(|(id, login)| uses_gh(id) && login.control.is_some()) {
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
pub(super) fn still_signed_in(account: Option<&str>) -> String {
    format!("GitHub on that computer is now signed in as {}. Press Sign out again to remove it too.", account.unwrap_or("another account"))
}

/// Whether git already has a credential helper for github.com in the user's global config (`config`
/// instead, in tests); `None` when git didn't say.
async fn github_helper_set(config: Option<&std::path::Path>) -> Option<bool> {
    let mut command = tokio::process::Command::new(crate::providers::tool_path("git")?);
    command.args(["config", "--global", "--get-all", "credential.https://github.com.helper"]);
    if let Some(config) = config {
        command.env("GIT_CONFIG_GLOBAL", config);
    }
    crate::child_env::sanitize(&mut command);
    command.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(GH_WAIT, command.output()).await.ok()?.ok()?;
    match output.status.code() {
        Some(0) => Some(!output.stdout.trim_ascii().is_empty()),
        // The key is not set.
        Some(1) => Some(false),
        _ => None,
    }
}

/// After a GitHub sign-in: git uses gh's login for github.com too (`gh auth setup-git`), so agents
/// can push. That replaces any helper git has for github.com and a sign-out can't bring it back, so
/// one already set is left alone. A failure only goes to the log: gh's own clones work without it.
pub(super) async fn setup_git(config: Option<&std::path::Path>) {
    match github_helper_set(config).await {
        Some(false) => {}
        Some(true) => return eprintln!("agents.signIn: git already has a credential helper for github.com; left as it is."),
        None => return eprintln!("agents.signIn: could not read git's credential helper for github.com; gh auth setup-git was not run."),
    }
    if !matches!(gh_output(&["auth", "setup-git", "--hostname", GITHUB_HOST], GH_WAIT).await, Some((true, _))) {
        eprintln!("agents.signIn: gh auth setup-git did not finish; git may still ask for GitHub credentials.");
    }
}

/// The logout of gh's active account, `before` being the status read just now. gh 2.40+ (its status
/// shows `Active account:`) is told the account (`--user`), and refused here when that is unknown;
/// an older gh has one account per host. Without a status, gh itself refuses to choose between
/// several accounts ("unable to determine which account"), so none but the only one can go.
fn logout_args(before: Option<&GhStatus>) -> Result<Vec<&str>> {
    let mut args = vec!["auth", "logout", "--hostname", GITHUB_HOST];
    match before {
        Some(GhStatus { state: (_, Some(account)), modern: true, .. }) => args.extend(["--user", account.as_str()]),
        Some(GhStatus { state: (_, None), modern: true, .. }) => return Err(WHICH_ACCOUNT.into()),
        _ => {}
    }
    Ok(args)
}

/// Runs the logout; an older gh refusing `--user` is asked again without it.
async fn logout(args: &[&str], left: impl Fn() -> Duration) -> Result<()> {
    let mut out = gh_output(args, left()).await;
    if args.contains(&"--user") && matches!(&out, Some((false, text)) if text.contains("unknown flag")) {
        out = gh_output(&args[..4], left()).await;
    }
    match out {
        Some((true, _)) => Ok(()),
        Some((false, text)) if text.contains("not logged in") => Ok(()),
        Some((false, text)) if text.contains("unable to determine which account") => Err(WHICH_ACCOUNT.into()),
        _ => Err(SIGN_OUT_FAILED.into()),
    }
}

/// Signs gh's active github.com account out here, from a fresh status (never the kept one), which
/// may take at most [`STATUS_WAIT`] so the logout keeps its share of [`SIGN_OUT_BUDGET`]. Done
/// without a logout only when gh says no account is logged in: one it couldn't check is still saved.
/// Never done while gh still lists the account (or a nameless credential) after the logout; if gh
/// switched to another account, says so. The status after the logout is kept for the reply. Its
/// output stays here. `admit` checks the caller's access again right before the logout.
pub(super) async fn github_sign_out(admit: impl Fn() -> Result<()>) -> Result<()> {
    let deadline = tokio::time::Instant::now() + SIGN_OUT_BUDGET;
    let left = || deadline.saturating_duration_since(tokio::time::Instant::now());
    let before = read_github_status(STATUS_WAIT.min(left())).await;
    if before.as_ref().is_some_and(|status| status.state.0 == Some(false)) {
        bump_github_status(before.map(|status| status.state));
        return Ok(());
    }
    let args = logout_args(before.as_ref())?;
    admit()?;
    if let Err(error) = logout(&args, left).await {
        bump_github_status(None);
        return Err(error);
    }
    let after = read_github_status(STATUS_WAIT.min(left())).await;
    bump_github_status(after.as_ref().map(|status| status.state.clone()));
    let Some(after) = after else { return Ok(()) };
    let left_account = before.as_ref().and_then(|status| status.state.1.as_ref());
    match after.state {
        _ if left_account.is_some_and(|account| after.accounts.iter().flatten().any(|listed| listed == account)) => Err(SIGN_OUT_FAILED.into()),
        // Signed in, or an account gh couldn't check: either way another one is active now.
        (Some(true), account) => Err(still_signed_in(account.as_deref())),
        (None, Some(account)) => Err(still_signed_in(Some(&account))),
        // Still a credential, without a name.
        (None, None) if !after.accounts.is_empty() => Err(SIGN_OUT_FAILED.into()),
        _ => Ok(()),
    }
}

/// The login a [`still_signed_in`] error names, when `text` is one: only a login-shaped name.
pub(super) fn still_signed_in_login(text: &str) -> Option<&str> {
    let login = text.strip_prefix("GitHub on that computer is now signed in as ")?.strip_suffix(". Press Sign out again to remove it too.")?;
    (login == "another account" || crate::github::valid_github_login(login)).then_some(login)
}
