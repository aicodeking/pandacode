//! SandboxPlease sandboxes for cloud agents (docs/cloud-agents.md), through the REST API at
//! https://api.sandboxplease.com/v1 (https://sandboxplease.com/docs/api-reference). One key
//! routes each create to one of several providers; the optional `sandbox` option picks one
//! (`e2b`, `e2b/large`), otherwise the router does. Commands run with `/exec` and files are
//! written with `/files`. The lifetime and idle timeout are set only at creation, so
//! `keep_alive` resets the idle clock with a short command instead of extending anything.
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};

use super::{http, http::block, sandbox::{checked, Info, Sandbox}, Machine};
use crate::Result;

const DEFAULT_API: &str = "https://api.sandboxplease.com/v1";
const SERVICE: &str = "SandboxPlease";
/// The longest lifetime the API grants; past it the sandbox is killed and recreated.
const LIFETIME_SECONDS: u32 = 24 * 3600;
/// A sandbox with no API call for this long is killed, so a forgotten one stops billing.
const IDLE_MINUTES: u32 = 2 * 60;
/// Keep about this much of a command's output (the tail).
const KEEP: usize = 4 * 1024 * 1024;

pub struct SandboxPlease {
    api: String,
    key: String,
    /// `auto`, a provider (`e2b`) or a provider and size (`e2b/large`).
    sandbox: String,
    lifetime_seconds: u32,
}

fn machine(sandbox: &Value) -> Machine {
    let id = sandbox["id"].as_str().unwrap_or_default();
    let state = match sandbox["status"].as_str().unwrap_or("unknown") {
        "running" => "running",
        "paused" => "stopped",
        // Killed (idle, lifetime, credits): gone for good, so the caller recreates it.
        "killed" => "error",
        other => other,
    };
    let resources = match (sandbox["size"]["cpu"].as_f64(), sandbox["size"]["memory_gb"].as_f64()) {
        (Some(cpu), Some(gb)) => format!(" · {cpu} CPU · {gb} GB"),
        _ => String::new(),
    };
    let served = sandbox["sandbox"].as_str().map(|s| format!(" · {s}")).unwrap_or_default();
    Machine {
        id: format!("sandboxplease:{id}"),
        provider: "sandboxplease".into(),
        name: id.into(),
        state: state.into(),
        os: "linux".into(),
        desktop: false,
        detail: format!("SandboxPlease{served}{resources}"),
    }
}

