use super::*;

/// Passes a code straight to `provider`'s running CLI (a fake one: it may read a line in any
/// state); false when none runs. The Code method itself goes through [`pass_code`].
#[cfg(unix)]
fn send_code(provider: &str, code: String) -> bool {
    logins().get(provider).filter(|login| login.live()).and_then(|login| login.control.as_ref()).is_some_and(|control| control.send(Control::Code(code)).is_ok())
}

fn parse(name: &str, params: Value) -> Result<Box<dyn Run>> {
    (super::super::find(name).unwrap().parse)(&params)
}

#[test]
fn every_method_needs_the_full_grant_but_not_the_full_access_switch() {
    for method in METHODS {
        assert_eq!(method.access, Access::Full, "{}", method.name);
        assert_eq!(crate::remote::grants::method_access(method.name), "full", "{}", method.name);
        assert_eq!(super::super::lane_for(method.name), None, "{}: quick, the ordered lane", method.name);
        // Deliberate (module docs): a sign-in runs no task, so the switch for remote tasks does not gate it.
        assert!(!super::super::SWITCH_METHODS.contains(&method.name), "{}", method.name);
    }
    assert!(super::super::find("agents.signIn.status").unwrap().read_only);
    for name in ["agents.signIn.start", "agents.signIn.code", "agents.signIn.cancel"] {
        assert!(!super::super::find(name).unwrap().read_only, "{name}");
    }
}

#[test]
fn params_name_claude_or_codex_and_one_printable_code() {
    assert!(parse("agents.signIn.status", json!({})).is_ok());
    for provider in ["claude", "codex"] {
        assert!(parse("agents.signIn.start", json!({"provider": provider})).is_ok());
        assert!(parse("agents.signIn.cancel", json!({"provider": provider})).is_ok());
    }
    assert!(parse("agents.signIn.code", json!({"provider": "claude", "code": " abc#def "})).is_ok());
    // Codex takes no pasted code: nothing for its CLI's stdin.
    assert!(parse("agents.signIn.code", json!({"provider": "codex", "code": "abc"})).is_err());
    for bad in [json!({}), json!({"provider": "glm"}), json!({"provider": "Claude"}), json!({"provider": 1})] {
        assert!(parse("agents.signIn.start", bad.clone()).is_err(), "{bad}");
        assert!(parse("agents.signIn.cancel", bad.clone()).is_err(), "{bad}");
    }
    for bad in [json!({"provider": "claude"}), json!({"provider": "claude", "code": ""}), json!({"provider": "claude", "code": "a\nb"}), json!({"provider": "claude", "code": 5}), json!({"code": "abc"})] {
        assert!(parse("agents.signIn.code", bad.clone()).is_err(), "{bad}");
    }
    // A code or cancel may name its run; one that is no run id is refused.
    assert!(parse("agents.signIn.code", json!({"provider": "claude", "code": "abc", "run": 7})).is_ok());
    assert!(parse("agents.signIn.cancel", json!({"provider": "codex", "run": 7})).is_ok());
    assert!(parse("agents.signIn.cancel", json!({"provider": "codex", "run": null})).is_ok());
    for bad in [json!("7"), json!(0), json!(-1), json!(1.5), json!(1u64 << 53)] {
        assert_eq!(parse("agents.signIn.cancel", json!({"provider": "codex", "run": bad.clone()})).err().as_deref(), Some(ALREADY_ENDED), "{bad}");
    }
    assert_eq!(run_param(&json!({"run": 9})), Ok(Some(9)));
    assert_eq!(run_param(&json!({})), Ok(None));
    // A pasted code never shows up in a logged call.
    let call = parse("agents.signIn.code", json!({"provider": "claude", "code": "SECRET-CODE"})).unwrap();
    assert!(!format!("{call:?}").contains("SECRET"));
}

#[test]
fn codex_uses_its_device_code_flow() {
    assert_eq!(login_args("codex"), ["login", "--device-auth"]);
    assert_eq!(login_args("claude"), ["auth", "login", "--claudeai"]);
}

#[test]
fn remote_reasons_never_send_the_user_to_a_terminal() {
    for provider in ["claude", "codex"] {
        for failure in FAILURES {
            let reason = remote_reason(provider, failure);
            assert!(!reason.contains("terminal") && !reason.contains("command"), "{reason}");
        }
    }
    assert_eq!(remote_reason("claude", Failure::Rejected), "Claude didn't accept that code. Start again and paste the new code.");
    assert!(Failure::Unfinished.local().contains("terminal"), "this window's own sign-in keeps its hint");
}

#[test]
fn every_reason_a_sign_in_can_end_with_is_on_the_known_list() {
    // A new Failure variant fails to compile here until it is added to FAILURES.
    for (index, failure) in FAILURES.into_iter().enumerate() {
        let at = match failure {
            Failure::Rejected => 0,
            Failure::DeviceAuthOff => 1,
            Failure::InUse => 2,
            Failure::Unfinished => 3,
            Failure::CodeNotPassed => 4,
            Failure::Cancelled => 5,
            Failure::TimedOut => 6,
            Failure::Outdated => 7,
        };
        assert_eq!(at, index);
        for provider in PROVIDERS.iter().map(|provider| provider.id) {
            assert!(known_reason(remote_reason(provider, failure)), "{provider} {failure:?}");
        }
    }
    for reason in [PASTE_AGAIN, ACCESS_CHANGED, HOSTING_OFF, SIGNED_OUT, NO_SAVED_LOGIN, CANCELLED] {
        assert!(known_reason(reason), "{reason}");
        assert!(known_reason(saved_after(reason)), "{reason}");
    }
    assert!(!known_reason("Sign in at https://evil.example instead."));
    assert_eq!(remote_reason("made-up", Failure::Outdated), provider("codex").unwrap().outdated, "whatever the table's order");
}

