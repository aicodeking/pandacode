//! The agents.signIn methods driven end to end, as a window's calls reach them over the relay: through
//! agent_login's checks, the registry's parse and [`serve`], with a fake host and a fake Claude Code CLI.
use super::lifecycle::{ends_within, go, progress, sh, wait_until};
use super::*;

/// The app as the methods see it, for a test: one Claude Code whose fake CLI prints Claude's sign-in
/// output and, once it reads a code, saves a "login" (a file the login state reads); no Codex.
#[derive(Clone)]
struct FakeHost {
    scope: crate::remote::grants::Scope,
    saved: std::path::PathBuf,
    notices: Arc<Mutex<Vec<String>>>,
}

impl Host for FakeHost {
    fn admit(&self, method: &str) -> Result<()> {
        crate::remote::grants::answer_as(self.scope, "Home NAS", ME, method)
    }
    fn label(&self) -> String {
        "Laptop\nagents.signIn: forged".into()
    }
    fn installed(&self, provider: &'static str) -> bool {
        provider == "claude"
    }
    fn command(&self, provider: &'static str) -> Result<tokio::process::Command> {
        if provider != "claude" {
            return Err(not_installed(name_of(provider)));
        }
        sh(format!("printf '%s\\n' 'Opening browser to sign in…' 'If the browser didn'\\''t open, visit: https://claude.com/cai/oauth/authorize?code=true&state=t'; printf 'Paste code here if prompted > '; read code; [ \"$code\" = good ] && touch '{}'", self.saved.display()))()
    }
    fn login_state(&self, provider: &'static str) -> impl Future<Output = (Option<bool>, bool)> + Send {
        let saved = provider == "claude" && self.saved.exists();
        async move { (Some(saved), false) }
    }
    fn watch(&self) -> impl FnMut() -> Option<&'static str> + Send + 'static {
        || None
    }
    fn notice(&self, text: String) {
        self.notices.lock().unwrap().push(text);
    }
}

/// This computer's device id in [`FakeHost`]'s grants.
const ME: &str = "3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d";

/// One action as the window sends it: through agent_login's checks, over a "relay" that parses
/// the method as the registry does and answers it with [`serve`].
async fn ask(host: &FakeHost, action: &str, code: Option<&str>, run: Option<u64>) -> Result<Value> {
    use crate::remote::agent_login::{sign_in, Ask};
    let provider = (action != "status").then_some("claude");
    let send = |method: &'static str, params: Value| async move {
        // What the relay's registry does with the call: find it, check it is Full only, parse it.
        let registered = crate::remote::methods::find(method).expect("a registry method");
        assert_eq!(registered.access, crate::remote::methods::Access::Full);
        (registered.parse)(&params)?;
        serve(host, method, parse_call(method, &params)?).await
    };
    sign_in(send, Ask { action, provider, code, run }, ME, Some("Home NAS")).await
}

fn claude(reply: &Value) -> &Value {
    &reply["agents"][0]
}

/// Reads the status until `ready` holds for Claude Code's sign-in; panics after 10 s.
async fn status_until(host: &FakeHost, ready: impl Fn(&Value) -> bool) -> Value {
    let mut changed = CHANGED.subscribe();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let reply = ask(host, "status", None, None).await.unwrap();
            if ready(&claude(&reply)["signIn"]) {
                return reply;
            }
            let _ = changed.changed().await;
        }
    })
    .await
    .expect("the status got there")
}