impl SandboxPlease {
    pub fn new(api: Option<String>, key: String, sandbox: Option<String>) -> Self {
        SandboxPlease {
            api: api.filter(|a| !a.trim().is_empty()).unwrap_or_else(|| DEFAULT_API.into()).trim_end_matches('/').to_string(),
            key,
            sandbox: sandbox.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "auto".into()),
            lifetime_seconds: LIFETIME_SECONDS,
        }
    }
    fn connected() -> Result<Self> {
        let key = super::secret("sandboxplease_key").ok_or("Connect SandboxPlease in Settings → Cloud first.")?;
        let sandbox = super::settings().providers.get("sandboxplease").and_then(|options| options.get("sandbox").cloned());
        Ok(SandboxPlease::new(None, key, sandbox))
    }
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>, timeout: Duration) -> Result<Value> {
        let request = http::client(timeout)?.request(method, format!("{}{path}", self.api)).bearer_auth(&self.key);
        http::send(SERVICE, match body { Some(body) => request.json(&body), None => request }).await
    }
    async fn api(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.call(method, path, body, Duration::from_secs(60)).await
    }

    pub async fn list(&self) -> Result<Vec<Machine>> {
        let page = self.api(reqwest::Method::GET, "/sandboxes", None).await?;
        Ok(page["data"].as_array().into_iter().flatten().map(machine).collect())
    }
    pub async fn create(&self) -> Result<Machine> {
        let body = json!({"sandbox": self.sandbox, "timeout": self.lifetime_seconds, "idle_timeout": IDLE_MINUTES * 60});
        // Creates wait for the sandbox to boot, which can take longer than other calls.
        Ok(machine(&self.call(reqwest::Method::POST, "/sandboxes", Some(body), Duration::from_secs(180)).await?))
    }
    pub async fn power(&self, id: &str, action: &str) -> Result<()> {
        let (method, path) = match action {
            "start" => (reqwest::Method::POST, format!("/sandboxes/{id}/resume")),
            "stop" => (reqwest::Method::POST, format!("/sandboxes/{id}/pause")),
            "delete" => (reqwest::Method::DELETE, format!("/sandboxes/{id}")),
            _ => return Err(format!("SandboxPlease sandboxes can start, stop or be deleted, not {action}.")),
        };
        self.api(method, &path, None).await.map(|_| ())
    }
    pub async fn state(&self, id: &str) -> Result<String> {
        Ok(machine(&self.api(reqwest::Method::GET, &format!("/sandboxes/{id}"), None).await?).state)
    }

    pub async fn exec(&self, id: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        let body = json!({"cmd": command, "timeout": timeout.as_secs().max(1)});
        let result = self.call(reqwest::Method::POST, &format!("/sandboxes/{id}/exec"), Some(body), timeout + Duration::from_secs(30)).await?;
        let mut output = format!("{}{}", result["stdout"].as_str().unwrap_or_default(), result["stderr"].as_str().unwrap_or_default());
        if output.len() > KEEP {
            let cut = output.len() - KEEP;
            let cut = (cut..output.len()).find(|&i| output.is_char_boundary(i)).unwrap_or(cut);
            output.drain(..cut);
        }
        Ok((result["exit_code"].as_i64().map(|code| code as i32), output))
    }

    /// The file API creates parent folders and writes as the command user.
    pub async fn upload(&self, id: &str, path: &str, bytes: &[u8], private: bool) -> Result<()> {
        let mut target = reqwest::Url::parse(&format!("{}/sandboxes/{id}/files", self.api)).map_err(|_| "That file path is not valid.".to_string())?;
        target.query_pairs_mut().append_pair("path", path);
        let request = http::client(Duration::from_secs(300))?.put(target).bearer_auth(&self.key).header("Content-Type", "application/octet-stream").body(bytes.to_vec());
        http::send(SERVICE, request).await?;
        let mode = if private { "600" } else { "644" };
        checked(self.exec(id, &format!("chmod {mode} {}", super::shell_quote(path)), Duration::from_secs(60)).await?)
    }
}

impl Sandbox for SandboxPlease {
    /// Paused sandboxes keep their files; idle ones are killed after `IDLE_MINUTES`.
    fn info(&self) -> Info {
        Info { persistent: true, max_unattended_minutes: IDLE_MINUTES }
    }
    fn list(&self) -> Result<Vec<Machine>> {
        block(SandboxPlease::list(self))
    }
    fn create(&self, _name: &str) -> Result<Machine> {
        block(SandboxPlease::create(self))
    }
    fn power(&self, native: &str, action: &str) -> Result<()> {
        block(SandboxPlease::power(self, native, action))
    }
    fn state(&self, native: &str) -> Result<String> {
        block(SandboxPlease::state(self, native))
    }
    fn exec(&self, native: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        block(SandboxPlease::exec(self, native, command, timeout))
    }
    /// The idle timeout is fixed at creation; any call restarts its clock.
    fn keep_alive(&self, native: &str, _minutes: u32) -> Result<()> {
        checked(block(SandboxPlease::exec(self, native, "true", Duration::from_secs(30)))?)
    }
    fn upload(&self, native: &str, path: &str, bytes: &[u8], private: bool) -> Result<()> {
        block(SandboxPlease::upload(self, native, path, bytes, private))
    }
}