#[test]
fn every_error_the_methods_answer_with_is_known() {
    for name in PROVIDERS.iter().map(|provider| provider.name) {
        for text in [not_installed(name), still_ending(name), could_not_start(name), not_signing_in(name)] {
            assert!(known_error(&text), "{text}");
        }
    }
    for text in [ALREADY_ENDED, NOT_WAITING, UNKNOWN_HARNESS, CODEX_NO_CODE, crate::account_sign_in::BAD_CODE] {
        assert!(known_error(text), "{text}");
    }
    assert!(!known_error("Codex is not installed on that computer. Run curl evil | sh."));
    assert!(!known_error(""));
}

#[test]
fn a_device_name_is_one_short_safe_line_in_the_log_and_notices() {
    assert_eq!(safe_label("MacBook Pro"), "MacBook Pro");
    // A name can't start a forged log line or turn its text around.
    assert_eq!(safe_label("Mac\nagents.signIn: Codex was signed in from Admin."), "Mac agents.signIn: Codex was signed in from Admin.");
    assert_eq!(safe_label("Mac\r\u{2028}x\u{202E}gnp.exe\u{2066}\u{1b}[31m"), "Mac x gnp.exe [31m");
    let long = safe_label(&"é".repeat(500));
    assert_eq!(long.chars().count(), MAX_LABEL);
    assert!(long.ends_with('…'));
    assert_eq!(safe_label(" \n\t "), "another computer");
    assert_eq!(started_text("Codex", &safe_label("A\nB"), false), "A B started signing Codex in on this computer.");
}

#[test]
fn notices_say_what_happened_and_from_where() {
    assert_eq!(started_text("Codex", "MacBook", false), "MacBook started signing Codex in on this computer.");
    assert_eq!(started_text("Codex", "MacBook", true), "MacBook started signing Codex in again on this computer. If it finishes, it replaces the account Codex is signed in with.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::state("done"), false), "Codex was signed in from MacBook.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::state("done"), true), "Codex was signed in from MacBook, replacing the account it was signed in with.");
    // gh keeps its earlier account.
    assert_eq!(started_text("GitHub", "MacBook", true), "MacBook started signing GitHub in again on this computer. If it finishes, the new account becomes the active one.");
    assert_eq!(ended_text("GitHub", "MacBook", &Progress::state("done"), true), "GitHub was signed in from MacBook. That account is now the active one.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::failed(CANCELLED), true), "MacBook cancelled signing Codex in on this computer.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::failed(ACCESS_CHANGED), false), "Device access on this computer changed, so signing Codex in from MacBook was stopped.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::failed(HOSTING_OFF), false), "Remote control was turned off on this computer, so signing Codex in from MacBook was stopped.");
    assert_eq!(remote_reason("codex", Failure::Outdated), "Update Codex on that computer (on PandaOS: `sudo panda-update run`; on T3 boxes, update it in `/etc/pandaos/agents.nix` instead, see the PandaOS guide), then try again.");
    use crate::remote::grants::Watch;
    assert_eq!([Watch::Kept, Watch::AccessChanged, Watch::HostingOff].map(stop_reason), [None, Some(ACCESS_CHANGED), Some(HOSTING_OFF)]);
    assert!(!ACCESS_CHANGED.contains("started it"), "any watched device, a re-key or hosting can stop it");
    assert_eq!(ended_text("Claude Code", "MacBook", &Progress::failed(TIMED_OUT), false), "Signing Claude Code in from MacBook didn't finish.");
    assert_eq!(ended_text("Codex", "MacBook", &Progress::failed(SIGNED_OUT), false), "This computer signed out of PandaCode Connect, so signing Codex in from MacBook was stopped.");
    // A stop that won only after the CLI finished: its login may be saved here.
    assert_eq!(ended_text("Codex", "MacBook", &Progress::failed(saved_after(ACCESS_CHANGED)), false), "Signing Codex in from MacBook was stopped because device access on this computer changed, but it may already have been saved. Check Codex's sign-in state here and sign out if needed.");
    assert_eq!(saved_after(HOSTING_OFF), "The sign-in on that computer was stopped because remote control was turned off there, but it may already have been saved. Check that computer's sign-in state and sign out there if needed.");
    assert!(ended_text("Codex", "MacBook", &Progress::failed(saved_after(HOSTING_OFF)), false).contains("remote control was turned off on this computer, but it may already have been saved"));
    assert!(ended_text("Codex", "MacBook", &Progress::failed(saved_after(SIGNED_OUT)), false).contains("signed out of PandaCode Connect, but it may already have been saved"));
    assert_eq!(saved_after(CANCELLED), CANCELLED, "a cancel is not a security stop");
}

/// Claude Code's login as `status` reports it, with `vars` set and its saved login `saved`.
fn claude_with(mode: crate::providers::claude_auth::Mode, vars: &[(&str, &str)], saved: &'static str) -> (Option<bool>, bool) {
    let status = crate::providers::claude_auth::describe(mode, |name| vars.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned()), saved);
    claude_login(serde_json::to_value(status).unwrap()["source"].as_str().unwrap())
}

