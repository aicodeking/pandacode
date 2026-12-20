//! This computer's side of signing another computer's Claude Code, Codex and GitHub CLI in
//! (Settings → Remote access → Agent sign-in; the host side is `methods/agents.rs`).
//! `remote_agent_sign_in` sends one `agents.signIn.*` call to the host and passes on only a
//! checked copy of its reply: known harnesses, booleans (`startedNow` among them), a known state,
//! an allowlisted link, a code-shaped one-time code, GitHub's account login (login-shaped), bounded
//! run ids and a reason from the host's
//! fixed list (`agents::known_reason`; any other text is dropped). An error is passed on only when
//! it is one this computer knows: its own transport errors, a host's grant refusal (checked by
//! rebuilding it) or an agents method's error (`agents::known_error`), as one line of at most 800
//! characters with its `Next:` steps whole; anything else becomes a generic line for the action,
//! without the host's text. The webview opens the link here.
use super::{client, host::valid_id};
use crate::Result;
use serde_json::{json, Map, Value};

const PROVIDERS: [&str; 3] = ["claude", "codex", "github"];
const STATES: [&str; 5] = ["starting", "waiting", "needs-code", "done", "failed"];
/// Longest error passed on: the host's refusals name a device id and its whole grant command.
const MAX_ERROR: usize = 800;
/// Largest run id passed on (fits a JavaScript number exactly).
const MAX_RUN: u64 = (1 << 53) - 1;

/// The method and params for an action the webview asks for. A code or cancel names the run the
/// webview shows (`run`), so the host refuses it for any newer run another device started.
fn request(action: &str, provider: Option<&str>, code: Option<&str>, run: Option<u64>) -> Result<(&'static str, Value)> {
    let named = provider;
    let provider = || named.filter(|p| PROVIDERS.contains(p)).ok_or("Sign-in from another computer is available for Claude Code, Codex and GitHub.");
    let run = run.filter(|n| (1..=MAX_RUN).contains(n));
    let with_run = |mut params: Value| {
        if let Some(run) = run {
            params["run"] = json!(run);
        }
        params
    };
    Ok(match action {
        "status" => ("agents.signIn.status", json!({})),
        "start" => ("agents.signIn.start", json!({"provider": provider()?})),
        "cancel" => ("agents.signIn.cancel", with_run(json!({"provider": provider()?}))),
        "signOut" if named == Some("github") => ("agents.signIn.signOut", json!({"provider": "github"})),
        "signOut" => return Err("Only GitHub can be signed out from another computer.".into()),
        "code" => {
            let code = crate::account_sign_in::valid_code(code.unwrap_or_default())?;
            ("agents.signIn.code", with_run(json!({"provider": provider()?, "code": code})))
        }
        _ => return Err("Unknown sign-in action.".into()),
    })
}