pub fn connect(key: &str, options: &Value) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Enter your SandboxPlease API key.".into());
    }
    block(SandboxPlease::new(None, key.into(), None).api(reqwest::Method::GET, "/key", None))?;
    super::set_secret("sandboxplease_key", key)?;
    let mut saved = BTreeMap::from([("detail".to_string(), "API key saved".to_string())]);
    if let Some(sandbox) = options["sandbox"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
        saved.insert("sandbox".into(), sandbox.into());
    }
    let mut settings = super::settings();
    settings.providers.insert("sandboxplease".into(), saved);
    super::save_settings(&settings)
}
pub fn disconnect() -> Result<()> {
    super::remove_secret("sandboxplease_key");
    let mut settings = super::settings();
    settings.providers.remove("sandboxplease");
    super::save_settings(&settings)
}
pub fn sandbox() -> Result<Box<dyn Sandbox>> {
    Ok(Box::new(SandboxPlease::connected()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::http::mock;

    fn sandboxplease(sandbox: Option<&str>) -> (SandboxPlease, mock::Seen) {
        let (base, seen) = mock::serve(|request, _| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/sandboxes") => (200, r#"{"data":[{"id":"sbx_1","sandbox":"e2b/standard","status":"running","size":{"name":"standard","cpu":2,"memory_gb":4}},{"id":"sbx_2","status":"paused"}]}"#.to_string()),
            ("POST", "/sandboxes") => (201, r#"{"id":"sbx_3","sandbox":"e2b/standard","provider":"e2b","status":"running"}"#.into()),
            ("POST", "/sandboxes/sbx_1/pause") | ("POST", "/sandboxes/sbx_2/resume") => (200, r#"{"id":"sbx_1","status":"paused"}"#.into()),
            ("DELETE", "/sandboxes/sbx_1") => (200, r#"{"id":"sbx_1","status":"killed"}"#.into()),
            ("GET", "/sandboxes/sbx_2") => (200, r#"{"id":"sbx_2","status":"paused"}"#.into()),
            ("GET", "/sandboxes/sbx_4") => (200, r#"{"id":"sbx_4","status":"killed","end_reason":"idle"}"#.into()),
            ("POST", "/sandboxes/sbx_1/exec") if request.body.contains("echo 42") => (200, r#"{"exit_code":3,"stdout":"42\n","stderr":"oops\n"}"#.into()),
            ("POST", "/sandboxes/sbx_1/exec") => (200, r#"{"exit_code":0,"stdout":"","stderr":""}"#.into()),
            ("POST", "/sandboxes/sbx_2/exec") => (409, r#"{"error":{"code":"sandbox_paused","message":"Sandbox sbx_2 is paused","hint":"Resume it first."}}"#.into()),
            ("PUT", "/sandboxes/sbx_1/files?path=%2Fhome%2Fuser%2Fa+b") => (200, r#"{"path":"/home/user/a b","bytes":6}"#.into()),
            _ => (404, r#"{"error":{"code":"not_found","message":"Sandbox not found"}}"#.into()),
        });
        (SandboxPlease::new(Some(format!("{base}/")), "sp-key".into(), sandbox.map(str::to_string)), seen)
    }

    #[tokio::test]
    async fn lists_creates_and_powers_sandboxes_with_the_key() {
        let (api, seen) = sandboxplease(None);
        let machines = api.list().await.unwrap();
        assert_eq!(machines.iter().map(|m| (m.id.as_str(), m.state.as_str())).collect::<Vec<_>>(), vec![("sandboxplease:sbx_1", "running"), ("sandboxplease:sbx_2", "stopped")]);
        assert_eq!(machines[0].detail, "SandboxPlease · e2b/standard · 2 CPU · 4 GB");
        assert_eq!(api.create().await.unwrap().id, "sandboxplease:sbx_3");
        api.power("sbx_1", "stop").await.unwrap();
        api.power("sbx_2", "start").await.unwrap();
        api.power("sbx_1", "delete").await.unwrap();
        assert!(api.power("sbx_1", "reboot").await.is_err());
        assert_eq!(api.state("sbx_2").await.unwrap(), "stopped");
        assert_eq!(api.state("sbx_4").await.unwrap(), "error");
        assert_eq!(api.state("sbx_9").await.unwrap_err(), "SandboxPlease: Sandbox not found");
        let log = seen.lock().unwrap();
        assert!(log.iter().all(|r| r.authorization.as_deref() == Some("Bearer sp-key")));
        let body: Value = serde_json::from_str(&log[1].body).unwrap();
        assert_eq!(body, json!({"sandbox": "auto", "timeout": 86400, "idle_timeout": 7200}));
        assert_eq!(Sandbox::info(&api), Info { persistent: true, max_unattended_minutes: 120 });
    }

    #[tokio::test]
    async fn creates_on_the_chosen_provider() {
        let (api, seen) = sandboxplease(Some(" e2b/large "));
        api.create().await.unwrap();
        let body: Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
        assert_eq!(body["sandbox"], "e2b/large");
    }

    #[tokio::test]
    async fn runs_commands_and_writes_files() {
        let (api, seen) = sandboxplease(None);
        assert_eq!(api.exec("sbx_1", "echo 42", Duration::from_secs(9)).await.unwrap(), (Some(3), "42\noops\n".to_string()));
        assert_eq!(api.exec("sbx_2", "ls", Duration::from_secs(5)).await.unwrap_err(), "SandboxPlease: Sandbox sbx_2 is paused");
        api.upload("sbx_1", "/home/user/a b", b"secret", true).await.unwrap();
        let log = seen.lock().unwrap();
        let run: Value = serde_json::from_str(&log[0].body).unwrap();
        assert_eq!(run, json!({"cmd": "echo 42", "timeout": 9}));
        let put = log.iter().find(|r| r.method == "PUT").unwrap();
        assert_eq!(put.body, "secret");
        assert!(put.headers.iter().any(|(n, v)| n == "content-type" && v == "application/octet-stream"));
        let chmod: Value = serde_json::from_str(&log[3].body).unwrap();
        assert_eq!(chmod["cmd"], "chmod 600 '/home/user/a b'");
    }

    #[test]
    fn keep_alive_restarts_the_idle_clock_with_a_short_command() {
        let (api, seen) = sandboxplease(None);
        Sandbox::keep_alive(&api, "sbx_1", 15).unwrap();
        assert!(Sandbox::keep_alive(&api, "sbx_2", 15).is_err());
        let kept: Value = serde_json::from_str(&seen.lock().unwrap()[0].body).unwrap();
        assert_eq!(kept, json!({"cmd": "true", "timeout": 30}));
    }

    #[tokio::test]
    async fn bad_keys_are_readable() {
        let (base, _) = mock::serve(|_, _| (401, r#"{"error":{"code":"invalid_key","message":"Invalid API key"}}"#.to_string()));
        let api = SandboxPlease::new(Some(base), "nope".into(), None);
        assert!(api.list().await.unwrap_err().contains("refused the credentials"));
        assert!(connect(" ", &Value::Null).is_err());
    }

    /// Needs SANDBOXPLEASE_API_KEY; `SANDBOXPLEASE_SANDBOX` picks the provider (e2b by
    /// default). Run with `cargo test sandboxplease_live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn sandboxplease_live() {
        let key = std::env::var("SANDBOXPLEASE_API_KEY").expect("SANDBOXPLEASE_API_KEY");
        let mut api = SandboxPlease::new(None, key, Some(std::env::var("SANDBOXPLEASE_SANDBOX").unwrap_or_else(|_| "e2b/small".into())));
        api.lifetime_seconds = 600;
        let made = Sandbox::create(&api, "pandacode-smoke").unwrap();
        println!("created {} ({}) state {}", made.id, made.detail, made.state);
        let id = made.id.trim_start_matches("sandboxplease:").to_string();
        let run = || -> Result<()> {
            let (code, output) = Sandbox::exec(&api, &id, "echo hi && uname -sm", Duration::from_secs(60))?;
            println!("exec exit {code:?}: {}", output.trim());
            assert_eq!(code, Some(0));
            Sandbox::spawn(&api, &id, "sleep 120")?;
            let (_, ps) = Sandbox::exec(&api, &id, "ps -eo args | grep '[s]leep 120'", Duration::from_secs(30))?;
            println!("spawned: {}", ps.lines().last().unwrap_or_default());
            assert!(ps.contains("sleep 120"));
            Sandbox::keep_alive(&api, &id, 30)?;
            Sandbox::upload(&api, &id, "/tmp/pandacode/p.txt", b"panda", true)?;
            let read = Sandbox::download(&api, &id, "/tmp/pandacode/p.txt", 0, 10)?;
            println!("read back: {}", String::from_utf8_lossy(&read));
            assert_eq!(read, b"panda");
            let (_, mode) = Sandbox::exec(&api, &id, "stat -c %a /tmp/pandacode/p.txt", Duration::from_secs(30))?;
            println!("mode: {}", mode.trim());
            assert_eq!(mode.trim(), "600");
            Ok(())
        };
        let result = run();
        Sandbox::power(&api, &id, "delete").unwrap();
        println!("deleted, state {}", Sandbox::state(&api, &id).unwrap());
        result.unwrap();
    }
}
