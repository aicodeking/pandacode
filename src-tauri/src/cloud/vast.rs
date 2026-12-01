//! Vast.ai GPU instances for cloud agents (docs/cloud-agents.md): rented GPU machines over the
//! shared SSH transport (cloud/ssh.rs), driven by the REST API (console.vast.ai, one API key).
//! Vast is a marketplace, so creating a machine is a search for matching offers (GPU type,
//! verified host, reliability, optional price cap and countries) followed by a rent of the
//! cheapest one returned, in SSH mode. Our key is attached to the instance alone, never to the account. A rent bills
//! from the moment Vast accepts it, so `create` only moves to another offer when it knows the
//! last one left nothing behind.
//!
//! Instances are on-demand and keep their disk when stopped, so they are persistent.
use serde_json::{json, Value};
use std::time::Duration;

use super::{http, http::block, sandbox::{Info, Sandbox}, ssh, Machine};
use crate::Result;

const SERVICE: &str = "Vast.ai";
const DEFAULT_API: &str = "https://console.vast.ai/api/v0";
const IMAGE: &str = "vastai/pytorch:cuda-12.8.1-auto";
/// The default image needs a host driver that runs CUDA 12.8.
const IMAGE_CUDA: f64 = 12.8;
const GPU: &str = "RTX 3090";
/// GiB of container disk: the default image, a checkout and an installed coding CLI.
const DISK: f64 = 32.0;
const RELIABILITY: f64 = 0.98;
/// SSH straight to the host's mapped port 22, with Vast's SSH proxy as the fallback address.
/// `ssh_direc` (no t) is Vast's own spelling; vast-cli sends the same string.
const RUNTYPE: &str = "ssh_direc ssh_proxy";
/// Offers tried per create; a rent can lose the race for an offer, or a host can stall.
const OFFERS: usize = 3;
/// A fresh instance pulls its image (several GB on an uncached host) before SSH comes up.
const BOOT_TRIES: u32 = 120;
/// Seconds between polls.
const POLL: u32 = 5;
/// Offers asked of one search. Vast answers with a sample that changes from one identical
/// search to the next (a small limit more so), so "cheapest" is always of what one search
/// returned, and it filters and sorts on the price before storage.
const SEARCH: u32 = 64;
/// A rate-limited call is repeated this many times, after the wait Vast names (seconds, capped).
const RETRIES: u32 = 2;
const RETRY_WAIT: u64 = 30;
/// A stopped on-demand instance gets its GPU back within this many polls, or another renter has it.
const START_TRIES: u32 = 36;
/// Starts the error for an instance that should be gone but could not be deleted.
const LEFT_BILLING: &str = "Vast.ai could not delete instance";
const LIMIT: usize = 16 * 1024 * 1024;

/// Why a call failed, for the rent, where the difference decides whether money is at stake.
enum Failed {
    /// Vast said no (HTTP 4xx, or `success: false` naming no contract), with its error code:
    /// nothing was created.
    Refused(String, String),
    /// HTTP 429, with the seconds Vast asks to wait: nothing was done, and nothing was said
    /// about the offer or instance either.
    Limited(u64, String),
    /// No connection, so nothing was asked.
    Unsent(String),
    /// No answer to rely on (a timeout, a dropped connection, a 5xx, an unreadable body):
    /// the request may have gone through.
    Unknown(String),
}

impl Failed {
    fn text(self) -> String {
        match self {
            Failed::Refused(_, text) | Failed::Limited(_, text) | Failed::Unsent(text) | Failed::Unknown(text) => text,
        }
    }
}

/// How renting one offer failed.
enum Rent {
    /// Nothing of it is left on the account, so the next offer can be tried.
    Next(String),
    /// Another offer would not help (bad key, no credit, rate limit), or an instance may still exist.
    Stop(String),
}

pub struct Vast {
    api: String,
    key: String,
    /// One second of waiting between polls and after a rate limit; mocked tests shrink it.
    second: Duration,
}

impl Vast {
    pub fn new(api: Option<String>, key: String) -> Self {
        Vast { api: api.filter(|a| !a.trim().is_empty()).unwrap_or_else(|| DEFAULT_API.into()).trim_end_matches('/').to_string(), key, second: Duration::from_secs(1) }
    }
    fn connected() -> Result<Self> {
        Ok(Vast::new(None, super::secret("vast_key").ok_or("Connect Vast.ai in Settings → Cloud first.")?))
    }
    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value> {
        self.ask(method, path, body).await.map_err(Failed::text)
    }
    /// One request, repeated while Vast rate-limits it (3 requests a second when measured;
    /// the panel's listing and a create can add up to more).
    async fn ask(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> std::result::Result<Value, Failed> {
        let mut left = RETRIES;
        loop {
            match self.once(method.clone(), path, body.clone()).await {
                Err(Failed::Limited(wait, _)) if left > 0 => {
                    left -= 1;
                    std::thread::sleep(self.second * wait.clamp(1, RETRY_WAIT) as u32);
                }
                reply => return reply,
            }
        }
    }
    /// `http::send` with the status kept (the rent needs to tell a refusal from a reply it
    /// cannot rely on) and with Vast's `msg`, which the shared error text does not read.
    async fn once(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> std::result::Result<Value, Failed> {
        let mut request = http::client(Duration::from_secs(120)).map_err(Failed::Unsent)?.request(method, format!("{}{path}", self.api)).bearer_auth(&self.key);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request.send().await.map_err(|e| {
            let text = http::transport_error(SERVICE, &e);
            if e.is_connect() { Failed::Unsent(text) } else { Failed::Unknown(text) }
        })?;
        let status = response.status().as_u16();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| Failed::Unknown(http::body_transport_error(SERVICE, status, &e)))? {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(Failed::Unknown(format!("{SERVICE} sent a response that is too large.")));
            }
            bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&bytes);
        let reply: Option<Value> = serde_json::from_str(&text).ok();
        let code = reply.as_ref().and_then(|r| r["error"].as_str()).unwrap_or_default().to_string();
        let said = reply.as_ref().and_then(|r| r["msg"].as_str().or(r["message"].as_str())).filter(|m| !m.trim().is_empty()).or(Some(code.as_str()).filter(|c| !c.is_empty()));
        // Vast answers a bad key with HTTP 404 `auth_error`, which reads as a refusal elsewhere.
        let message = if code == "auth_error" || said.is_some_and(|m| m.contains("Invalid user key")) {
            format!("{SERVICE} refused the credentials. Check them in Settings → Cloud.")
        } else if matches!(status, 401 | 403) || (said.is_none() && !(200..300).contains(&status)) {
            http::error_message(SERVICE, status, &text)
        } else {
            format!("{SERVICE}: {}", said.unwrap_or("the request failed").chars().take(300).collect::<String>())
        };
        if status == 429 {
            let wait = reply.as_ref().and_then(|r| r["retry_after"].as_f64()).map_or(POLL as u64, |s| s.ceil() as u64);
            return Err(Failed::Limited(wait, format!("{SERVICE} is limiting how often PandaCode may ask ({}). Try again in a minute.", said.unwrap_or("HTTP 429"))));
        }
        if (400..500).contains(&status) {
            return Err(Failed::Refused(code, message));
        }
        if !(200..300).contains(&status) {
            return Err(Failed::Unknown(message));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        let reply = reply.ok_or_else(|| Failed::Unknown(format!("{SERVICE} returned an unreadable response.")))?;
        // Some failures arrive as HTTP 200 with `success: false`. One that still names a new
        // contract created an instance that bills, so the caller must see it.
        if reply["success"].as_bool() == Some(false) && reply["new_contract"].is_null() {
            return Err(Failed::Refused(code, message));
        }
        Ok(reply)
    }

    /// A named option of the provider, else its default.
    fn option(name: &str, default: &str) -> String {
        super::settings().providers.get("vast").and_then(|options| options.get(name)).filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| default.into())
    }

