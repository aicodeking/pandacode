//! One-click sign-in for a pool account (Settings → Connections → Add account…).
//!
//! Runs the harness's own login (`claude auth login --claudeai`, `codex login`) with the
//! account's config folder, the way the copied terminal command does. Both CLIs work without a
//! terminal: they open the provider's sign-in page in the default browser, wait for it on a
//! localhost callback and print a fallback link. Claude also takes a pasted code on stdin (its
//! fallback page shows one). The webview only ever gets the state, the allowlisted sign-in link
//! and a short fixed reason; the CLI's other output and the credentials it saves stay out of it.
use crate::Result;
use serde::Serialize;
use std::{collections::BTreeMap, future::Future, process::Stdio, sync::Mutex, time::Duration};
use tauri::Emitter;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Child,
    sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender},
};

const EVENT: &str = "account-sign-in";
pub(crate) const TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_CODE: usize = 4096;
/// Output kept for spotting the link and prompts; both appear in the first few hundred bytes.
const MAX_SCAN: usize = 64 * 1024;
/// Hosts a sign-in link may point at. Localhost callbacks are never opened.
const HOSTS: &[&str] = &["claude.ai", "claude.com", "auth.openai.com", "chatgpt.com"];
const HOST_SUFFIXES: &[&str] = &[".claude.ai", ".anthropic.com"];
/// How long writing a code to the CLI may take: a CLI that stops reading stdin must not hold the
/// login past Cancel or its timeout.
const WRITE_WAIT: Duration = Duration::from_secs(2);
/// How long the CLI must keep running after an error about a code before that counts as it
/// asking for another (one that exits instead has refused the sign-in). Longer in tests, so a
/// loaded machine's slow shell doesn't change the outcome.
const REFUSAL_GRACE: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_millis(300) };
/// How long a code that couldn't be written, or a Cancel, waits for a CLI that may be exiting on
/// its own: one that finishes the sign-in meanwhile (exit 0) succeeded.
const EXIT_GRACE: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_millis(500) };

/// This computer's own (pool) sign-in stops only its CLI.
const LOCAL: Group = Group::ChildOnly;
/// A sign-in another computer started stops its CLI's whole process group (`methods/agents.rs`).
pub(crate) const REMOTE: Group = Group::Whole;

/// What a sign-in stops along with its CLI ([`prepare`], [`drive`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    /// Only the CLI, as before agent sign-in from another computer existed: this computer's own
    /// sign-in, whose CLI may have started the user's browser (`xdg-open`, say), which must outlive
    /// it however it ends.
    ChildOnly,
    /// The CLI in its own process group, all of which goes when it ends, successfully or not: a
    /// sign-in for another computer, which opens no browser here (`BROWSER=true`, device code).
    Whole,
}

pub(crate) enum Control {
    Code(String),
    Cancel,
}

/// Why a login did not finish. Each caller words it for where the user is: this window
/// ([`Failure::local`]) or another computer (`remote/methods/agents.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The provider refused the pasted code.
    Rejected,
    /// Codex: device code sign-in is off for the ChatGPT account or workspace.
    DeviceAuthOff,
    /// Another login holds the CLI's callback port.
    InUse,
    /// The CLI exited without a login, for no reason it printed that is known here.
    Unfinished,
    CodeNotPassed,
    Cancelled,
    TimedOut,
    /// The CLI doesn't know an argument PandaCode passes (an older Codex without `--device-auth`).
    Outdated,
}

