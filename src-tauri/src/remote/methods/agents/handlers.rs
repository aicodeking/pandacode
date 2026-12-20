//! The `agents.signIn.*` methods. Their logic, from a parsed call to its reply ([`serve`]),
//! runs against a [`Host`]: the app in PandaCode ([`AppHost`]), a fake in tests, so the whole path
//! is tested without a `tauri::AppHandle`. The `Run` impl is a thin wrapper.
use super::*;
use crate::remote::methods::{Access, Ctx, Method, Reply, Run};
use tauri::Emitter;

/// What the methods need from the app.
pub(crate) trait Host: Clone + Send + Sync + 'static {
    /// The grant check `host::handle` runs before any method; run again here so a test drives it too.
    fn admit(&self, method: &str) -> Result<()>;
    /// The calling device's name as the relay lists it (unchecked: [`safe_label`] makes it safe).
    fn label(&self) -> String;
    /// Whether `provider`'s CLI is installed here.
    fn installed(&self, provider: &'static str) -> bool;
    /// The CLI that signs `provider` in.
    fn command(&self, provider: &'static str) -> Result<tokio::process::Command>;
    /// The harness's login: signed in (`None` when that can't be told), and whether through
    /// credentials in its environment.
    fn login_state(&self, provider: &'static str) -> impl Future<Output = (Option<bool>, bool)> + Send;
    /// A new sign-in's grants check: why it must stop now, if it must.
    fn watch(&self) -> impl FnMut() -> Option<&'static str> + Send + 'static;
    /// Records a notice where this computer's user looks.
    fn notice(&self, text: String);
    /// GitHub's sign-in: signed in (`None` when that can't be told) and the account's login.
    fn github(&self) -> impl Future<Output = (Option<bool>, Option<String>)> + Send {
        let state = self.login_state("github");
        async move { (state.await.0, None) }
    }
    /// Whether GitHub signs in here with a token in the environment, which gh uses first.
    fn github_env(&self) -> bool {
        false
    }
    /// Runs once `provider`'s sign-in finished and passed every check, before it is recorded done.
    fn after_sign_in(&self, provider: &'static str) -> impl Future<Output = ()> + Send {
        let _ = provider;
        async {}
    }
    /// Signs `provider` (GitHub) out here.
    fn sign_out(&self, provider: &'static str) -> impl Future<Output = Result<()>> + Send {
        let _ = provider;
        async { Err(SIGN_OUT_FAILED.into()) }
    }
}

/// The app, for the device `from`.
#[derive(Clone)]
struct AppHost {
    app: tauri::AppHandle,
    from: String,
}

impl Host for AppHost {
    fn admit(&self, method: &str) -> Result<()> {
        crate::remote::grants::check(&self.app, &self.from, method)
    }

    fn label(&self) -> String {
        crate::remote::device_label(&self.from)
    }

    fn installed(&self, provider: &'static str) -> bool {
        if provider == "github" {
            return crate::providers::tool_path("gh").is_some();
        }
        crate::providers::executable(provider).is_some()
    }

    fn command(&self, provider: &'static str) -> Result<tokio::process::Command> {
        if provider == "github" {
            let mut command = gh(login_args(provider)).ok_or_else(|| not_installed(name_of(provider)))?;
            quiet_browser(&mut command);
            die_with_parent(&mut command);
            return Ok(command);
        }
        let path = crate::providers::executable(provider).ok_or_else(|| not_installed(name_of(provider)))?;
        let mut command = crate::providers::provider_command(provider, &path)?;
        command.args(login_args(provider));
        quiet_browser(&mut command);
        die_with_parent(&mut command);
        Ok(command)
    }

    fn login_state(&self, provider: &'static str) -> impl Future<Output = (Option<bool>, bool)> + Send {
        login_state(provider)
    }

    fn github(&self) -> impl Future<Output = (Option<bool>, Option<String>)> + Send {
        cached_github_status()
    }

    fn github_env(&self) -> bool {
        github_env_token(|name| std::env::var_os(name))
    }

    async fn after_sign_in(&self, provider: &'static str) {
        if provider == "github" {
            // A status read started before the sign-in finished keeps nothing.
            bump_github_status(None);
            setup_git().await;
        }
    }

    async fn sign_out(&self, provider: &'static str) -> Result<()> {
        // Access is checked again right before gh's logout, after the status read it awaits.
        if provider == "github" { github_sign_out(|| self.admit(SIGN_OUT)).await } else { Err(ONLY_GITHUB_SIGN_OUT.into()) }
    }

    fn watch(&self) -> impl FnMut() -> Option<&'static str> + Send + 'static {
        // Every Full device can read the link and Codex's code, including one granted Full later:
        // the sign-in stops once any of them loses Full.
        let app = self.app.clone();
        let mut watched = crate::remote::grants::full_keys(&app);
        move || stop_reason(crate::remote::grants::watch_full(&app, &mut watched))
    }

    /// Remote access → Diagnostics, the log (a headless server's journal) and a notice in the window.
    fn notice(&self, text: String) {
        crate::remote::diagnostics::record("agents.signIn", text.clone());
        eprintln!("{text}");
        let _ = self.app.emit("remote://agent-sign-in", json!({"text": text}));
    }
}

/// Starts the harness's login here for the calling device; the new run's id when this call started
/// it. It stops once any device watched with Full access loses it or hosting is off.
async fn start(host: &impl Host, provider: &'static str) -> Result<Option<u64>> {
    let (name, label) = (name_of(provider), safe_label(&host.label()));
    if provider == "github" && host.github_env() {
        return Err(GITHUB_ENV.into());
    }
    let replacing = if provider == "github" { host.github().await.0 } else { host.login_state(provider).await.0 } == Some(true);
    let ended = {
        let (host, label) = (host.clone(), label.clone());
        move |progress: &Progress| host.notice(ended_text(name, &label, progress, replacing))
    };
    let verify = {
        let host = host.clone();
        move || async move { host.login_state(provider).await.0 }
    };
    // Only once the sign-in passed every check (`begin_then`): a device that lost access meanwhile
    // changes nothing more here.
    let finish = {
        let host = host.clone();
        move || async move { host.after_sign_in(provider).await }
    };
    let hooks = Hooks { timeout: TIMEOUT, every: GRANT_CHECK, check: host.watch() };
    let started = begin_then(provider, hooks, || host.command(provider), verify, finish, ended).await?.map(|(run, _)| run);
    if started.is_some() {
        host.notice(started_text(name, &label, replacing));
    }
    Ok(started)
}

/// Every harness: installed, signed in (`null` when unknown), `signedInVia: "environment"` when
/// environment credentials sign it in, GitHub's `account` (its login, nothing else of gh's status)
/// and the last sign-in, if any.
async fn status_reply(host: &impl Host) -> Value {
    let agents = futures_util::future::join_all(AGENTS.map(|(provider, name)| agent_row(host, provider, name))).await;
    json!({"agents": agents})
}

/// One harness's row. Its check runs alongside the others' and is given up after [`STATUS_WAIT`]
/// (signed in `null`), so a slow `gh auth status` never holds a reply past `client::TIMEOUT`.
async fn agent_row(host: &impl Host, provider: &'static str, name: &str) -> Value {
    let installed = host.installed(provider);
    let check = async {
        if provider == "github" {
            let (signed_in, account) = host.github().await;
            (signed_in, host.github_env(), account.filter(|_| signed_in == Some(true)))
        } else {
            let (signed_in, environment) = host.login_state(provider).await;
            (signed_in, environment, None)
        }
    };
    let (signed_in, environment, account) = if installed { tokio::time::timeout(STATUS_WAIT, check).await.unwrap_or((None, false, None)) } else { (None, false, None) };
    let sign_in = logins().get(provider).map(progress_json);
    let mut agent = json!({"provider": provider, "name": name, "installed": installed, "signedIn": signed_in, "signIn": sign_in});
    if environment {
        agent["signedInVia"] = json!("environment");
    }
    if let Some(account) = account {
        agent["account"] = json!(account);
    }
    agent
}

/// A parsed `agents.signIn.*` call.
#[derive(PartialEq)]
pub(crate) enum Call {
    Status,
    Start(&'static str),
    Code { provider: &'static str, run: Option<u64>, code: String },
    Cancel { provider: &'static str, run: Option<u64> },
    SignOut(&'static str),
}

impl std::fmt::Debug for Call {
    /// Never the code: parsed calls may be logged.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Call::Status => f.write_str("Status"),
            Call::Start(provider) => f.debug_tuple("Start").field(provider).finish(),
            Call::Code { provider, run, .. } => f.debug_struct("Code").field("provider", provider).field("run", run).finish_non_exhaustive(),
            Call::Cancel { provider, run } => f.debug_struct("Cancel").field("provider", provider).field("run", run).finish(),
            Call::SignOut(provider) => f.debug_tuple("SignOut").field(provider).finish(),
        }
    }
}

/// Validates the params of `method`. Only Claude Code takes a pasted code (Codex's and GitHub's
/// one-time codes are entered on the sign-in page); only GitHub is signed out from here.
pub(crate) fn parse_call(method: &str, p: &Value) -> Result<Call> {
    Ok(match method {
        STATUS => Call::Status,
        START => Call::Start(provider_param(p)?),
        CODE => {
            let provider = provider_param(p)?;
            match provider {
                "claude" => {}
                "github" => return Err(GITHUB_NO_CODE.into()),
                _ => return Err(CODEX_NO_CODE.into()),
            }
            let code = valid_code(p.get("code").and_then(Value::as_str).unwrap_or_default())?.to_owned();
            Call::Code { provider, run: run_param(p)?, code }
        }
        CANCEL => Call::Cancel { provider: provider_param(p)?, run: run_param(p)? },
        SIGN_OUT => match provider_param(p)? {
            "github" => Call::SignOut("github"),
            _ => return Err(ONLY_GITHUB_SIGN_OUT.into()),
        },
        _ => return Err("Unknown method.".into()),
    })
}

/// Answers `call` (a call of `method`) for the device `host` serves: the grant check, then every
/// running sign-in's grants check (before a reply carries a link or code, lost access stops it
/// first), then the action, then the status. A start's reply also says whether this call started
/// the CLI (`startedNow`, so only its caller opens the link by itself) and which run it started.
pub(crate) async fn serve(host: &impl Host, method: &str, call: Call) -> Result<Value> {
    host.admit(method)?;
    check_all_now();
    let started = match call {
        Call::Status => None,
        Call::Start(provider) => Some(start(host, provider).await?),
        Call::Code { provider, run, code } => {
            pass_code(provider, run, code)?;
            None
        }
        // Nothing running is already cancelled (a retried cancel).
        Call::Cancel { provider, run } => {
            cancel(provider, run)?;
            None
        }
        Call::SignOut(provider) => {
            if host.github_env() {
                return Err(GITHUB_ENV.into());
            }
            // Held for the whole sign-out: a GitHub sign-in can't start meanwhile.
            let _hold = SignOutHold::take()?;
            // Recorded whatever came of it: gh's logout may have run even when this fails.
            let signed_out = host.sign_out(provider).await;
            let (label, name) = (safe_label(&host.label()), name_of(provider));
            host.notice(match &signed_out {
                Ok(()) => format!("{label} signed {name} out on this computer."),
                Err(error) => format!("{label} tried to sign {name} out on this computer: {error}"),
            });
            signed_out?;
            None
        }
    };
    let mut reply = status_reply(host).await;
    if let Some(started) = started {
        reply["startedNow"] = json!(started.is_some());
        if let Some(run) = started {
            reply["startedRun"] = json!(run);
        }
    }
    Ok(reply)
}

const STATUS: &str = "agents.signIn.status";
const START: &str = "agents.signIn.start";
const CODE: &str = "agents.signIn.code";
const CANCEL: &str = "agents.signIn.cancel";
const SIGN_OUT: &str = "agents.signIn.signOut";

#[derive(Debug)]
struct Handler {
    method: &'static str,
    call: Call,
}

impl Run for Handler {
    fn run<'a>(self: Box<Self>, ctx: Ctx<'a>) -> Reply<'a> {
        let host = AppHost { app: ctx.app.clone(), from: ctx.from.to_owned() };
        Box::pin(async move { serve(&host, self.method, self.call).await })
    }
}

fn handler(method: &'static str, p: &Value) -> Result<Box<dyn Run>> {
    Ok(Box::new(Handler { method, call: parse_call(method, p)? }))
}

pub(crate) const METHODS: &[Method] = &[
    // Even the status is Full: it carries a running sign-in's link and one-time code.
    Method { name: STATUS, access: Access::Full, read_only: true, parse: |p| handler(STATUS, p) },
    Method { name: START, access: Access::Full, read_only: false, parse: |p| handler(START, p) },
    Method { name: CODE, access: Access::Full, read_only: false, parse: |p| handler(CODE, p) },
    Method { name: CANCEL, access: Access::Full, read_only: false, parse: |p| handler(CANCEL, p) },
    Method { name: SIGN_OUT, access: Access::Full, read_only: false, parse: |p| handler(SIGN_OUT, p) },
];