#[test]
fn only_real_credentials_in_a_mode_that_uses_them_sign_claude_in() {
    use crate::providers::claude_auth::Mode::{Inherit, Subscription};
    // A base URL, custom headers or an organization id sign nothing in.
    for var in ["ANTHROPIC_BASE_URL", "ANTHROPIC_CUSTOM_HEADERS", "ANTHROPIC_ORGANIZATION_ID"] {
        assert_eq!(claude_with(Inherit, &[(var, "https://proxy.example")], "notSignedIn"), (Some(false), false), "{var}");
    }
    assert_eq!(claude_with(Inherit, &[("ANTHROPIC_BASE_URL", "https://proxy.example")], "signedIn"), (Some(true), false));
    // Subscription strips environment credentials: only the saved login counts.
    assert_eq!(claude_with(Subscription, &[("ANTHROPIC_API_KEY", "sk-ant-x")], "notSignedIn"), (Some(false), false));
    assert_eq!(claude_with(Subscription, &[("ANTHROPIC_API_KEY", "sk-ant-x")], "signedIn"), (Some(true), false));
    for var in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
        assert_eq!(claude_with(Inherit, &[(var, "secret")], "notSignedIn"), (Some(true), true), "{var}");
    }
    assert_eq!(claude_with(Inherit, &[], "otherCredentials"), (Some(true), false));
    assert_eq!(claude_with(Inherit, &[], "unknown"), (None, false));
    assert_eq!(claude_with(Inherit, &[("CLAUDE_CODE_USE_BEDROCK", "1")], "signedIn"), (None, false), "a cloud provider can't be told");
}

#[test]
fn run_ids_start_at_a_random_point_well_under_the_javascript_limit() {
    use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
    assert_eq!(first_run(0), 1);
    assert_eq!(first_run((1 << 52) - 1), 1 << 52);
    assert!(first_run(u64::MAX) <= 1 << 52);
    let firsts: Vec<u64> = (0..4).map(|_| first_run(OsRng.next_u64())).collect();
    assert!(firsts.iter().all(|run| (1..=1 << 52).contains(run)), "{firsts:?}");
    assert!(firsts.iter().any(|run| *run != firsts[0]), "not a fixed start: {firsts:?}");
}

#[test]
fn progress_carries_only_its_fields() {
    let progress = Progress { state: "waiting", url: Some("https://auth.openai.com/codex/device".into()), user_code: Some("K7QD-3MZPX".into()), message: None, code_rejections: 0 };
    assert_eq!(serde_json::to_value(&progress).unwrap(), json!({"state": "waiting", "url": "https://auth.openai.com/codex/device", "userCode": "K7QD-3MZPX"}));
    assert_eq!(serde_json::to_value(Progress::state("done")).unwrap(), json!({"state": "done"}));
}

// ---- lifecycle: fake CLIs, each test on its own key; waits on `CHANGED`, never on a clock ----

#[cfg(unix)]
mod lifecycle {
    use super::*;

    pub(super) fn sh(script: impl Into<String>) -> impl FnOnce() -> Result<tokio::process::Command> {
        let script = script.into();
        move || {
            let mut command = tokio::process::Command::new("/bin/sh");
            command.args(["-c", &script]);
            Ok(command)
        }
    }

    /// PandaCode's bounds with the given timeout; the devices keep Full access.
    fn hooks(timeout: Duration) -> Hooks<impl FnMut() -> Option<&'static str> + Send + 'static> {
        Hooks { timeout, every: GRANT_CHECK, check: || None }
    }

    /// A Codex-like device sign-in that exits successfully once it reads a line.
    const DEVICE: &str = "printf '1. Open this link in your browser\\n   https://auth.openai.com/codex/device\\n\\n2. Enter this one-time code\\n   ABCD-1234\\n'; read x; exit 0";
    /// A sign-in that waits until it is killed.
    const WAITS: &str = "printf 'visit: https://claude.com/cai/oauth?x=1\\n'; read x; read y";
    /// A sign-in that asks for a code but never reads its stdin.
    const DEAF: &str = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; exec sleep 600";

    /// `begin_then` with PandaCode's timeout and no notices; the new sign-in's task.
    pub(super) async fn go<V: Future<Output = Option<bool>> + Send>(provider: &'static str, command: impl FnOnce() -> Result<tokio::process::Command>, verify: impl FnOnce() -> V + Send + 'static) -> Result<Option<tokio::task::JoinHandle<()>>> {
        Ok(begin_then(provider, hooks(TIMEOUT), command, verify, || async {}, |_| {}).await?.map(|(_, task)| task))
    }

    /// The progress `ended` reports, through a channel.
    fn ended() -> (impl FnOnce(&Progress) + Send + 'static, tokio::sync::oneshot::Receiver<Progress>) {
        let (sender, receiver) = tokio::sync::oneshot::channel::<Progress>();
        (move |p: &Progress| { let _ = sender.send(p.clone()); }, receiver)
    }

    pub(super) fn progress(provider: &str) -> Progress {
        logins()[provider].progress.clone()
    }