impl Failure {
    /// The reason this window's own sign-in shows.
    pub(crate) fn local(self) -> &'static str {
        match self {
            Failure::Rejected => "That code wasn't accepted. Start the sign-in again to get a new code.",
            Failure::DeviceAuthOff => DEVICE_AUTH_OFF,
            Failure::InUse => "Another sign-in is already running. Finish or close it, then try again.",
            Failure::Unfinished => "The sign-in didn't finish. Try again, or copy the sign-in command and run it in a terminal.",
            Failure::CodeNotPassed => "Could not pass the code to the sign-in. Start it again.",
            Failure::Cancelled => CANCELLED,
            Failure::TimedOut => TIMED_OUT,
            Failure::Outdated => "This version of the agent's CLI can't sign in this way. Update it, then try again.",
        }
    }

    /// What the CLI's output says went wrong. Once a code went in, only `answer` (what it printed
    /// after the last code it hadn't already answered; empty when none) can say the code was
    /// refused, the rule the running check uses.
    fn from_output(text: &str, answer: Option<&str>) -> Self {
        if text.contains("device code login is not enabled") {
            Failure::DeviceAuthOff
        } else if ["unexpected argument", "unrecognized option", "unrecognized argument", "unknown option", "unknown flag", "Found argument"].iter().any(|t| text.contains(t)) {
            Failure::Outdated
        } else if REFUSED.iter().any(|t| answer.unwrap_or(text).contains(t)) {
            Failure::Rejected
        } else if text.contains("already in use") {
            Failure::InUse
        } else {
            Failure::Unfinished
        }
    }
}

pub(crate) const CANCELLED: &str = "Sign-in cancelled.";
pub(crate) const TIMED_OUT: &str = "Sign-in timed out after 10 minutes. Start it again.";
pub(crate) const DEVICE_AUTH_OFF: &str = "Device code sign-in is off for this ChatGPT account or workspace. Turn it on in ChatGPT's security settings, then try again.";

/// Running sign-ins by connection id.
static RUNS: Mutex<BTreeMap<String, UnboundedSender<Control>>> = Mutex::new(BTreeMap::new());

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    id: String,
    /// `waiting`, `needs-code`, `done` or `failed`.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

/// The first allowlisted `https` link in `text` that has been printed in full (whitespace after it).
fn sign_in_url(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(start) = rest.find("https://") {
        let tail = &rest[start..];
        let end = tail.find(char::is_whitespace)?;
        if let Some(url) = allowed(&tail[..end]) {
            return Some(url);
        }
        rest = &tail[end..];
    }
    None
}

pub(crate) fn allowed(candidate: &str) -> Option<String> {
    let url = tauri::Url::parse(candidate).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let ok = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && candidate.len() <= 8192
        && (HOSTS.contains(&host.as_str()) || HOST_SUFFIXES.iter().any(|s| host.ends_with(s)));
    ok.then(|| url.to_string())
}

/// `text` without terminal escape sequences: colours (CSI, as Codex prints its link and code),
/// OSC strings such as OSC 8 hyperlinks (a CLI with `FORCE_HYPERLINK` wraps its link in one),
/// DCS/SOS/PM/APC strings and the short ESC sequences.
pub(crate) fn strip_ansi(text: &str) -> String {
    const ESC: char = '\u{1b}';
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != ESC {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then one final byte in `@`..=`~`.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // A string: up to BEL or ST (`ESC \`).
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == ESC {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            // Intermediate bytes, then one final byte (`ESC ( B` and the like).
            Some(' '..='/') => {
                while chars.next_if(|c| (' '..='/').contains(c)).is_some() {}
                chars.next();
            }
            // A two-character sequence (`ESC =`, `ESC 7`…), or a lone ESC at the end.
            _ => {}
        }
    }
    out
}

/// A one-time code shown for `codex login --device-auth`: the first non-empty line after
/// "one-time code", once printed in full (a line break after it). Letters, digits and `-` only.
/// Codex may word or lay that out differently: failing that, the first code-shaped word
/// (`ABCD-1234`, see [`shaped_code`]) printed in full after its device link.
pub(crate) fn device_code(text: &str) -> Option<String> {
    labelled_code(text).or_else(|| shaped_code(text))
}

/// Which CLI [`drive_cli`] reads: Claude Code and Codex (allowlisted links, their code layouts), or
/// gh, whose only link is [`GITHUB_DEVICE`] and only code GitHub's shape ([`github_code`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cli {
    Agent,
    Github,
}

impl Cli {
    fn url(self, text: &str) -> Option<String> {
        match self {
            Cli::Agent => sign_in_url(text),
            Cli::Github => github_url(text),
        }
    }

