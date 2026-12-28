//! GitHub (gh) as the third harness signed in from another computer: gh's status parsed to its
//! login only, its params, and a whole sign-in, cancel and sign-out through the relay path with a
//! fake host and a fake gh.
use super::*;

#[test]
fn gh_signs_in_with_its_device_flow_for_https_git() {
    assert_eq!(login_args("github"), ["auth", "login", "--hostname", "github.com", "--git-protocol", "https", "--web"]);
    assert_eq!(name_of("github"), "GitHub");
}

#[test]
fn gh_auth_status_gives_only_signed_in_and_the_active_login() {
    // gh 2.40 and later: every account, the active one first, with a masked token.
    let current = "github.com\n  ✓ Logged in to github.com account octo-cat (keyring)\n  - Active account: true\n  - Git operations protocol: https\n  - Token: gho_************************************\n  - Token scopes: 'gist', 'read:org', 'repo', 'workflow'\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n";
    assert_eq!(crate::github::auth_status(true, current), (Some(true), Some("octo-cat".into())));
    // Older gh.
    let older = "github.com\n  ✓ Logged in to github.com as octocat (/home/agent/.config/gh/hosts.yml)\n  ✓ Git operations for github.com configured to use https protocol.\n  ✓ Token: *******************\n";
    assert_eq!(crate::github::auth_status(true, older), (Some(true), Some("octocat".into())));
    // Signed out only when gh says so. A saved account it couldn't sign in with is unknown: gh says
    // "invalid" for a DNS failure or a 5xx too.
    assert_eq!(crate::github::auth_status(false, "You are not logged into any GitHub hosts. To log in, run: gh auth login\n"), (Some(false), None));
    let invalid = "github.com\n  X Failed to log in to github.com account octocat (default)\n  - Active account: true\n  - The token in default is invalid.\n";
    assert_eq!(crate::github::auth_status(false, invalid), (None, Some("octocat".into())));
    assert_eq!(crate::github::auth_status(false, "You are not logged into any accounts on github.com\n"), (Some(false), None));
    // Anything else (no network, say) can't be told; a success without a known line is signed in.
    assert_eq!(crate::github::auth_status(false, "error connecting to api.github.com\n"), (None, None));
    assert_eq!(crate::github::auth_status(true, "something new\n"), (Some(true), None));
    // Never anything but a login-shaped name.
    assert_eq!(crate::github::auth_status(true, "Logged in to github.com account <img src=x> (keyring)\n").1, None);
    assert_eq!(crate::github::auth_status(true, "Logged in to github.com account gho_SECRET:x (keyring)\n").1, None);
    // gh 2.40+: an invalid active account is unknown, never the valid inactive one's state.
    let mixed = "github.com\n  X Failed to log in to github.com account octocat (keyring)\n  - Active account: true\n  - The token in keyring is invalid.\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n";
    assert_eq!(crate::github::auth_status(false, mixed), (None, Some("octocat".into())));
    assert_eq!(crate::github::auth_accounts(mixed), [Some("octocat".into()), Some("other".into())]);
    // The active account is the one counted, wherever it is listed.
    let second = "github.com\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n\n  ✓ Logged in to github.com account octocat (keyring)\n  - Active account: true\n";
    assert_eq!(crate::github::auth_status(true, second), (Some(true), Some("octocat".into())));
    // Another host's section after github.com's is not part of its block.
    let hosts = "github.com\n  ✓ Logged in to github.com account octocat (keyring)\n  - Active account: true\n\nmycorp.ghe.com\n  X Failed to log in to mycorp.ghe.com account dev (keyring)\n  - Active account: true\n  - The token in keyring is invalid.\n";
    assert_eq!(crate::github::auth_status(false, hosts), (Some(true), Some("octocat".into())));
    // gh couldn't check the active account in time: unknown, never the valid inactive one's state.
    let timeout = "github.com\n  X Timeout trying to log in to github.com account octocat (keyring)\n  - Active account: true\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n";
    assert_eq!(crate::github::auth_status(false, timeout), (None, Some("octocat".into())));
    // Accounts without an active one, or a token's (no name): not another account's state either.
    let none_active = "github.com\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n";
    assert_eq!(crate::github::auth_status(true, none_active), (None, None));
    let token = |line: &str| format!("github.com\n  X {line} github.com using token (GH_TOKEN)\n  - Active account: true\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n");
    assert_eq!(crate::github::auth_status(false, &token("Failed to log in to")), (Some(false), None));
    assert_eq!(crate::github::auth_status(false, &token("Timeout trying to log in to")), (None, None));
    // Older gh's invalid token: still saved, without a name; one from the environment is not.
    let older_invalid = |source: &str| format!("github.com\n  X github.com: authentication failed\n  - The github.com token in {source} is no longer valid.\n");
    let saved = older_invalid("/home/a/.config/gh/hosts.yml");
    assert_eq!((crate::github::auth_status(false, &saved), crate::github::auth_accounts(&saved)), ((None, None), vec![None]));
    assert_eq!(crate::github::auth_status(false, &older_invalid("GH_TOKEN")), (Some(false), None));
    // An Enterprise Managed User.
    assert_eq!(crate::github::auth_status(true, "github.com\n  ✓ Logged in to github.com account octo_acme (keyring)\n  - Active account: true\n"), (Some(true), Some("octo_acme".into())));
}