    pub async fn verify(&self) -> Result<()> {
        self.call(reqwest::Method::GET, "/users/current/", None).await.map(|_| ())
    }

    /// Instances PandaCode started (their machines are all labelled `pc-<short id>`); the API
    /// has no tags, so the panel never sees the account's other instances.
    pub async fn list(&self) -> Result<Vec<Machine>> {
        let data = self.call(reqwest::Method::GET, "/instances/?owner=me", None).await?;
        Ok(data["instances"].as_array().map(|all| all.iter().filter_map(machine).collect()).unwrap_or_default())
    }
    /// IDs of the account's instances carrying exactly this label.
    async fn labelled(&self, name: &str) -> Result<Vec<String>> {
        let data = self.call(reqwest::Method::GET, "/instances/?owner=me", None).await?;
        Ok(data["instances"].as_array().map(|all| all.iter().filter(|i| i["label"].as_str() == Some(name)).filter_map(|i| Some(i["id"].as_u64()?.to_string())).collect()).unwrap_or_default())
    }

    pub async fn create(&self, name: &str) -> Result<Machine> {
        let name = valid_name(name)?;
        let public = ssh::key_pair()?.1;
        self.rent_any(name, &Filters::from_settings()?, &public).await
    }

    /// Rent the cheapest offer the search returned that comes up, trying up to `OFFERS` of them.
    async fn rent_any(&self, name: &str, filters: &Filters, public: &str) -> Result<Machine> {
        let found = self.call(reqwest::Method::POST, "/bundles/", Some(offer_query(filters))).await?;
        let offers = cheapest(found["offers"].as_array().cloned().unwrap_or_default(), filters.max_price);
        if offers.is_empty() {
            return Err(format!("{SERVICE} has no {} offer that matches your settings right now. Try another GPU type, a higher max price or more countries.", filters.gpu));
        }
        // A task's replaced machine can still carry this label; only instances that appear
        // after this point are a rent of ours.
        let before = self.labelled(name).await?;
        let mut last = String::new();
        for offer in offers.iter().take(OFFERS) {
            match self.rent(offer, name, filters, public, &before).await {
                Ok(machine) => return Ok(machine),
                Err(Rent::Stop(e)) => return Err(e),
                Err(Rent::Next(e)) => last = e,
            }
        }
        Err(last)
    }

    /// Rent one offer and wait for SSH. A host that never comes up, or that bills more than
    /// the price cap, is destroyed, so the next offer can be tried and nothing is left billing.
    async fn rent(&self, offer: &Value, name: &str, filters: &Filters, public: &str, before: &[String]) -> std::result::Result<Machine, Rent> {
        let Some(ask) = offer["id"].as_u64() else { return Err(Rent::Next("Vast.ai sent an offer without an ID.".into())) };
        let made = match self.ask(reqwest::Method::PUT, &format!("/asks/{ask}/"), Some(rent_body(name, &filters.image))).await {
            Ok(made) => made,
            Err(Failed::Refused(code, text)) if !account_wide(&code, &text) => return Err(Rent::Next(text)),
            Err(Failed::Refused(_, text) | Failed::Limited(_, text) | Failed::Unsent(text)) => return Err(Rent::Stop(text)),
            Err(Failed::Unknown(text)) => return Err(Rent::Stop(self.unconfirmed(name, before, &text).await)),
        };
        let Some(native) = made["new_contract"].as_u64().map(|id| id.to_string()) else {
            return Err(Rent::Stop(self.unconfirmed(name, before, "Vast.ai did not report the new instance.").await));
        };
        let ready = async {
            self.call(reqwest::Method::POST, &format!("/instances/{native}/ssh/"), Some(json!({"ssh_key": public}))).await?;
            let mut priced = filters.max_price.is_none();
            let mut address = Err(String::from("never tried"));
            for _ in 0..BOOT_TRIES {
                let instance = self.instance(&native).await;
                // The offers were under the cap when searched, which is minutes ago by the
                // last one, so the cap is checked again on what the instance itself bills.
                if let (false, Some(cap), Ok(instance)) = (priced, filters.max_price, &instance) {
                    match instance["dph_total"].as_f64() {
                        Some(price) if price <= cap => priced = true,
                        Some(price) => return Err(format!("{SERVICE} rented this offer at ${price:.3}/hr, above your max price of ${cap:.3}/hr.")),
                        None => return Err(format!("{SERVICE} did not report the instance's price, so it could not be checked against your max price.")),
                    }
                }
                address = instance.and_then(|instance| running_endpoint(&instance));
                if priced && address.is_ok() { break; }
                std::thread::sleep(self.second * POLL);
            }
            let (host, port) = address.map_err(|_| format!("The {SERVICE} instance did not get an SSH address in time."))?;
            self.remember(&native, &host, port);
            // Hosts and their ports are reused between renters; the new container's key is the one to trust.
            ssh::forget_host(&host, port);
            ssh::wait_ready(&ssh::Target { host, port, user: "root" }, READY)
        };
        match ready.await {
            Ok(()) => {
                let instance = self.instance(&native).await.unwrap_or_else(|_| offer.clone());
                Ok(machine_with(&instance, &native, "running"))
            }
            Err(e) => match self.destroy(&native).await {
                Ok(()) => Err(Rent::Next(e)),
                Err(gone) => Err(Rent::Stop(format!("{LEFT_BILLING} {native} after it failed ({e}): {gone}. Delete it at cloud.vast.ai/instances so it stops billing."))),
            },
        }
    }

    /// The error for a rent Vast did not confirm. The instance may exist all the same, so one
    /// that now carries our label and did not before is deleted.
    async fn unconfirmed(&self, name: &str, before: &[String], why: &str) -> String {
        let why = why.trim_end_matches('.');
        let new: Vec<String> = self.labelled(name).await.unwrap_or_default().into_iter().filter(|id| !before.contains(id)).collect();
        for native in &new {
            if let Err(gone) = self.destroy(native).await {
                return format!("{LEFT_BILLING} {native}, which an unconfirmed rent created ({why}): {gone}. Delete it at cloud.vast.ai/instances so it stops billing.");
            }
        }
        if new.is_empty() {
            format!("{SERVICE} did not confirm the rent ({why}). An instance may have been created and be billing: look for {name} in the Virtual machines panel or at cloud.vast.ai/instances and delete it before trying again.")
        } else {
            format!("{SERVICE} did not confirm the rent ({why}). It had created instance {}, which PandaCode deleted. Send the prompt again.", new.join(", "))
        }
    }

    async fn instance(&self, native: &str) -> Result<Value> {
        let data = self.call(reqwest::Method::GET, &format!("/instances/{native}/?owner=me"), None).await?;
        if !data["instances"].is_object() {
            return Err("That Vast.ai instance no longer exists.".into());
        }
        Ok(data["instances"].clone())
    }
    /// The instance's SSH endpoint once it runs, from one lookup.
    async fn ssh_address(&self, native: &str) -> Result<(String, u16)> {
        running_endpoint(&self.instance(native).await?)
    }
    fn remember(&self, native: &str, host: &str, port: u16) {
        ssh::address_cache().lock().unwrap().insert(format!("{}:{native}", self.api), format!("{host}:{port}"));
    }
    /// The cached endpoint, else one lookup recorded in the cache; `fresh` re-asks the API.
    async fn address(&self, native: &str, fresh: bool) -> Result<(String, u16)> {
        let key = format!("{}:{native}", self.api);
        if !fresh {
            if let Some(hit) = ssh::address_cache().lock().unwrap().get(&key) {
                if let Some((host, port)) = hit.rsplit_once(':').and_then(|(host, port)| port.parse().ok().map(|port: u16| (host.to_string(), port))) {
                    return Ok((host, port));
                }
            }
        }
        let (host, port) = self.ssh_address(native).await?;
        self.remember(native, &host, port);
        Ok((host, port))
    }