    fn code(self, text: &str) -> Option<String> {
        match self {
            Cli::Agent => device_code(text),
            Cli::Github => github_code(text),
        }
    }
}

/// [`GITHUB_DEVICE`] once printed in full (whitespace after it), exactly: no other link, query or path.
fn github_url(text: &str) -> Option<String> {
    let after = &text[text.find(GITHUB_DEVICE)? + GITHUB_DEVICE.len()..];
    after.starts_with(char::is_whitespace).then(|| GITHUB_DEVICE.to_owned())
}

/// GitHub's device page, the only link `gh auth login --web` may show (an exact match, not a host).
pub(crate) const GITHUB_DEVICE: &str = "https://github.com/login/device";

/// The code `gh auth login --web` prints on the label's own line (`! First copy your one-time code:
/// ABCD-1234`), once printed in full: GitHub's shape exactly, two groups of four capitals or digits.
fn github_code(text: &str) -> Option<String> {
    static LABEL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"one-time code: (\S+)\s").unwrap());
    LABEL.captures(text).map(|found| found[1].to_owned()).filter(|code| github_code_shaped(code))
}

/// GitHub's one-time code shape exactly: `XXXX-XXXX`, capitals or digits.
pub(crate) fn github_code_shaped(text: &str) -> bool {
    text.len() == 9 && text.bytes().enumerate().all(|(at, b)| if at == 4 { b == b'-' } else { b.is_ascii_uppercase() || b.is_ascii_digit() })
}

fn labelled_code(text: &str) -> Option<String> {
    let after = &text[text.find("one-time code")?..];
    let mut lines = after.split_inclusive('\n').skip(1);
    let line = lines.find(|line| !line.trim().is_empty())?;
    let code = line.trim();
    let ok = line.ends_with('\n') && (4..=32).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| code.to_owned())
}

/// Codex's device page, after which [`shaped_code`] looks for its code.
const CODEX_DEVICE_PAGE: &str = "https://auth.openai.com/codex/device";

/// The first word after Codex's device link shaped like its code: two groups of 4 to 16 capital
/// letters or digits joined by `-`, followed by a space, a line break or closing punctuation.
fn shaped_code(text: &str) -> Option<String> {
    static SHAPE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?:^|[\s:(\[\x22'])([A-Z0-9]{4,16}-[A-Z0-9]{4,16})[\s.,;)\]\x22']").unwrap());
    let after = &text[text.find(CODEX_DEVICE_PAGE)? + CODEX_DEVICE_PAGE.len()..];
    SHAPE.captures(after).map(|found| found[1].to_owned())
}

/// A pasted code: one line of printable text.
/// What [`valid_code`] refuses a code with.
pub(crate) const BAD_CODE: &str = "Paste the code the sign-in page shows: one line, up to 4096 characters.";

pub(crate) fn valid_code(code: &str) -> std::result::Result<&str, &'static str> {
    let code = code.trim();
    if code.is_empty() || code.chars().count() > MAX_CODE || code.chars().any(char::is_control) {
        return Err(BAD_CODE);
    }
    Ok(code)
}

/// What a running login shows: its state, link and one-time code, and how many pasted codes the
/// CLI refused while it kept waiting for another (Claude Code with a pipe for stdin prints an
/// error and waits, without a new prompt).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seen<'a> {
    pub(crate) state: &'static str,
    pub(crate) url: Option<&'a str>,
    pub(crate) user_code: Option<&'a str>,
    pub(crate) rejected: u32,
}

/// Pipes a login command's output and stdin and stops it with PandaCode. With [`Group::Whole`] it
/// gets its own process group on unix, so [`drive`] can stop whatever it started too.
pub(crate) fn prepare(command: &mut tokio::process::Command, group: Group) {
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(unix)]
    if group == Group::Whole {
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = group;
}

/// Waits up to [`EXIT_GRACE`] for the CLI to exit by itself; true when it exited successfully.
/// `pid` is its process group's (`None` with [`Group::ChildOnly`]).
async fn exited_ok(child: &mut Child, pid: Option<u32>) -> bool {
    let ok = matches!(tokio::time::timeout(EXIT_GRACE, child.wait()).await, Ok(Ok(status)) if status.success());
    if ok {
        stop_group(pid);
    }
    ok
}