#[test]
fn a_github_login_is_letters_digits_inner_underscores_and_single_inner_hyphens() {
    for good in ["a", "octo-cat", "0x1", "a_b", "octo-cat_acme", &"a".repeat(39)] {
        assert!(crate::github::valid_github_login(good), "{good}");
    }
    for bad in ["", "-a", "a-", "a--b", "_a", "a_", "a b", "a_b\n", "<b>a_b</b>", "é", &"a".repeat(40)] {
        assert!(!crate::github::valid_github_login(bad), "{bad}");
        assert!(!known_error(&still_signed_in(Some(bad))), "{bad}");
    }
}

#[test]
fn a_token_in_the_environment_is_how_github_signs_in() {
    let env = |vars: &'static [(&'static str, &'static str)]| move |name: &str| vars.iter().find(|(key, _)| *key == name).map(|(_, value)| std::ffi::OsString::from(value));
    assert!(github_env_token(env(&[("GH_TOKEN", "x")])));
    assert!(github_env_token(env(&[("GITHUB_TOKEN", "x")])));
    assert!(!github_env_token(env(&[("GH_TOKEN", "")])));
    assert!(!github_env_token(env(&[("HOME", "/x")])));
    for text in [GITHUB_ENV, SIGNING_IN, WHICH_ACCOUNT] {
        assert!(known_error(text), "{text}");
    }
}

#[cfg(unix)]
mod relay {
    use super::super::lifecycle::sh;
    use super::*;
    use crate::remote::grants::Scope;

    /// A host with only gh installed: its fake `gh auth login` prints gh's device code and page, then
    /// waits for one line (GitHub approving the code) and saves a "login" (a file the status reads).
    #[derive(Clone, Default)]
    struct GhHost {
        scope: Scope,
        saved: std::path::PathBuf,
        calls: Arc<Mutex<Vec<&'static str>>>,
        /// Device access changes as the sign-in's login is checked (after GitHub approved it).
        lose_access: bool,
        lost: Arc<std::sync::atomic::AtomicBool>,
        /// A token in the environment signs gh in.
        env: bool,
        /// Every harness installed, and `gh auth status` takes 25 s.
        slow: bool,
        /// gh's logout runs, then gh switches to another account (the sign-out errors).
        switched: bool,
        /// The calling device loses Full access while a start waits for gh's status.
        revoke_in_status: bool,
        revoked: Arc<std::sync::atomic::AtomicBool>,
        notices: Arc<Mutex<Vec<String>>>,
    }

    impl GhHost {
        fn new(scope: Scope) -> Self {
            let saved = std::env::temp_dir().join(format!("pandacode-gh-login-{}", uuid::Uuid::new_v4()));
            GhHost { scope, saved, ..Default::default() }
        }
    }