    pub async fn power(&self, native: &str, action: &str) -> Result<()> {
        match action {
            "start" => {
                self.set_state(native, "running").await?;
                // Why the last poll gave no address, and whether it saw the instance not running.
                let (mut last, mut idle) = (String::new(), false);
                let mut address = None;
                for _ in 0..START_TRIES {
                    match self.instance(native).await {
                        Ok(instance) => {
                            idle = instance["actual_status"].as_str() != Some("running");
                            match running_endpoint(&instance) {
                                Ok(found) => {
                                    address = Some(found);
                                    break;
                                }
                                Err(e) => last = e,
                            }
                        }
                        Err(e) => (last, idle) = (e, false),
                    }
                    std::thread::sleep(self.second * POLL);
                }
                let Some((host, port)) = address else {
                    // The disk is still on that host, so the instance is left for the user to
                    // retry or delete. Left wanting to run, it would start, and bill, whenever
                    // its GPU frees, so ask for stopped again.
                    let last = last.trim_end_matches('.');
                    let cause = if idle { " Another renter may have its GPU." } else { "" };
                    return Err(match self.set_state(native, "stopped").await {
                        Ok(()) => format!("{SERVICE} did not start this machine in time. {last}.{cause} It is set to stopped again. Try starting it later, or delete it and send the prompt again to continue on a fresh machine from your local copy."),
                        Err(e) => format!("{SERVICE} did not start this machine in time. {last}.{cause} Setting it back to stopped failed too ({e}), so it may start and bill when its GPU frees: stop or delete it at cloud.vast.ai/instances."),
                    });
                };
                self.remember(native, &host, port);
                // A restarted container may come back on a new port with new host keys.
                ssh::forget_host(&host, port);
                ssh::wait_ready(&ssh::Target { host, port, user: "root" }, READY)
            }
            // Stopping releases the GPU; the disk stays (and bills storage) until deleted.
            "stop" => self.set_state(native, "stopped").await,
            "delete" => self.destroy(native).await,
            _ => Err(format!("{SERVICE} instances can start, stop or be deleted, not {action}.")),
        }
    }

    async fn set_state(&self, native: &str, state: &str) -> Result<()> {
        self.call(reqwest::Method::PUT, &format!("/instances/{native}/"), Some(json!({"state": state}))).await.map(|_| ())
    }

    async fn destroy(&self, native: &str) -> Result<()> {
        let endpoint = self.address(native, false).await.ok();
        match self.ask(reqwest::Method::DELETE, &format!("/instances/{native}/"), None).await {
            // An instance that is already gone did what was asked; its address may be recycled.
            Err(Failed::Refused(code, _)) if code == "no_such_instance" => Ok(()),
            other => {
                if other.is_ok() {
                    if let Some((host, port)) = endpoint {
                        ssh::forget_host(&host, port);
                    }
                }
                other.map(|_| ()).map_err(Failed::text)
            }
        }
    }

    pub async fn exec(&self, native: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        let (host, port) = self.address(native, false).await?;
        let target = ssh::Target { host, port, user: "root" };
        match ssh::exec(&target, command, timeout) {
            // A cached endpoint can be stale after a restart; re-ask once and retry.
            Err(e) if ssh::transport_error(&e) => match self.address(native, true).await {
                Ok((host, port)) => {
                    if host != target.host || port != target.port {
                        ssh::forget_host(&target.host, target.port);
                    }
                    ssh::exec(&ssh::Target { host, port, user: "root" }, command, timeout)
                }
                Err(_) => Err(unreachable_text(&e)),
            },
            result => result,
        }
    }
}

/// Vast's images start their own services; readiness is simply sshd answering.
const READY: &str = "true";

/// A refusal every offer would get: the key, or the account's credit.
fn account_wide(code: &str, text: &str) -> bool {
    code == "auth_error" || text.contains("refused the credentials") || [code, text].iter().any(|t| t.to_ascii_lowercase().contains("credit"))
}

/// A price cap in dollars per hour; a leading `$` is fine. Anything that is not a finite
/// positive number is an error, because read as "no cap" it would rent at any price.
fn max_price(text: &str) -> Result<Option<f64>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    text.trim_start_matches('$').parse().ok().filter(|p: &f64| p.is_finite() && *p > 0.0).map(Some).ok_or_else(|| format!("Max price per hour must be a number of dollars above 0, like 0.40, not \"{text}\"."))
}
fn reliability(text: &str) -> Result<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(RELIABILITY);
    }
    text.parse().ok().filter(|r: &f64| (0.0..=1.0).contains(r)).ok_or_else(|| format!("Minimum reliability must be a number from 0 to 1, like 0.98, not \"{text}\"."))
}

/// What the offer search filters on, from the provider's options.
struct Filters {
    gpu: String,
    image: String,
    max_price: Option<f64>,
    countries: Vec<String>,
    verified: bool,
    reliability: f64,
}

impl Filters {
    fn from_settings() -> Result<Self> {
        Filters::parse(Vast::option)
    }
    fn parse(option: impl Fn(&str, &str) -> String) -> Result<Self> {
        // Vast names cards without the vendor ("RTX 3090"); accept RunPod-style names too.
        let gpu = option("gpu", GPU);
        let gpu = gpu.trim().strip_prefix("NVIDIA ").unwrap_or(gpu.trim()).to_string();
        Ok(Filters {
            gpu,
            image: option("image", IMAGE).trim().to_string(),
            max_price: max_price(&option("maxPrice", ""))?,
            countries: option("countries", "").split([',', ' ']).map(|c| c.trim().to_ascii_uppercase()).filter(|c| c.len() == 2).collect(),
            verified: !matches!(option("verified", "").trim().to_ascii_lowercase().as_str(), "false" | "off" | "no" | "0"),
            reliability: reliability(&option("reliability", ""))?,
        })
    }
}

/// The offers to try, cheapest first by the hourly price with storage (`dph_total`, what an
/// instance bills), without those above the price cap. The search's own price filter and
/// order go by the price before storage, so it returns offers above the cap, out of order.
fn cheapest(mut offers: Vec<Value>, cap: Option<f64>) -> Vec<Value> {
    let price = |offer: &Value| offer["dph_total"].as_f64().unwrap_or(f64::INFINITY);
    offers.retain(|offer| cap.is_none_or(|cap| price(offer) <= cap));
    offers.sort_by(|a, b| price(a).total_cmp(&price(b)));
    offers
}

/// The offer search: one GPU of the chosen type on a host that can be reached over SSH.
fn offer_query(filters: &Filters) -> Value {
    let mut query = json!({
        "rentable": {"eq": true},
        "rented": {"eq": false},
        "external": {"eq": false},
        "gpu_name": {"eq": filters.gpu},
        "num_gpus": {"eq": 1},
        "direct_port_count": {"gte": 1},
        "reliability2": {"gte": filters.reliability},
        "type": "on-demand",
        "order": [["dph_total", "asc"]],
        "limit": SEARCH,
        "allocated_storage": DISK,
    });
    if filters.verified {
        query["verified"] = json!({"eq": true});
    }
    if filters.image == IMAGE {
        query["cuda_max_good"] = json!({"gte": IMAGE_CUDA});
    }
    if let Some(price) = filters.max_price {
        query["dph_total"] = json!({"lte": price});
    }
    if !filters.countries.is_empty() {
        query["geolocation"] = json!({"in": filters.countries});
    }
    query
}

fn rent_body(name: &str, image: &str) -> Value {
    json!({"client_id": "me", "image": image, "disk": DISK, "label": name, "runtype": RUNTYPE, "env": {}})
}

/// The ssh failure without the transport marker, for when a retry cannot run.
fn unreachable_text(error: &str) -> String {
    error.strip_prefix(ssh::UNREACHABLE).map(str::to_string).unwrap_or_else(|| error.to_string())
}