/// Stops anything the exited CLI left running in its process group (none with [`Group::ChildOnly`]).
fn stop_group(pid: Option<u32>) {
    if let Some(pid) = pid {
        crate::providers::kill_group(pid);
    }
}

/// Stops the CLI and everything in its process group, if it has one (as providers.rs stops agent groups).
async fn stop(child: &mut Child, pid: Option<u32>) {
    if let Some(pid) = pid {
        crate::providers::kill_group(pid);
    }
    let _ = child.kill().await;
}

/// Output that means the provider refused a pasted code: code-specific phrases only, so a good code
/// followed by an unrelated warning ("telemetry error") is no refusal. [`Failure::from_output`]
/// uses the same list.
const REFUSED: &[&str] = &["wasn't accepted", "not accepted", "Invalid code", "invalid code", "Invalid authorization code", "invalid authorization code", "Couldn't log in", "invalid_grant"];

/// Watches a running login until it exits: reports the link (opening it unless the CLI says it
/// opened the browser itself), a device sign-in's one-time code and the code prompt, passes a
/// pasted code to stdin (asking again when the CLI refuses it and keeps waiting), and stops it
/// on cancel, timeout or a code it doesn't read. With [`Group::Whole`] its process group goes too,
/// however it ends; with [`Group::ChildOnly`] nothing but the CLI is touched. `Ok` means the CLI
/// exited successfully. Start it with [`prepare`] and the same `group`.
pub(crate) async fn drive(child: Child, control: UnboundedReceiver<Control>, timeout: Duration, group: Group, emit: impl Fn(Seen<'_>), open: impl Fn(&str)) -> std::result::Result<(), Failure> {
    drive_cli(Cli::Agent, child, control, timeout, group, emit, open).await
}

/// [`drive`] for `cli`'s output.
pub(crate) async fn drive_cli(cli: Cli, mut child: Child, mut control: UnboundedReceiver<Control>, timeout: Duration, group: Group, emit: impl Fn(Seen<'_>), open: impl Fn(&str)) -> std::result::Result<(), Failure> {
    let (sender, mut chunks) = unbounded_channel::<Vec<u8>>();
    let pipes: [Option<Box<dyn tokio::io::AsyncRead + Unpin + Send>>; 2] = [child.stdout.take().map(|s| Box::new(s) as _), child.stderr.take().map(|s| Box::new(s) as _)];
    for mut pipe in pipes.into_iter().flatten() {
        let sender = sender.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0; 4096];
            while let Ok(read @ 1..) = pipe.read(&mut buffer).await {
                if sender.send(buffer[..read].to_vec()).is_err() {
                    break;
                }
            }
        });
    }
    drop(sender);
    // The process group to stop with it: none with `ChildOnly`, whose CLI leads no group.
    let (mut stdin, pid) = (child.stdin.take(), child.id().filter(|_| group == Group::Whole));
    let (mut seen, mut url, mut user_code, mut asked) = (Vec::new(), None::<String>, None::<String>, false);
    // Output read since the last code went in (`None` once answered), when an error in it is
    // checked against the CLI still running, codes refused, whether any code went in, and whether
    // the CLI refused the last one (then a failed exit is that refusal, however late it comes).
    let (mut reply, mut recheck, mut rejected, mut coded, mut refused) = (None::<Vec<u8>>, None::<tokio::time::Instant>, 0, false, false);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            Some(chunk) = chunks.recv() => {
                if seen.len() < MAX_SCAN {
                    seen.extend_from_slice(&chunk);
                }
                let text = strip_ansi(&String::from_utf8_lossy(&seen));
                let found = url.is_none().then(|| cli.url(&text)).flatten();
                if let Some(found) = &found {
                    // Both CLIs say "browser" when they open it themselves.
                    if !text.contains("browser") {
                        open(found);
                    }
                    url = Some(found.clone());
                }
                let code = user_code.is_none().then(|| cli.code(&text)).flatten();
                if code.is_some() {
                    user_code = code.clone();
                }
                let seen_now = |state| Seen { state, url: url.as_deref(), user_code: user_code.as_deref(), rejected };
                if found.is_some() || code.is_some() {
                    emit(seen_now("waiting"));
                }
                if !asked && text.contains("Paste code") {
                    asked = true;
                    emit(seen_now("needs-code"));
                }
                // An error about the code: if the CLI is still running a moment later, it waits for another.
                if let Some(reply) = reply.as_mut() {
                    if reply.len() < MAX_SCAN {
                        reply.extend_from_slice(&chunk);
                    }
                    let after = strip_ansi(&String::from_utf8_lossy(reply));
                    if recheck.is_none() && REFUSED.iter().any(|word| after.contains(word)) {
                        recheck = Some(tokio::time::Instant::now() + REFUSAL_GRACE);
                        refused = true;
                    }
                }
            }
            () = tokio::time::sleep_until(recheck.unwrap_or_else(tokio::time::Instant::now)), if recheck.is_some() => {
                recheck = None;
                if matches!(child.try_wait(), Ok(None)) {
                    reply = None;
                    rejected += 1;
                    emit(Seen { state: "needs-code", url: url.as_deref(), user_code: user_code.as_deref(), rejected });
                }
            }
            status = child.wait() => {
                let ok = status.is_ok_and(|s| s.success());
                // Whatever it started goes with it (`Whole` only).
                stop_group(pid);
                if ok {
                    return Ok(());
                }
                // It refused the last code, then exited (counted once, if it waited long enough).
                if refused {
                    return Err(Failure::Rejected);
                }
                // The reason may still be in the pipes; they close with the process.
                let _ = tokio::time::timeout(Duration::from_secs(1), async {
                    while let Some(chunk) = chunks.recv().await {
                        seen.extend_from_slice(&chunk);
                        if let Some(reply) = reply.as_mut() {
                            reply.extend_from_slice(&chunk);
                        }
                    }
                })
                .await;
                let answer = coded.then(|| reply.as_deref().map(|bytes| strip_ansi(&String::from_utf8_lossy(bytes))).unwrap_or_default());
                return Err(Failure::from_output(&strip_ansi(&String::from_utf8_lossy(&seen)), answer.as_deref()));
            }
            message = control.recv() => match message {
                Some(Control::Code(code)) => {
                    // Output already read was printed before this code: only what comes after it
                    // answers the code. (What the CLI printed but isn't read yet can't be told
                    // apart; Claude prints its prompt and then waits, printing nothing between.)
                    while let Ok(chunk) = chunks.try_recv() {
                        if seen.len() < MAX_SCAN {
                            seen.extend_from_slice(&chunk);
                        }
                    }
                    let line = format!("{code}\n");
                    let written = match stdin.as_mut() {
                        Some(pipe) => {
                            let write = async { pipe.write_all(line.as_bytes()).await?; pipe.flush().await };
                            matches!(tokio::time::timeout(WRITE_WAIT, write).await, Ok(Ok(())))
                        }
                        None => false,
                    };
                    if !written {
                        // Its stdin may be closed because it finished (a code sent twice, say).
                        if exited_ok(&mut child, pid).await {
                            return Ok(());
                        }
                        stop(&mut child, pid).await;
                        return Err(Failure::CodeNotPassed);
                    }
                    // Only what the CLI prints from now on answers this code.
                    (reply, recheck, coded, refused) = (Some(Vec::new()), None, true, false);
                }
                Some(Control::Cancel) | None => {
                    // A Cancel that crossed a sign-in finishing by itself doesn't undo it.
                    if exited_ok(&mut child, pid).await {
                        return Ok(());
                    }
                    stop(&mut child, pid).await;
                    return Err(Failure::Cancelled);
                }
            },
            () = &mut deadline => {
                stop(&mut child, pid).await;
                return Err(Failure::TimedOut);
            }
        }
    }
}