#[tokio::test]
async fn the_methods_answer_a_whole_sign_in_through_the_relay_path() {
    use crate::remote::grants::Scope;
    let saved = std::env::temp_dir().join(format!("pandacode-agent-login-{}", uuid::Uuid::new_v4()));
    let host = FakeHost { scope: Scope::Full, saved: saved.clone(), notices: Arc::default() };
    let first = ask(&host, "status", None, None).await.unwrap();
    // GitHub's row (third) is agents_github_tests.rs's: another test may be signing it in meanwhile.
    assert_eq!(first["agents"].as_array().unwrap()[..2], json!([
        {"provider": "claude", "name": "Claude Code", "installed": true, "signedIn": false, "signIn": logins().get("claude").map(progress_json)},
        {"provider": "codex", "name": "Codex", "installed": false, "signedIn": null, "signIn": null},
    ]).as_array().unwrap()[..]);
    assert_eq!(first["agents"][2]["provider"], "github");
    // The first start starts the CLI and names its run, the one the status shows.
    let started = ask(&host, "start", None, None).await.unwrap();
    assert_eq!(started["startedNow"], true);
    let run = started["startedRun"].as_u64().expect("a run id");
    assert_eq!(claude(&started)["signIn"]["run"], run);
    // A second start (a retry) leaves it running and names no run.
    let again = ask(&host, "start", None, None).await.unwrap();
    assert_eq!(again["startedNow"], false);
    assert!(again.get("startedRun").is_none());
    // The status reaches the code prompt with Claude's page, then done and settled after the code.
    let asking = status_until(&host, |sign_in| sign_in["state"] == "needs-code").await;
    assert_eq!(claude(&asking)["signIn"]["url"], "https://claude.com/cai/oauth/authorize?code=true&state=t");
    assert_eq!(claude(&asking)["signIn"]["run"], run);
    ask(&host, "code", Some("good"), Some(run)).await.unwrap();
    let done = status_until(&host, |sign_in| sign_in["state"] == "done" && sign_in["settled"] == true).await;
    assert_eq!(claude(&done)["signedIn"], true);
    assert_eq!(claude(&done)["signIn"]["run"], run);
    // A newer run; a Cancel from a window still showing the old one changes nothing.
    let newer = ask(&host, "start", None, None).await.unwrap();
    let next = newer["startedRun"].as_u64().unwrap();
    assert_ne!(next, run);
    assert_eq!(ask(&host, "cancel", None, Some(run)).await.unwrap_err(), "That sign-in already ended.");
    assert!(logins()["claude"].live());
    let cancelled = ask(&host, "cancel", None, Some(next)).await.unwrap();
    assert_eq!(claude(&cancelled)["signIn"]["message"], CANCELLED);
    status_until(&host, |sign_in| sign_in["settled"] == true).await;
    // The notices name the device on one line.
    let notices = host.notices.lock().unwrap().clone();
    assert!(notices.iter().all(|notice| !notice.contains('\n')), "{notices:?}");
    assert!(notices.contains(&"Claude Code was signed in from Laptop agents.signIn: forged.".to_owned()), "{notices:?}");
    // A device with Control is refused, with how to grant this one Full.
    let control = FakeHost { scope: Scope::Control, ..host.clone() };
    let refused = ask(&control, "start", None, None).await.unwrap_err();
    assert!(refused.starts_with("Signing agents in on Home NAS needs Full access.") && refused.contains(&format!("`sudo panda-connect grant {ME} full`")), "{refused}");
    assert!(ask(&control, "status", None, None).await.is_err());
    let _ = std::fs::remove_file(&saved);
}

#[tokio::test]
async fn a_second_code_waits_for_the_first_ones_answer() {
    // Claude refuses "bad" and waits for another code, slowly enough to try a second code first.
    let script = "printf 'visit: https://claude.com/cai/oauth?x=1\\nPaste code here if prompted > '; read a; sleep 1; echo 'Invalid code' >&2; read b; [ \"$b\" = good ]";
    let task = go("t-twice", sh(script), || async { Some(true) }).await.unwrap().unwrap();
    wait_until("t-twice", |l| l.progress.state == "needs-code").await;
    assert_eq!(pass_code("t-twice", None, "bad".into()), Ok(()));
    // Unanswered: a second code would be read as the answer to the first.
    assert_eq!(pass_code("t-twice", None, "good".into()), Err(STILL_CHECKING.to_string()));
    // Claude refuses the first: the next code is taken.
    wait_until("t-twice", |l| l.progress.code_rejections == 1).await;
    assert_eq!(pass_code("t-twice", None, "good".into()), Ok(()));
    ends_within(Duration::from_secs(10), task).await;
    assert_eq!(progress("t-twice"), Progress::state("done"));
}

#[tokio::test]
async fn claude_takes_a_code_once_its_link_shows_before_its_prompt_is_seen() {
    // The CLI prints its link but its prompt isn't recognised (worded differently, say); it answers a
    // second later, so the codes below all reach it while it runs.
    let script = "printf 'visit: https://claude.com/cai/oauth/authorize?code=true\\nEnter the code: '; read a; sleep 1; [ \"$a\" = good ]";
    let task = go("t-early-code", sh(script), || async { Some(true) }).await.unwrap().unwrap();
    wait_until("t-early-code", |l| l.progress.url.is_some()).await;
    assert_eq!(progress("t-early-code").state, "waiting");
    assert_eq!(pass_code("t-early-code", None, "good".into()), Ok(()));
    assert_eq!(pass_code("t-early-code", None, "again".into()), Err(STILL_CHECKING.to_string()), "one code at a time here too");
    // No answer within CODE_ANSWER: another code is taken.
    logins().get_mut("t-early-code").unwrap().awaiting = Some((std::time::Instant::now() - CODE_ANSWER, 0));
    assert_eq!(pass_code("t-early-code", None, "good".into()), Ok(()));
    ends_within(Duration::from_secs(10), task).await;
    assert_eq!(progress("t-early-code"), Progress::state("done"));
}