/// The SSH endpoint of an instance that runs.
fn running_endpoint(instance: &Value) -> Result<(String, u16)> {
    match instance["actual_status"].as_str() {
        Some("running") => ssh_endpoint(instance).ok_or_else(|| "The instance has no SSH address yet; try again in a minute.".to_string()),
        status => Err(format!("The instance is not running (its status is {}).", status.unwrap_or("not set"))),
    }
}

/// The host's own port 22 mapping when it has one, else Vast's SSH proxy.
fn ssh_endpoint(instance: &Value) -> Option<(String, u16)> {
    let direct = instance["ports"]["22/tcp"].as_array().and_then(|maps| maps.iter().find_map(|m| m["HostPort"].as_str()?.parse::<u16>().ok()));
    let ip = instance["public_ipaddr"].as_str().map(str::trim).filter(|ip| !ip.is_empty());
    if let (Some(ip), Some(port)) = (ip, direct) {
        return Some((ip.to_string(), port));
    }
    let host = instance["ssh_host"].as_str().filter(|h| !h.is_empty())?;
    let port = instance["ssh_port"].as_u64().filter(|p| *p > 0)?;
    Some((host.to_string(), port as u16))
}

fn machine_with(instance: &Value, native: &str, state: &str) -> Machine {
    let gpu = instance["gpu_name"].as_str().unwrap_or("GPU");
    let gpus = instance["num_gpus"].as_i64().unwrap_or(1);
    let card = if gpus > 1 { format!("{gpus}× {gpu}") } else { gpu.to_string() };
    let price = instance["dph_total"].as_f64().map(|p| format!(" · ${p:.2}/hr")).unwrap_or_default();
    let name = instance["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(native);
    Machine { id: format!("vast:{native}"), provider: "vast".into(), name: name.into(), state: state.into(), os: "linux".into(), desktop: false, detail: format!("{SERVICE} · {card}{price}") }
}
fn machine(instance: &Value) -> Option<Machine> {
    let native = instance["id"].as_u64()?.to_string();
    // Only PandaCode's own machines: the pipeline names every one `pc-<short id>`.
    if !instance["label"].as_str()?.starts_with("pc-") {
        return None;
    }
    Some(machine_with(instance, &native, state(instance)))
}

/// Never `error`: the run pipeline deletes a persistent machine that reports it, and no Vast
/// status is known to mean the disk is lost.
fn state(instance: &Value) -> &'static str {
    let stop = instance["intended_status"].as_str() == Some("stopped");
    match instance["actual_status"].as_str() {
        Some("running") if stop => "stopping",
        Some("running") if ssh_endpoint(instance).is_some() => "running",
        // Also when it is wanted running (exited waiting for a GPU, or its host is offline):
        // `stopped` gets a start asked for, which ends in a running machine or in the reason
        // it is not, where `starting` would only be waited on.
        Some("exited" | "stopped" | "offline") => "stopped",
        _ if stop => "stopped",
        // loading, created, scheduling, running without an address yet, and any status not
        // listed here.
        _ => "starting",
    }
}

/// Labels become machine names in the panel; keep them host-safe like the other providers.
fn valid_name(name: &str) -> Result<&str> {
    let ok = (1..=63).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.ends_with('-');
    ok.then_some(name).ok_or_else(|| "Vast.ai names use lowercase letters, digits and dashes, starting with a letter or digit (up to 63).".to_string())
}

/// Options saved on connect; empty ones keep the default.
const OPTIONS: [&str; 6] = ["gpu", "image", "maxPrice", "countries", "verified", "reliability"];

/// The options to save, refusing a price cap or reliability the search could not apply.
fn chosen(options: &Value) -> Result<Vec<(&'static str, String)>> {
    let set: Vec<_> = OPTIONS.into_iter().filter_map(|name| Some((name, options[name].as_str().map(str::trim).filter(|v| !v.is_empty())?.to_string()))).collect();
    Filters::parse(|name, default| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone()).unwrap_or_else(|| default.to_string()))?;
    Ok(set)
}

pub fn connect(key: &str, options: &Value) -> Result<()> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Enter your Vast.ai API key.".into());
    }
    let chosen = chosen(options)?;
    block(Vast::new(None, key.into()).verify())?;
    super::set_secret("vast_key", key)?;
    let mut settings = super::settings();
    let entry = settings.providers.entry("vast".into()).or_default();
    for (name, value) in chosen {
        entry.insert(name.into(), value);
    }
    entry.insert("detail".into(), "API key saved".into());
    super::save_settings(&settings)
}
pub fn disconnect() -> Result<()> {
    super::remove_secret("vast_key");
    let mut settings = super::settings();
    settings.providers.remove("vast");
    super::save_settings(&settings)
}
pub fn sandbox() -> Result<Box<dyn Sandbox>> {
    Ok(Box::new(Vast::connected()?))
}