/// A one-time code as `provider` shows it: GitHub's is exactly `XXXX-XXXX` (capitals or digits).
fn user_code(provider: &str, text: &str) -> Option<String> {
    let shaped = if provider == "github" {
        text.len() == 9 && text.bytes().enumerate().all(|(at, b)| if at == 4 { b == b'-' } else { b.is_ascii_uppercase() || b.is_ascii_digit() })
    } else {
        (4..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    shaped.then(|| text.to_owned())
}

/// A GitHub login: 1 to 39 letters, digits or single hyphens, not starting or ending with one.
fn github_login(text: &str) -> Option<String> {
    let ok = (1..=39).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !text.starts_with('-') && !text.ends_with('-') && !text.contains("--");
    ok.then(|| text.to_owned())
}

/// A sign-in's progress, keeping only what passes the checks; `None` for anything unknown.
/// `provider`'s own sign-in page, by exact scheme, host and path, else `None`: Codex's device page
/// (no query), Claude's OAuth authorize page on claude.ai or claude.com (any query), or GitHub's
/// device page (that exact link). Any other link, even on those hosts, is dropped.
fn sign_in_link(provider: &str, candidate: &str) -> Option<String> {
    use crate::account_sign_in::GITHUB_DEVICE;
    if provider == "github" {
        return (candidate == GITHUB_DEVICE).then(|| GITHUB_DEVICE.to_owned());
    }
    let checked = crate::account_sign_in::allowed(candidate)?;
    let url = tauri::Url::parse(&checked).ok()?;
    let (host, path) = (url.host_str()?, url.path());
    let exact = match provider {
        "codex" => host == "auth.openai.com" && path == "/codex/device" && url.query().is_none(),
        "claude" => matches!((host, path), ("claude.ai", "/oauth/authorize") | ("claude.com", "/cai/oauth/authorize")),
        _ => false,
    };
    (exact && url.fragment().is_none()).then_some(checked)
}

fn clean_progress(provider: &str, progress: &Value) -> Option<Value> {
    let state = progress["state"].as_str().filter(|s| STATES.contains(s))?;
    let mut out = Map::new();
    out.insert("state".into(), json!(state));
    if let Some(url) = progress["url"].as_str().and_then(|url| sign_in_link(provider, url)) {
        out.insert("url".into(), json!(url));
    }
    if let Some(code) = progress["userCode"].as_str().and_then(|code| user_code(provider, code)) {
        out.insert("userCode".into(), json!(code));
    }
    // Only one of the host's own fixed reasons; the webview words anything else itself.
    if let Some(message) = progress["message"].as_str().filter(|m| super::methods::agents::known_reason(m)) {
        out.insert("message".into(), json!(message));
    }
    if let Some(count) = progress["codeRejections"].as_u64().filter(|n| (1..=1000).contains(n)) {
        out.insert("codeRejections".into(), json!(count));
    }
    // The run id: which start this progress belongs to (a bounded integer, nothing else).
    if let Some(run) = progress["run"].as_u64().filter(|n| (1..=MAX_RUN).contains(n)) {
        out.insert("run".into(), json!(run));
    }
    // Whether the host has recorded how the run ended (a stop may still end done): a boolean only.
    if let Some(settled) = progress["settled"].as_bool() {
        out.insert("settled".into(), json!(settled));
    }
    Some(Value::Object(out))
}

/// The host's reply with only the fields and values the webview may see.
fn clean_reply(reply: &Value) -> Value {
    let agents: Vec<Value> = PROVIDERS
        .iter()
        .filter_map(|provider| {
            let agent = reply["agents"].as_array()?.iter().find(|a| a["provider"] == *provider)?;
            let name = match *provider {
                "codex" => "Codex",
                "github" => "GitHub",
                _ => "Claude Code",
            };
            let mut out = json!({
                "provider": provider,
                "name": name,
                "installed": agent["installed"].as_bool() == Some(true),
                "signedIn": agent["signedIn"].as_bool(),
                "signIn": clean_progress(provider, &agent["signIn"]),
            });
            // Only the one known value: signed in through environment credentials alone.
            if agent["signedInVia"] == "environment" {
                out["signedInVia"] = json!("environment");
            }
            // GitHub's account: a login-shaped name, only while signed in.
            if let Some(account) = agent["account"].as_str().filter(|_| *provider == "github" && out["signedIn"] == true).and_then(github_login) {
                out["account"] = json!(account);
            }
            Some(out)
        })
        .collect();
    let mut out = json!({"agents": agents});
    // Only a boolean: whether this start call is the one that started the CLI there.
    if let Some(started) = reply["startedNow"].as_bool() {
        out["startedNow"] = json!(started);
    }
    // The run that start began: a bounded integer, and only with `startedNow`.
    if let Some(run) = reply["startedRun"].as_u64().filter(|n| reply["startedNow"] == true && (1..=MAX_RUN).contains(n)) {
        out["startedRun"] = json!(run);
    }
    out
}

/// Bidirectional controls, which could make a reason read differently from what it says, and line
/// and paragraph separators, which could start a new line in a log.
fn directional(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// `text` on one line: control and direction-changing characters become spaces, runs of space one.
pub(crate) fn flat(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_control() || directional(c) { ' ' } else { c }).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A failed call's error as the webview may show it: [`flat`], at most [`MAX_ERROR`] characters.
/// A longer one is cut in the middle: its `Next:` steps (else its last line) stay whole, so a
/// refusal's grant command is never cut off.
fn clean_error(text: &str) -> String {
    let whole = flat(text);
    if whole.chars().count() <= MAX_ERROR {
        return whole;
    }
    let at = text.rfind("Next:").or_else(|| text.trim_end().rfind('\n').map(|i| i + 1)).unwrap_or(text.len());
    let tail: String = flat(&text[at..]).chars().take(MAX_ERROR - 2).collect();
    if tail.is_empty() {
        return format!("{}…", whole.chars().take(MAX_ERROR - 1).collect::<String>());
    }
    let head: String = flat(&text[..at]).chars().take(MAX_ERROR - 2 - tail.chars().count()).collect();
    format!("{head}… {tail}")
}

/// This computer's own errors for a call (client.rs, socket.rs, remote.rs), and an older host's answer
/// for a method it doesn't know.
const LOCAL_ERRORS: &[&str] = &[
    super::client::TIMED_OUT,
    super::client::LOST,
    super::socket::OFFLINE,
    "Too many requests to that computer. Try again in a moment.",
    "Not connected to the relay.",
    "Too much is waiting to go to the relay. Try again in a moment.",
    "That computer is not on this account.",
    "Sign in to PandaCode Connect first.",
    "Signed out of PandaCode Connect.",
    "That is this computer.",
    "Unknown remote method.",
    "That request is too large.",
    "Unknown method.",
    "The other computer refused the request.",
];
/// What an older host refuses an agents call with (it words it for tasks): passed on as this line,
/// which the webview words for agent sign-in.
const OLD_REFUSAL: &str = "This device is not allowed to do that on that computer.";

/// The text between `start` and `end` in `text`, if both are there in that order.
fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

/// Longest host name a refusal may carry when this computer doesn't know that computer's name.
const MAX_HOST_NAME: usize = 40;

/// Whether `text` is exactly a grant refusal a host sends for an agents call: rebuilt from the host
/// name and device id it names, so nothing else can ride along. The device id must be this
/// computer's own (`me`), and the host name the name this computer knows for it (`known`), else at
/// most [`MAX_HOST_NAME`] characters, never with a backtick (the window shows backtick text as code).
fn grant_refusal(text: &str, me: &str, known: Option<&str>) -> bool {
    use super::grants::{refusal, waiting_for_approval, Scope};
    let host_ok = |host: &str| !host.is_empty() && !host.contains('`') && known.map_or(host.chars().count() <= MAX_HOST_NAME, |known| host == known);
    let device = || between(text, "(ID ", ")").filter(|id| *id == me && valid_id(id).is_ok());
    if let Some(host) = text.strip_suffix(" has blocked this device.").filter(|host| host_ok(host)) {
        return text == refusal(Scope::Blocked, host, "", "agents.signIn.status");
    }
    if let (Some(host), Some(device)) = (between(text, "Signing agents in on ", " needs Full access."), device()) {
        return host_ok(host) && text == refusal(Scope::Control, host, device, "agents.signIn.status");
    }
    if let (Some(host), Some(device)) = (between(text, "Waiting for approval on ", ". Next:"), device()) {
        return host_ok(host) && text == waiting_for_approval(host, device, "agents.signIn.status");
    }
    false
}

/// A failed call's error as the webview may show it (see the module docs); `me` is this computer's
/// device id, `known` the name this computer knows for the other one.
fn shown_error(action: &str, text: &str, me: &str, known: Option<&str>) -> String {
    let text = clean_error(text);
    if LOCAL_ERRORS.contains(&text.as_str()) || super::methods::agents::known_error(&text) || grant_refusal(&text, me, known) {
        return text;
    }
    if text.starts_with("This device can only view tasks on ") || text.starts_with("This device is not allowed to do that on ") {
        return OLD_REFUSAL.into();
    }
    match action {
        "start" => "The computer couldn't start the sign-in.",
        "code" => "The computer couldn't take the code.",
        "cancel" => "The computer couldn't cancel the sign-in.",
        "signOut" => "The computer couldn't sign GitHub out.",
        _ => "The computer couldn't report its sign-in state.",
    }
    .into()
}

/// One action as the webview asks for it, the call sent with `send` (the relay; the host's own
/// methods in tests): the request checked and built, the error or reply cut to what may be shown.
/// `me` is this computer's device id, `known` its name for the other computer.
pub(crate) struct Ask<'a> {
    pub(crate) action: &'a str,
    pub(crate) provider: Option<&'a str>,
    pub(crate) code: Option<&'a str>,
    pub(crate) run: Option<u64>,
}

pub(crate) async fn sign_in<F, Fut>(send: F, ask: Ask<'_>, me: &str, known: Option<&str>) -> Result<Value>
where
    F: FnOnce(&'static str, Value) -> Fut,
    Fut: std::future::Future<Output = Result<Value>>,
{
    let (method, params) = request(ask.action, ask.provider, ask.code, ask.run)?;
    let reply = send(method, params).await.map_err(|error| shown_error(ask.action, &error, me, known))?;
    Ok(clean_reply(&reply))
}

#[tauri::command]
pub async fn remote_agent_sign_in(app: tauri::AppHandle, device_id: String, action: String, provider: Option<String>, code: Option<String>, run: Option<u64>) -> Result<Value> {
    valid_id(&device_id).map_err(|_| "Unknown computer.")?;
    let me = super::remote(&app).device_id();
    let known = super::names().lock().unwrap_or_else(|e| e.into_inner()).get(&device_id).filter(|name| !name.is_empty()).cloned();
    let ask = Ask { action: &action, provider: provider.as_deref(), code: code.as_deref(), run };
    sign_in(|method, params| client::call(&app, &device_id, method, params), ask, &me, known.as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_map_to_host_methods_with_checked_params() {
        assert_eq!(request("status", None, None, None).unwrap(), ("agents.signIn.status", json!({})));
        assert_eq!(request("start", Some("codex"), None, None).unwrap(), ("agents.signIn.start", json!({"provider": "codex"})));
        assert_eq!(request("cancel", Some("claude"), None, None).unwrap(), ("agents.signIn.cancel", json!({"provider": "claude"})));
        assert_eq!(request("code", Some("claude"), Some(" abc#def\n"), None).unwrap(), ("agents.signIn.code", json!({"provider": "claude", "code": "abc#def"})));
        assert!(request("start", Some("glm"), None, None).is_err());
        assert!(request("start", None, None, None).is_err());
        assert!(request("code", Some("claude"), Some("a\nb"), None).is_err());
        assert!(request("code", Some("claude"), None, None).is_err());
        assert!(request("delete", Some("claude"), None, None).is_err());
        // A code or cancel carries the run the webview shows; a start never does.
        assert_eq!(request("cancel", Some("codex"), None, Some(5)).unwrap(), ("agents.signIn.cancel", json!({"provider": "codex", "run": 5})));
        assert_eq!(request("code", Some("claude"), Some("abc"), Some(5)).unwrap(), ("agents.signIn.code", json!({"provider": "claude", "code": "abc", "run": 5})));
        assert_eq!(request("start", Some("codex"), None, Some(5)).unwrap(), ("agents.signIn.start", json!({"provider": "codex"})));
        assert_eq!(request("cancel", Some("codex"), None, Some(0)).unwrap(), ("agents.signIn.cancel", json!({"provider": "codex"})), "no run id");
        // Every action names a method this computer knows how to send.
        for action in ["status", "start", "cancel", "code"] {
            let (method, _) = request(action, Some("codex"), Some("x"), None).unwrap();
            assert!(super::super::host::is_method(method), "{method}");
        }
    }

    #[test]
    fn a_host_reply_is_cut_to_the_allowlist() {
        let reply = json!({"agents": [
            {"provider": "codex", "name": "<img src=x>", "installed": true, "signedIn": false, "token": "SECRET",
             "signIn": {"state": "waiting", "url": "https://auth.openai.com/codex/device", "userCode": "K7QD-3MZPX", "output": "SECRET"}},
            {"provider": "claude", "installed": "yes", "signedIn": "maybe",
             "signIn": {"state": "needs-code", "url": "https://evil.example/phish", "userCode": "<b>x</b>", "message": "line\nbreak", "codeRejections": "2"}},
            {"provider": "glm", "installed": true},
        ], "extra": "SECRET"});
        let clean = clean_reply(&reply);
        assert_eq!(clean, json!({"agents": [
            {"provider": "claude", "name": "Claude Code", "installed": false, "signedIn": null, "signIn": {"state": "needs-code"}},
            {"provider": "codex", "name": "Codex", "installed": true, "signedIn": false, "signIn": {"state": "waiting", "url": "https://auth.openai.com/codex/device", "userCode": "K7QD-3MZPX"}},
        ]}));
        assert!(!clean.to_string().contains("SECRET"));
        let failed = clean_progress("claude", &json!({"state": "failed", "message": "Sign-in cancelled."})).unwrap();
        assert_eq!(failed, json!({"state": "failed", "message": "Sign-in cancelled."}));
        assert_eq!(clean_progress("claude", &json!({"state": "hacked"})), None);
        let again = json!({"state": "needs-code", "message": "Claude didn't accept that code. Paste the code again.", "codeRejections": 2});
        assert_eq!(clean_progress("claude", &again).unwrap(), again);
        assert_eq!(clean_progress("claude", &json!({"state": "needs-code", "codeRejections": -1})).unwrap(), json!({"state": "needs-code"}));
        assert_eq!(clean_progress("claude", &Value::Null), None);
        assert_eq!(clean_progress("claude", &json!({"state": "waiting", "run": 7})).unwrap(), json!({"state": "waiting", "run": 7}));
        for bad in [json!("7"), json!(-1), json!(0), json!(1.5), json!(1u64 << 60)] {
            assert_eq!(clean_progress("claude", &json!({"state": "waiting", "run": bad})).unwrap(), json!({"state": "waiting"}), "{bad}");
        }
        assert_eq!(clean_reply(&json!({})), json!({"agents": []}));
        assert_eq!(clean_progress("claude", &json!({"state": "failed", "settled": false})).unwrap(), json!({"state": "failed", "settled": false}));
        assert_eq!(clean_progress("claude", &json!({"state": "failed", "settled": "no"})).unwrap(), json!({"state": "failed"}));
        let via = |value: Value| clean_reply(&json!({"agents": [{"provider": "claude", "installed": true, "signedIn": true, "signedInVia": value}]}))["agents"][0].get("signedInVia").cloned();
        assert_eq!(via(json!("environment")), Some(json!("environment")));
        for bad in [json!("<b>env</b>"), json!(true), json!("saved")] {
            assert_eq!(via(bad.clone()), None, "{bad}");
        }
        assert_eq!(clean_reply(&json!({"startedNow": true})), json!({"agents": [], "startedNow": true}));
        assert_eq!(clean_reply(&json!({"startedNow": false})), json!({"agents": [], "startedNow": false}));
        for bad in [json!("true"), json!(1), json!({"x": 1}), Value::Null] {
            assert_eq!(clean_reply(&json!({"startedNow": bad})), json!({"agents": []}), "{bad}");
        }
        assert_eq!(clean_reply(&json!({"startedNow": true, "startedRun": 9})), json!({"agents": [], "startedNow": true, "startedRun": 9}));
        assert_eq!(clean_reply(&json!({"startedNow": false, "startedRun": 9})), json!({"agents": [], "startedNow": false}), "only the call that started it");
        for bad in [json!("9"), json!(0), json!(-3), json!(2.5), json!(1u64 << 53)] {
            assert_eq!(clean_reply(&json!({"startedNow": true, "startedRun": bad})), json!({"agents": [], "startedNow": true}), "{bad}");
        }
    }

    #[test]
    fn only_each_agents_own_sign_in_page_is_passed_on() {
        let codex = "https://auth.openai.com/codex/device";
        let claude = "https://claude.com/cai/oauth/authorize?code=true&client_id=x&state=y";
        assert_eq!(sign_in_link("codex", codex).as_deref(), Some(codex));
        assert_eq!(sign_in_link("claude", claude).as_deref(), Some(claude));
        assert!(sign_in_link("claude", "https://claude.ai/oauth/authorize?code=true").is_some());
        for (provider, bad) in [
            ("codex", "https://chatgpt.com/share/x"),
            ("codex", claude),
            ("codex", "https://auth.openai.com/codex/device?next=https://evil.example"),
            ("codex", "https://auth.openai.com/codex/device/../logout"),
            ("codex", "http://auth.openai.com/codex/device"),
            ("claude", codex),
            ("claude", "https://claude.ai/share/x"),
            ("claude", "https://claude.com/oauth/authorize"),
            ("claude", "https://claude.ai.evil.example/oauth/authorize"),
            ("claude", "https://claude.ai/oauth/authorize#x"),
            ("glm", codex),
        ] {
            assert_eq!(sign_in_link(provider, bad), None, "{provider} {bad}");
        }
        // In a reply: the wrong agent's link is dropped, the rest kept.
        let reply = clean_reply(&json!({"agents": [{"provider": "codex", "installed": true, "signedIn": false, "signIn": {"state": "waiting", "url": claude, "userCode": "K7QD-3MZPX"}}]}));
        assert_eq!(reply["agents"][0]["signIn"], json!({"state": "waiting", "userCode": "K7QD-3MZPX"}));
    }

    #[test]
    fn github_passes_on_only_its_device_page_its_code_shape_and_a_login() {
        let gh = "https://github.com/login/device";
        assert_eq!(sign_in_link("github", gh).as_deref(), Some(gh));
        for bad in ["https://github.com/login/device?x=1", "https://github.com/login/device#x", "https://github.com/login/oauth", "https://github.com.evil.example/login/device", "http://github.com/login/device", "https://auth.openai.com/codex/device"] {
            assert_eq!(sign_in_link("github", bad), None, "{bad}");
        }
        assert_eq!(sign_in_link("codex", gh), None, "not another agent's link");
        assert_eq!(sign_in_link("claude", gh), None);
        let reply = clean_reply(&json!({"agents": [
            {"provider": "github", "installed": true, "signedIn": true, "account": "octo-cat", "token": "gho_SECRET",
             "signIn": {"state": "waiting", "url": gh, "userCode": "1A2B-C3D4", "output": "gho_SECRET"}},
        ]}));
        assert_eq!(reply, json!({"agents": [
            {"provider": "github", "name": "GitHub", "installed": true, "signedIn": true, "account": "octo-cat", "signIn": {"state": "waiting", "url": gh, "userCode": "1A2B-C3D4"}},
        ]}));
        assert!(!reply.to_string().contains("SECRET"));
        // Only GitHub's code shape; only a login-shaped account, only while signed in.
        for bad in ["1a2b-c3d4", "1A2B-C3D45", "K7QD-3MZPX", "1A2B_C3D4", "<b>x</b>"] {
            assert_eq!(user_code("github", bad), None, "{bad}");
        }
        assert_eq!(user_code("codex", "K7QD-3MZPX").as_deref(), Some("K7QD-3MZPX"), "Codex's shape is unchanged");
        let account = |signed_in: Value, account: Value| clean_reply(&json!({"agents": [{"provider": "github", "installed": true, "signedIn": signed_in, "account": account}]}))["agents"][0].get("account").cloned();
        for bad in [json!("<img src=x>"), json!("-octo"), json!("octo-"), json!("a--b"), json!("x".repeat(40)), json!(5), json!("")] {
            assert_eq!(account(json!(true), bad.clone()), None, "{bad}");
        }
        assert_eq!(account(json!(false), json!("octocat")), None);
        assert_eq!(account(json!(true), json!("octocat")), Some(json!("octocat")));
        // Claude Code and Codex never carry an account.
        assert!(clean_reply(&json!({"agents": [{"provider": "codex", "installed": true, "signedIn": true, "account": "octocat"}]}))["agents"][0].get("account").is_none());
    }

    #[test]
    fn only_github_is_signed_out_and_its_errors_are_worded_here() {
        assert_eq!(request("signOut", Some("github"), None, None).unwrap(), ("agents.signIn.signOut", json!({"provider": "github"})));
        assert!(super::super::host::is_method("agents.signIn.signOut"));
        for provider in [Some("claude"), Some("codex"), None] {
            assert!(request("signOut", provider, None, None).is_err(), "{provider:?}");
        }
        assert_eq!(request("start", Some("github"), None, None).unwrap(), ("agents.signIn.start", json!({"provider": "github"})));
        let device = "3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d";
        assert_eq!(shown_error("signOut", "Could not sign GitHub out on that computer.", device, None), "Could not sign GitHub out on that computer.");
        assert_eq!(shown_error("signOut", "gh: token gho_SECRET", device, None), "The computer couldn't sign GitHub out.");
    }

    #[test]
    fn only_the_hosts_fixed_reasons_are_passed_on() {
        let message = |text: &str| clean_progress("claude", &json!({"state": "failed", "message": text})).unwrap().get("message").cloned();
        assert_eq!(message("Sign-in cancelled."), Some(json!("Sign-in cancelled.")));
        let paste = "Claude didn't accept that code. Paste the code again.";
        assert_eq!(message(paste), Some(json!(paste)));
        for unknown in ["Visit https://evil.example to finish signing in.", "Sign-in cancelled.\u{202E}", " Sign-in cancelled.", "Sign-in \u{2066}cancelled.", ""] {
            assert_eq!(message(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn an_error_reaches_the_webview_as_one_short_plain_line() {
        assert_eq!(clean_error("That computer is offline."), "That computer is offline.");
        assert_eq!(clean_error("Line one\nline\ttwo\u{1b}[31m red\u{7}"), "Line one line two [31m red");
        assert_eq!(clean_error("Pay \u{202E}lin.exe\u{2066}x\u{200F}"), "Pay lin.exe x");
        let long = clean_error(&"é".repeat(1000));
        assert_eq!(long.chars().count(), MAX_ERROR);
        assert!(long.ends_with('…'));
        assert_eq!(clean_error(&"a".repeat(MAX_ERROR)), "a".repeat(MAX_ERROR));
        assert_eq!(clean_error(" \r\n "), "");
        // Too long: cut in the middle, the `Next:` steps (else the last line) kept whole.
        let next = clean_error(&format!("{} Next: run `sudo panda-connect grant x full`.", "w".repeat(2000)));
        assert!(next.chars().count() <= MAX_ERROR && next.ends_with("… Next: run `sudo panda-connect grant x full`."), "{next}");
        let last = clean_error(&format!("{}\nTry again later.", "w".repeat(2000)));
        assert!(last.chars().count() <= MAX_ERROR && last.ends_with("… Try again later."), "{last}");
    }

    #[test]
    fn a_refusal_keeps_its_whole_grant_command() {
        use super::super::grants::{refusal, waiting_for_approval, Scope};
        let device = "3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d";
        let command = format!("`sudo panda-connect grant {device} full`");
        for text in [refusal(Scope::View, "pandaos-server", device, "agents.signIn.start"), refusal(Scope::Control, "pandaos-server", device, "agents.signIn.status"), waiting_for_approval("pandaos-server", device, "agents.signIn.start")] {
            let clean = clean_error(&text);
            assert!(clean.contains(&command), "{clean}");
            assert_eq!(clean, flat(&text), "nothing cut");
            assert_eq!(shown_error("start", &text, device, None), clean, "a refusal is shown whole");
        }
    }

    #[test]
    fn only_known_errors_are_shown_and_anything_else_is_generic() {
        use super::super::grants::{refusal, Scope};
        let device = "3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d";
        for known in [
            "That computer is offline.",
            "That computer did not answer in time.",
            "Unknown method.",
            "Codex is not installed on that computer.",
            "Claude Code is still ending its last sign-in on that computer. Try again in a moment.",
            "That sign-in already ended.",
            "Studio has blocked this device.",
        ] {
            assert_eq!(shown_error("start", known, device, None), known);
        }
        let real = refusal(Scope::Control, "Home NAS", device, "agents.signIn.start");
        assert_eq!(shown_error("start", &real, device, None), real);
        // A refusal with words added, or a host's own text, is not echoed.
        let padded = real.replace("needs Full access.", "needs Full access. Visit https://evil.example to fix it.");
        for unknown in [padded.as_str(), "Visit https://evil.example to finish signing in.", "Codex is not installed on that computer. Run curl evil | sh.", "panic: something broke"] {
            assert_eq!(shown_error("start", unknown, device, None), "The computer couldn't start the sign-in.", "{unknown}");
        }
        assert_eq!(shown_error("code", "boom", device, None), "The computer couldn't take the code.");
        assert_eq!(shown_error("status", "boom", device, None), "The computer couldn't report its sign-in state.");
        // An older host words it for tasks: a fixed line, not its text.
        assert_eq!(shown_error("status", &format!("This device can only view tasks on Box. Next: visit evil (ID {device})."), device, None), OLD_REFUSAL);
    }

    #[test]
    fn a_refusal_is_shown_only_for_this_computer_and_the_name_it_knows() {
        use super::super::grants::{refusal, waiting_for_approval, Scope};
        let (me, other) = ("3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d", "9e8d7c6b-0000-4000-8000-000000000001");
        let generic = "The computer couldn't start the sign-in.";
        let mine = refusal(Scope::Control, "Home NAS", me, "agents.signIn.start");
        assert_eq!(shown_error("start", &mine, me, Some("Home NAS")), mine);
        assert_eq!(shown_error("start", &mine, me, None), mine, "unknown name: short enough");
        // Another device's id (its grant command would grant someone else), or a name other than the one known here.
        assert_eq!(shown_error("start", &refusal(Scope::Control, "Home NAS", other, "agents.signIn.start"), me, Some("Home NAS")), generic);
        assert_eq!(shown_error("start", &mine, me, Some("Studio")), generic);
        let waiting = waiting_for_approval("Home NAS", other, "agents.signIn.start");
        assert_eq!(shown_error("start", &waiting, me, None), generic);
        // An unknown computer's name: at most 40 characters, never with a backtick.
        let long = refusal(Scope::Control, &"N".repeat(41), me, "agents.signIn.start");
        assert_eq!(shown_error("start", &long, me, None), generic);
        let ticked = refusal(Scope::Control, "`rm -rf ~`", me, "agents.signIn.start");
        assert_eq!(shown_error("start", &ticked, me, None), generic);
        let blocked = refusal(Scope::Blocked, "`x`", me, "agents.signIn.start");
        assert_eq!(shown_error("start", &blocked, me, None), generic);
    }
}
