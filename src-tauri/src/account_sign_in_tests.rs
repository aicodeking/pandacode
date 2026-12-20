use super::*;
use std::sync::Arc;

#[test]
fn links_are_taken_only_from_allowed_hosts_once_complete() {
    assert_eq!(sign_in_url("visit: https://claude.com/cai/oauth/authorize?code=true&x=1\n").as_deref(), Some("https://claude.com/cai/oauth/authorize?code=true&x=1"));
    let codex = "Starting local login server on http://localhost:1455.\n\nhttps://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1455 \n";
    assert_eq!(sign_in_url(codex).as_deref(), Some("https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A1455"));
    // Not printed in full yet.
    assert_eq!(sign_in_url("https://claude.com/cai/oauth/auth"), None);
    for bad in ["https://evil.com/x ", "https://claude.com.evil.com/x ", "https://user@claude.ai/x ", "https://claude.ai:8443/x ", "http://claude.ai/x ", "https://localhost:1455/cb ", "https://notanthropic.com/ "] {
        assert_eq!(sign_in_url(bad), None, "{bad}");
    }
    assert!(sign_in_url("see https://evil.com/a then https://console.anthropic.com/b\n").is_some_and(|u| u.starts_with("https://console.anthropic.com/")));
    assert!(sign_in_url("https://www.claude.ai/x\nhttps://chatgpt.com/y\n").is_some());
}

/// What `codex login --device-auth` prints (codex-rs login/src/device_code_auth.rs), colours included.
const CODEX_DEVICE: &str = "\nWelcome to Codex [v\x1b[90m0.171.0\x1b[0m]\n\x1b[90mOpenAI's command-line coding agent\x1b[0m\n\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   \x1b[94mhttps://auth.openai.com/codex/device\x1b[0m\n\n2. Enter this one-time code \x1b[90m(expires in 15 minutes)\x1b[0m\n   \x1b[94mK7QD-3MZPX\x1b[0m\n\n\x1b[90mDevice codes are a common phishing target. Never share this code.\x1b[0m\n";

#[test]
fn codex_device_sign_in_yields_its_link_and_one_time_code() {
    let text = strip_ansi(CODEX_DEVICE);
    assert!(!text.contains('\u{1b}'));
    assert_eq!(sign_in_url(&text).as_deref(), Some("https://auth.openai.com/codex/device"));
    assert_eq!(device_code(&text).as_deref(), Some("K7QD-3MZPX"));
    // Not printed in full yet, no marker, or something that is not a code.
    assert_eq!(device_code(&strip_ansi(&CODEX_DEVICE[..CODEX_DEVICE.find("3MZPX").unwrap()])), None);
    assert_eq!(device_code("visit https://claude.com/x\nABCD-EFGH\n"), None);
    assert_eq!(device_code("one-time code\n  rm -rf / \n"), None);
    assert_eq!(device_code(&format!("one-time code\n{}\n", "A".repeat(33))), None);
}

#[test]
fn osc_hyperlinks_and_other_escapes_are_stripped() {
    let url = "https://claude.com/cai/oauth/authorize?code=true&state=x";
    let printed = format!("Browser didn't open? Use the url below to sign in:\n\n\x1b]8;;{url}\x07{url}\x1b]8;;\x07\n");
    assert_eq!(strip_ansi(&printed), format!("Browser didn't open? Use the url below to sign in:\n\n{url}\n"));
    assert_eq!(sign_in_url(&strip_ansi(&printed)).as_deref(), Some(url));
    // ST-terminated OSC, a window title, a charset switch, keypad mode, DCS, a lone ESC at the end.
    assert_eq!(strip_ansi(&format!("\x1b]8;id=1;{url}\x1b\\link\x1b]8;;\x1b\\ ok")), "link ok");
    assert_eq!(strip_ansi("\x1b]0;title\x07a\x1b(Bb\x1b=c\x1bPq#0\x1b\\d\x1b"), "abcd");
    assert_eq!(strip_ansi("plain"), "plain");
}

#[test]
fn known_cli_failures_get_their_own_reason() {
    assert_eq!(Failure::from_output("OAuth error: Invalid code", None), Failure::Rejected);
    assert_eq!(Failure::from_output("Login failed: Couldn't log in", None), Failure::Rejected);
    assert_eq!(Failure::from_output("device code login is not enabled for this Codex server.", None), Failure::DeviceAuthOff);
    assert_eq!(Failure::from_output("port 1455 already in use", None), Failure::InUse);
    assert_eq!(Failure::from_output("something else", None), Failure::Unfinished);
    assert_eq!(Failure::from_output("error: unexpected argument '--device-auth' found", None), Failure::Outdated);
    assert_eq!(Failure::from_output("error: Found argument '--device-auth' which wasn't expected", None), Failure::Outdated);
}