    /// The sign-in tests share the one GitHub row (`logins()["github"]`), so they run one at a time.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Ends the GitHub sign-in a failed test left running and forgets its row, so the next one starts
    /// from nothing.
    struct EndSignIn;

    impl Drop for EndSignIn {
        fn drop(&mut self) {
            kill_where(uses_gh);
            logins().retain(|id, _| !uses_gh(id));
        }
    }

    /// This test's turn at the GitHub row; dropped in order, so the row is clean before the next turn.
    async fn one_at_a_time() -> (EndSignIn, tokio::sync::MutexGuard<'static, ()>) {
        let turn = ONE_AT_A_TIME.lock().await;
        (EndSignIn, turn)
    }

    impl Host for GhHost {
        fn admit(&self, method: &str) -> Result<()> {
            let scope = if self.revoked.load(std::sync::atomic::Ordering::SeqCst) { Scope::Control } else { self.scope };
            crate::remote::grants::answer_as(scope, "Home NAS", ME, method)
        }
        fn label(&self) -> String {
            "Laptop".into()
        }
        fn installed(&self, provider: &'static str) -> bool {
            provider == "github" || self.slow
        }
        fn command(&self, provider: &'static str) -> Result<tokio::process::Command> {
            assert_eq!(provider, "github");
            sh(format!("echo '  - Token: gho_SECRET'; printf '! First copy your one-time code: 1A2B-C3D4\\nOpen this URL to continue in your web browser: https://github.com/login/device\\n'; read approved; touch '{}'", self.saved.display()))()
        }
        fn login_state(&self, provider: &'static str) -> impl Future<Output = (Option<bool>, bool)> + Send {
            let saved = provider == "github" && self.saved.exists();
            if saved && self.lose_access {
                self.lost.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            async move { (Some(saved), false) }
        }
        async fn shown_state(&self, provider: &'static str) -> handlers::Shown {
            if !uses_gh(provider) {
                return handlers::Shown { signed_in: Some(false), ..Default::default() };
            }
            if self.revoke_in_status {
                self.revoked.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            let saved = self.saved.exists() || self.env;
            if self.slow {
                tokio::time::sleep(Duration::from_secs(25)).await;
            }
            handlers::Shown { signed_in: Some(saved), environment: self.env, account: saved.then(|| "octocat".to_owned()) }
        }
        fn blocked(&self, _: &'static str) -> Option<&'static str> {
            self.env.then_some(GITHUB_ENV)
        }
        fn after_sign_in(&self, provider: &'static str) -> impl Future<Output = ()> + Send {
            assert_eq!(provider, "github");
            self.calls.lock().unwrap().push("setup-git");
            async {}
        }
        fn sign_out(&self, _: &'static str) -> impl Future<Output = Result<()>> + Send {
            self.calls.lock().unwrap().push("logout");
            let _ = std::fs::remove_file(&self.saved);
            let switched = self.switched;
            async move { if switched { Err(still_signed_in(Some("other"))) } else { Ok(()) } }
        }
        fn watch(&self) -> impl FnMut() -> Option<&'static str> + Send + 'static {
            let lost = self.lost.clone();
            move || lost.load(std::sync::atomic::Ordering::SeqCst).then_some(ACCESS_CHANGED)
        }
        fn notice(&self, text: String) {
            self.notices.lock().unwrap().push(text);
        }
    }

    const ME: &str = "3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d";

    /// One action as the window sends it, through agent_login's checks and the registry's parse.
    async fn ask(host: &GhHost, action: &str, run: Option<u64>) -> Result<Value> {
        use crate::remote::agent_login::{sign_in, Ask};
        let provider = (action != "status").then_some("github");
        let send = |method: &'static str, params: Value| async move {
            let registered = crate::remote::methods::find(method).expect("a registry method");
            assert_eq!(registered.access, crate::remote::methods::Access::Full);
            (registered.parse)(&params)?;
            serve(host, method, parse_call(method, &params)?).await
        };
        sign_in(send, Ask { action, provider, code: None, run }, ME, Some("Home NAS")).await
    }

    fn github(reply: &Value) -> Value {
        reply["agents"].as_array().unwrap().iter().find(|agent| agent["provider"] == "github").cloned().expect("a GitHub row")
    }

    /// Reads the status until `ready` holds for GitHub's row; long, for a loaded machine.
    async fn status_until(host: &GhHost, ready: impl Fn(&Value) -> bool) -> Value {
        let mut changed = CHANGED.subscribe();
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let reply = ask(host, "status", None).await.unwrap();
                if ready(&github(&reply)) {
                    return reply;
                }
                let _ = changed.changed().await;
            }
        })
        .await
        .expect("the status got there")
    }

    /// Run `run` shows both its link and its code: the CLI prints them in two parts.
    fn shows_both(gh: &Value, run: u64) -> bool {
        gh["signIn"]["run"] == run && gh["signIn"]["userCode"] == "1A2B-C3D4" && gh["signIn"]["url"].is_string()
    }

    /// Lets the fake gh's sign-in finish, as GitHub approving the code would.
    fn approve() {
        let logins = logins();
        let control = logins["github"].control.as_ref().expect("a running sign-in");
        assert!(control.send(Control::Code("approved".into())).is_ok());
    }

    #[tokio::test]
    async fn a_whole_github_sign_in_cancel_and_sign_out_through_the_relay_path() {
        let _one = one_at_a_time().await;
        let host = GhHost::new(Scope::Full);
        let saved = host.saved.clone();
        let first = github(&ask(&host, "status", None).await.unwrap());
        assert_eq!((&first["name"], &first["installed"], &first["signedIn"]), (&json!("GitHub"), &json!(true), &json!(false)));
        assert!(first.get("account").is_none());

        // A start that is cancelled: shown at once, then settled.
        let started = ask(&host, "start", None).await.unwrap();
        let run = started["startedRun"].as_u64().expect("a run id");
        let waiting = status_until(&host, |gh| shows_both(gh, run)).await;
        assert_eq!(github(&waiting)["signIn"], json!({"state": "waiting", "url": "https://github.com/login/device", "userCode": "1A2B-C3D4", "run": run, "settled": false}));
        assert!(!waiting.to_string().contains("SECRET"));
        let cancelled = ask(&host, "cancel", Some(run)).await.unwrap();
        assert_eq!(github(&cancelled)["signIn"]["message"], CANCELLED);
        status_until(&host, |gh| gh["signIn"]["settled"] == true).await;
        assert!(!saved.exists());

        // A start GitHub approves: done, git set up, signed in with the account's login.
        let run = ask(&host, "start", None).await.unwrap()["startedRun"].as_u64().unwrap();
        status_until(&host, |gh| shows_both(gh, run)).await;
        approve();
        let done = github(&status_until(&host, |gh| gh["signIn"]["state"] == "done" && gh["signIn"]["settled"] == true).await);
        assert_eq!((&done["signedIn"], &done["account"]), (&json!(true), &json!("octocat")));
        assert_eq!(*host.calls.lock().unwrap(), ["setup-git"]);

        // Sign out: gh's logout runs and the row says signed out.
        let out = github(&ask(&host, "signOut", None).await.unwrap());
        assert_eq!(out["signedIn"], false);
        assert!(out.get("account").is_none());
        assert_eq!(*host.calls.lock().unwrap(), ["setup-git", "logout"]);

        // A device with Control can neither read, start nor sign out.
        let control = GhHost { scope: Scope::Control, ..host.clone() };
        for action in ["status", "start", "signOut"] {
            let refused = ask(&control, action, None).await.unwrap_err();
            assert!(refused.starts_with("Signing agents in on Home NAS needs Full access.") && refused.contains(&format!("`sudo panda-connect grant {ME} full`")), "{action}: {refused}");
        }
        assert_eq!(*host.calls.lock().unwrap(), ["setup-git", "logout"], "nothing ran for Control");
        let _ = std::fs::remove_file(&saved);
    }

    #[tokio::test]
    async fn access_lost_as_github_approves_saves_nothing_more_here() {
        let _one = one_at_a_time().await;
        let host = GhHost { lose_access: true, ..GhHost::new(Scope::Full) };
        let run = ask(&host, "start", None).await.unwrap()["startedRun"].as_u64().unwrap();
        status_until(&host, |gh| shows_both(gh, run)).await;
        // Sign-out is refused while it runs.
        assert_eq!(ask(&host, "signOut", None).await.unwrap_err(), SIGNING_IN);
        approve();
        let done = github(&status_until(&host, |gh| gh["signIn"]["run"] == run && gh["signIn"]["settled"] == true).await);
        assert_eq!(done["signIn"]["message"], ACCESS_CHANGED_SAVED);
        assert!(host.calls.lock().unwrap().is_empty(), "no setup-git once access changed");
        let _ = std::fs::remove_file(&host.saved);
    }

    #[tokio::test]
    async fn access_lost_during_a_starts_status_check_starts_nothing() {
        let _one = one_at_a_time().await;
        let host = GhHost { revoke_in_status: true, ..GhHost::new(Scope::Full) };
        let refused = ask(&host, "start", None).await.unwrap_err();
        assert!(refused.starts_with("Signing agents in on Home NAS needs Full access."), "{refused}");
        assert!(!logins().contains_key("github"), "gh auth login never ran");
        assert!(host.notices.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_token_in_the_environment_shows_and_refuses_sign_in_and_out() {
        let _one = one_at_a_time().await;
        let host = GhHost { env: true, ..GhHost::new(Scope::Full) };
        let row = github(&ask(&host, "status", None).await.unwrap());
        assert_eq!((&row["signedIn"], &row["signedInVia"]), (&json!(true), &json!("environment")));
        assert_eq!(ask(&host, "start", None).await.unwrap_err(), GITHUB_ENV);
        assert_eq!(ask(&host, "signOut", None).await.unwrap_err(), GITHUB_ENV);
        assert!(host.calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_gh_status_never_holds_the_reply() {
        let host = GhHost { slow: true, ..GhHost::new(Scope::Full) };
        let started = tokio::time::Instant::now();
        let reply = serve(&host, "agents.signIn.status", handlers::Call::Status).await.unwrap();
        assert!(started.elapsed() < crate::remote::client::TIMEOUT / 2, "{:?}", started.elapsed());
        let rows = reply["agents"].as_array().unwrap();
        assert_eq!(rows.iter().map(|row| row["provider"].as_str().unwrap()).collect::<Vec<_>>(), ["claude", "codex", "github"]);
        assert_eq!((&rows[0]["signedIn"], &rows[1]["signedIn"]), (&json!(false), &json!(false)));
        assert_eq!(rows[2]["signedIn"], Value::Null, "given up: unknown");
    }

    /// A fake gh in its own directory, run in place of the real one ([`FAKE_GH`]): `state` is what
    /// `gh auth status` shows (`modern`, `old`, `two`, `timeout` (the active of two), `unnamed`, `invalid`, `oldinvalid`, `hang`, `other`, `out`) and `logout` how
    /// `gh auth logout` answers (`ok`, `stuck` (success, but the account stays), `noflag`, `notloggedin`, `ambiguous`). Every call's args go to `log`.
    struct FakeGh(std::path::PathBuf);

    impl FakeGh {
        fn new(state: &str, logout: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("pandacode-fake-gh-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("state"), state).unwrap();
            std::fs::write(dir.join("logout"), logout).unwrap();
            let script = format!(r#"#!/bin/sh
d='{}'
echo "$*" >> "$d/log"
if [ "$1 $2" = "auth status" ]; then
  n=$(cat "$d/n" 2>/dev/null || echo 0); echo $((n+1)) > "$d/n"
  st=$(cat "$d/state")
  [ -f "$d/slow" ] && [ "$n" = 0 ] && touch "$d/reading" && sleep 1
  case "$st" in
    modern) printf 'github.com\n  ✓ Logged in to github.com account octocat (keyring)\n  - Active account: true\n';;
    old) printf 'github.com\n  ✓ Logged in to github.com as octocat (/x/hosts.yml)\n';;
    two) printf 'github.com\n  ✓ Logged in to github.com account octocat (keyring)\n  - Active account: true\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n';;
    timeout) printf 'github.com\n  X Timeout trying to log in to github.com account octocat (keyring)\n  - Active account: true\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n' >&2; exit 1;;
    unnamed) printf 'github.com\n  X Timeout trying to log in to github.com using token (x)\n  - Active account: true\n\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: false\n' >&2; exit 1;;
    invalid) printf 'github.com\n  X Failed to log in to github.com account octo_acme (keyring)\n  - Active account: true\n  - The token in keyring is invalid.\n' >&2; exit 1;;
    oldinvalid) printf 'github.com\n  X github.com: authentication failed\n  - The github.com token in /x/hosts.yml is no longer valid.\n' >&2; exit 1;;
    hang) exec sleep 60;;
    other) printf 'github.com\n  ✓ Logged in to github.com account other (keyring)\n  - Active account: true\n';;
    *) echo 'You are not logged into any GitHub hosts. To log in, run: gh auth login' >&2; exit 1;;
  esac
  exit 0