impl Sandbox for Vast {
    /// Instances keep their disk across stop/start.
    fn info(&self) -> Info {
        Info { persistent: true, max_unattended_minutes: 24 * 60 }
    }
    fn list(&self) -> Result<Vec<Machine>> {
        block(Vast::list(self))
    }
    fn create(&self, name: &str) -> Result<Machine> {
        block(Vast::create(self, name))
    }
    fn power(&self, native: &str, action: &str) -> Result<()> {
        block(Vast::power(self, native, action))
    }
    fn exec(&self, native: &str, command: &str, timeout: Duration) -> Result<(Option<i32>, String)> {
        block(Vast::exec(self, native, command, timeout))
    }
    /// Instances keep running (and billing their GPU) until stopped from the panel or
    /// replaced by the next run of the same task; keep_alive has nothing to extend.
    fn keep_alive(&self, _native: &str, _minutes: u32) -> Result<()> {
        Ok(())
    }
    /// Whole files over scp; the chunked default would open a connection per 44 KiB.
    fn upload(&self, native: &str, path: &str, bytes: &[u8], private: bool) -> Result<()> {
        let (host, port) = block(self.address(native, false))?;
        let target = ssh::Target { host, port, user: "root" };
        match ssh::upload(&target, path, bytes, private) {
            Err(e) if ssh::transport_error(&e) => match block(self.address(native, true)) {
                Ok((host, port)) => {
                    if host != target.host || port != target.port {
                        ssh::forget_host(&target.host, target.port);
                    }
                    ssh::upload(&ssh::Target { host, port, user: "root" }, path, bytes, private)
                }
                Err(_) => Err(unreachable_text(&e)),
            },
            result => result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::http::mock;

    const RUNNING: &str = r#"{"id":7,"label":"pc-abc123","gpu_name":"RTX 3090","num_gpus":1,"dph_total":0.186,"actual_status":"running","intended_status":"running","public_ipaddr":"203.0.113.8","ports":{"22/tcp":[{"HostIp":"0.0.0.0","HostPort":"41022"}]},"ssh_host":"ssh5.vast.ai","ssh_port":17000}"#;

    fn vast(base: String) -> Vast {
        Vast { second: Duration::from_millis(1), ..Vast::new(Some(base), "tok-1".into()) }
    }

    // Replies as Vast sent them on 2026-12-01, cut down to the fields read here.
    const NO_SUCH_ASK: &str = r#"{"success":false,"error":"invalid_args","msg":"error 404/3603: no_such_ask  Instance type by id 6 is not available.","ask_id":6}"#;
    const NO_SUCH_INSTANCE: &str = r#"{"success":false,"error":"no_such_instance","msg":"Instance 9 not found."}"#;
    const TOO_MANY: &str = r#"{"error":"HTTPTooManyRequests","msg":"API requests too frequent","retry_after":13,"limit":3.0,"remaining":0}"#;

    fn api() -> (Vast, mock::Seen) {
        let (base, seen) = mock::serve(|request, _| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/v0/instances/?owner=me") => (200, format!(r#"{{"instances":[{RUNNING},{{"id":8,"label":"my-own","actual_status":"running","intended_status":"running"}}]}}"#)),
            ("GET", "/api/v0/instances/7/?owner=me") => (200, format!(r#"{{"instances":{RUNNING}}}"#)),
            ("GET", "/api/v0/instances/9/?owner=me") => (200, r#"{"instances":null}"#.to_string()),
            ("PUT", "/api/v0/instances/7/") => (200, r#"{"success":true}"#.to_string()),
            ("DELETE", "/api/v0/instances/7/") => (200, r#"{"success":true}"#.to_string()),
            ("DELETE", "/api/v0/instances/9/") => (404, NO_SUCH_INSTANCE.to_string()),
            ("GET", "/api/v0/users/current/") => (200, r#"{"id":1}"#.to_string()),
            // Never seen from Vast: a rent that says it failed and names a contract all the same.
            ("PUT", "/api/v0/asks/5/") => (200, r#"{"success":false,"new_contract":7}"#.to_string()),
            ("PUT", "/api/v0/asks/6/") => (400, NO_SUCH_ASK.to_string()),
            // Never seen from Vast either: a refusal sent as HTTP 200.
            ("PUT", "/api/v0/asks/4/") => (200, r#"{"success":false,"msg":"no"}"#.to_string()),
            _ => (500, r#"{"msg":"unexpected"}"#.to_string()),
        });
        (vast(format!("{base}/api/v0")), seen)
    }

    fn parsed(options: &[(&str, &str)]) -> Result<Filters> {
        Filters::parse(|name, default| options.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string()).unwrap_or_else(|| default.to_string()))
    }
    fn filters(options: &[(&str, &str)]) -> Filters {
        parsed(options).ok().unwrap()
    }

    const KEY: &str = "ssh-ed25519 AAAA";

    /// A Vast where offers 5 and 6 match, nothing carries the label yet, and `route` answers
    /// the rest (None is an HTTP 500).
    fn market(route: impl Fn(&mock::Request) -> Option<(u16, String)> + Send + 'static) -> (Vast, mock::Seen) {
        let (base, seen) = mock::serve(move |request, _| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api/v0/bundles/") => (200, r#"{"offers":[{"id":6,"dph_total":0.21},{"id":5,"dph_total":0.19}],"truncated":false}"#.to_string()),
            _ => route(request).unwrap_or_else(|| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/api/v0/instances/?owner=me") => (200, r#"{"instances":[]}"#.to_string()),
                _ => (500, r#"{"msg":"unexpected"}"#.to_string()),
            }),
        });
        (vast(format!("{base}/api/v0")), seen)
    }
    fn rents(seen: &mock::Seen) -> Vec<String> {
        seen.lock().unwrap().iter().filter(|r| r.method == "PUT" && r.path.contains("/asks/")).map(|r| r.path.clone()).collect()
    }
    fn deleted(seen: &mock::Seen, native: u32) -> bool {
        seen.lock().unwrap().iter().any(|r| r.method == "DELETE" && r.path == format!("/api/v0/instances/{native}/"))
    }
    fn ok() -> Option<(u16, String)> {
        Some((200, r#"{"success":true}"#.to_string()))
    }
    fn rented(native: u32) -> Option<(u16, String)> {
        Some((200, format!(r#"{{"success":true,"new_contract":{native},"instance_api_key":"k"}}"#)))
    }

    #[tokio::test]
    async fn lists_only_its_own_prefix_instances() {
        let (api, seen) = api();
        let machines = api.list().await.unwrap();
        assert_eq!(machines.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.state.as_str())).collect::<Vec<_>>(), vec![("vast:7", "pc-abc123", "running")]);
        assert_eq!(machines[0].detail, "Vast.ai · RTX 3090 · $0.19/hr");
        assert!(!machines[0].desktop && machines[0].os == "linux");
        assert!(seen.lock().unwrap().iter().all(|r| r.authorization.as_deref() == Some("Bearer tok-1")));
    }

    #[test]
    fn rents_with_our_label_and_reads_the_ssh_port() {
        let body = rent_body("pc-job", "img:1");
        assert_eq!(body["label"], "pc-job");
        assert_eq!(body["image"], "img:1");
        assert_eq!(body["runtype"], RUNTYPE);
        // A `price` would make the rent an interruptible bid.
        assert!(body.get("price").is_none());
        let instance: Value = serde_json::from_str(RUNNING).unwrap();
        assert_eq!(ssh_endpoint(&instance), Some(("203.0.113.8".to_string(), 41022)));
        // Without a direct mapping, Vast's SSH proxy.
        let proxied = json!({"public_ipaddr":"203.0.113.8","ports":{},"ssh_host":"ssh5.vast.ai","ssh_port":17000});
        assert_eq!(ssh_endpoint(&proxied), Some(("ssh5.vast.ai".to_string(), 17000)));
        assert_eq!(ssh_endpoint(&json!({"ssh_host":"","ssh_port":0})), None);
    }

    #[test]
    fn offer_search_follows_the_options() {
        let defaults = offer_query(&filters(&[]));
        assert_eq!(defaults["gpu_name"], json!({"eq": "RTX 3090"}));
        assert_eq!(defaults["type"], "on-demand");
        assert_eq!(defaults["verified"], json!({"eq": true}));
        assert_eq!(defaults["reliability2"], json!({"gte": RELIABILITY}));
        assert_eq!(defaults["cuda_max_good"], json!({"gte": IMAGE_CUDA}));
        assert!(defaults.get("dph_total").is_none() && defaults.get("geolocation").is_none());

        let chosen = filters(&[("gpu", "NVIDIA RTX 4090"), ("image", "ubuntu:24.04"), ("maxPrice", "$0.40"), ("countries", "de, fr nl"), ("verified", "no"), ("reliability", "0.9")]);
        let query = offer_query(&chosen);
        assert_eq!(query["gpu_name"], json!({"eq": "RTX 4090"}));
        assert_eq!(query["type"], "on-demand");
        assert_eq!(query["dph_total"], json!({"lte": 0.4}));
        assert_eq!(query["geolocation"], json!({"in": ["DE", "FR", "NL"]}));
        assert_eq!(query["reliability2"], json!({"gte": 0.9}));
        assert!(query.get("verified").is_none() && query.get("cuda_max_good").is_none());
    }

    #[tokio::test]
    async fn a_rent_that_says_unsuccessful_still_reports_its_instance() {
        let (api, _) = api();
        let made = api.call(reqwest::Method::PUT, "/asks/5/", Some(json!({}))).await.unwrap();
        assert_eq!(made["new_contract"], 7);
        assert_eq!(api.call(reqwest::Method::PUT, "/asks/6/", Some(json!({}))).await.unwrap_err(), "Vast.ai: error 404/3603: no_such_ask  Instance type by id 6 is not available.");
        assert_eq!(api.call(reqwest::Method::PUT, "/asks/4/", Some(json!({}))).await.unwrap_err(), "Vast.ai: no");
    }

    #[tokio::test]
    async fn a_failed_boot_that_cannot_be_deleted_stops_the_renting() {
        let (api, seen) = market(|request| (request.path == "/api/v0/asks/5/").then(|| rented(7)).flatten());
        let error = api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err();
        assert!(error.starts_with(LEFT_BILLING) && error.contains(" 7 "), "names the instance left billing: {error}");
        assert!(deleted(&seen, 7), "tried to delete it");
        assert_eq!(rents(&seen), ["/api/v0/asks/5/"], "no second machine on top of one that still bills");
    }

    #[tokio::test]
    async fn a_refused_offer_gives_way_to_the_next() {
        let (api, seen) = market(|request| match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/v0/asks/5/") => Some((400, NO_SUCH_ASK.to_string())),
            ("PUT", "/api/v0/asks/6/") => rented(8),
            ("DELETE", "/api/v0/instances/8/") => ok(),
            _ => None,
        });
        // Instance 8 never boots here (its key cannot be attached), which ends the test without SSH.
        assert!(api.rent_any("pc-job", &filters(&[]), KEY).await.is_err());
        assert_eq!(rents(&seen), ["/api/v0/asks/5/", "/api/v0/asks/6/"]);
        assert!(deleted(&seen, 8));

        // A refusal sent as HTTP 200 (not seen from Vast) counts the same.
        let (api, seen) = market(|request| request.path.contains("/asks/").then(|| (200, r#"{"success":false,"msg":"gone"}"#.to_string())));
        assert_eq!(api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err(), "Vast.ai: gone");
        assert_eq!(rents(&seen).len(), 2);
    }

    #[tokio::test]
    async fn a_rate_limit_is_waited_out_and_never_read_as_an_answer() {
        // Limited throughout: the rent is repeated, then the create stops. The other offer is
        // not rented in its place.
        let (api, seen) = market(|request| request.path.contains("/asks/").then(|| (429, TOO_MANY.to_string())));
        let error = api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err();
        assert!(error.contains("limiting") && error.contains("API requests too frequent"), "{error}");
        assert_eq!(rents(&seen), ["/api/v0/asks/5/"; 3]);

        // Limited once: the same call goes through on the next try.
        let first = std::sync::atomic::AtomicBool::new(true);
        let (api, seen) = market(move |request| (request.path == "/api/v0/instances/?owner=me").then(|| match first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            true => (429, TOO_MANY.to_string()),
            false => (200, r#"{"instances":[{"id":7,"label":"pc-abc123","actual_status":"exited","intended_status":"stopped"}]}"#.to_string()),
        }));
        assert_eq!(api.list().await.unwrap().iter().map(|m| m.state.as_str()).collect::<Vec<_>>(), ["stopped"]);
        assert_eq!(seen.lock().unwrap().len(), 2);

        // A delete that stays limited is a failure, not an instance that is gone.
        let (api, seen) = market(|request| (request.method == "DELETE").then(|| (429, TOO_MANY.to_string())));
        assert!(api.power("7", "delete").await.unwrap_err().contains("limiting"));
        assert_eq!(seen.lock().unwrap().iter().filter(|r| r.method == "DELETE").count(), 3);
        // Nor is one that Vast answers with some other 404.
        let (api, _) = market(|request| (request.method == "DELETE").then(|| (404, r#"{"success":false,"error":"auth_error","msg":"page not found"}"#.to_string())));
        assert!(api.power("7", "delete").await.is_err());
    }

    #[test]
    fn offers_are_tried_cheapest_first_and_never_above_the_cap() {
        // What a search capped at $0.20 returned: the cap had filtered on the price before
        // storage, and the order was not by `dph_total` either.
        let found = || vec![json!({"id":1,"dph_total":0.2057}), json!({"id":2,"dph_total":0.1985}), json!({"id":3,"dph_total":0.1807}), json!({"id":4}), json!({"id":5,"dph_total":0.2})];
        let ids = |offers: Vec<Value>| offers.iter().map(|o| o["id"].as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids(cheapest(found(), Some(0.2))), [3, 2, 5]);
        assert_eq!(ids(cheapest(found(), Some(0.17))), [0u64; 0]);
        assert_eq!(ids(cheapest(found(), None)), [3, 2, 5, 1, 4]);
        assert_eq!(offer_query(&filters(&[]))["limit"], SEARCH);
    }

    #[tokio::test]
    async fn a_cap_below_every_offer_rents_nothing() {
        // The market's offers are $0.19 and $0.21 with storage.
        let (api, seen) = market(|_| None);
        let error = api.rent_any("pc-job", &filters(&[("maxPrice", "0.17")]), KEY).await.unwrap_err();
        assert!(error.contains("no RTX 3090 offer that matches your settings"), "{error}");
        assert_eq!(rents(&seen), [""; 0]);
        // With $0.20 only the $0.19 offer is tried, though the search returned it second.
        let (api, seen) = market(|_| None);
        assert!(api.rent_any("pc-job", &filters(&[("maxPrice", "0.20")]), KEY).await.is_err());
        assert_eq!(rents(&seen), ["/api/v0/asks/5/"]);
    }

    #[tokio::test]
    async fn a_refusal_no_other_offer_can_fix_stops_the_renting() {
        for (status, body, says) in [
            (404, r#"{"success":false,"error":"auth_error","msg":"Invalid user key"}"#, "refused the credentials"),
            (403, r#"{"msg":"no"}"#, "refused the credentials"),
            // The code and text of Vast's out-of-credit refusal are assumed, not captured.
            (400, r#"{"success":false,"error":"insufficient_credit","msg":"Your account lacks credit."}"#, "lacks credit"),
        ] {
            let (api, seen) = market(move |request| request.path.contains("/asks/").then(|| (status, body.to_string())));
            let error = api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err();
            assert!(error.contains(says), "{error}");
            assert_eq!(rents(&seen), ["/api/v0/asks/5/"]);
        }
    }

    #[tokio::test]
    async fn a_rent_vast_did_not_confirm_is_not_followed_by_another() {
        let replies: [(u16, &str); 4] = [(500, r#"{"msg":"oops"}"#), (502, "<html>bad gateway</html>"), (200, "not json"), (200, r#"{"success":true}"#)];
        for (status, body) in replies {
            let (api, seen) = market(move |request| request.path.contains("/asks/").then(|| (status, body.to_string())));
            let error = api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err();
            assert!(error.contains("may have been created") && error.contains("pc-job"), "{status} {body}: {error}");
            assert_eq!(rents(&seen), ["/api/v0/asks/5/"], "{status} {body}");
        }
        // A reply that never arrives.
        let (base, seen) = mock::serve_raw(|request, _| if request.path.contains("/bundles/") {
            let body = r#"{"offers":[{"id":5,"dph_total":0.19},{"id":6,"dph_total":0.21}]}"#;
            format!("HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
        } else if request.path.contains("/asks/") {
            Vec::new()
        } else {
            b"HTTP/1.1 200 X\r\nContent-Length: 16\r\nConnection: close\r\n\r\n{\"instances\":[]}".to_vec()
        });
        let api = vast(format!("{base}/api/v0"));
        let error = api.rent_any("pc-job", &filters(&[]), KEY).await.unwrap_err();
        assert!(error.contains("may have been created"), "{error}");
        assert_eq!(rents(&seen), ["/api/v0/asks/5/"]);
    }

    /// An account where instance 3 is the task's earlier machine under the same label and 7
    /// appears with a rent that got no usable answer.
    fn orphan(delete: u16) -> (Vast, mock::Seen) {
        let (base, seen) = mock::serve(move |request, _| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/v0/instances/?owner=me") => (200, r#"{"instances":[{"id":3,"label":"pc-job"},{"id":4,"label":"pc-other"},{"id":7,"label":"pc-job"}]}"#.to_string()),
            ("DELETE", "/api/v0/instances/7/") => (delete, r#"{"success":true}"#.to_string()),
            _ => (500, r#"{"msg":"oops"}"#.to_string()),
        });
        (vast(format!("{base}/api/v0")), seen)
    }

    #[tokio::test]
    async fn an_unconfirmed_rent_that_made_an_instance_has_it_deleted() {
        let (api, seen) = orphan(200);
        let failed = api.rent(&json!({"id": 5}), "pc-job", &filters(&[]), KEY, &["3".to_string()]).await.err().unwrap();
        assert!(matches!(&failed, Rent::Stop(e) if e.contains("instance 7, which PandaCode deleted")));
        assert!(deleted(&seen, 7) && !deleted(&seen, 3) && !deleted(&seen, 4));

        let (api, _) = orphan(500);
        let failed = api.rent(&json!({"id": 5}), "pc-job", &filters(&[]), KEY, &["3".to_string()]).await.err().unwrap();
        assert!(matches!(&failed, Rent::Stop(e) if e.starts_with(LEFT_BILLING) && e.contains(" 7,")));
    }

    /// Offer 5 rented as instance 7, which reports `price` (JSON) per hour and, as a fresh
    /// instance does, no status on its first read and `loading` after it, for good here.
    /// The cap is $0.40. Offer 6 is refused.
    fn priced(price: &'static str) -> (Vast, mock::Seen, Filters) {
        let first = std::sync::atomic::AtomicBool::new(true);
        let (api, seen) = market(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/v0/asks/5/") => rented(7),
            ("PUT", "/api/v0/asks/6/") => Some((400, NO_SUCH_ASK.to_string())),
            ("POST", "/api/v0/instances/7/ssh/") => Some((200, r#"{"success":true,"msg":"SSH key added to instance."}"#.to_string())),
            ("DELETE", "/api/v0/instances/7/") => ok(),
            ("GET", "/api/v0/instances/7/?owner=me") => {
                let status = if first.swap(false, std::sync::atomic::Ordering::SeqCst) { "null" } else { r#""loading""# };
                Some((200, format!(r#"{{"instances":{{"id":7,"label":"pc-job","actual_status":{status},"intended_status":"running","dph_total":{price},"ssh_host":"ssh7.vast.ai","ssh_port":12180}}}}"#)))
            }
            _ => None,
        });
        (api, seen, filters(&[("maxPrice", "0.40")]))
    }
    fn lookups(seen: &mock::Seen) -> u32 {
        seen.lock().unwrap().iter().filter(|r| r.path == "/api/v0/instances/7/?owner=me").count() as u32
    }

    #[tokio::test]
    async fn an_instance_billed_above_the_price_cap_is_deleted() {
        for (price, says) in [("0.55", "$0.550/hr, above your max price of $0.400/hr"), ("null", "did not report the instance's price")] {
            let (api, seen, capped) = priced(price);
            let failed = api.rent(&json!({"id": 5}), "pc-job", &capped, KEY, &[]).await.err().unwrap();
            assert!(matches!(&failed, Rent::Next(e) if e.contains(says)), "{price}");
            // One lookup for the price, one by the delete.
            assert!(deleted(&seen, 7) && lookups(&seen) == 2, "{price}");
        }
        // The next offer is then tried.
        let (api, seen, capped) = priced("0.55");
        assert!(api.rent_any("pc-job", &capped, KEY).await.unwrap_err().contains("no_such_ask"));
        assert_eq!(rents(&seen), ["/api/v0/asks/5/", "/api/v0/asks/6/"]);
    }

    #[tokio::test]
    async fn an_instance_within_the_price_cap_is_kept_while_it_boots() {
        for (price, capped) in [("0.40", true), ("0.39", true), ("0.55", false)] {
            let (api, seen, mut filters) = priced(price);
            if !capped {
                filters.max_price = None;
            }
            let failed = api.rent(&json!({"id": 5}), "pc-job", &filters, KEY, &[]).await.err().unwrap();
            assert!(matches!(&failed, Rent::Next(e) if e.contains("SSH address in time")), "{price}");
            assert_eq!(lookups(&seen), BOOT_TRIES + 1, "{price}");
        }
    }

    #[tokio::test]
    async fn the_ssh_key_goes_to_the_instance_and_the_rent_names_no_price() {
        let (api, seen, capped) = priced("0.55");
        assert!(api.rent_any("pc-job", &capped, KEY).await.is_err());
        let log = seen.lock().unwrap();
        let attach = log.iter().find(|r| r.method == "POST" && r.path == "/api/v0/instances/7/ssh/").expect("key attached to the instance");
        assert_eq!(serde_json::from_str::<Value>(&attach.body).unwrap(), json!({"ssh_key": KEY}));
        // Vast's account-level keys are at /ssh/; the key may go nowhere but the instance.
        assert!(log.iter().all(|r| !r.path.starts_with("/api/v0/ssh") && (r.path == attach.path || !r.body.contains(KEY))));
        let rent: Value = serde_json::from_str(&log.iter().find(|r| r.path == "/api/v0/asks/5/").unwrap().body).unwrap();
        assert!(rent.get("price").is_none() && rent["label"] == "pc-job" && rent["runtype"] == RUNTYPE, "{rent}");
    }

    /// `power("7", "start")` against an instance that reports `status` and never runs
    /// (`exited` is what a stopped instance reports until its GPU is back).
    async fn start(status: &'static str, stop: u16) -> (String, mock::Seen) {
        let (api, seen) = market(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/v0/instances/7/") if request.body.contains("running") => ok(),
            ("PUT", "/api/v0/instances/7/") => Some((stop, r#"{"success":true}"#.to_string())),
            ("GET", "/api/v0/instances/7/?owner=me") if !status.is_empty() => Some((200, format!(r#"{{"instances":{{"id":7,"actual_status":"{status}","intended_status":"running"}}}}"#))),
            _ => None,
        });
        (api.power("7", "start").await.unwrap_err(), seen)
    }
    fn states(seen: &mock::Seen) -> Vec<String> {
        seen.lock().unwrap().iter().filter(|r| r.method == "PUT").map(|r| r.body.clone()).collect()
    }

    #[tokio::test]
    async fn a_start_that_gets_no_gpu_asks_for_stopped_again() {
        let (error, seen) = start("exited", 200).await;
        assert!(error.contains("status is exited") && error.contains("Another renter may have its GPU") && error.contains("set to stopped again"), "{error}");
        assert_eq!(states(&seen), [r#"{"state":"running"}"#, r#"{"state":"stopped"}"#]);
        assert_eq!(seen.lock().unwrap().iter().filter(|r| r.method == "GET").count() as u32, START_TRIES);
    }

    #[tokio::test]
    async fn a_start_that_cannot_stop_again_warns_of_the_billing() {
        let (error, seen) = start("exited", 500).await;
        assert!(error.contains("failed too") && error.contains("may start and bill"), "{error}");
        assert!(!error.contains("set to stopped again"));
        assert_eq!(states(&seen).len(), 2);
    }

    #[tokio::test]
    async fn a_start_that_cannot_see_the_instance_does_not_blame_another_renter() {
        let (error, _) = start("", 200).await;
        assert!(!error.contains("renter") && error.contains("Vast.ai: unexpected"), "{error}");
        // Running but with no address is not a taken GPU either.
        let (error, _) = start("running", 200).await;
        assert!(!error.contains("renter") && error.contains("no SSH address"), "{error}");
    }

    #[tokio::test]
    async fn power_stops_and_destroys() {
        let (api, seen) = api();
        api.power("7", "stop").await.unwrap();
        api.power("7", "delete").await.unwrap();
        // Already gone counts as deleted.
        api.power("9", "delete").await.unwrap();
        assert!(api.power("7", "reboot").await.is_err());
        let log = seen.lock().unwrap();
        assert!(log.iter().any(|r| r.method == "PUT" && r.path == "/api/v0/instances/7/" && r.body.contains(r#""state":"stopped""#)));
        assert!(log.iter().any(|r| r.method == "DELETE" && r.path == "/api/v0/instances/7/"));
    }

    #[tokio::test]
    async fn a_delete_that_fails_is_an_error() {
        let (api, _) = market(|_| None);
        assert_eq!(api.power("7", "delete").await.unwrap_err(), "Vast.ai: unexpected");
        assert_eq!(api.power("7", "stop").await.unwrap_err(), "Vast.ai: unexpected");
    }

    #[tokio::test]
    async fn errors_carry_vasts_message_not_its_code() {
        let (base, _) = mock::serve(|_, _| (400, NO_SUCH_ASK.to_string()));
        assert_eq!(Vast::new(Some(base), "tok-1".into()).verify().await.unwrap_err(), "Vast.ai: error 404/3603: no_such_ask  Instance type by id 6 is not available.");
        let (base, _) = mock::serve(|_, _| (400, r#"{"success":false,"error":"invalid_args"}"#.to_string()));
        assert_eq!(Vast::new(Some(base), "tok-1".into()).verify().await.unwrap_err(), "Vast.ai: invalid_args");
        let (base, _) = mock::serve(|_, _| (503, "<html>".to_string()));
        assert_eq!(Vast::new(Some(base), "tok-1".into()).verify().await.unwrap_err(), "Vast.ai returned HTTP 503.");
    }

    #[test]
    fn a_price_cap_or_reliability_that_cannot_be_applied_is_refused() {
        for (text, cap) in [("0.40", 0.4), ("$0.40", 0.4), (" 1 ", 1.0)] {
            assert_eq!(max_price(text), Ok(Some(cap)), "{text}");
        }
        assert_eq!(max_price(" "), Ok(None));
        for text in ["0,40", "0.40/hr", "40c", "0", "-1", "inf", "infinity", "nan", "$", "$ 2", "free"] {
            let error = max_price(text).unwrap_err();
            assert!(error.contains("Max price") && error.contains(text), "{text}: {error}");
            assert!(parsed(&[("maxPrice", text)]).is_err(), "{text}");
            assert!(chosen(&json!({"maxPrice": text})).is_err(), "{text}");
        }
        assert_eq!((reliability(""), reliability("0.9"), reliability("0"), reliability(" 1 ")), (Ok(RELIABILITY), Ok(0.9), Ok(0.0), Ok(1.0)));
        for text in ["98", "1.01", "-0.1", "high", "nan", "inf", "98%"] {
            assert!(reliability(text).unwrap_err().contains("0 to 1"), "{text}");
            assert!(parsed(&[("reliability", text)]).is_err(), "{text}");
            assert!(chosen(&json!({"reliability": text})).is_err(), "{text}");
        }
        assert_eq!(chosen(&json!({"gpu": " RTX 4090 ", "maxPrice": "$0.40", "reliability": "", "other": "x"})).unwrap(), vec![("gpu", "RTX 4090".to_string()), ("maxPrice", "$0.40".to_string())]);
        assert_eq!(chosen(&Value::Null).unwrap(), vec![]);
    }

    #[tokio::test]
    async fn addresses_are_cached_per_instance() {
        let (api, seen) = api();
        assert_eq!(api.address("7", false).await.unwrap(), ("203.0.113.8".to_string(), 41022));
        assert_eq!(api.address("7", false).await.unwrap(), ("203.0.113.8".to_string(), 41022));
        assert_eq!(api.address("7", true).await.unwrap(), ("203.0.113.8".to_string(), 41022));
        let lookups = seen.lock().unwrap().iter().filter(|r| r.path == "/api/v0/instances/7/?owner=me").count();
        assert_eq!(lookups, 2);
        assert!(api.address("9", true).await.unwrap_err().contains("no longer exists"));
    }

    #[tokio::test]
    async fn bad_keys_are_refused() {
        // Vast answers a bad key with 404 auth_error.
        let (base, _) = mock::serve(|_, _| (404, br#"{"success":false,"error":"auth_error","msg":"Invalid user key"}"#.to_vec()));
        let api = Vast::new(Some(format!("{base}/api/v0")), "nope".into());
        assert!(api.verify().await.unwrap_err().contains("refused the credentials"));
        let (base, _) = mock::serve(|_, _| (401, br#"{"msg":"no"}"#.to_vec()));
        assert!(Vast::new(Some(base), "nope".into()).verify().await.unwrap_err().contains("refused the credentials"));
        assert!(connect(" ", &Value::Null).is_err());
    }

    #[test]
    fn states_and_names() {
        let instance = |actual: Value, wanted: &str| json!({"id":1,"label":"pc-x","actual_status":actual,"intended_status":wanted,"public_ipaddr":"1.2.3.4","ports":{"22/tcp":[{"HostPort":"100"}]}});
        assert_eq!(state(&instance(json!("running"), "running")), "running");
        assert_eq!(state(&json!({"actual_status":"running","intended_status":"running"})), "starting");
        assert_eq!(state(&instance(json!("loading"), "running")), "starting");
        assert_eq!(state(&instance(Value::Null, "running")), "starting");
        assert_eq!(state(&instance(json!("running"), "stopped")), "stopping");
        assert_eq!(state(&instance(json!("exited"), "stopped")), "stopped");
        // What Vast reported through a rent, stop and start: no status, `loading`, `created`;
        // `running` wanted stopped, then `exited` (never `stopped`); `exited` wanted running.
        let seen = [(Value::Null, "running", "starting"), (json!("loading"), "running", "starting"), (json!("created"), "running", "starting"), (json!("running"), "running", "running"), (json!("running"), "stopped", "stopping"), (json!("exited"), "stopped", "stopped"), (json!("exited"), "running", "stopped")];
        for (actual, wanted, shown) in seen {
            assert_eq!(state(&instance(actual.clone(), wanted)), shown, "{actual} {wanted}");
        }
        assert_eq!(state(&instance(json!("scheduling"), "running")), "starting");
        // Stopped gets a start asked for; starting would be waited on with nothing coming.
        assert_eq!(state(&instance(json!("exited"), "running")), "stopped");
        assert_eq!(state(&instance(json!("offline"), "running")), "stopped");
        assert_eq!(state(&instance(json!("offline"), "stopped")), "stopped");
        // `error` has a persistent machine deleted, so nothing Vast says may map to it.
        for (actual, wanted) in [(json!("a-status-of-the-future"), "running"), (json!("a-status-of-the-future"), "stopped"), (json!("a-status-of-the-future"), ""), (Value::Null, ""), (json!(7), "running"), (json!("error"), "running")] {
            let stopped = wanted == "stopped";
            assert_eq!(state(&instance(actual.clone(), wanted)), if stopped { "stopped" } else { "starting" }, "{actual} {wanted}");
        }
        // Another instance of the account's, without the pc- prefix, is not PandaCode's machine.
        assert_eq!(machine(&json!({"id":2,"label":"other","actual_status":"running"})), None);
        assert_eq!(machine(&json!({"id":3,"label":null,"actual_status":"running"})), None);
        assert_eq!(valid_name("pc-1").unwrap(), "pc-1");
        assert!(valid_name("Pc").is_err() && valid_name("").is_err());
    }

    /// Needs VAST_API_KEY and a working local ssh; rents an RTX 3090 for a few minutes as
    /// `pc-live-test` and deletes it. Run with `cargo test vast_live -- --ignored`.
    #[test]
    #[ignore]
    fn vast_live() {
        let key = std::env::var("VAST_API_KEY").expect("VAST_API_KEY");
        // The SSH key pair and known_hosts live in the app data dir.
        let dir = std::env::temp_dir().join("pandacode-vast-live");
        std::fs::create_dir_all(&dir).unwrap();
        crate::secret_store::setup(&dir);
        let api = Vast::new(None, key);
        let made = Sandbox::create(&api, "pc-live-test").unwrap();
        let id = made.id.trim_start_matches("vast:").to_string();
        let run = || -> Result<()> {
            assert_eq!(Sandbox::exec(&api, &id, "echo hi", Duration::from_secs(30))?, (Some(0), "hi\n".into()));
            Sandbox::upload(&api, &id, "/tmp/p.txt", b"x", true)?;
            assert_eq!(Sandbox::download(&api, &id, "/tmp/p.txt", 0, 10)?, b"x");
            Sandbox::power(&api, &id, "stop")?;
            // A start sent while the instance still runs cancels the stop, and nothing restarts.
            let mut status = String::new();
            for _ in 0..START_TRIES {
                status = block(api.instance(&id))?["actual_status"].as_str().unwrap_or_default().to_string();
                if status == "exited" { break; }
                std::thread::sleep(api.second * POLL);
            }
            assert_eq!(status, "exited", "stopped in time");
            assert_eq!(Sandbox::state(&api, &id)?, "stopped");
            Sandbox::power(&api, &id, "start")?;
            assert_eq!(Sandbox::state(&api, &id)?, "running");
            assert_eq!(Sandbox::exec(&api, &id, "cat /tmp/p.txt", Duration::from_secs(30))?, (Some(0), "x".into()));
            Ok(())
        };
        let result = run();
        Sandbox::power(&api, &id, "delete").unwrap();
        result.unwrap();
    }
}