/// Drives the login to the end and reports `done` only when the account's folder holds a login.
async fn finish<V: Future<Output = bool>>(id: &str, child: Child, control: UnboundedReceiver<Control>, timeout: Duration, emit: impl Fn(Update), open: impl Fn(&str), verify: impl FnOnce() -> V) {
    let update = |state, url: Option<&str>, message: Option<&str>| Update { id: id.to_owned(), state, url: url.map(str::to_owned), message: message.map(str::to_owned) };
    // The CLI may have opened this computer's browser: that stays open however it ends.
    let outcome = drive(child, control, timeout, LOCAL, |seen| emit(update(seen.state, seen.url, None)), open).await;
    let outcome = match outcome {
        Ok(()) if verify().await => Ok(()),
        Ok(()) => Err("The sign-in finished, but no saved login was found in this account's folder."),
        Err(failure) => Err(failure.local()),
    };
    if let Ok(mut runs) = RUNS.lock() {
        runs.remove(id);
    }
    emit(match outcome {
        Ok(()) => update("done", None, None),
        Err(reason) => update("failed", None, Some(reason)),
    });
}

/// Whether the pool now counts the account as signed in (the check Settings shows).
async fn signed_in(provider: String, id: &str) -> bool {
    let Ok(members) = crate::account_pool::account_pool_status(provider).await else { return false };
    members.iter().filter_map(|m| serde_json::to_value(m).ok()).any(|m| m["id"] == id && m["signedIn"] == true)
}