fi
if [ "$1 $2" = "auth logout" ]; then
  mode=$(cat "$d/logout")
  case "$*" in *--user*) [ "$mode" = noflag ] && {{ echo 'unknown flag: --user' >&2; exit 1; }};; esac
  if [ "$mode" = notloggedin ]; then echo out > "$d/state"; echo 'not logged in to any hosts' >&2; exit 1; fi
  [ "$mode" = ambiguous ] && {{ echo 'unable to determine which account to log out of, please specify `--hostname` and `--user`' >&2; exit 1; }}
  [ "$mode" = stuck ] && exit 0
  case "$(cat "$d/state")" in two|timeout) next=other;; *) next=out;; esac
  echo $next > "$d/state"
  exit 0
fi
if [ "$1 $2" = "auth setup-git" ]; then exit 0; fi
exit 1
"#, dir.display());
            let gh = dir.join("gh");
            std::fs::write(&gh, script).unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            *FAKE_GH.lock().unwrap() = Some(gh);
            bump_github_status(None);
            FakeGh(dir)
        }

        fn ran(&self, call: &str) -> usize {
            std::fs::read_to_string(self.0.join("log")).unwrap_or_default().lines().filter(|line| line.starts_with(call)).count()
        }

        fn logouts(&self) -> Vec<String> {
            std::fs::read_to_string(self.0.join("log")).unwrap_or_default().lines().filter(|line| line.starts_with("auth logout")).map(str::to_owned).collect()
        }
    }

    impl Drop for FakeGh {
        fn drop(&mut self) {
            *FAKE_GH.lock().unwrap_or_else(|e| e.into_inner()) = None;
            bump_github_status(None);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn sign_out_names_the_account_only_for_gh_240_and_later() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "ok");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(gh.logouts(), ["auth logout --hostname github.com --user octocat"]);
        assert_eq!(cached_github_status().await, (Some(false), None), "the post-logout status is kept for the reply");
        drop(gh);
        let gh = FakeGh::new("old", "ok");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(gh.logouts(), ["auth logout --hostname github.com"], "an older gh gets no --user");
    }

    #[tokio::test]
    async fn a_failed_start_asks_gh_itself_and_leaves_no_old_answer() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("out", "ok");
        assert_eq!(cached_github_status().await, (Some(false), None));
        // Signed in on that computer meanwhile, outside PandaCode.
        std::fs::write(gh.0.join("state"), "modern").unwrap();
        assert_eq!(github_signed_in_now().await, Some(true));
        assert_eq!(cached_github_status().await, (Some(true), Some("octocat".into())), "Settings agrees");
        std::fs::write(gh.0.join("state"), "timeout").unwrap();
        assert_eq!(github_signed_in_now().await, None, "gh couldn't check it");
    }

    #[tokio::test]
    async fn a_sign_out_that_fails_after_the_logout_ran_is_still_recorded_once() {
        let _one = one_at_a_time().await;
        let host = GhHost { switched: true, ..GhHost::new(Scope::Full) };
        let error = serve(&host, "agents.signIn.signOut", handlers::Call::SignOut("github")).await.unwrap_err();
        assert_eq!(error, still_signed_in(Some("other")));
        assert_eq!(*host.calls.lock().unwrap(), ["logout"]);
        assert_eq!(*host.notices.lock().unwrap(), [format!("Laptop tried to sign GitHub out on this computer: {error}")]);
    }

    #[tokio::test]
    async fn sign_out_checks_access_again_right_before_the_logout() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "ok");
        assert_eq!(github_sign_out(|| Err(ACCESS_CHANGED.into())).await, Err(ACCESS_CHANGED.into()));
        assert!(gh.logouts().is_empty(), "no logout once access changed");
        // The host's own sign-out asks its grants there, not only when the call arrives.
        assert!(include_str!("agents/handlers.rs").contains("github_sign_out(|| self.admit(SIGN_OUT)).await"));
    }

    #[tokio::test]
    async fn sign_out_retries_without_user_when_gh_refuses_the_flag() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "noflag");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(gh.logouts(), ["auth logout --hostname github.com --user octocat", "auth logout --hostname github.com"]);
    }

    #[tokio::test]
    async fn sign_out_says_when_gh_switched_to_another_account() {
        let _one = one_at_a_time().await;
        let _gh = FakeGh::new("two", "ok");
        let error = github_sign_out(|| Ok(())).await.unwrap_err();
        assert_eq!(error, "GitHub on that computer is now signed in as other. Press Sign out again to remove it too.");
        assert!(known_error(&error));
        assert!(!known_error("GitHub on that computer is now signed in as <b>x</b>. Press Sign out again to remove it too."));
        assert_eq!(cached_github_status().await, (Some(true), Some("other".into())));
    }

    #[tokio::test]
    async fn sign_out_removes_an_account_gh_could_not_check() {
        let _one = one_at_a_time().await;
        for (state, logout) in [("invalid", "auth logout --hostname github.com --user octo_acme"), ("oldinvalid", "auth logout --hostname github.com")] {
            let gh = FakeGh::new(state, "ok");
            assert_eq!(github_status().await.0, None, "{state}: still saved, so not signed out");
            assert_eq!(github_sign_out(|| Ok(())).await, Ok(()), "{state}");
            assert_eq!(gh.logouts(), [logout]);
        }
        // gh says no account is logged in: nothing to do.
        let gh = FakeGh::new("out", "ok");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert!(gh.logouts().is_empty());
    }

    #[tokio::test]
    async fn sign_out_fails_while_gh_still_lists_the_account() {
        let _one = one_at_a_time().await;
        for state in ["modern", "old", "two", "invalid", "oldinvalid", "timeout"] {
            let gh = FakeGh::new(state, "stuck");
            assert_eq!(github_sign_out(|| Ok(())).await, Err(SIGN_OUT_FAILED.into()), "{state}");
            assert_eq!(gh.logouts().len(), 1, "{state}");
        }
    }

    #[tokio::test]
    async fn sign_out_with_a_timed_out_active_account_never_touches_the_other_one() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("timeout", "ok");
        assert_eq!(github_status().await.0, None, "not signed in as the inactive one");
        let error = github_sign_out(|| Ok(())).await.unwrap_err();
        assert_eq!(gh.logouts(), ["auth logout --hostname github.com --user octocat"]);
        assert_eq!(error, still_signed_in(Some("other")));
        drop(gh);
        // An active account without a name: nothing is signed out.
        let gh = FakeGh::new("unnamed", "ok");
        assert_eq!(github_sign_out(|| Ok(())).await, Err(WHICH_ACCOUNT.into()));
        assert!(gh.logouts().is_empty());
    }

    #[tokio::test]
    async fn a_hanging_status_leaves_time_for_the_logout() {
        let _one = one_at_a_time().await;
        for (answer, expected) in [("ok", Ok(())), ("ambiguous", Err(WHICH_ACCOUNT.to_owned()))] {
            let gh = FakeGh::new("hang", answer);
            let started = std::time::Instant::now();
            assert_eq!(github_sign_out(|| Ok(())).await, expected);
            assert!(started.elapsed() >= STATUS_WAIT && started.elapsed() < SIGN_OUT_BUDGET, "{:?}", started.elapsed());
            assert_eq!(gh.logouts(), ["auth logout --hostname github.com"], "gh itself refuses to choose an account");
        }
    }

    /// The reply's own limit must not drop the read before its unknown answer is kept. On a paused clock the
    /// two limits run out in order at once.
    #[tokio::test(start_paused = true)]
    async fn a_gh_that_hangs_is_not_started_again_by_the_next_poll() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("hang", "ok");
        bump_github_status(None);
        // The reply's limit starts a moment before gh's.
        let read = async {
            tokio::time::advance(Duration::from_millis(1)).await;
            cached_github_status().await
        };
        assert_eq!(tokio::time::timeout(STATUS_WAIT, read).await, Ok((None, None)), "gh's own limit comes first");
        let polled = tokio::time::Instant::now();
        assert_eq!(cached_github_status().await, (None, None));
        assert!(polled.elapsed() < Duration::from_secs(1), "the next poll reuses it");
        drop(gh);
    }

    #[tokio::test]
    async fn setup_git_leaves_a_github_credential_helper_alone() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "ok");
        let config = gh.0.join("gitconfig");
        std::fs::write(&config, "[credential \"https://github.com\"]\n\thelper = store\n").unwrap();
        setup_git(Some(&config)).await;
        assert_eq!(gh.ran("auth setup-git"), 0);
        std::fs::write(&config, "[credential]\n\thelper = store\n").unwrap();
        setup_git(Some(&config)).await;
        assert_eq!(gh.ran("auth setup-git"), 1, "none for github.com itself");
    }

    #[tokio::test]
    async fn sign_out_treats_not_logged_in_as_done() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "notloggedin");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(gh.logouts().len(), 1);
    }

    #[tokio::test]
    async fn sign_out_asks_afresh_past_a_stale_signed_out_status() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "ok");
        bump_github_status(Some((Some(false), None)));
        assert_eq!(cached_github_status().await, (Some(false), None), "stale: kept as signed out");
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(gh.logouts(), ["auth logout --hostname github.com --user octocat"], "logout still ran");
    }

    #[tokio::test]
    async fn a_slow_status_read_from_before_a_sign_out_keeps_nothing() {
        let _one = one_at_a_time().await;
        let gh = FakeGh::new("modern", "ok");
        std::fs::write(gh.0.join("slow"), "").unwrap();
        let slow = tokio::spawn(github_status());
        while !gh.0.join("reading").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(github_sign_out(|| Ok(())).await, Ok(()));
        assert_eq!(slow.await.unwrap(), (Some(true), Some("octocat".into())), "it read the old state");
        assert_eq!(cached_github_status().await, (Some(false), None), "but did not keep it");
    }

    #[tokio::test]
    async fn a_github_sign_in_waits_for_a_running_sign_out() {
        let _one = one_at_a_time().await;
        let host = GhHost::new(Scope::Full);
        let hold = SignOutHold::take().unwrap();
        assert_eq!(ask(&host, "start", None).await.unwrap_err(), SIGNING_OUT);
        assert_eq!(ask(&host, "signOut", None).await.unwrap_err(), SIGNING_OUT);
        drop(hold);
        assert!(known_error(SIGNING_OUT) && known_error(GITHUB_NO_CODE));
        assert_eq!(parse_call("agents.signIn.code", &json!({"provider": "github", "code": "1A2B-C3D4"})), Err(GITHUB_NO_CODE.into()));
    }
}