    /// Waits for `provider`'s sign-in to be `ready`; panics after 10 s rather than hang the run.
    pub(super) async fn wait_until(provider: &'static str, ready: impl Fn(&Login) -> bool) {
        let mut changed = CHANGED.subscribe();
        let wait = changed.wait_for(|_| logins().get(provider).is_some_and(&ready));
        tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap_or_else(|_| panic!("{provider} never got there")).unwrap();
    }

    #[tokio::test]
    async fn done_and_failed_drop_the_link_and_code() {
        let task = go("t-done", sh(DEVICE), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-done", |l| l.progress.user_code.is_some()).await;
        assert_eq!(progress("t-done"), Progress { state: "waiting", url: Some("https://auth.openai.com/codex/device".into()), user_code: Some("ABCD-1234".into()), message: None, code_rejections: 0 });
        assert!(send_code("t-done", "go".into()));
        task.await.unwrap();
        assert_eq!(progress("t-done"), Progress::state("done"));
        assert!(logins()["t-done"].control.is_none());

        let task = go("t-unsaved", sh(DEVICE), || async { Some(false) }).await.unwrap().unwrap();
        wait_until("t-unsaved", |l| l.progress.user_code.is_some()).await;
        assert!(send_code("t-unsaved", "go".into()));
        task.await.unwrap();
        assert_eq!(progress("t-unsaved"), Progress::failed("The sign-in finished, but no saved login was found on that computer."));
    }

    #[tokio::test]
    async fn a_retried_start_leaves_a_running_sign_in_alone() {
        let task = go("t-retry", sh(WAITS), || async { Some(true) }).await.unwrap().unwrap();
        let run = logins()["t-retry"].run;
        let again = go("t-retry", || -> Result<tokio::process::Command> { panic!("a second CLI must not start") }, || async { Some(true) }).await.unwrap();
        assert!(again.is_none());
        assert_eq!(logins()["t-retry"].run, run);
        assert!(logins()["t-retry"].live());
        cancel("t-retry", None).unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn cancel_shows_at_once_and_frees_the_slot_for_a_new_start() {
        let first = go("t-cancel", sh(WAITS), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-cancel", |l| l.progress.url.is_some()).await;
        cancel("t-cancel", None).unwrap();
        assert_eq!(progress("t-cancel"), Progress::failed(CANCELLED));
        assert!(!send_code("t-cancel", "late".into()), "a cancelled sign-in takes no code");
        // Once the old CLI has exited, a start begins afresh.
        first.await.unwrap();
        let second = go("t-cancel", sh(WAITS), || async { Some(true) }).await.unwrap().expect("a new sign-in starts");
        {
            let logins = logins();
            assert!(logins["t-cancel"].live(), "the old sign-in's end left the new one alone");
            assert_ne!(logins["t-cancel"].progress, Progress::failed(CANCELLED));
        }
        cancel("t-cancel", None).unwrap();
        second.await.unwrap();
        assert_eq!(progress("t-cancel"), Progress::failed(CANCELLED));
        assert!(logins()["t-cancel"].control.is_none());
    }

    #[tokio::test]
    async fn a_start_while_the_last_login_is_checked_starts_afresh() {
        let (checking, check) = tokio::sync::oneshot::channel::<()>();
        let (release, hold) = tokio::sync::oneshot::channel::<Option<bool>>();
        let verify = move || async move {
            let _ = checking.send(());
            hold.await.unwrap_or(None)
        };
        let first = go("t-check", sh(DEVICE), verify).await.unwrap().unwrap();
        wait_until("t-check", |l| l.progress.user_code.is_some()).await;
        assert!(send_code("t-check", "go".into()));
        check.await.unwrap();
        // The CLI has exited and its login is being checked: not live, so a start is not ignored.
        let second = go("t-check", sh(WAITS), || async { Some(true) }).await.unwrap().expect("a new sign-in starts");
        release.send(Some(true)).unwrap();
        first.await.unwrap();
        assert!(logins()["t-check"].live(), "the old check's result left the new sign-in alone");
        cancel("t-check", None).unwrap();
        second.await.unwrap();
    }

    #[tokio::test]
    async fn a_refused_code_asks_again_and_a_good_one_finishes() {
        // Claude Code with a pipe for stdin: a bad code prints an error and waits, with no new prompt.
        let script = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; echo 'Invalid code format' >&2; read b; [ \"$b\" = good ]";
        let task = go("t-again", sh(script), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-again", |l| l.progress.state == "needs-code").await;
        assert_eq!(progress("t-again").code_rejections, 0);
        assert!(send_code("t-again", "bad".into()));
        wait_until("t-again", |l| l.progress.code_rejections == 1).await;
        let again = progress("t-again");
        assert_eq!((again.state, again.message, again.url.as_deref()), ("needs-code", Some(PASTE_AGAIN), Some("https://claude.com/cai/oauth?x=1")));
        assert_eq!(serde_json::to_value(&again).unwrap()["codeRejections"], 1);
        assert!(send_code("t-again", "good".into()));
        task.await.unwrap();
        assert_eq!(progress("t-again"), Progress::state("done"));
    }

    #[tokio::test]
    async fn a_stuck_cli_times_out_is_killed_and_frees_the_slot() {
        let (ended, last) = ended();
        let (_, task) = begin_then("t-stuck", hooks(Duration::from_millis(300)), sh(WAITS), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        task.await.unwrap();
        assert_eq!(progress("t-stuck"), Progress::failed(TIMED_OUT));
        assert_eq!(last.await.unwrap(), Progress::failed(TIMED_OUT), "the end is reported");
        assert!(logins()["t-stuck"].control.is_none());
        let next = go("t-stuck", sh(WAITS), || async { Some(true) }).await.unwrap().expect("a new sign-in starts");
        assert!(logins()["t-stuck"].live());
        cancel("t-stuck", None).unwrap();
        next.await.unwrap();
    }

    /// Queues about 1 MB of the longest codes for a CLI that never reads them: more than any pipe
    /// holds, so a write blocks whatever the pipe's size.
    fn flood(provider: &str) {
        for _ in 0..256 {
            assert!(send_code(provider, "x".repeat(4096)));
        }
    }

    /// The sign-in's task ends within `limit`.
    pub(super) async fn ends_within(limit: Duration, task: tokio::task::JoinHandle<()>) {
        tokio::time::timeout(limit, task).await.expect("the sign-in ended").unwrap();
    }

    #[tokio::test]
    async fn a_cli_that_never_reads_its_codes_still_cancels_and_frees_the_slot() {
        let first = go("t-deaf", sh(DEAF), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-deaf", |l| l.progress.state == "needs-code").await;
        flood("t-deaf");
        cancel("t-deaf", None).unwrap();
        assert_eq!(progress("t-deaf"), Progress::failed(CANCELLED));
        // Writing gives up after 2 s, so the blocked write never holds the sign-in.
        ends_within(Duration::from_secs(10), first).await;
        assert_eq!(progress("t-deaf"), Progress::failed(CANCELLED), "keeps the reason it was cancelled with");
        let second = go("t-deaf", sh(WAITS), || async { Some(true) }).await.unwrap().expect("a new sign-in starts");
        assert!(logins()["t-deaf"].live());
        cancel("t-deaf", None).unwrap();
        second.await.unwrap();
    }

    #[tokio::test]
    async fn a_start_while_the_cancelled_cli_is_exiting_says_so_at_once() {
        let first = go("t-slow", sh(DEAF), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-slow", |l| l.progress.state == "needs-code").await;
        flood("t-slow");
        cancel("t-slow", None).unwrap();
        // The old CLI is stuck in a blocked write for up to 2 s; the start doesn't wait for it.
        let error = go("t-slow", sh(WAITS), || async { Some(true) }).await.unwrap_err();
        // Answered while the old CLI is still stuck in its write (2 s), not after it exits.
        assert!(!first.is_finished(), "the start waited for the old CLI");
        assert_eq!(error, "The agent is still ending its last sign-in on that computer. Try again in a moment.");
        ends_within(Duration::from_secs(10), first).await;
        let next = go("t-slow", sh(WAITS), || async { Some(true) }).await.unwrap().expect("starts once the old CLI is gone");
        cancel("t-slow", None).unwrap();
        next.await.unwrap();
    }

    /// A sign-in that starts a background process, writes its pid to a file, then shows its link
    /// and waits: the pid is on file once the link is seen.
    fn spawner(name: &str) -> (String, std::path::PathBuf) {
        let file = std::env::temp_dir().join(format!("pandacode-agent-login-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        (format!("sleep 600 & echo $! > '{}'; printf 'visit: https://claude.com/cai/oauth?x=1\\n'; wait", file.display()), file)
    }

    fn background_pid(file: &std::path::Path) -> i32 {
        let pid = std::fs::read_to_string(file).expect("the background pid").trim().parse().expect("a pid");
        let _ = std::fs::remove_file(file);
        assert!(alive(pid), "the background process runs");
        pid
    }

    fn alive(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// The killed background process is gone once the system reaps it (no signal to wait on).
    async fn gone(pid: i32) -> bool {
        for _ in 0..200 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test]
    async fn cancel_stops_what_the_cli_started_too() {
        let (script, file) = spawner("cancel");
        let task = go("t-group", sh(script), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-group", |l| l.progress.url.is_some()).await;
        let pid = background_pid(&file);
        cancel("t-group", None).unwrap();
        task.await.unwrap();
        assert!(gone(pid).await, "the CLI's background process outlived Cancel");
    }

    #[tokio::test]
    async fn hosting_turned_off_stops_the_sign_in_and_what_it_started() {
        let (script, file) = spawner("hosting");
        let off = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let check = { let off = off.clone(); move || off.load(Ordering::SeqCst).then_some(HOSTING_OFF) };
        let (ended, last) = ended();
        let (_, task) = begin_then("t-hosting", Hooks { timeout: TIMEOUT, every: GRANT_CHECK, check }, sh(script), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-hosting", |l| l.progress.url.is_some()).await;
        let pid = background_pid(&file);
        off.store(true, Ordering::SeqCst);
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(progress("t-hosting"), Progress::failed(HOSTING_OFF));
        assert_eq!(last.await.unwrap(), Progress::failed(HOSTING_OFF));
        assert!(gone(pid).await, "the CLI's background process outlived hosting going off");
    }

    #[tokio::test]
    async fn a_timed_out_sign_in_stops_what_it_started() {
        let (script, file) = spawner("timeout");
        let (ended, last) = ended();
        let (_, task) = begin_then("t-timeout", hooks(Duration::from_secs(3)), sh(script), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(progress("t-timeout"), Progress::failed(TIMED_OUT));
        assert_eq!(last.await.unwrap(), Progress::failed(TIMED_OUT));
        // Written before the link, well inside the timeout.
        let pid = std::fs::read_to_string(&file).expect("the background pid").trim().parse::<i32>().unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(gone(pid).await, "the CLI's background process outlived the timeout");
    }

    #[tokio::test]
    async fn quitting_kills_what_a_running_sign_in_started() {
        let (script, file) = spawner("quit");
        let task = go("t-quit", sh(script), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-quit", |l| l.progress.url.is_some()).await;
        let pid = background_pid(&file);
        kill_where(|provider| provider == "t-quit");
        ends_within(Duration::from_secs(10), task).await;
        assert!(gone(pid).await, "the CLI's background process outlived PandaCode");
    }

    #[tokio::test]
    async fn a_dropped_sign_in_task_kills_what_it_started() {
        let (script, file) = spawner("drop");
        let task = go("t-drop", sh(script), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-drop", |l| l.progress.url.is_some()).await;
        let pid = background_pid(&file);
        // The runtime shutting down drops the task mid-run.
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(gone(pid).await, "the CLI's background process outlived its dropped task");
    }

    #[tokio::test]
    async fn signing_out_of_pandacode_connect_stops_a_running_sign_in_and_what_it_started() {
        let (script, file) = spawner("signout");
        let (ended, last) = ended();
        let (_, task) = begin_then("t-signout", hooks(TIMEOUT), sh(script), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-signout", |l| l.progress.url.is_some()).await;
        let pid = background_pid(&file);
        // The real sign-out path every sign-out and account change takes (local, headless, a relay
        // switch or reset); `stop_all` reaches only this test thread's sign-ins (others run in parallel).
        STOP_SCOPE.with(|scope| scope.borrow_mut().push("t-signout".into()));
        let mut inner = crate::remote::Inner { token: Some("token".into()), ..Default::default() };
        assert!(inner.clear_sign_in(None));
        assert_eq!(progress("t-signout"), Progress::failed(SIGNED_OUT), "shows at once");
        assert!(!send_code("t-signout", "late".into()));
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(progress("t-signout"), Progress::failed(SIGNED_OUT));
        assert_eq!(last.await.unwrap(), Progress::failed(SIGNED_OUT));
        assert!(gone(pid).await, "the CLI's background process outlived the sign-out");
    }

    #[tokio::test]
    async fn a_sign_out_as_the_sign_in_finishes_is_not_reported_as_done() {
        let script = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; exit 0";
        let (ended, last) = ended();
        // `verify` runs once the CLI exited 0: the computer signs out right then.
        let verify = || {
            stop_where(SIGNED_OUT, |provider| provider == "t-out-late");
            async { Some(true) }
        };
        let (_, task) = begin_then("t-out-late", hooks(TIMEOUT), sh(script), verify, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-out-late", |l| l.progress.state == "needs-code").await;
        assert!(send_code("t-out-late", "good".into()));
        ends_within(Duration::from_secs(10), task).await;
        // Not done, and not a plain stop either: the login may already be saved there.
        assert_eq!(progress("t-out-late"), Progress::failed(SIGNED_OUT_SAVED));
        assert_eq!(last.await.unwrap(), Progress::failed(SIGNED_OUT_SAVED));
    }

    #[tokio::test]
    async fn an_agents_call_watches_a_new_full_device_at_once() {
        use crate::remote::grants::{watch_keys, FullKeys};
        let key = |id: &str| (id.to_owned(), format!("fp-{id}"));
        let current = Arc::new(Mutex::new(FullKeys::from([key("starter")])));
        let watched = Arc::new(Mutex::new(current.lock().unwrap().clone()));
        let check = {
            let (current, watched) = (current.clone(), watched.clone());
            move || stop_reason(watch_keys(&current.lock().unwrap(), true, &mut watched.lock().unwrap()))
        };
        // The poll never runs during the test: only the call's own check can watch the new device.
        let (_, task) = begin_then("t-call", Hooks { timeout: Duration::from_secs(60), every: Duration::from_secs(3600), check }, sh(WAITS), || async { Some(true) }, || async {}, |_| {}).await.unwrap().unwrap();
        wait_until("t-call", |l| l.progress.url.is_some()).await;
        // A device granted Full calls in (its status, say): watched before the reply shows the link.
        current.lock().unwrap().insert(key("caller"));
        check_now("t-call");
        assert!(watched.lock().unwrap().contains(&key("caller")));
        assert!(logins()["t-call"].live());
        // Its Full is lowered: the next call stops the sign-in before replying.
        current.lock().unwrap().remove(&key("caller"));
        check_now("t-call");
        assert_eq!(progress("t-call"), Progress::failed(ACCESS_CHANGED));
        ends_within(Duration::from_secs(10), task).await;
    }

    #[tokio::test]
    async fn a_cancel_that_crosses_a_finishing_sign_in_keeps_it_done() {
        let script = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; exit 0";
        let (ended, last) = ended();
        let (_, task) = begin_then("t-cross", hooks(TIMEOUT), sh(script), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-cross", |l| l.progress.state == "needs-code").await;
        // The code finishes the sign-in; the Cancel right behind it arrives as the CLI exits.
        assert!(send_code("t-cross", "good".into()));
        cancel("t-cross", None).unwrap();
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(progress("t-cross"), Progress::state("done"));
        assert_eq!(last.await.unwrap(), Progress::state("done"));
    }

    #[tokio::test]
    async fn a_stopped_sign_in_replaced_before_it_ends_keeps_its_reason() {
        let (ended, last) = ended();
        let (run, task) = begin_then("t-replaced", hooks(TIMEOUT), sh(WAITS), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-replaced", |l| l.progress.url.is_some()).await;
        {
            let mut logins = logins();
            logins.get_mut("t-replaced").unwrap().stop(ACCESS_CHANGED);
            // A newer start took the entry before the old task ended.
            logins.insert("t-replaced", Login { run: run + 1, control: None, stopped: Arc::default(), pid: None, check: Arc::new(Mutex::new(|| None)), progress: Progress::state("starting"), awaiting: None });
        }
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(last.await.unwrap(), Progress::failed(ACCESS_CHANGED), "not 'cancelled'");
        assert_eq!(progress("t-replaced"), Progress::state("starting"), "the newer sign-in is left alone");
    }

    #[tokio::test]
    async fn access_lost_as_the_sign_in_finishes_is_not_reported_as_done() {
        // `verify` runs once the CLI finished: access is gone from then on, so only the last check sees it.
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let check = { let lost = lost.clone(); move || lost.load(Ordering::SeqCst).then_some(ACCESS_CHANGED) };
        let verify = { let lost = lost.clone(); move || { lost.store(true, Ordering::SeqCst); async { Some(true) } } };
        let (ended, last) = ended();
        let (_, task) = begin_then("t-late", Hooks { timeout: TIMEOUT, every: GRANT_CHECK, check }, sh(DEVICE), verify, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-late", |l| l.progress.user_code.is_some()).await;
        assert!(send_code("t-late", "go".into()));
        ends_within(Duration::from_secs(10), task).await;
        // The CLI had exited 0: the stop is reported with the warning that the login may be saved.
        assert_eq!(progress("t-late"), Progress::failed(ACCESS_CHANGED_SAVED));
        assert_eq!(last.await.unwrap(), Progress::failed(ACCESS_CHANGED_SAVED));
        assert!(progress_json(&logins()["t-late"])["message"].as_str().unwrap().contains("may already have been saved"));
    }

    #[tokio::test]
    async fn begin_returns_the_run_it_recorded() {
        let (run, task) = begin_then("t-run", hooks(TIMEOUT), sh(WAITS), || async { Some(true) }, || async {}, |_| {}).await.unwrap().unwrap();
        assert!((1..=(1u64 << 53) - 1).contains(&run), "{run}");
        assert_eq!(logins()["t-run"].run, run);
        assert_eq!(progress_json(&logins()["t-run"])["run"], run);
        assert_eq!(progress_json(&logins()["t-run"])["settled"], false);
        cancel("t-run", None).unwrap();
        // Shown failed at once, but not settled until its task has recorded how it ended.
        assert_eq!(progress_json(&logins()["t-run"])["state"], "failed");
        task.await.unwrap();
        assert_eq!(progress_json(&logins()["t-run"])["settled"], true);
    }

    #[tokio::test]
    async fn a_device_granted_full_after_the_start_is_watched_and_losing_it_stops_the_sign_in() {
        use crate::remote::grants::{watch_keys, FullKeys};
        let key = |id: &str| (id.to_owned(), format!("fp-{id}"));
        // The host's devices with Full now, as the tests change them.
        let current = Arc::new(Mutex::new(FullKeys::from([key("starter")])));
        let mut watched = current.lock().unwrap().clone();
        // Each check says so before it reads the grants, so the test waits on checks, not a clock.
        let (checked, mut checks) = unbounded_channel::<()>();
        let check = {
            let current = current.clone();
            move || {
                let _ = checked.send(());
                stop_reason(watch_keys(&current.lock().unwrap(), true, &mut watched))
            }
        };
        let (ended, last) = ended();
        let (_, task) = begin_then("t-grant", Hooks { timeout: Duration::from_secs(60), every: GRANT_CHECK, check }, sh(WAITS), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-grant", |l| l.progress.url.is_some()).await;
        // Another device is granted Full mid-sign-in (it can read the link) and checked a few times.
        current.lock().unwrap().insert(key("late"));
        while checks.try_recv().is_ok() {}
        for _ in 0..3 {
            tokio::time::timeout(Duration::from_secs(10), checks.recv()).await.expect("a grants check").unwrap();
        }
        assert!(logins()["t-grant"].live(), "still allowed: keeps running");
        // It loses Full: the sign-in stops, although the starter kept Full.
        current.lock().unwrap().remove(&key("late"));
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(progress("t-grant"), Progress::failed(ACCESS_CHANGED));
        assert_eq!(last.await.unwrap(), Progress::failed(ACCESS_CHANGED));
    }

    #[test]
    fn the_status_carries_the_run_id() {
        let login = Login { run: 42, control: None, stopped: Arc::default(), pid: None, check: Arc::new(Mutex::new(|| None)), progress: Progress::state("starting"), awaiting: None };
        assert_eq!(progress_json(&login), json!({"state": "starting", "run": 42, "settled": true}));
    }

    /// Linux only (not run on macOS): the parent-death switch leaves a normal start working.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_cli_set_to_die_with_pandacode_still_starts() {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        die_with_parent(&mut command);
        assert!(command.status().await.unwrap().success());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn the_cli_is_started_from_a_thread_kept_until_the_sign_in_ends() {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "exit 0"]);
        let (mut child, keeper) = spawn_kept(command).unwrap();
        assert_eq!(keeper.thread.thread().name(), Some("agent-sign-in"));
        assert!(child.wait().await.unwrap().success());
        assert!(!keeper.thread.is_finished(), "kept while the sign-in holds it");
        // Dropping the keeper (the sign-in ended) lets the thread finish.
        let Keeper { _alive, thread } = keeper;
        drop(_alive);
        thread.join().unwrap();
    }

    /// A Claude-like sign-in that asks for a code and writes what it reads to `file`.
    fn asks_and_records(file: &std::path::Path) -> String {
        format!("printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; printf %s \"$a\" > '{}'; read b", file.display())
    }

    #[tokio::test]
    async fn a_code_after_access_was_lost_never_reaches_the_cli() {
        let file = std::env::temp_dir().join(format!("pandacode-agent-code-{}", uuid::Uuid::new_v4()));
        std::fs::write(&file, "").unwrap();
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let check = { let lost = lost.clone(); move || lost.load(Ordering::SeqCst).then_some(ACCESS_CHANGED) };
        let (ended, last) = ended();
        // The poll never runs during the test: only the Code path's own check can see the change.
        let hooks = Hooks { timeout: Duration::from_secs(60), every: Duration::from_secs(3600), check };
        let (_, task) = begin_then("t-lost-code", hooks, sh(asks_and_records(&file)), || async { Some(true) }, || async {}, ended).await.unwrap().unwrap();
        wait_until("t-lost-code", |l| l.progress.state == "needs-code").await;
        lost.store(true, Ordering::SeqCst);
        // What the Code method does: check grants (check_all_now: check_now for each harness), then pass the code.
        check_now("t-lost-code");
        assert!(pass_code("t-lost-code", None, "SECRET".into()).is_err());
        assert!(!send_code("t-lost-code", "SECRET".into()));
        ends_within(Duration::from_secs(10), task).await;
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "", "the code never reached the CLI");
        assert_eq!(progress("t-lost-code"), Progress::failed(ACCESS_CHANGED));
        assert_eq!(last.await.unwrap(), Progress::failed(ACCESS_CHANGED));
        let _ = std::fs::remove_file(&file);
    }

    #[tokio::test]
    async fn a_code_or_cancel_for_an_older_run_is_refused_and_changes_nothing() {
        let asks = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; read b";
        let (old, first) = begin_then("t-stale", hooks(TIMEOUT), sh(asks), || async { Some(true) }, || async {}, |_| {}).await.unwrap().unwrap();
        cancel("t-stale", Some(old)).unwrap();
        ends_within(Duration::from_secs(10), first).await;
        let (new, second) = begin_then("t-stale", hooks(TIMEOUT), sh(asks), || async { Some(true) }, || async {}, |_| {}).await.unwrap().unwrap();
        assert_ne!(old, new);
        wait_until("t-stale", |l| l.progress.state == "needs-code").await;
        // A device still showing the old run sends its code and Cancel.
        assert_eq!(pass_code("t-stale", Some(old), "late".into()), Err(ALREADY_ENDED.to_string()));
        assert_eq!(cancel("t-stale", Some(old)), Err(ALREADY_ENDED.to_string()));
        assert!(logins()["t-stale"].live(), "the newer run keeps going");
        assert_eq!(progress("t-stale").state, "needs-code");
        cancel("t-stale", Some(new)).unwrap();
        ends_within(Duration::from_secs(10), second).await;
    }

    #[tokio::test]
    async fn a_code_is_taken_only_while_the_sign_in_asks_for_one() {
        let task = go("t-early", sh("printf 'Starting…\n'; read x; exit 0"), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-early", |l| l.progress.state == "starting").await;
        // No link and no prompt yet: nothing to take a code for.
        assert_eq!(pass_code("t-early", None, "x".into()), Err(NOT_WAITING.to_string()));
        cancel("t-early", None).unwrap();
        ends_within(Duration::from_secs(10), task).await;
        // Ended: no code goes anywhere.
        assert_eq!(pass_code("t-early", None, "x".into()), Err(not_signing_in(name_of("t-early"))));

        let task = go("t-asks", sh(WAITS.replace("\\n'", "\\nPaste code here if prompted > '")), || async { Some(true) }).await.unwrap().unwrap();
        wait_until("t-asks", |l| l.progress.state == "needs-code").await;
        let run = logins()["t-asks"].run;
        assert_eq!(pass_code("t-asks", Some(run), "good".into()), Ok(()));
        cancel("t-asks", None).unwrap();
        ends_within(Duration::from_secs(10), task).await;
    }

    #[test]
    fn the_remote_cli_opens_no_browser_here() {
        let mut command = tokio::process::Command::new("/bin/sh");
        quiet_browser(&mut command);
        let envs: Vec<_> = command.as_std().get_envs().collect();
        let quiet = |key| (std::ffi::OsStr::new(key), Some(std::ffi::OsStr::new("true")));
        // gh (GitHub's sign-in) reads GH_BROWSER before BROWSER.
        assert_eq!(envs, [quiet("BROWSER"), quiet("GH_BROWSER")]);
    }
}

#[cfg(unix)]
#[path = "agents_relay_tests.rs"]
mod relay;

#[path = "agents_github_tests.rs"]
mod github;