fn send(id: &str, message: Control) -> Result<()> {
    let runs = RUNS.lock().map_err(|e| e.to_string())?;
    runs.get(id).ok_or("This account isn't signing in.")?.send(message).map_err(|_| "This account isn't signing in.".into())
}

#[tauri::command]
pub async fn account_sign_in_start(app: tauri::AppHandle, id: String) -> Result<()> {
    let connection = crate::connections::get(&id).ok_or("This account no longer exists.")?;
    let provider = connection.provider.clone();
    if !crate::account_pool::POOLED.contains(&provider.as_str()) {
        return Err("One-click sign-in is available for Claude Code and Codex accounts.".into());
    }
    // Without its own folder the login would replace the main setup's.
    if connection.config_dir.is_none() {
        return Err("Give this account its own config folder first.".into());
    }
    let launch = crate::connections::launch(&connection)?;
    let name = if provider == "codex" { "Codex" } else { "Claude Code" };
    let path = launch.executable.clone().or_else(|| crate::providers::executable(&provider)).ok_or_else(|| format!("Could not find {name}. Install it or set its path in Settings."))?;
    let mut command = crate::providers::provider_command(&provider, &path)?;
    command.args(if provider == "codex" { &["login"][..] } else { &["auth", "login", "--claudeai"][..] });
    command.envs(launch.env.iter().map(|(k, v)| (k, v)));
    prepare(&mut command, LOCAL);
    let (sender, control) = unbounded_channel();
    let child = {
        let mut runs = RUNS.lock().map_err(|e| e.to_string())?;
        if runs.contains_key(&id) {
            return Err("This account is already signing in.".into());
        }
        let child = command.spawn().map_err(|_| format!("Could not start {name}. Install it or set its path in Settings."))?;
        runs.insert(id.clone(), sender);
        child
    };
    tauri::async_runtime::spawn(async move {
        let emit = |update: Update| { let _ = app.emit(EVENT, update); };
        let open = |url: &str| { tauri::async_runtime::spawn(crate::open_external_url(url.to_owned())); };
        finish(&id, child, control, TIMEOUT, emit, open, || signed_in(provider, &id)).await;
    });
    Ok(())
}

#[tauri::command]
pub async fn account_sign_in_code(id: String, code: String) -> Result<()> {
    let code = valid_code(&code)?.to_owned();
    send(&id, Control::Code(code))
}

#[tauri::command]
pub async fn account_sign_in_cancel(id: String) -> Result<()> {
    send(&id, Control::Cancel)
}

#[cfg(all(test, unix))]
#[path = "account_sign_in_tests.rs"]
mod tests;