#[test]
fn codes_must_be_one_printable_line() {
    assert_eq!(valid_code("  abc#def \n"), Ok("abc#def"));
    assert!(valid_code("").is_err());
    assert!(valid_code("a\nb").is_err());
    assert!(valid_code("a\u{7}b").is_err());
    assert!(valid_code(&"x".repeat(MAX_CODE + 1)).is_err());
    assert!(valid_code(&"x".repeat(MAX_CODE)).is_ok());
}

fn fake(script: &str) -> Child {
    fake_in(script, Group::ChildOnly)
}

fn fake_in(script: &str, group: Group) -> Child {
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", script]);
    prepare(&mut command, group);
    command.spawn().unwrap()
}

type Log = Arc<std::sync::Mutex<Vec<Update>>>;

/// Runs a fake login to the end; returns the updates and the links PandaCode opened.
async fn run(id: &str, script: &str, verified: bool, before: impl FnOnce(UnboundedSender<Control>, Log) -> tokio::task::JoinHandle<()>) -> (Vec<Update>, Vec<String>) {
    let (sender, control) = unbounded_channel();
    RUNS.lock().unwrap().insert(id.into(), sender.clone());
    let (log, opened): (Log, Arc<std::sync::Mutex<Vec<String>>>) = Default::default();
    let helper = before(sender, log.clone());
    let emit = { let log = log.clone(); move |u: Update| log.lock().unwrap().push(u) };
    let open = { let opened = opened.clone(); move |u: &str| opened.lock().unwrap().push(u.into()) };
    finish(id, fake(script), control, Duration::from_secs(10), emit, open, || async move { verified }).await;
    helper.abort();
    assert!(!RUNS.lock().unwrap().contains_key(id));
    let updates = log.lock().unwrap().clone();
    let opened = opened.lock().unwrap().clone();
    (updates, opened)
}

fn states(updates: &[Update]) -> Vec<&str> {
    updates.iter().map(|u| u.state).collect()
}

#[tokio::test]
async fn a_link_then_a_successful_exit_is_done() {
    // Codex-like: the link on stderr, no word about a browser, so PandaCode opens it.
    let (updates, opened) = run("a", "echo 'SECRET-TOKEN-xyz'; echo 'go to https://auth.openai.com/oauth/authorize?a=1' >&2; sleep 0.3; exit 0", true, |_, _| tokio::spawn(async {})).await;
    assert_eq!(states(&updates), ["waiting", "done"]);
    assert_eq!(updates[0].url.as_deref(), Some("https://auth.openai.com/oauth/authorize?a=1"));
    assert_eq!(opened, ["https://auth.openai.com/oauth/authorize?a=1"]);
    assert!(!serde_json::to_string(&updates).unwrap().contains("SECRET"));
}

#[tokio::test]
async fn drive_reports_a_device_code_with_its_link() {
    let (sender, control) = unbounded_channel();
    type Logged = (String, Option<String>, Option<String>);
    let log: Arc<std::sync::Mutex<Vec<Logged>>> = Default::default();
    // The fake CLI exits once it reads a line, which is sent only after the code was reported.
    let script = format!("printf '%b' '{}'; read x; exit 0", CODEX_DEVICE.replace('\x1b', "\\033").replace('\n', "\\n").replace('\'', "'\"'\"'"));
    let emit = {
        let log = log.clone();
        move |seen: Seen<'_>| {
            let (s, u, c) = (seen.state, seen.url, seen.user_code);
            log.lock().unwrap().push((s.into(), u.map(Into::into), c.map(Into::into)));
            if c.is_some() {
                let _ = sender.send(Control::Code("go".into()));
            }
        }
    };
    assert_eq!(drive(fake(&script), control, Duration::from_secs(10), Group::ChildOnly, emit, |_| {}).await, Ok(()));
    let last = log.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, ("waiting".into(), Some("https://auth.openai.com/codex/device".into()), Some("K7QD-3MZPX".into())));
}

