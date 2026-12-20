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
    assert_eq!(github_status_from(true, current), (Some(true), Some("octo-cat".into())));
    // Older gh.
    let older = "github.com\n  ✓ Logged in to github.com as octocat (/home/agent/.config/gh/hosts.yml)\n  ✓ Git operations for github.com configured to use https protocol.\n  ✓ Token: *******************\n";
    assert_eq!(github_status_from(true, older), (Some(true), Some("octocat".into())));
    // Signed out, or a token GitHub no longer takes.
    assert_eq!(github_status_from(false, "You are not logged into any GitHub hosts. To log in, run: gh auth login\n"), (Some(false), None));
    let invalid = "github.com\n  X Failed to log in to github.com account octocat (default)\n  - Active account: true\n  - The token in default is invalid.\n";
    assert_eq!(github_status_from(false, invalid), (Some(false), None));
    // Anything else (no network, say) can't be told; a success without a known line is signed in.
    assert_eq!(github_status_from(false, "error connecting to api.github.com\n"), (None, None));
    assert_eq!(github_status_from(true, "something new\n"), (Some(true), None));
    // Never anything but a login-shaped name.
    assert_eq!(github_status_from(true, "Logged in to github.com account <img src=x> (keyring)\n").1, None);
    assert_eq!(github_status_from(true, "Logged in to github.com account gho_SECRET:x (keyring)\n").1, None);
}

#[test]
fn only_github_is_signed_out_from_here_and_with_the_full_grant() {
    let parse = |params: Value| (crate::remote::methods::find("agents.signIn.signOut").unwrap().parse)(&params);
    assert!(parse(json!({"provider": "github"})).is_ok());
    for bad in [json!({"provider": "claude"}), json!({"provider": "codex"})] {
        assert_eq!(parse(bad.clone()).err().as_deref(), Some(ONLY_GITHUB_SIGN_OUT), "{bad}");
    }
    assert_eq!(parse(json!({})).err().as_deref(), Some(UNKNOWN_HARNESS));
    assert_eq!(handlers::parse_call("agents.signIn.signOut", &json!({"provider": "github"})), Ok(handlers::Call::SignOut("github")));
    let method = crate::remote::methods::find("agents.signIn.signOut").unwrap();
    assert_eq!(method.access, Access::Full);
    assert!(!method.read_only);
    assert_eq!(crate::remote::grants::method_access(method.name), "full");
    // GitHub's code is entered on its page: nothing for gh's stdin.
    assert!(handlers::parse_call("agents.signIn.code", &json!({"provider": "github", "code": "ABCD-1234"})).is_err());
    for text in [ONLY_GITHUB_SIGN_OUT, SIGN_OUT_FAILED, &not_installed("GitHub"), &still_ending("GitHub")] {
        assert!(known_error(text), "{text}");
    }
    for failure in FAILURES {
        let reason = remote_reason("github", failure);
        assert!(known_reason(reason) && !reason.contains("terminal") && !reason.contains("Claude") && !reason.contains("Codex"), "{reason}");
    }
}

#[cfg(unix)]
mod relay {
    use super::super::lifecycle::sh;
    use super::*;
    use crate::remote::grants::Scope;

    /// A host with only gh installed: its fake `gh auth login` prints gh's device code and page, then
    /// waits for one line (GitHub approving the code) and saves a "login" (a file the status reads).
    #[derive(Clone)]
    struct GhHost {
        scope: Scope,
        saved: std::path::PathBuf,
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Host for GhHost {
        fn admit(&self, method: &str) -> Result<()> {
            crate::remote::grants::answer_as(self.scope, "Home NAS", ME, method)
        }
        fn label(&self) -> String {
            "Laptop".into()
        }
        fn installed(&self, provider: &'static str) -> bool {
            provider == "github"
        }
        fn command(&self, provider: &'static str) -> Result<tokio::process::Command> {
            assert_eq!(provider, "github");
            sh(format!("echo '  - Token: gho_SECRET'; printf '! First copy your one-time code: 1A2B-C3D4\\nOpen this URL to continue in your web browser: https://github.com/login/device\\n'; read approved; touch '{}'", self.saved.display()))()
        }
        fn login_state(&self, _: &'static str) -> impl Future<Output = (Option<bool>, bool)> + Send {
            let saved = self.saved.exists();
            async move { (Some(saved), false) }
        }
        fn github(&self) -> impl Future<Output = (Option<bool>, Option<String>)> + Send {
            let saved = self.saved.exists();
            async move { (Some(saved), saved.then(|| "octocat".to_owned())) }
        }
        fn after_sign_in(&self, provider: &'static str) -> impl Future<Output = ()> + Send {
            assert_eq!(provider, "github");
            self.calls.lock().unwrap().push("setup-git");
            async {}
        }
        fn sign_out(&self, _: &'static str) -> impl Future<Output = Result<()>> + Send {
            self.calls.lock().unwrap().push("logout");
            let _ = std::fs::remove_file(&self.saved);
            async { Ok(()) }
        }
        fn watch(&self) -> impl FnMut() -> Option<&'static str> + Send + 'static {
            || None
        }
        fn notice(&self, _: String) {}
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

    async fn status_until(host: &GhHost, ready: impl Fn(&Value) -> bool) -> Value {
        let mut changed = CHANGED.subscribe();
        tokio::time::timeout(Duration::from_secs(10), async {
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

    /// Lets the fake gh's sign-in finish, as GitHub approving the code would.
    fn approve() {
        let logins = logins();
        let control = logins["github"].control.as_ref().expect("a running sign-in");
        assert!(control.send(Control::Code("approved".into())).is_ok());
    }

    #[tokio::test]
    async fn a_whole_github_sign_in_cancel_and_sign_out_through_the_relay_path() {
        let saved = std::env::temp_dir().join(format!("pandacode-gh-login-{}", uuid::Uuid::new_v4()));
        let host = GhHost { scope: Scope::Full, saved: saved.clone(), calls: Arc::default() };
        let first = github(&ask(&host, "status", None).await.unwrap());
        assert_eq!((&first["name"], &first["installed"], &first["signedIn"]), (&json!("GitHub"), &json!(true), &json!(false)));
        assert!(first.get("account").is_none());

        // A start that is cancelled: shown at once, then settled.
        let started = ask(&host, "start", None).await.unwrap();
        let run = started["startedRun"].as_u64().expect("a run id");
        let waiting = status_until(&host, |gh| gh["signIn"]["userCode"].is_string()).await;
        assert_eq!(github(&waiting)["signIn"], json!({"state": "waiting", "url": "https://github.com/login/device", "userCode": "1A2B-C3D4", "run": run, "settled": false}));
        assert!(!waiting.to_string().contains("SECRET"));
        let cancelled = ask(&host, "cancel", Some(run)).await.unwrap();
        assert_eq!(github(&cancelled)["signIn"]["message"], CANCELLED);
        status_until(&host, |gh| gh["signIn"]["settled"] == true).await;
        assert!(!saved.exists());

        // A start GitHub approves: done, git set up, signed in with the account's login.
        let run = ask(&host, "start", None).await.unwrap()["startedRun"].as_u64().unwrap();
        status_until(&host, |gh| gh["signIn"]["userCode"] == "1A2B-C3D4" && gh["signIn"]["run"] == run).await;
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
}