#[tokio::test]
async fn a_pasted_code_reaches_stdin_and_finishes() {
    let script = "echo 'Opening browser to sign in'; echo 'visit: https://claude.com/cai/oauth?x=1'; printf 'Paste code here if prompted > '; read code; [ \"$code\" = 'abc#def' ]";
    let (updates, opened) = run("b", script, true, |sender, log| tokio::spawn(async move {
        while !log.lock().unwrap().iter().any(|u| u.state == "needs-code") { tokio::time::sleep(Duration::from_millis(20)).await; }
        sender.send(Control::Code("abc#def".into())).unwrap();
    })).await;
    assert_eq!(states(&updates), ["waiting", "needs-code", "done"]);
    assert_eq!(updates[1].url.as_deref(), Some("https://claude.com/cai/oauth?x=1"));
    // The CLI opened the browser itself.
    assert!(opened.is_empty());
}

#[tokio::test]
async fn a_rejected_code_unsaved_login_and_cancel_fail_with_a_reason() {
    let rejected = "echo 'https://claude.com/a'; echo 'Login failed: That code wasn'\"'\"'t accepted.'; exit 1";
    let (updates, _) = run("c", rejected, true, |_, _| tokio::spawn(async {})).await;
    assert_eq!(updates.last().unwrap().message.as_deref(), Some("That code wasn't accepted. Start the sign-in again to get a new code."));
    let (updates, _) = run("d", "exit 0", false, |_, _| tokio::spawn(async {})).await;
    assert_eq!(states(&updates), ["failed"]);
    let (updates, _) = run("e", "echo 'https://claude.com/a'; sleep 30", true, |sender, log| tokio::spawn(async move {
        while log.lock().unwrap().is_empty() { tokio::time::sleep(Duration::from_millis(20)).await; }
        sender.send(Control::Cancel).unwrap();
    })).await;
    assert_eq!(states(&updates), ["waiting", "failed"]);
    assert_eq!(updates[1].message.as_deref(), Some("Sign-in cancelled."));
}

/// Drives `script`, sending `code` once it asks for one; returns the outcome and every refusal count seen.
async fn drive_with_code(script: &str, code: &str) -> (std::result::Result<(), Failure>, Vec<u32>) {
    let (sender, control) = unbounded_channel();
    let counts: Arc<std::sync::Mutex<Vec<u32>>> = Default::default();
    let emit = {
        let (counts, code) = (counts.clone(), code.to_owned());
        move |seen: Seen<'_>| {
            counts.lock().unwrap().push(seen.rejected);
            if seen.state == "needs-code" && seen.rejected == 0 {
                let _ = sender.send(Control::Code(code.clone()));
            }
        }
    };
    let outcome = drive(fake(script), control, Duration::from_secs(10), Group::ChildOnly, emit, |_| {}).await;
    let counts = counts.lock().unwrap().clone();
    (outcome, counts)
}

#[tokio::test]
async fn a_cli_that_exits_on_a_bad_code_fails_without_asking_again() {
    let script = "echo 'https://claude.com/a browser'; printf 'Paste code here if prompted > '; read a; echo 'Invalid code' >&2; exit 1";
    let (outcome, counts) = drive_with_code(script, "nope").await;
    assert_eq!(outcome, Err(Failure::Rejected));
    assert!(counts.iter().all(|n| *n == 0), "{counts:?}");
}

#[tokio::test]
async fn a_code_sent_after_the_cli_finished_reading_is_no_failure() {
    // The CLI takes the code, closes its stdin and exits successfully a moment later; a second
    // code meanwhile can't be written, which must not undo the sign-in.
    let (sender, control) = unbounded_channel();
    sender.send(Control::Code("good".into())).unwrap();
    let late = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = sender.send(Control::Code("dup".into()));
        sender
    });
    let outcome = drive(fake("read a; exec 0<&-; sleep 0.3; exit 0"), control, Duration::from_secs(10), Group::ChildOnly, |_| {}, |_| {}).await;
    assert_eq!(outcome, Ok(()));
    drop(late.await.unwrap());
}

#[tokio::test]
async fn a_cancel_that_crosses_a_finishing_sign_in_keeps_it() {
    let (sender, control) = unbounded_channel();
    sender.send(Control::Cancel).unwrap();
    // Still running when Cancel arrives, exits successfully within the grace.
    assert_eq!(drive(fake("sleep 0.2; exit 0"), control, Duration::from_secs(10), Group::ChildOnly, |_| {}, |_| {}).await, Ok(()));
    let (sender, control) = unbounded_channel();
    sender.send(Control::Cancel).unwrap();
    assert_eq!(drive(fake("sleep 30"), control, Duration::from_secs(10), Group::ChildOnly, |_| {}, |_| {}).await, Err(Failure::Cancelled));
}

#[tokio::test]
async fn a_good_code_followed_by_an_unrelated_error_is_no_refusal() {
    let script = "echo 'https://claude.com/a browser'; printf 'Paste code here if prompted > '; read a; echo 'Login successful, telemetry error'; sleep 1; exit 0";
    let (outcome, counts) = drive_with_code(script, "good").await;
    assert_eq!(outcome, Ok(()));
    assert!(counts.iter().all(|n| *n == 0), "{counts:?}");
}

/// A fake CLI that starts a background process and writes its pid to a file, then runs `rest`;
/// with `cancel`, a Cancel is waiting for it. Returns the outcome and the background pid.
async fn leaves(name: &str, group: Group, rest: &str, cancel: bool) -> (std::result::Result<(), Failure>, i32) {
    let file = std::env::temp_dir().join(format!("pandacode-sign-in-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let script = format!("sleep 600 & echo $! > '{}'; {rest}", file.display());
    let (sender, control) = unbounded_channel();
    if cancel {
        // Drive waits the exit grace (2 s in tests) before stopping it: the pid is on file by then.
        sender.send(Control::Cancel).unwrap();
    }
    let outcome = drive(fake_in(&script, group), control, Duration::from_secs(10), group, |_| {}, |_| {}).await;
    let pid = std::fs::read_to_string(&file).unwrap().trim().parse().unwrap();
    let _ = std::fs::remove_file(&file);
    (outcome, pid)
}

fn alive(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Whether `pid` is gone once the system reaps it (no signal to wait on); kills it if not.
async fn gone(pid: i32) -> bool {
    for _ in 0..200 {
        if !alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    unsafe { libc::kill(pid, libc::SIGKILL) };
    false
}

/// Whether `pid` still runs; kills it either way (cleanup).
fn survived(pid: i32) -> bool {
    let up = alive(pid);
    unsafe { libc::kill(pid, libc::SIGKILL) };
    up
}

#[cfg(unix)]
#[tokio::test]
async fn a_local_sign_in_leaves_what_its_cli_started_and_a_remote_one_stops_it() {
    // This computer's sign-in: the CLI may have started the browser, which must stay open,
    // whether it signed in or was cancelled.
    let (outcome, kept) = leaves("keep-ok", LOCAL, "exit 0", false).await;
    assert_eq!(outcome, Ok(()));
    assert!(survived(kept), "a successful local sign-in killed what its CLI started");
    let (outcome, kept) = leaves("keep-cancel", LOCAL, "wait", true).await;
    assert_eq!(outcome, Err(Failure::Cancelled));
    assert!(survived(kept), "a cancelled local sign-in killed what its CLI started");
    // Another computer's sign-in: nothing it started may linger, however it ends.
    let (outcome, stopped) = leaves("stop-ok", REMOTE, "exit 0", false).await;
    assert_eq!(outcome, Ok(()));
    assert!(gone(stopped).await, "a successful remote sign-in left what its CLI started running");
    let (outcome, stopped) = leaves("stop-cancel", REMOTE, "wait", true).await;
    assert_eq!(outcome, Err(Failure::Cancelled));
    assert!(gone(stopped).await, "a cancelled remote sign-in left what its CLI started running");
}

#[tokio::test]
async fn a_refusal_before_the_last_code_does_not_decide_a_failed_exit() {
    // Claude asked again after "bad" (counted at once), took "good", then failed for another reason.
    let (sender, control) = unbounded_channel();
    let emit = move |seen: Seen<'_>| {
        if seen.state == "needs-code" {
            let _ = sender.send(Control::Code(if seen.rejected == 0 { "bad" } else { "good" }.into()));
        }
    };
    let script = "printf 'visit: https://claude.com/a browser\\nPaste code here if prompted > '; read a; echo 'Invalid code' >&2; read b; echo 'network down' >&2; exit 1";
    assert_eq!(drive(fake(script), control, Duration::from_secs(10), Group::ChildOnly, emit, |_| {}).await, Err(Failure::Unfinished));
    // A refusal after the last code still decides it.
    assert_eq!(Failure::from_output("Invalid code", Some("")), Failure::Unfinished);
    assert_eq!(Failure::from_output("Invalid code", Some("Invalid code")), Failure::Rejected);
    // Codex takes no code: its whole output is read.
    assert_eq!(Failure::from_output("error: invalid_grant", None), Failure::Rejected);
}

#[tokio::test]
async fn only_output_after_the_code_answers_it() {
    // A refusal printed before the code went in is no answer to it.
    let script = "echo 'https://claude.com/a browser'; echo 'Invalid code (left over from an earlier try)'; printf 'Paste code here if prompted > '; read a; sleep 0.5; exit 0";
    let (outcome, counts) = drive_with_code(script, "good").await;
    assert_eq!(outcome, Ok(()));
    assert!(counts.iter().all(|n| *n == 0), "{counts:?}");
}

#[tokio::test]
async fn a_refusal_then_a_slow_failed_exit_is_a_refused_code_counted_once() {
    // The CLI refuses the code and exits only after the grace that counts the refusal.
    let late = REFUSAL_GRACE.as_secs_f32() + 0.5;
    let script = format!("printf 'Paste code here if prompted > '; read a; echo 'Invalid code' >&2; sleep {late}; exit 1");
    let (sender, control) = unbounded_channel();
    let counts: Arc<std::sync::Mutex<Vec<u32>>> = Default::default();
    let emit = {
        let counts = counts.clone();
        move |seen: Seen<'_>| {
            if seen.state == "needs-code" {
                if seen.rejected == 0 {
                    let _ = sender.send(Control::Code("bad".into()));
                }
                counts.lock().unwrap().push(seen.rejected);
            }
        }
    };
    let outcome = drive(fake(&script), control, Duration::from_secs(10), LOCAL, emit, |_| {}).await;
    assert_eq!(outcome, Err(Failure::Rejected));
    assert_eq!(*counts.lock().unwrap(), [0, 1], "asked once, refused once");
}

#[test]
fn a_codex_code_laid_out_differently_is_still_found_after_its_link() {
    // The code on the label's own line.
    let same_line = "1. Open https://auth.openai.com/codex/device\n2. Enter this one-time code: K7QD-3MZPX\n";
    assert_eq!(device_code(same_line).as_deref(), Some("K7QD-3MZPX"));
    // No label at all.
    let unlabelled = "Visit https://auth.openai.com/codex/device and enter ABCD-12EF (expires in 15 minutes)\n";
    assert_eq!(device_code(unlabelled).as_deref(), Some("ABCD-12EF"));
    // Not before the link, not cut off, not lower case, not a longer word.
    assert_eq!(device_code("ABCD-1234 then https://auth.openai.com/codex/device\n"), None);
    assert_eq!(device_code("https://auth.openai.com/codex/device ABCD-12"), None);
    assert_eq!(device_code("https://auth.openai.com/codex/device code abcd-1234\n"), None);
    assert_eq!(device_code("https://auth.openai.com/codex/device see X-ABCD-1234\n"), None);
    // Codex's own layout still comes from its label.
    assert_eq!(device_code(&strip_ansi(CODEX_DEVICE)).as_deref(), Some("K7QD-3MZPX"));
}

/// What `claude auth login --claudeai` prints with a pipe for its terminal (Claude Code 2.x): the
/// link on claude.com, then the prompt the host waits for. A change in that wording fails here.
const CLAUDE_LOGIN: &str = "Opening browser to sign in…\nIf the browser didn't open, visit: https://claude.com/cai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&scope=user%3Aprofile+user%3Ainference&state=Zm9v\nPaste code here if prompted > ";

#[tokio::test]
async fn claude_codes_current_sign_in_output_shows_its_page_and_asks_for_the_code() {
    let script = format!("printf '%s' '{}'; read code; [ \"$code\" = good ]", CLAUDE_LOGIN.replace('\'', "'\"'\"'"));
    let (sender, control) = unbounded_channel();
    type States = Vec<(String, Option<String>)>;
    let log: Arc<std::sync::Mutex<States>> = Default::default();
    let emit = {
        let log = log.clone();
        move |seen: Seen<'_>| {
            log.lock().unwrap().push((seen.state.into(), seen.url.map(Into::into)));
            if seen.state == "needs-code" {
                let _ = sender.send(Control::Code("good".into()));
            }
        }
    };
    assert_eq!(drive(fake(&script), control, Duration::from_secs(10), REMOTE, emit, |_| {}).await, Ok(()));
    let log = log.lock().unwrap();
    let url = log.last().and_then(|(_, url)| url.clone()).expect("the link");
    assert!(url.starts_with("https://claude.com/cai/oauth/authorize?code=true&client_id="), "{url}");
    assert_eq!(log.last().unwrap().0, "needs-code");
}


/// What `gh auth login --web` prints without a terminal (cli/cli internal/authflow/flow.go).
const GH_DEVICE: &str = "! First copy your one-time code: 1A2B-C3D4\nOpen this URL to continue in your web browser: https://github.com/login/device\n";

#[test]
fn gh_device_sign_in_yields_githubs_device_page_and_its_code() {
    let (url, code) = (|text: &str| Cli::Github.url(text), |text: &str| Cli::Github.code(text));
    assert_eq!(url(GH_DEVICE).as_deref(), Some(GITHUB_DEVICE));
    assert_eq!(code(GH_DEVICE).as_deref(), Some("1A2B-C3D4"));
    // Not printed in full yet.
    assert_eq!(code("! First copy your one-time code: 1A2B-C3D4"), None);
    assert_eq!(url("Open this URL: https://github.com/login/device"), None);
    // Only that exact page: no other GitHub link, host or scheme.
    for bad in ["https://github.com/login/device?next=x ", "https://github.com/login/device/ ", "https://github.com/login/oauth/authorize ", "https://github.com/evil/repo ", "https://github.com.evil.com/login/device ", "http://github.com/login/device ", "https://gist.github.com/login/device ", "https://user@github.com/login/device "] {
        assert_eq!(url(bad), None, "{bad}");
    }
    // Only GitHub's code shape.
    for bad in ["one-time code: 1A2B-C3D45\n", "one-time code: 1a2b-c3d4\n", "one-time code: 1A2B_C3D4\n", "one-time code: ABC-1234\n", "one-time code: rm -rf /\n"] {
        assert_eq!(code(bad), None, "{bad}");
    }
    // gh reads no other CLI's link or code, and Claude Code and Codex never take GitHub's.
    assert_eq!(code(&strip_ansi(CODEX_DEVICE)), None);
    assert_eq!(Cli::Agent.url(GH_DEVICE), None);
    assert_eq!(Cli::Agent.code("! First copy your one-time code: 1A2B-C3D4 \n"), None);
    assert_eq!(Cli::Agent.code(&strip_ansi(CODEX_DEVICE)).as_deref(), Some("K7QD-3MZPX"));
}

#[test]
fn an_old_gh_without_a_flag_is_outdated() {
    assert_eq!(Failure::from_output("unknown flag: --web\nUsage:  gh auth login [flags]", None), Failure::Outdated);
}

#[tokio::test]
async fn drive_reports_gh_device_code_and_page_and_finishes_when_gh_exits() {
    let (sender, control) = unbounded_channel();
    type Logged = (String, Option<String>, Option<String>);
    let seen: Arc<std::sync::Mutex<Vec<Logged>>> = Default::default();
    // The fake gh exits once it reads a line, sent only after its code was reported (GitHub approved it).
    let script = format!("printf '%b' '{}'; read x; exit 0", GH_DEVICE.replace('\n', "\\n"));
    let emit = {
        let seen = seen.clone();
        move |s: Seen<'_>| {
            seen.lock().unwrap().push((s.state.into(), s.url.map(Into::into), s.user_code.map(Into::into)));
            if s.user_code.is_some() && s.url.is_some() {
                let _ = sender.send(Control::Code("approved".into()));
            }
        }
    };
    assert_eq!(drive_cli(Cli::Github, fake_in(&script, Group::Whole), control, Duration::from_secs(10), Group::Whole, emit, |_| {}).await, Ok(()));
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last, ("waiting".into(), Some(GITHUB_DEVICE.into()), Some("1A2B-C3D4".into())));
}

#[tokio::test]
async fn a_cancelled_gh_sign_in_is_stopped() {
    let (sender, control) = unbounded_channel();
    let script = format!("printf '%b' '{}'; read x; read y", GH_DEVICE.replace('\n', "\\n"));
    let emit = move |s: Seen<'_>| {
        if s.user_code.is_some() && s.url.is_some() {
            let _ = sender.send(Control::Cancel);
        }
    };
    assert_eq!(drive_cli(Cli::Github, fake_in(&script, Group::Whole), control, Duration::from_secs(10), Group::Whole, emit, |_| {}).await, Err(Failure::Cancelled));
}
