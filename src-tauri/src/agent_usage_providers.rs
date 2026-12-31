//! Read-only account quota adapters. Only vendor-owned, fixed usage endpoints
//! receive credentials; neither inference nor OAuth refresh is performed here.
//!
//! Wire contracts:
//! https://github.com/MoonshotAI/kimi-code/blob/main/packages/oauth/src/managed-usage.ts
//! https://github.com/zai-org/zai-coding-plugins/blob/main/plugins/glm-plan-usage/skills/usage-query-skill/scripts/query-usage.mjs
//! https://github.com/anomalyco/opencode/blob/dev/packages/console/app/src/routes/zen/go/v1/usage.ts
//! https://api-docs.deepseek.com/api/get-user-balance
use crate::agent_usage::{http_client, request_json, FetchError, Usage, UsageReset, UsageWindow};
use serde::Deserialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncReadExt;

const CREDENTIAL_LIMIT: u64 = 256 * 1024;
const KIMI_BASE: &str = "https://api.kimi.com/coding/v1";
const KIMI_GLOBAL_BASE: &str = "https://api.kimi.ai/coding/v1";
const GLM_URL: &str = "https://api.z.ai/api/monitor/usage/quota/limit";
// The banked-reset inventory beside the quota read, and the endpoint that
// spends one. Both /api/biz reads take `Bearer` first (retrying the raw key
// once on a 401); the monitor quota read keeps its raw key, as Z.AI's
// official quota script sends it.
const GLM_RESET_LIST_URL: &str =
    "https://api.z.ai/api/biz/customer-package-reset/list?targetType=PERSONAL";
const GLM_RESET_USE_URL: &str = "https://api.z.ai/api/biz/customer-package-reset/use";
const OPENCODE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const DEEPSEEK_URL: &str = "https://api.deepseek.com/user/balance";
const COMMANDCODE_CREDITS_URL: &str = "https://api.commandcode.ai/alpha/billing/credits";
const COMMANDCODE_USAGE_URL: &str = "https://api.commandcode.ai/alpha/usage/summary";

pub(crate) async fn fetch(provider: &str, env: &[(String, String)]) -> Usage {
    let mut usage = match provider {
        "kimi" => fetch_kimi().await,
        "glm" => fetch_glm().await,
        "deepseek" => fetch_deepseek().await,
        "commandcode" => fetch_commandcode(env).await,
        "opencode" => fetch_opencode().await,
        "antigravity" => fetch_antigravity().await,
        _ => Usage::empty(
            provider,
            "unsupported",
            "Account limits are not available from this agent.",
        ),
    };
    if usage.dashboard_url.is_none() {
        usage.dashboard_url = match provider {
            "kimi" => Some("https://www.kimi.com/code/console"),
            "glm" => Some("https://z.ai/manage-apikey/subscription"),
            "opencode" => Some("https://opencode.ai/zen"),
            "antigravity" => Some("https://antigravity.google/docs/plans"),
            _ => None,
        }
        .map(str::to_owned);
    }
    usage
}

fn key(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.len() <= 16 * 1024 && value.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| value.to_owned())
}

fn env_key(name: &str) -> Option<String> {
    std::env::var(name).ok().and_then(|value| key(&value))
}

pub(crate) fn home() -> Option<PathBuf> {
    let names = if cfg!(windows) {
        ["USERPROFILE", "HOME"]
    } else {
        ["HOME", "USERPROFILE"]
    };
    names.into_iter().find_map(|name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    })
}

// Bound both bytes and elapsed time. Only the exact harness-owned credential
// file is opened; no directory traversal, browser storage, or credential scan.
pub(crate) async fn credential_bytes(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let metadata = match tokio::fs::metadata(path).await {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        if !metadata.is_file() || metadata.len() > CREDENTIAL_LIMIT {
            return Err(());
        }
        let file = tokio::fs::File::open(path).await.map_err(|_| ())?;
        let mut bytes = Vec::new();
        file.take(CREDENTIAL_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| ())?;
        if bytes.len() as u64 > CREDENTIAL_LIMIT {
            bytes.fill(0);
            return Err(());
        }
        Ok(Some(bytes))
    })
    .await
    .map_err(|_| ())?
}

/// The key the GLM quota and reset reads may use, resolved once for both: a
/// failed background read cannot establish which key the harness uses, so
/// only a successful, empty store lookup falls back to the environment.
async fn glm_api_key() -> Result<String, Box<Usage>> {
    let saved = tokio::task::spawn_blocking(crate::provider_settings::glm_key_for_usage).await;
    let saved = saved.ok().and_then(Result::ok).ok_or(());
    match saved_key_or_environment(saved, env_key("ZAI_API_KEY")) {
        Ok(Some(key)) => Ok(key),
        Ok(None) => Err(Box::new(Usage::empty("glm", "signedOut", "Add your Z.AI Coding Plan key in Settings → Agents to read its limits."))),
        Err(()) => Err(Box::new(Usage::empty("glm", "unavailable", "The configured GLM account could not be verified without opening secure storage. View its limits in the Z.AI dashboard."))),
    }
}

async fn fetch_glm() -> Usage {
    let api_key = match glm_api_key().await {
        Ok(api_key) => api_key,
        Err(usage) => return *usage,
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(error) => return error.into_usage("glm"),
    };
    // This is the raw Authorization header used by Z.AI's official quota script.
    match request_json(
        client
            .get(GLM_URL)
            .header("Authorization", api_key.clone())
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(value) => {
            let mut usage = parse_glm(&value);
            if usage.status == "ready" {
                // The banked-reset inventory rides along best-effort: a failed
                // or refused read never disturbs the quota card that succeeded.
                let inventory = zai_biz_request(
                    &client,
                    reqwest::Method::GET,
                    GLM_RESET_LIST_URL,
                    None,
                    &api_key,
                )
                .await
                .map(|list| parse_glm_resets(&list));
                attach_glm_resets(&mut usage, inventory);
            }
            usage
        }
        Err(error) => error.into_usage("glm"),
    }
}

fn saved_key_or_environment(
    saved: Result<Option<String>, ()>,
    environment: Option<String>,
) -> Result<Option<String>, ()> {
    match saved? {
        Some(saved) => key(&saved).map(Some).ok_or(()),
        None => Ok(environment.and_then(|value| key(&value))),
    }
}

/// The Authorization header for one `/api/biz` attempt: the official reset
/// endpoints take `Bearer <key>` first, and the single retry sends the raw
/// key after a 401 (an entitlement server that expects the key verbatim).
/// The monitor quota read always sends the raw key and retries nothing, so
/// it does not pass through here. `None` ends the exchange.
fn zai_auth_header(attempt: u8, api_key: &str) -> Option<String> {
    match attempt {
        0 => Some(format!("Bearer {api_key}")),
        1 => Some(api_key.to_owned()),
        _ => None,
    }
}

/// One bounded `/api/biz` exchange with the Bearer-then-raw retry: any
/// failure other than a first 401 ends it. The caller treats every outcome
/// as best-effort inventory (or reports a scrubbed business failure on a
/// spend); no upstream text is logged.
async fn zai_biz_request(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    body: Option<String>,
    api_key: &str,
) -> Result<Value, ()> {
    for attempt in 0..=1_u8 {
        let Some(header) = zai_auth_header(attempt, api_key) else {
            break;
        };
        let mut request = client
            .request(method.clone(), url)
            .header("Authorization", header)
            .header("Accept", "application/json");
        if let Some(body) = body.as_deref() {
            request = request
                .header("Content-Type", "application/json")
                .body(body.to_owned());
        }
        match request_json(request).await {
            Ok(value) => return Ok(value),
            Err(FetchError::Http(401)) if attempt == 0 => {}
            Err(_) => return Err(()),
        }
    }
    Err(())
}

/// Days since the epoch of a proleptic-Gregorian date (UTC), the inverse of
/// the civil-from-days split `epoch_iso` performs.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = if shifted >= 0 { shifted } else { shifted - 399 } / 400;
    let year_of_era = shifted - era * 400;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// GLM stamps reset expiries "YYYY-MM-DD HH:mm:ss" in UTC+8; the epoch
/// second behind one, so entries order without a date library and
/// `epoch_iso` can present UTC ISO for the card. Anything else is unreadable.
fn glm_stamp_seconds(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() != 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b' '
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let field = |range: std::ops::Range<usize>| -> Option<i64> {
        let part = bytes.get(range)?;
        part.iter()
            .all(|byte| byte.is_ascii_digit())
            .then(|| part.iter().fold(0_i64, |sum, byte| sum * 10 + i64::from(byte - b'0')))
    };
    let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
    let (hour, minute, second) = (field(11..13)?, field(14..16)?, field(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second - 8 * 3_600)
}

/// A spendable record id: the inventory reports it as a number (or a plain
/// digit string); anything else cannot be spent and is not counted.
fn glm_record_id(value: &Value) -> Option<String> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|record| *record > 0)
        .map(|record| record.to_string())
}

/// The banked reset inventory beside the quota windows: per reset kind, the
/// count of available entries and the earliest expiry among them, whose
/// record id names the entry a later spend consumes. A refused or unreadable
/// read (HTTP 200 with `success:false` is a business refusal) is simply no
/// inventory — never a usage failure.
fn parse_glm_resets(value: &Value) -> Vec<UsageReset> {
    if value["success"] == false {
        return Vec::new();
    }
    let root = if value.get("data").is_some_and(Value::is_object) {
        &value["data"]
    } else {
        value
    };
    let mut resets = Vec::new();
    for (field, window) in [("fiveHourResets", "5 hours"), ("weekResets", "7 days")] {
        let Some(entries) = root.get(field).and_then(Value::as_array) else {
            continue;
        };
        let mut count = 0_u32;
        let mut earliest: Option<(Option<i64>, String)> = None;
        for entry in entries.iter().take(64) {
            if entry["available"] != true {
                continue;
            }
            let Some(record) = glm_record_id(&entry["recordId"]) else {
                continue;
            };
            count += 1;
            let expires = glm_stamp_seconds(entry["expireTime"].as_str().unwrap_or_default());
            // An undated expiry loses to any dated one and never displaces
            // another (the first entry stands), as the Grok reader orders.
            let best = earliest.as_ref().and_then(|(expires, _)| *expires);
            let better = match (expires, best) {
                (Some(_), None) => true,
                (Some(new), Some(best)) => new < best,
                (None, _) => false,
            };
            if better {
                earliest = Some((expires, record));
            }
        }
        let Some((expires, record)) = earliest else {
            continue;
        };
        resets.push(UsageReset {
            window: window.into(),
            available: count,
            expires_at: expires.and_then(epoch_iso),
            id: record,
        });
    }
    resets
}

/// The inventory beside a quota card that already succeeded: attached only
/// from a usable read, and never touching the card's status, message or
/// windows.
fn attach_glm_resets(usage: &mut Usage, inventory: Result<Vec<UsageReset>, ()>) {
    if usage.status == "ready" {
        if let Ok(resets) = inventory {
            usage.resets = resets;
        }
    }
}

/// The reset kind a window spends, or `None` for a window this plan offers
/// no reset for (fail closed).
fn glm_reset_type(window: &str) -> Option<&'static str> {
    match window {
        "5 hours" => Some("FIVE_HOUR"),
        "7 days" => Some("WEEK"),
        _ => None,
    }
}

/// The record id behind a card's opaque reset id: it must be the plain
/// positive integer the inventory named.
fn glm_record_for_spend(reset_id: &str) -> Result<i64, ()> {
    match reset_id.trim().parse::<i64>() {
        Ok(record) if record > 0 => Ok(record),
        _ => Err(()),
    }
}

/// The upstream business-failure text a card may show: bounded, control
/// characters stripped, and any occurrence of the key replaced. An
/// unreadable message degrades to a fixed sentence; the key is never echoed.
fn glm_business_message(message: Option<&str>, api_key: &str) -> String {
    let text = message
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect::<String>()
        .replace(api_key, "…");
    let text = text.trim();
    if text.is_empty() {
        "Z.AI could not spend this reset.".into()
    } else {
        text.to_owned()
    }
}

/// Spend one banked GLM reset. The record id must be the exact number the
/// inventory named, and the request carries a fresh request id, so a
/// retried click cannot spend twice upstream. `success:false` is a business
/// failure carrying the upstream message, scrubbed; nothing is logged.
pub(crate) async fn use_glm_reset(window: &str, reset_id: &str) -> Result<String, String> {
    const REFUSE: &str = "That reset could not be identified. Refresh the usage panel and try again.";
    let Some(reset_type) = glm_reset_type(window) else {
        return Err("That window has no reset to spend.".into());
    };
    let Ok(record) = glm_record_for_spend(reset_id) else {
        return Err(REFUSE.into());
    };
    let api_key = match glm_api_key().await {
        Ok(api_key) => api_key,
        Err(_) => {
            return Err(
                "The saved Z.AI key could not be read. Check the key in Settings → Agents and refresh."
                    .into(),
            )
        }
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(_) => return Err("The usage service could not be reached. Try again later.".into()),
    };
    let body = serde_json::json!({
        "targetType": "PERSONAL",
        "resetType": reset_type,
        "recordId": record,
        "grantType": "DIRECT",
        "requestId": uuid::Uuid::new_v4().to_string(),
    })
    .to_string();
    match zai_biz_request(
        &client,
        reqwest::Method::POST,
        GLM_RESET_USE_URL,
        Some(body),
        &api_key,
    )
    .await
    {
        Ok(reply) if reply["success"] != false => {
            Ok("Reset applied. Refresh the usage panel to see the new limits.".into())
        }
        Ok(reply) => Err(glm_business_message(
            reply["msg"].as_str().or_else(|| reply["message"].as_str()),
            &api_key,
        )),
        Err(()) => Err("Z.AI could not spend the reset. Try again later.".into()),
    }
}

async fn fetch_deepseek() -> Usage {
    // Same rule as GLM: a failed background read cannot establish which key
    // the harness uses. Only fall back to the environment after a successful,
    // empty store lookup.
    let saved = tokio::task::spawn_blocking(crate::provider_settings::deepseek_key_for_usage).await;
    let saved = saved.ok().and_then(Result::ok).ok_or(());
    let api_key = match saved_key_or_environment(saved, env_key("DEEPSEEK_API_KEY")) {
        Ok(Some(key)) => key,
        Ok(None) => {
            return Usage::empty(
                "deepseek",
                "signedOut",
                "Add your DeepSeek API key in Settings → Agents to read your balance.",
            )
        }
        Err(()) => {
            return Usage::empty(
                "deepseek",
                "unavailable",
                "The configured DeepSeek key could not be verified without opening secure storage. View your balance on the DeepSeek platform.",
            )
        }
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(error) => return error.into_usage("deepseek"),
    };
    match request_json(
        client
            .get(DEEPSEEK_URL)
            .header("Authorization", format!("Bearer {api_key}"))
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(value) => parse_deepseek(&value),
        Err(error) => error.into_usage("deepseek"),
    }
}

// A supplied connection key is authoritative, including when it is invalid:
// never silently read a different account after rejecting that key.
fn commandcode_usage_key(
    env: &[(String, String)],
    saved: Result<Option<String>, ()>,
    environment: Option<String>,
) -> Result<Option<String>, ()> {
    match env.iter().rev().find(|(name, _)| name == "COMMAND_CODE_API_KEY") {
        Some((_, value)) => key(value).map(Some).ok_or(()),
        None => saved_key_or_environment(saved, environment),
    }
}

/// Command Code's two billing reads: the plan windows and credits, and the
/// billing-period spend that makes the monthly pool's used share. Only the
/// bearer key and fixed URLs travel; neither response text is echoed.
async fn fetch_commandcode(env: &[(String, String)]) -> Usage {
    // A connection key needs no global secure-store read. Without one, keep
    // the GLM/DeepSeek rule: only an Ok(None) read permits process-env fallback.
    let saved = if env.iter().any(|(name, _)| name == "COMMAND_CODE_API_KEY") {
        Ok(None)
    } else {
        let saved = tokio::task::spawn_blocking(crate::provider_settings::commandcode_key).await;
        saved.ok().and_then(Result::ok).ok_or(())
    };
    let api_key = match commandcode_usage_key(env, saved, env_key("COMMAND_CODE_API_KEY")) {
        Ok(Some(key)) => key,
        Ok(None) => {
            return Usage::empty(
                "commandcode",
                "signedOut",
                "Add your Command Code API key to this connection or save it in Settings → Agents to read your plan usage.",
            )
        }
        Err(()) => {
            return Usage::empty(
                "commandcode",
                "unavailable",
                "The configured Command Code key is invalid or could not be read from secure storage. Check the connection key or saved key in Settings → Agents. View your plan usage in Command Code Studio.",
            )
        }
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(error) => return error.into_usage("commandcode"),
    };
    let credits = match request_json(
        client
            .get(COMMANDCODE_CREDITS_URL)
            .bearer_auth(&api_key)
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(value) => value,
        Err(error) => return error.into_usage("commandcode"),
    };
    // The spend read only sizes the monthly window: a failure there must not
    // hide the 5-hour and weekly limits that the credits response gave.
    let summary = request_json(
        client
            .get(COMMANDCODE_USAGE_URL)
            .bearer_auth(&api_key)
            .header("Accept", "application/json"),
    )
    .await
    .unwrap_or(Value::Null);
    parse_commandcode(&credits, &summary)
}

#[derive(Deserialize)]
struct KimiToken {
    access_token: String,
    expires_at: f64,
}

fn kimi_token(bytes: &[u8], now: f64) -> Option<String> {
    let token: KimiToken = serde_json::from_slice(bytes).ok()?;
    (token.expires_at.is_finite() && token.expires_at > now + 30.0)
        .then(|| key(&token.access_token))
        .flatten()
}

fn kimi_endpoint(base: Option<&str>) -> Option<&'static str> {
    match base
        .map(|s| s.trim().trim_end_matches('/'))
        .unwrap_or(KIMI_BASE)
    {
        KIMI_BASE => Some("https://api.kimi.com/coding/v1/usages"),
        KIMI_GLOBAL_BASE => Some("https://api.kimi.ai/coding/v1/usages"),
        _ => None,
    }
}

fn default_kimi_oauth(base: Option<&str>, host: Option<&str>, legacy_host: Option<&str>) -> bool {
    base.is_none_or(|v| v.trim().trim_end_matches('/') == KIMI_BASE)
        && [host, legacy_host].into_iter().all(|value| {
            value.is_none_or(|v| v.trim().trim_end_matches('/') == "https://auth.kimi.com")
        })
}

// Both official CLIs use config.toml, with snake_case in Python and
// snake_case/camelCase compatibility in kimi-code. Select only the default
// model's provider; unrelated provider keys never become usage credentials.
#[derive(Deserialize)]
struct KimiConfig {
    #[serde(default, alias = "defaultModel")]
    default_model: String,
    #[serde(default)]
    models: std::collections::HashMap<String, KimiModel>,
    #[serde(default)]
    providers: std::collections::HashMap<String, KimiProvider>,
}
#[derive(Deserialize)]
struct KimiModel {
    provider: String,
}
#[derive(Deserialize)]
struct KimiProvider {
    #[serde(rename = "type")]
    kind: String,
    #[serde(alias = "baseUrl")]
    base_url: Option<String>,
    #[serde(alias = "apiKey")]
    api_key: Option<String>,
    oauth: Option<KimiOAuthRef>,
    env: Option<std::collections::HashMap<String, String>>,
}
#[derive(Deserialize)]
struct KimiOAuthRef {
    storage: String,
    key: String,
    #[serde(alias = "oauthHost")]
    oauth_host: Option<String>,
}
struct KimiAuth {
    endpoint: &'static str,
    key: String,
}

fn selected_kimi_provider(config: KimiConfig) -> Result<KimiProvider, Box<Usage>> {
    let provider_id = config
        .models
        .get(&config.default_model)
        .map(|model| model.provider.as_str());
    let Some(provider) = provider_id.and_then(|id| config.providers.get(id)) else {
        return Err(Box::new(Usage::empty("kimi", "unavailable", "Kimi’s default model does not identify a configured account. Check its CLI configuration.")));
    };
    if provider.kind != "kimi" {
        return Err(Box::new(Usage::empty(
            "kimi",
            "unsupported",
            "Kimi’s configured model uses another provider. Check that provider’s account limits.",
        )));
    }
    let id = provider_id.unwrap().to_owned();
    let mut providers = config.providers;
    Ok(providers.remove(&id).unwrap())
}

async fn read_kimi_config(directory: &Path) -> Result<Option<KimiConfig>, Box<Usage>> {
    for (filename, json) in [("config.toml", false), ("config.json", true)] {
        let bytes = credential_bytes(&directory.join(filename))
            .await
            .map_err(|_| {
                Usage::empty(
                    "kimi",
                    "unavailable",
                    "The Kimi CLI configuration could not be read.",
                )
            })?;
        if let Some(mut bytes) = bytes {
            let config = if json {
                serde_json::from_slice(&bytes).ok()
            } else {
                std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|text| toml::from_str(text).ok())
            };
            bytes.fill(0);
            return config.map(Some).ok_or_else(|| {
                Box::new(Usage::empty(
                    "kimi",
                    "unavailable",
                    "The Kimi CLI configuration could not be parsed.",
                ))
            });
        }
    }
    Ok(None)
}

fn kimi_directories() -> Result<Vec<PathBuf>, Box<Usage>> {
    // Explicit homes are authoritative; never fall back to another account.
    for name in ["KIMI_CODE_HOME", "KIMI_SHARE_DIR"] {
        if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            let path = PathBuf::from(value);
            return if path.is_absolute() {
                Ok(vec![path])
            } else {
                Err(Box::new(Usage::empty(
                    "kimi",
                    "unavailable",
                    "Kimi usage needs an absolute CLI configuration directory.",
                )))
            };
        }
    }
    home()
        .map(|home| vec![home.join(".kimi-code"), home.join(".kimi")])
        .ok_or_else(|| {
            Box::new(Usage::empty(
                "kimi",
                "unavailable",
                "The Kimi CLI configuration location is unavailable.",
            ))
        })
}

async fn configured_kimi_auth() -> Result<KimiAuth, Box<Usage>> {
    let code_base = std::env::var("KIMI_CODE_BASE_URL").ok();
    let directories = kimi_directories()?;
    if let Some((directory, config)) = unambiguous_kimi_config(&directories).await? {
        let provider = selected_kimi_provider(config)?;
        let provider_env = provider.env.as_ref();
        let base = std::env::var("KIMI_BASE_URL")
            .ok()
            .or(code_base.clone())
            .or_else(|| {
                provider_env
                    .and_then(|env| env.get("KIMI_BASE_URL"))
                    .cloned()
            })
            .or(provider.base_url);
        // A generic KIMI_API_KEY can belong to Moonshot Open Platform. Require
        // an explicit supported Code base from the selected CLI provider.
        let endpoint = base.as_deref().and_then(|base| kimi_endpoint(Some(base)))
            .ok_or_else(|| Usage::empty("kimi", "unsupported", "Kimi’s configured endpoint does not expose supported Code subscription limits."))?;
        if let Some(oauth) = provider.oauth {
            let host = std::env::var("KIMI_CODE_OAUTH_HOST")
                .ok()
                .or(oauth.oauth_host);
            let legacy_host = std::env::var("KIMI_OAUTH_HOST").ok();
            if oauth.storage != "file"
                || oauth.key != "oauth/kimi-code"
                || !default_kimi_oauth(base.as_deref(), host.as_deref(), legacy_host.as_deref())
            {
                return Err(Box::new(Usage::empty("kimi", "unavailable", "This Kimi login uses a credential scope that cannot be reused safely for usage.")));
            }
            let mut bytes = credential_bytes(&directory.join("credentials/kimi-code.json"))
                .await
                .map_err(|_| {
                    Usage::empty(
                        "kimi",
                        "unavailable",
                        "The Kimi CLI credential could not be read.",
                    )
                })?
                .ok_or_else(|| {
                    Usage::empty(
                        "kimi",
                        "signedOut",
                        "Sign in with Kimi Code CLI to read account limits.",
                    )
                })?;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64();
            let access_token = kimi_token(&bytes, now);
            bytes.fill(0);
            return access_token.map(|key| KimiAuth { endpoint, key }).ok_or_else(||
                Box::new(Usage::empty("kimi", "signedOut", "The Kimi CLI session needs to be refreshed. Sign in with Kimi, then refresh usage.")));
        }
        let api_key = env_key("KIMI_API_KEY")
            .or_else(|| {
                provider_env
                    .and_then(|env| env.get("KIMI_API_KEY"))
                    .and_then(|value| key(value))
            })
            .or_else(|| provider.api_key.as_deref().and_then(key));
        return api_key
            .map(|key| KimiAuth { endpoint, key })
            .ok_or_else(|| {
                Box::new(Usage::empty(
                    "kimi",
                    "signedOut",
                    "Kimi’s selected provider has no readable account credential.",
                ))
            });
    }
    Err(Box::new(Usage::empty(
        "kimi",
        "signedOut",
        "Configure a Kimi Code account in the Kimi CLI to read its limits.",
    )))
}

async fn unambiguous_kimi_config(
    directories: &[PathBuf],
) -> Result<Option<(PathBuf, KimiConfig)>, Box<Usage>> {
    let mut selected = None;
    for directory in directories {
        if let Some(config) = read_kimi_config(directory).await? {
            if selected.is_some() {
                return Err(Box::new(Usage::empty("kimi", "unavailable", "Both Kimi CLI configurations are present. Set the active CLI’s home directory explicitly before reading account limits.")));
            }
            selected = Some((directory.clone(), config));
        }
    }
    Ok(selected)
}

async fn fetch_kimi() -> Usage {
    let KimiAuth {
        endpoint,
        key: api_key,
    } = match configured_kimi_auth().await {
        Ok(auth) => auth,
        Err(usage) => return *usage,
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(error) => return error.into_usage("kimi"),
    };
    let mut result = match request_json(
        client
            .get(endpoint)
            .bearer_auth(api_key)
            .header("Accept", "application/json"),
    )
    .await
    {
        Ok(value) => parse_kimi(&value),
        Err(error) => error.into_usage("kimi"),
    };
    if endpoint.contains("api.kimi.ai/") {
        result.dashboard_url = Some("https://www.kimi.ai/code/console".into());
    }
    result
}

#[derive(Deserialize)]
struct OpenCodeAuth {
    #[serde(rename = "opencode-go")]
    go: Option<OpenCodeKey>,
    opencode: Option<OpenCodeKey>,
}

#[derive(Deserialize)]
struct OpenCodeKey {
    #[serde(rename = "type")]
    kind: String,
    key: Option<String>,
}

fn opencode_key(bytes: &[u8]) -> Option<String> {
    let auth: OpenCodeAuth = serde_json::from_slice(bytes).ok()?;
    let entry = auth.go.or(auth.opencode)?;
    (entry.kind == "api")
        .then(|| entry.key.as_deref().and_then(key))
        .flatten()
}

/// OpenCode's data directory: `$XDG_DATA_HOME`, else `~/.local/share`, then
/// `opencode`. Its credentials and its usage database both live there.
pub(crate) fn opencode_data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|p| p.join(".local/share")))
        .map(|p| p.join("opencode"))
}

async fn fetch_opencode() -> Usage {
    let path = opencode_data_dir().map(|dir| dir.join("auth.json"));
    let content = std::env::var("OPENCODE_AUTH_CONTENT").ok();
    let saved = match opencode_auth_bytes(path.as_deref(), content.as_deref()).await {
        // OpenCode 2.x keeps credentials in opencode.db instead of auth.json.
        Ok(None) => match path.as_deref().and_then(Path::parent).map(|dir| dir.join("opencode.db")) {
            Some(db) => tokio::task::spawn_blocking(move || opencode_db_auth(&db)).await.ok().flatten(),
            None => None,
        },
        Ok(bytes) => bytes,
        Err(()) => {
            return Usage::empty(
                "opencode",
                "unavailable",
                "OpenCode’s account configuration could not be read safely.",
            )
        }
    };
    let api_key = match opencode_usage_key(saved.as_deref(), env_key("OPENCODE_API_KEY")) {
        Ok(key) => key,
        Err(()) => {
            return Usage::empty(
                "opencode",
                "unavailable",
                "OpenCode’s account credential could not be identified safely.",
            )
        }
    };
    if let Some(mut bytes) = saved {
        bytes.fill(0);
    }
    let Some(api_key) = api_key else {
        return Usage::empty("opencode", "unsupported", "OpenCode Go limits need an existing Go or Zen API key in OpenCode. Other connected providers have separate limits.");
    };
    let client = match http_client() {
        Ok(client) => client,
        Err(error) => return error.into_usage("opencode"),
    };
    match request_json(client.get(OPENCODE_URL).bearer_auth(api_key).header("Accept", "application/json")).await {
        Ok(value) => parse_opencode(&value),
        Err(FetchError::Http(403)) => Usage::empty("opencode", "unavailable", "This OpenCode key has no Go subscription. Zen balance and other providers’ limits are available in their dashboards."),
        Err(error) => error.into_usage("opencode"),
    }
}

async fn opencode_auth_bytes(
    path: Option<&Path>,
    content: Option<&str>,
) -> Result<Option<Vec<u8>>, ()> {
    if let Some(content) = content.filter(|value| !value.is_empty()) {
        if content.len() as u64 > CREDENTIAL_LIMIT {
            return Err(());
        }
        // Auth.all() uses valid OPENCODE_AUTH_CONTENT instead of the file; an
        // empty/malformed JSON environment value falls back to the saved file.
        if serde_json::from_str::<Value>(content).is_ok() {
            return Ok(Some(content.as_bytes().to_vec()));
        }
    }
    credential_bytes(path.ok_or(())?).await
}

/// Rebuilds auth.json's shape from OpenCode 2.x's `credential` table, so
/// the same Go-before-Zen rules apply. Only active `opencode-go` and
/// `opencode` rows are read, and only their type and key are kept;
/// `{"type":"key"}` there means an API key. A malformed newest row stays
/// invalid rather than falling back to an older, possibly different account.
fn opencode_db_auth(db: &Path) -> Option<Vec<u8>> {
    use rusqlite::{Connection, OpenFlags};
    // A link must not lead out of OpenCode's directory. SQLITE_OPEN_NOFOLLOW is
    // too strict: it also refuses links above it, such as a symlinked home.
    if !std::fs::symlink_metadata(db).is_ok_and(|metadata| metadata.is_file()) {
        return None;
    }
    // No URI flag, so the fixed path is taken literally.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(db, flags).ok()?;
    connection.busy_timeout(Duration::from_millis(500)).ok()?;
    let mut statement = connection
        .prepare("SELECT integration_id, value FROM credential WHERE active = 1 AND integration_id IN ('opencode-go', 'opencode') AND length(value) <= ?1 ORDER BY time_updated DESC")
        .ok()?;
    let rows = statement
        .query_map([CREDENTIAL_LIMIT as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;
    let mut auth = serde_json::Map::new();
    for (integration, value) in rows.flatten() {
        if auth.contains_key(&integration) {
            continue;
        }
        let entry = serde_json::from_str::<Value>(&value).unwrap_or(Value::Null);
        let kind = match entry["type"].as_str() {
            Some("key") => "api",
            Some(kind) => kind,
            None => "invalid",
        };
        auth.insert(integration, serde_json::json!({"type": kind, "key": entry["key"].as_str()}));
    }
    (!auth.is_empty()).then(|| serde_json::to_vec(&auth).ok()).flatten()
}

fn opencode_usage_key(
    saved: Option<&[u8]>,
    environment: Option<String>,
) -> Result<Option<String>, ()> {
    if let Some(bytes) = saved {
        // Auth content replaces the file, and saved API credentials override
        // environment keys in the official provider loader. Invalid explicit
        // credentials are not replaced with a potentially different account.
        let parsed: OpenCodeAuth = serde_json::from_slice(bytes).map_err(|_| ())?;
        if parsed.go.is_some() || parsed.opencode.is_some() {
            let saved = opencode_key(bytes).ok_or(())?;
            // Go and Zen are distinct provider entries. A Zen-only saved key
            // plus a different environment key does not identify the Go account.
            if parsed.go.is_none() && environment.as_deref().is_some_and(|env| env != saved) {
                return Err(());
            }
            return Ok(Some(saved));
        }
    }
    Ok(environment.and_then(|value| key(&value)))
}

// Native /usage JSON is supported starting with agy 1.1.11. An older CLI can
// interpret an unknown slash command as a model prompt, so this gate precedes
// every print invocation; prereleases and ambiguous output fail closed.
// https://antigravity.google/docs/cli/headless/
// https://github.com/steipete/CodexBar/blob/main/Tests/CodexBarTests/AntigravityCLIUsageReportTests.swift
fn antigravity_version_supported(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let parts: Vec<_> = text.trim().split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    let mut version = [0_u32; 3];
    for (index, part) in parts.into_iter().enumerate() {
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(value) = part.parse() else {
            return false;
        };
        version[index] = value;
    }
    version >= [1, 1, 11]
}

fn antigravity_command(
    path: &Path,
    cwd: &Path,
    args: &[&str],
    limit: usize,
    timeout: Duration,
) -> Result<Vec<u8>, ()> {
    let mut command = crate::providers::provider_command("antigravity", path).map_err(|_|())?.into_std();
    // Prevent agy auto-update notices from corrupting --version or /usage JSON on stdout.
    command
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .args(args)
        .current_dir(cwd);
    let output = crate::workspace::run_process(command, "Antigravity usage", limit, timeout)
        .map_err(|_| ())?;
    if !output.status.success() || output.stdout.truncated {
        return Err(());
    }
    // Raw stderr can contain authentication details. It never leaves native code.
    Ok(output.stdout.bytes)
}

fn antigravity_report(path: &Path, cwd: &Path, timeout: Duration) -> Usage {
    let version = match antigravity_command(path, cwd, &["--version"], 256, Duration::from_secs(3))
    {
        Ok(bytes) => bytes,
        Err(()) => {
            return Usage::empty(
                "antigravity",
                "unavailable",
                "The Antigravity CLI version could not be verified.",
            )
        }
    };
    if !antigravity_version_supported(&version) {
        return Usage::empty("antigravity", "unsupported", "Account limits need the standalone agy CLI version 1.1.11 or later. Your agent connection can still be used.");
    }
    let bytes = match antigravity_command(
        path,
        cwd,
        &[
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            "12s",
        ],
        CREDENTIAL_LIMIT as usize,
        timeout,
    ) {
        Ok(bytes) => bytes,
        Err(()) => {
            return Usage::empty(
                "antigravity",
                "unavailable",
                "Antigravity could not report usage. Check the agy CLI sign-in and try again.",
            )
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => parse_antigravity(&value),
        Err(_) => Usage::empty(
            "antigravity",
            "unavailable",
            "Antigravity did not return a supported usage report.",
        ),
    }
}

fn is_agy_cli(path: &Path) -> bool {
    path.file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case("agy"))
}

fn has_explicit_antigravity_credentials(
    process_env: bool,
    provider_env: &[(String, String)],
) -> bool {
    process_env
        || provider_env
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("ANTIGRAVITY_OAUTH_CREDENTIALS_JSON"))
}

/// `agy -p /usage` has no `--gemini-dir` flag and ignores `GEMINI_DIR`/`ANTIGRAVITY_GEMINI_DIR`,
/// so a provider setting that moves the directory would report the default account's limits.
fn has_custom_antigravity_gemini_dir(provider_env: &[(String, String)]) -> bool {
    provider_env.iter().any(|(key, value)| {
        !value.trim().is_empty()
            && (key.eq_ignore_ascii_case("GEMINI_DIR")
                || key.eq_ignore_ascii_case("ANTIGRAVITY_GEMINI_DIR"))
    })
}

pub(crate) fn select_antigravity_cli(
    antigravity_executable: Option<PathBuf>,
    fallback: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    // Prefer the resolved Antigravity executable only when it is the agy CLI.
    // The ACP server executable (e.g. agy_acp_server) must never be invoked in print mode.
    antigravity_executable
        .filter(|path| is_agy_cli(path))
        .or_else(fallback)
}

async fn fetch_antigravity() -> Usage {
    let provider_env = crate::provider_settings::environment("antigravity");
    if has_explicit_antigravity_credentials(
        std::env::var_os("ANTIGRAVITY_OAUTH_CREDENTIALS_JSON").is_some(),
        &provider_env,
    ) {
        return Usage::empty("antigravity", "unavailable", "This Antigravity connection uses explicit credentials that the CLI usage report cannot identify safely.");
    }
    if has_custom_antigravity_gemini_dir(&provider_env) {
        return Usage::empty("antigravity", "unavailable", "Antigravity provider settings specify a custom GEMINI_DIR that the agy CLI usage report cannot target safely.");
    }
    let Some(path) = select_antigravity_cli(crate::providers::executable("antigravity"), || {
        crate::providers::executable("agy")
    }) else {
        return Usage::empty(
            "antigravity",
            "unsupported",
            "Account limits need the standalone agy CLI version 1.1.11 or later.",
        );
    };
    tokio::task::spawn_blocking(move || {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-{}", uuid::Uuid::new_v4()));
        if std::fs::create_dir(&directory).is_err() {
            return Usage::empty(
                "antigravity",
                "unavailable",
                "A temporary directory for the usage check could not be created.",
            );
        }
        let usage = antigravity_report(&path, &directory, Duration::from_secs(12));
        let _ = std::fs::remove_dir_all(directory);
        usage
    })
    .await
    .unwrap_or_else(|_| {
        Usage::empty(
            "antigravity",
            "unavailable",
            "The Antigravity usage check could not finish.",
        )
    })
}

fn parse_antigravity(value: &Value) -> Usage {
    if value["status"] != "SUCCESS"
        || value["command"]["name"] != "usage"
        || number(&value["num_turns"]).is_some_and(|n| n > 0.0)
        || number(&value["usage"]["total_tokens"]).is_some_and(|n| n > 0.0)
    {
        return Usage::empty(
            "antigravity",
            "unavailable",
            "Antigravity did not return a successful native usage report.",
        );
    }
    let mut windows = Vec::new();
    if let Some(groups) = value["command"]["data"]["groups"].as_array() {
        for group in groups.iter().take(8) {
            if group["disabled"] == true {
                continue;
            }
            let name = group["name"]
                .as_str()
                .filter(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 80
                        && !name.chars().any(char::is_control)
                })
                .unwrap_or("Models");
            let Some(buckets) = group["buckets"].as_array() else {
                continue;
            };
            for bucket in buckets.iter().take(8) {
                if bucket["disabled"] == true {
                    continue;
                }
                let Some(remaining) = number(&bucket["remaining_fraction"]).filter(|n| *n <= 1.0)
                else {
                    continue;
                };
                let duration = match bucket["window"].as_str().or_else(|| bucket["id"].as_str()) {
                    Some("5h" | "gemini-5h" | "3p-5h") => "5 hours",
                    Some("weekly" | "gemini-weekly" | "3p-weekly") => "7 days",
                    Some("monthly") => "Monthly",
                    _ => continue,
                };
                windows.push(UsageWindow::new(
                    format!("{name} · {duration}"),
                    (1.0 - remaining) * 100.0,
                    reset(&bucket["reset_time"]),
                ));
            }
        }
    }
    let mut usage = ready("antigravity", windows, "Antigravity CLI usage report");
    if usage.status == "ready" {
        usage.message = Some("From the account signed in to the standalone agy CLI.".into());
    }
    usage
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| {
            value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| s.parse().ok())
        })
        .filter(|n| n.is_finite() && *n >= 0.0)
}

fn reset(value: &Value) -> Option<String> {
    let value = value.as_str()?;
    let bytes = value.as_bytes();
    (bytes.len() >= 20
        && bytes.len() <= 64
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || b"-T:Z+.".contains(b)))
    .then(|| value.to_owned())
}

fn ready(provider: &str, windows: Vec<UsageWindow>, source: &str) -> Usage {
    if windows.is_empty() {
        return Usage::empty(
            provider,
            "unavailable",
            "The provider did not return a supported account quota window.",
        );
    }
    let mut usage = Usage::empty(provider, "ready", "");
    usage.message = None;
    usage.windows = windows;
    usage.source = Some(source.into());
    usage
}

fn count_window(label: &str, value: &Value) -> Option<UsageWindow> {
    let total = number(&value["limit"])?;
    if total <= 0.0 {
        return None;
    }
    let used = number(&value["used"]).or_else(|| {
        number(&value["remaining"])
            .filter(|r| *r <= total)
            .map(|remaining| total - remaining)
    })?;
    Some(UsageWindow::new(
        label,
        (used / total * 100.0).min(100.0),
        reset(&value["resetTime"]),
    ))
}

fn parse_kimi(value: &Value) -> Usage {
    let mut windows = Vec::new();
    for (field, label) in [
        ("limit_5h", "5 hours"),
        ("limit_7d", "7 days"),
        ("limit_month_total", "Monthly total"),
        ("limit_month_code", "Monthly coding"),
    ] {
        let entry = &value["usages"][field];
        if let Some(ratio) = number(&entry["used_ratio"]) {
            windows.push(UsageWindow::new(
                label,
                (ratio * 100.0).min(100.0),
                reset(&entry["reset_time"]),
            ));
        }
    }
    if !windows.iter().any(|w| w.label == "5 hours") {
        if let Some(limits) = value["limits"].as_array() {
            for limit in limits.iter().take(16) {
                let window = &limit["window"];
                let is_five_hours = match window["timeUnit"].as_str() {
                    Some("TIME_UNIT_MINUTE") => number(&window["duration"]) == Some(300.0),
                    Some("TIME_UNIT_HOUR") => number(&window["duration"]) == Some(5.0),
                    Some("TIME_UNIT_SECOND") => number(&window["duration"]) == Some(18000.0),
                    _ => false,
                };
                if is_five_hours {
                    if let Some(window) = count_window("5 hours", &limit["detail"]) {
                        windows.insert(0, window);
                        break;
                    }
                }
            }
        }
    }
    if !windows.iter().any(|w| w.label == "7 days") {
        if let Some(window) = count_window("7 days", &value["usage"]) {
            windows.push(window);
        }
    }
    ready("kimi", windows, "Kimi Code usage API")
}

fn glm_window_label(entry: &Value, kind: &str) -> String {
    if kind == "TIME_LIMIT" {
        return "Monthly MCP tools".into();
    }
    let period = match (entry["unit"].as_u64(), entry["number"].as_u64()) {
        (Some(3), Some(5)) => "5 hours",
        (Some(6), Some(1)) | (Some(1), Some(7)) => "7 days",
        (Some(1), Some(1)) => "Daily",
        (Some(5), Some(1)) => "1 minute",
        _ => "Coding quota",
    };
    period.into()
}

fn parse_glm(value: &Value) -> Usage {
    if value["success"] == false
        || value
            .get("code")
            .is_some_and(|code| !code.is_null() && code != 200 && code != 0)
    {
        return Usage::empty(
            "glm",
            "unavailable",
            "Z.AI could not return Coding Plan limits. Check the account dashboard.",
        );
    }
    let mut windows = Vec::new();
    if let Some(limits) = value["data"]["limits"].as_array() {
        for entry in limits.iter().take(16) {
            let Some(kind @ ("TOKENS_LIMIT" | "CREDIT_LIMIT" | "TIME_LIMIT")) =
                entry["type"].as_str()
            else {
                continue;
            };
            let percent = number(&entry["usage"])
                .filter(|v| *v > 0.0)
                .and_then(|total| {
                    number(&entry["currentValue"])
                        .or_else(|| {
                            number(&entry["remaining"])
                                .filter(|r| *r <= total)
                                .map(|r| total - r)
                        })
                        .map(|used| used / total * 100.0)
                })
                .or_else(|| number(&entry["percentage"]));
            if let Some(percent) = percent.filter(|n| n.is_finite()) {
                let reset = entry["nextResetTime"]
                    .as_i64()
                    .filter(|n| *n > 0)
                    .and_then(|ms| epoch_iso(ms / 1000));
                windows.push(UsageWindow::new(
                    glm_window_label(entry, kind),
                    percent.min(100.0),
                    reset,
                ));
            }
        }
    }
    ready("glm", windows, "Z.AI Coding Plan quota API")
}

/// DeepSeek's only account endpoint returns a prepaid balance, not plan
/// windows, so the card is a ready message without progress bars.
fn parse_deepseek(value: &Value) -> Usage {
    let mut usage = Usage::empty("deepseek", "ready", "");
    usage.source = Some("DeepSeek balance API".into());
    if value["is_available"].as_bool() == Some(false) {
        usage.status = "unavailable".into();
        usage.message = Some(
            "DeepSeek reports the balance is insufficient for API calls. Top up on the DeepSeek platform."
                .into(),
        );
        return usage;
    }
    let parts: Vec<String> = value["balance_infos"]
        .as_array()
        .map(|entries| entries.iter().take(4).filter_map(deepseek_part).collect())
        .unwrap_or_default();
    if parts.is_empty() {
        usage.status = "unavailable".into();
        usage.message =
            Some("DeepSeek did not return a readable balance. Check the DeepSeek platform.".into());
        return usage;
    }
    usage.message = Some(format!("Balance {}.", parts.join(" · ")));
    usage
}

fn deepseek_part(entry: &Value) -> Option<String> {
    let currency = entry["currency"].as_str().map(str::trim).filter(|name| {
        !name.is_empty() && name.len() <= 8 && name.bytes().all(|b| b.is_ascii_alphanumeric())
    })?;
    let total = deepseek_amount(&entry["total_balance"])?;
    let extras = [
        ("granted_balance", "granted"),
        ("topped_up_balance", "topped up"),
    ]
    .iter()
    .filter_map(|(field, label)| {
        deepseek_amount(&entry[field]).map(|value| format!("{label} {value}"))
    })
    .collect::<Vec<_>>();
    if extras.is_empty() {
        Some(format!("{currency} {total}"))
    } else {
        Some(format!("{currency} {total} ({})", extras.join(", ")))
    }
}

fn deepseek_amount(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()
        && text.len() <= 24
        && text.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && text.parse::<f64>().is_ok())
        .then(|| text.to_owned())
}

/// A limit amount in credit units: always two decimals, so 1.3 reads "1.30".
fn commandcode_amount(value: f64) -> String {
    format!("{value:.2}")
}

/// One window limit. A missing cap, a zero cap or unreadable numbers skip the
/// window; `resetAt` is epoch milliseconds.
fn commandcode_window(entry: &Value, label: &str) -> Option<UsageWindow> {
    let cap = number(&entry["cap"]).filter(|cap| *cap > 0.0)?;
    let used = number(&entry["used"])?;
    let mut window = UsageWindow::new(
        label,
        (used / cap * 100.0).clamp(0.0, 100.0),
        entry["resetAt"]
            .as_i64()
            .filter(|ms| *ms > 0)
            .and_then(|ms| epoch_iso(ms / 1000)),
    );
    // The CLI shows these as "used / cap"; the percent alone hides how much room is left.
    window.detail = Some(format!(
        "{} of {} used · {} left",
        commandcode_amount(used),
        commandcode_amount(cap),
        commandcode_amount((cap - used).max(0.0))
    ));
    Some(window)
}

/// One credit bucket as a window: what is left and what the period drew from it.
/// A bucket the API did not report, or whose figure is unreadable, is left out
/// rather than shown as an invented zero. A bucket the API reports as zero is kept
/// when `keep_zero`: "top-up: $0.00 left" is the absence of a safety net, which is
/// exactly what the user needs to see before an allowance runs out.
fn commandcode_bucket(field: Option<&Value>, used: Option<f64>, label: &str, keep_zero: bool) -> Option<UsageWindow> {
    let raw = field.filter(|value| !value.is_null())?;
    // An unreadable figure is not a zero: leave the bucket out rather than report
    // an invented balance (a truncated diagnostic must never surface).
    let remaining = number(raw).filter(|value| *value >= 0.0)?;
    let used = used.filter(|used| *used >= 0.0).unwrap_or(0.0);
    if remaining == 0.0 && used == 0.0 && !keep_zero {
        return None;
    }
    let total = remaining + used;
    let percent = if total > 0.0 { (used / total * 100.0).clamp(0.0, 100.0) } else { 0.0 };
    let mut window = UsageWindow::new(label, percent, None);
    window.detail = Some(format!(
        "${:.2} used · ${:.2} left",
        used, remaining
    ));
    Some(window)
}

/// Command Code bills one account from two buckets in a fixed order: the included
/// subscription allowance first, at no extra cost, then pay-as-you-go top-up
/// credits that cover an exhausted allowance or a model the plan does not include.
/// They stay separate windows — summing them would hide that the allowance is spent
/// and a top-up is now paying, which is the state that matters before a run stops.
fn parse_commandcode(credits: &Value, summary: &Value) -> Usage {
    let limits = &credits["windowLimits"];
    let mut windows: Vec<UsageWindow> = [("fiveHour", "5-hour"), ("weekly", "Weekly")]
        .into_iter()
        .filter_map(|(field, label)| commandcode_window(&limits[field], label))
        .collect();
    let balance = credits.get("credits").filter(|balance| balance.is_object());
    let field = |name: &str| balance.and_then(|balance| balance.get(name));
    let bucket = |name: &str, used_field: &str, label: &str, keep_zero: bool| {
        commandcode_bucket(field(name), number(&summary[used_field]), label, keep_zero)
    };
    // The amounts are kept beside the windows for the message, rather than read back
    // out of the formatted text.
    let amount_left = |name: &str| field(name).and_then(number);
    let (included_left, topup_left) = (amount_left("monthlyCredits"), amount_left("purchasedCredits"));
    let included = bucket("monthlyCredits", "totalMonthlyCredits", "Included credits", false);
    // A reported zero top-up is kept only next to a readable allowance: on its own it
    // would make a payload with no credit data at all look like a ready account.
    let topup = if included.is_some() {
        bucket("purchasedCredits", "totalPurchasedCredits", "Top-up credits", true)
    } else {
        bucket("purchasedCredits", "totalPurchasedCredits", "Top-up credits", false)
    };
    // Free credits are promotional and never the allowance under test here.
    let free = bucket("freeCredits", "totalFreeCredits", "Free credits", false);
    let nearly_spent = included.as_ref().is_some_and(|window| window.used_percent >= 90.0);
    windows.extend(included);
    windows.extend(topup);
    windows.extend(free);
    let mut usage = ready("commandcode", windows, "Command Code billing API");
    if usage.status == "ready" {
        // Allowance is nearly gone and no top-up covers the overflow: the next run
        // past a rolling cap pauses until the balance is topped up.
        let spent = included_left.is_some_and(|left| left >= 0.0) && nearly_spent && topup_left.unwrap_or(0.0) <= 0.0;
        usage.message = match (included_left, topup_left) {
            (Some(included), Some(topup)) if included > 0.0 => Some(format!(
                "Included allowance pays first (${included:.2} left); top-up credits cover overflow (${topup:.2} left)."
            )),
            (Some(_), Some(topup)) => Some(format!(
                "Included allowance is spent; top-up credits are paying (${topup:.2} left)."
            )),
            (Some(included), None) if included > 0.0 => Some(format!("${included:.2} of included credits left.")),
            (Some(_), None) => Some("Included allowance is spent.".to_owned()),
            (None, Some(topup)) => Some(format!("${topup:.2} of top-up credits left.")),
            (None, None) => None,
        };
        if spent {
            let warning = "No top-up credits: a run past the included allowance or on a model the plan does not cover will pause until you add credits in Command Code Studio.";
            usage.message = Some(match usage.message.take() {
                Some(text) => format!("{text} {warning}"),
                None => warning.to_owned(),
            });
        }
    }
    usage
}

fn parse_opencode(value: &Value) -> Usage {
    let mut windows = Vec::new();
    for (field, label) in [
        ("rolling", "Go · 5 hours"),
        ("weekly", "Go · 7 days"),
        ("monthly", "Go · Monthly"),
    ] {
        let entry = &value["usage"][field];
        if !matches!(entry["status"].as_str(), Some("ok" | "rate-limited")) {
            continue;
        }
        if let Some(percent) = number(&entry["percent"]) {
            windows.push(UsageWindow::new(
                label,
                percent.min(100.0),
                reset(&entry["resetsAt"]),
            ));
        }
    }
    let mut usage = ready("opencode", windows, "OpenCode Go usage API");
    if usage.status == "ready" {
        usage.plan = Some("OpenCode Go".into());
        usage.message = Some(
            "These limits apply to OpenCode Go. Other connected providers have separate limits."
                .into(),
        );
    }
    usage
}

/// UTC ISO timestamp for vendor Unix seconds, without platform/local-time APIs.
pub(crate) fn epoch_iso(seconds: i64) -> Option<String> {
    if !(0..=253_402_300_799).contains(&seconds) {
        return None;
    }
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = month_part + if month_part < 10 { 3 } else { -9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The test child has isolated process variables and the test-only in-memory secret store.
    #[cfg(target_os = "macos")]
    #[test]
    fn glm_quota_key_matches_harness_with_conflicting_saved_environment() {
        const CHILD: &str = "PANDACODE_TEST_GLM_PRECEDENCE";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "agent_usage_providers::tests::glm_quota_key_matches_harness_with_conflicting_saved_environment", "--nocapture"])
                .env(CHILD, "1")
                .env("ZAI_API_KEY", "process-key-A")
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let directory = std::env::temp_dir().join(format!("glm-precedence-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("provider-settings.json"), r#"{"executablePaths":{},"environment":{"glm":{"ZAI_API_KEY":"saved-provider-key-B"}}}"#).unwrap();
        crate::provider_settings::setup(&directory).unwrap();
        let effective = crate::account_config::environment("glm", &[]);
        assert_eq!(crate::account_config::var(&effective, "ZAI_API_KEY").as_deref(), Some("saved-provider-key-B"));
        let harness = crate::providers::glm_environment().unwrap();
        let harness_key = &harness.iter().find(|(name, _)| name == "ANTHROPIC_AUTH_TOKEN").unwrap().1;
        let quota_key = saved_key_or_environment(Ok(None), env_key("ZAI_API_KEY")).unwrap().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
        assert_eq!(harness_key, "process-key-A");
        assert_eq!(&quota_key, harness_key);
    }

    use serde_json::json;

    #[tokio::test]
    async fn opencode_saved_auth_overrides_environment_and_auth_content_overrides_file() {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-auth-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let file = directory.join("auth.json");
        std::fs::write(
            &file,
            br#"{"opencode-go":{"type":"api","key":"file-account-A"}}"#,
        )
        .unwrap();
        for (content, expected) in [
            (None, "file-account-A"),
            (Some(""), "file-account-A"),
            (Some("malformed-json"), "file-account-A"),
            (
                Some(r#"{"opencode-go":{"type":"api","key":"explicit-account-C"}}"#),
                "explicit-account-C",
            ),
            (Some("{}"), "environment-account-B"),
        ] {
            let bytes = opencode_auth_bytes(Some(&file), content).await.unwrap();
            let selected =
                opencode_usage_key(bytes.as_deref(), Some("environment-account-B".into())).unwrap();
            assert_eq!(selected.as_deref(), Some(expected));
        }
        assert!(opencode_usage_key(
            Some(br#"{"opencode-go":{"type":"oauth","access":"unrelated-token"}}"#),
            Some("environment-account-B".into())
        )
        .is_err());
        assert!(opencode_usage_key(
            Some(br#"{"opencode-go":{"type":"api","key":"bad\nheader"}}"#),
            Some("environment-account-B".into())
        )
        .is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn opencode_does_not_mix_go_and_zen_accounts() {
        let zen = br#"{"opencode":{"type":"api","key":"zen-A"}}"#;
        assert_eq!(
            opencode_usage_key(Some(zen), None).unwrap().as_deref(),
            Some("zen-A")
        );
        assert!(opencode_usage_key(Some(zen), Some("different-Go-environment-B".into())).is_err());
        let wrong_go = br#"{"opencode-go":{"type":"oauth","access":"unusable"},"opencode":{"type":"api","key":"zen-A"}}"#;
        assert!(opencode_usage_key(Some(wrong_go), None).is_err());
    }

    #[test]
    fn usage_key_never_falls_back_to_a_different_account_when_saved_key_is_unreadable() {
        assert_eq!(
            saved_key_or_environment(Ok(Some("saved-A".into())), Some("environment-B".into()))
                .unwrap()
                .as_deref(),
            Some("saved-A")
        );
        assert_eq!(
            saved_key_or_environment(Ok(None), Some("environment-B".into()))
                .unwrap()
                .as_deref(),
            Some("environment-B")
        );
        assert!(saved_key_or_environment(Err(()), Some("environment-B".into())).is_err());
        assert!(saved_key_or_environment(
            Ok(Some("invalid\nkey".into())),
            Some("environment-B".into())
        )
        .is_err());
        assert_eq!(saved_key_or_environment(Ok(None), None).unwrap(), None);
    }

    #[test]
    fn commandcode_connection_key_overrides_saved_and_process_keys() {
        let env = vec![("COMMAND_CODE_API_KEY".into(), " connection-A ".into())];
        for saved in [Ok(Some("saved-B".into())), Err(())] {
            assert_eq!(
                commandcode_usage_key(&env, saved, Some("process-C".into()))
                    .unwrap()
                    .as_deref(),
                Some("connection-A")
            );
        }
    }

    #[test]
    fn commandcode_without_connection_key_preserves_global_resolution() {
        let env = vec![("OTHER_VARIABLE".into(), "value".into())];
        assert_eq!(
            commandcode_usage_key(&env, Ok(Some("saved-B".into())), Some("process-C".into()))
                .unwrap()
                .as_deref(),
            Some("saved-B")
        );
        assert_eq!(
            commandcode_usage_key(&env, Ok(None), Some("process-C".into()))
                .unwrap()
                .as_deref(),
            Some("process-C")
        );
        assert_eq!(commandcode_usage_key(&[], Ok(None), None).unwrap(), None);
        assert!(commandcode_usage_key(&env, Err(()), Some("process-C".into())).is_err());
        assert!(commandcode_usage_key(
            &env,
            Ok(Some("invalid\nkey".into())),
            Some("process-C".into())
        ).is_err());
    }

    #[test]
    fn commandcode_invalid_connection_key_never_borrows_another_account() {
        for invalid in ["".into(), " \t\n".into(), "non-ASCII-é".into(), "x".repeat(16 * 1024 + 1)] {
            let env = vec![("COMMAND_CODE_API_KEY".into(), invalid)];
            assert!(commandcode_usage_key(
                &env,
                Ok(Some("saved-B".into())),
                Some("process-C".into())
            ).is_err());
        }
    }

    #[test]
    fn deepseek_balance_parses_totals_and_flags_insufficiency() {
        let usage = parse_deepseek(&json!({
            "is_available": true,
            "balance_infos": [
                {"currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00"},
                {"currency": "USD", "total_balance": "12.50", "granted_balance": "0.00", "topped_up_balance": "12.50"}
            ]
        }));
        assert_eq!(usage.status, "ready");
        assert!(usage.windows.is_empty());
        assert_eq!(usage.source.as_deref(), Some("DeepSeek balance API"));
        assert_eq!(
            usage.message.as_deref(),
            Some("Balance CNY 110.00 (granted 10.00, topped up 100.00) · USD 12.50 (granted 0.00, topped up 12.50).")
        );

        let plain = parse_deepseek(&json!({
            "is_available": true,
            "balance_infos": [{"currency": "CNY", "total_balance": "5.00"}]
        }));
        assert_eq!(plain.message.as_deref(), Some("Balance CNY 5.00."));

        let insufficient = parse_deepseek(&json!({
            "is_available": false,
            "balance_infos": [{"currency": "CNY", "total_balance": "0.00"}]
        }));
        assert_eq!(insufficient.status, "unavailable");
        assert!(
            insufficient
                .message
                .as_deref()
                .is_some_and(|message| message.contains("insufficient")),
            "unexpected message: {:?}",
            insufficient.message
        );
    }

    #[test]
    fn deepseek_rejects_unreadable_balances() {
        for body in [
            json!({}),
            json!({"is_available": true}),
            json!({"is_available": true, "balance_infos": []}),
            json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "about 110"}]}),
            json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "1.2.3"}]}),
            json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "."}]}),
            json!({"is_available": true, "balance_infos": [{"currency": "C\nY", "total_balance": "110.00"}]}),
            json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": 110}]}),
        ] {
            let usage = parse_deepseek(&body);
            assert_eq!(usage.status, "unavailable", "case: {body}");
            assert!(usage.windows.is_empty());
        }
    }

    /// Recorded live Command Code billing payloads.
    fn commandcode_fixtures() -> (Value, Value) {
        (
            json!({"credits":{"belowThreshold":false,"creditThreshold":0,"monthlyCredits":68.699074271,"purchasedCredits":0,"freeCredits":0},"windowLimits":{"limited":true,"exceeded":null,"fiveHour":{"used":1.298331809,"cap":14,"exceeded":false,"resetAt":1795708935914_i64},"weekly":{"used":1.300925729,"cap":35,"exceeded":false,"resetAt":1795955817816_i64}},"sandboxAccess":true,"sandboxMinutes":{"usedMinutes":0,"limitMinutes":0,"overageUsd":0,"resetAt":1796083200000_i64}}),
            json!({"totalCount":1029,"totalCost":1.2955396364,"totalCredits":1.2955396364,"totalMonthlyCredits":1.2955396364,"totalPurchasedCredits":0,"totalFreeCredits":0,"periodBasis":"billing-period","periodStart":"2026-11-22T12:13:05.000Z","daily":[]}),
        )
    }

    #[test]
    fn commandcode_reads_recorded_live_credits_and_window_limits() {
        let (credits, summary) = commandcode_fixtures();
        let usage = parse_commandcode(&credits, &summary);
        assert_eq!(usage.status, "ready");
        assert_eq!(usage.windows.len(), 4);
        assert_eq!(
            usage.windows.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(),
            ["5-hour", "Weekly", "Included credits", "Top-up credits"]
        );
        for (window, expected) in usage.windows.iter().take(2).zip([9.2738, 3.7169]) {
            assert!(
                (window.used_percent - expected).abs() < 1e-3,
                "{}: {}",
                window.label,
                window.used_percent
            );
        }
        assert_eq!(
            usage.windows[0].resets_at.as_deref(),
            epoch_iso(1795708935914 / 1000).as_deref()
        );
        // The two buckets are reported apart: the included allowance has been drawn
        // on, and nothing has come out of top-up credits.
        assert!((usage.windows[2].used_percent - 1.8509).abs() < 1e-3);
        assert_eq!(usage.windows[2].detail.as_deref(), Some("$1.30 used · $68.70 left"));
        assert_eq!(usage.windows[3].used_percent, 0.0);
        assert_eq!(usage.windows[3].detail.as_deref(), Some("$0.00 used · $0.00 left"));
        assert!(usage.windows[2].resets_at.is_none());
        assert_eq!(usage.source.as_deref(), Some("Command Code billing API"));
        assert!(usage.plan.is_none());
        assert_eq!(
            usage.windows[0].detail.as_deref(),
            Some("1.30 of 14.00 used · 12.70 left")
        );
        assert_eq!(
            usage.windows[1].detail.as_deref(),
            Some("1.30 of 35.00 used · 33.70 left")
        );
        assert_eq!(
            usage.message.as_deref(),
            Some("Included allowance pays first ($68.70 left); top-up credits cover overflow ($0.00 left).")
        );
    }

    #[test]
    fn commandcode_reports_an_exhausted_allowance_paid_by_top_up() {
        // Nothing left in the allowance and a healthy top-up: the top-up is now paying.
        let spent = json!({"credits":{"monthlyCredits":0,"purchasedCredits":25.5,"freeCredits":0},"windowLimits":{
            "fiveHour":{"used":14,"cap":14,"resetAt":1795708935914_i64},
            "weekly":{"used":35,"cap":35,"resetAt":1795955817816_i64}}});
        let summary = json!({"totalMonthlyCredits":68.699074271,"totalPurchasedCredits":5.25});
        let usage = parse_commandcode(&spent, &summary);
        assert_eq!(usage.windows[0].used_percent, 100.0);
        assert_eq!(usage.windows[2].used_percent, 100.0);
        assert_eq!(usage.windows[2].detail.as_deref(), Some("$68.70 used · $0.00 left"));
        assert_eq!(usage.windows[3].detail.as_deref(), Some("$5.25 used · $25.50 left"));
        assert!(
            usage.message.as_deref().unwrap().contains("Included allowance is spent; top-up credits are paying ($25.50 left)"),
            "{:?}",
            usage.message
        );
    }

    #[test]
    fn commandcode_warns_when_the_allowance_is_spent_and_no_top_up_covers_the_overflow() {
        let spent = json!({"credits":{"monthlyCredits":2.0,"purchasedCredits":0,"freeCredits":0},"windowLimits":{}});
        let usage = parse_commandcode(&spent, &json!({"totalMonthlyCredits":68.7}));
        assert!(usage.status == "ready", "the rolling windows are absent but credits remain");
        let message = usage.message.as_deref().unwrap_or_default();
        assert!(message.contains("No top-up credits"), "{message}");
        assert!(message.contains("will pause until you add credits"), "{message}");
        // With a top-up balance the warning is not raised.
        let covered = json!({"credits":{"monthlyCredits":2.0,"purchasedCredits":20.0,"freeCredits":0},"windowLimits":{}});
        let usage = parse_commandcode(&covered, &json!({"totalMonthlyCredits":68.7}));
        assert!(!usage.message.as_deref().unwrap_or_default().contains("No top-up credits"));
    }

    #[test]
    fn commandcode_a_past_window_never_reports_a_negative_remaining() {
        let (_, summary) = commandcode_fixtures();
        let over = json!({"windowLimits":{
            "fiveHour":{"used":20,"cap":14,"resetAt":1795708935914_i64},
            "weekly":{"used":1.30,"cap":35,"resetAt":1795955817816_i64}}});
        let usage = parse_commandcode(&over, &summary);
        assert_eq!(usage.windows[0].used_percent, 100.0);
        assert_eq!(
            usage.windows[0].detail.as_deref(),
            Some("20.00 of 14.00 used · 0.00 left")
        );
    }

    #[test]
    fn commandcode_missing_fields_never_become_windows_or_leak_details() {
        const PRIVATE: &str = "PRIVATE_DIAGNOSTIC";
        for (credits, summary) in [
            (json!(null), json!(null)),
            (json!({}), json!({})),
            (json!({"windowLimits":{},"credits":{}}), json!({})),
            (
                json!({"windowLimits":{"fiveHour":{"used":1,"cap":0},"weekly":{"used":1,"cap":0}},"credits":{}}),
                json!({}),
            ),
            (
                json!({"windowLimits":{"fiveHour":{"used":PRIVATE,"cap":14},"weekly":{"used":true,"cap":null}},"credits":{}}),
                json!({"totalCost":PRIVATE}),
            ),
            (
                json!({"credits":{"monthlyCredits":PRIVATE,"purchasedCredits":0,"freeCredits":0}}),
                json!({"totalCost":1.0}),
            ),
            (
                json!({"windowLimits":{"fiveHour":{"used":0,"cap":0}},"credits":{"monthlyCredits":0,"purchasedCredits":0,"freeCredits":0}}),
                json!({"totalCost":0.0}),
            ),
        ] {
            let usage = parse_commandcode(&credits, &summary);
            assert_ne!(usage.status, "ready", "case: {credits} {summary}");
            assert!(usage.windows.is_empty(), "case: {credits} {summary}");
            let serialized = serde_json::to_string(&usage).unwrap();
            assert!(!serialized.contains(PRIVATE), "case: {credits} {summary}");
            assert!(
                usage
                    .message
                    .as_deref()
                    .is_some_and(|message| !message.is_empty() && message.len() < 200),
                "case: {credits} {summary}"
            );
        }
        // A known monthly pool with no readable spend still reports what is left,
        // as its own window beside the rolling limits.
        let only_remaining = parse_commandcode(
            &json!({"windowLimits":{"fiveHour":{"used":1,"cap":2}},"credits":{"monthlyCredits":68.699074271}}),
            &json!({}),
        );
        assert_eq!(only_remaining.status, "ready");
        assert_eq!(only_remaining.windows.len(), 2);
        assert_eq!(only_remaining.windows[1].label, "Included credits");
        assert_eq!(only_remaining.windows[1].used_percent, 0.0);
        assert_eq!(
            only_remaining.windows[1].detail.as_deref(),
            Some("$0.00 used · $68.70 left")
        );
        assert_eq!(
            only_remaining.message.as_deref(),
            Some("$68.70 of included credits left.")
        );
    }

    #[test]
    fn commandcode_clamps_used_over_cap_and_reset_milliseconds() {
        let usage = parse_commandcode(
            &json!({"windowLimits":{"fiveHour":{"used":20,"cap":14,"resetAt":1795708935914_i64},"weekly":{"used":70,"cap":35,"resetAt":"soon"}}}),
            &json!({}),
        );
        assert_eq!(usage.status, "ready");
        assert_eq!(usage.windows.len(), 2);
        assert_eq!(usage.windows[0].used_percent, 100.0);
        assert_eq!(usage.windows[1].used_percent, 100.0);
        assert_eq!(
            usage.windows[0].resets_at.as_deref(),
            epoch_iso(1795708935914 / 1000).as_deref()
        );
        assert!(usage.windows[1].resets_at.is_none());
        assert!(usage.message.is_none());
    }

    #[tokio::test]
    async fn kimi_dual_config_roots_require_an_explicit_home_before_reading_credentials() {
        let directory = std::env::temp_dir().join(format!(
            "pandacode-usage-kimi-roots-{}",
            uuid::Uuid::new_v4()
        ));
        let modern = directory.join(".kimi-code");
        let legacy = directory.join(".kimi");
        std::fs::create_dir_all(&modern).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        let fixture = |key| {
            json!({"default_model":"model","models":{"model":{"provider":"kimi"}},"providers":{"kimi":{"type":"kimi","base_url":KIMI_BASE,"api_key":key}}}).to_string()
        };
        std::fs::write(legacy.join("config.json"), fixture("legacy-A")).unwrap();
        let selected = unambiguous_kimi_config(&[modern.clone(), legacy.clone()])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selected.0, legacy);
        std::fs::write(modern.join("config.json"), fixture("modern-B")).unwrap();
        let error = unambiguous_kimi_config(&[modern.clone(), legacy.clone()])
            .await
            .err()
            .unwrap();
        assert_eq!(error.status, "unavailable");
        assert!(error.windows.is_empty());
        let (_, selected) = unambiguous_kimi_config(&[modern]).await.unwrap().unwrap();
        assert_eq!(
            selected_kimi_provider(selected).unwrap().api_key.as_deref(),
            Some("modern-B")
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn kimi_raw_ratio_pools_preserve_precision_and_absent_windows() {
        let usage = parse_kimi(&json!({"usages":{
            "limit_5h":{"used_ratio":"0.0125","reset_time":"2026-09-22T18:00:00Z"},
            "limit_7d":{"used_ratio":0},
            "limit_month_total":{"used_ratio":0.4},
            "limit_month_code":{"used_ratio":null}
        },"usage":{"limit":"100","used":"99"}}));
        assert_eq!(usage.status, "ready");
        assert_eq!(usage.windows.len(), 3);
        assert_eq!(usage.windows[0].used_percent, 1.25);
        assert_eq!(usage.windows[1].used_percent, 0.0);
        assert_eq!(usage.windows[2].used_percent, 40.0);
    }

    #[test]
    fn kimi_legacy_counts_do_not_guess_missing_or_zero_denominators() {
        let usage = parse_kimi(
            &json!({"usage":{"limit":"2048","used":"214","resetTime":"2026-01-09T15:23:13.716839300Z"},"limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},"detail":{"limit":"200","used":"139"}}]}),
        );
        assert_eq!(usage.windows.len(), 2);
        assert_eq!(usage.windows[0].used_percent, 69.5);
        assert_eq!(usage.windows[1].used_percent, 214.0 / 2048.0 * 100.0);
        for body in [
            json!({}),
            json!({"usage":{"limit":0,"used":0}}),
            json!({"usage":{"limit":100}}),
            json!({"usages":{"limit_5h":{"used_ratio":"NaN"}}}),
        ] {
            let result = parse_kimi(&body);
            assert_eq!(result.status, "unavailable");
            assert!(result.windows.is_empty());
        }
    }

    #[test]
    fn opencode_percent_is_already_a_percentage_and_scope_is_explicit() {
        let usage = parse_opencode(
            &json!({"usage":{"rolling":{"status":"ok","percent":1,"resetsAt":"2026-09-22T12:30:00.000Z"},"weekly":{"status":"ok","percent":0.5},"monthly":{"status":"rate-limited","percent":100}}}),
        );
        assert_eq!(
            usage
                .windows
                .iter()
                .map(|w| w.used_percent)
                .collect::<Vec<_>>(),
            vec![1.0, 0.5, 100.0]
        );
        assert_eq!(usage.plan.as_deref(), Some("OpenCode Go"));
        assert!(usage.message.unwrap().contains("Other connected providers"));
        assert!(parse_opencode(&json!({"usage":{"rolling":{"percent":0}}}))
            .windows
            .is_empty());
        assert!(
            parse_opencode(&json!({"usage":{"rolling":{"status":"ok","percent":null}}}))
                .windows
                .is_empty()
        );
    }

    #[test]
    fn glm_supports_token_credit_and_separate_mcp_quotas() {
        let usage = parse_glm(&json!({"success":true,"code":200,"data":{"limits":[
            {"type":"TOKENS_LIMIT","unit":3,"number":5,"percentage":23,"nextResetTime":0},
            {"type":"CREDIT_LIMIT","unit":6,"number":1,"usage":200,"currentValue":50,"percentage":99,"nextResetTime":1789437600000_i64},
            {"type":"TIME_LIMIT","unit":5,"number":1,"percentage":0},
            {"type":"UNKNOWN","percentage":100},
            {"type":"TOKENS_LIMIT","percentage":null}
        ]}}));
        assert_eq!(usage.windows.len(), 3);
        assert_eq!(usage.windows[0].label, "5 hours");
        assert_eq!(usage.windows[1].used_percent, 25.0);
        assert_eq!(usage.windows[1].label, "7 days");
        assert_eq!(usage.windows[2].label, "Monthly MCP tools");
        assert!(usage.windows[0].resets_at.is_none());
        assert_eq!(
            usage.windows[1].resets_at.as_deref(),
            Some("2026-09-15T02:00:00Z")
        );
    }

    #[test]
    fn upstream_errors_and_unknown_fields_never_become_usage_or_leak_diagnostics() {
        let value = json!({"success":false,"code":401,"message":"PRIVATE_TOKEN","data":{"limits":[{"type":"TOKENS_LIMIT","percentage":0}]}});
        let usage = parse_glm(&value);
        assert_eq!(usage.status, "unavailable");
        assert!(!serde_json::to_string(&usage)
            .unwrap()
            .contains("PRIVATE_TOKEN"));
        assert!(
            parse_glm(&json!({"data":{"limits":[{"type":"TOKENS_LIMIT","percentage":null}]}}))
                .windows
                .is_empty()
        );
    }

    #[test]
    fn exact_opencode_auth_fields_ignore_downstream_and_oauth_keys() {
        assert_eq!(opencode_key(br#"{"opencode-go":{"type":"api","key":"go-key"},"opencode":{"type":"api","key":"zen-key"},"openai":{"type":"oauth","access":"PRIVATE"}}"#).as_deref(), Some("go-key"));
        assert_eq!(
            opencode_key(br#"{"opencode":{"type":"api","key":"zen-key"}}"#).as_deref(),
            Some("zen-key")
        );
        assert!(opencode_key(br#"{"opencode-go":{"type":"oauth","key":"wrong-type"},"openai":{"type":"api","key":"wrong-provider"}}"#).is_none());
        assert!(opencode_key(br#"{"opencode":{"type":"api","key":"bad\nheader"}}"#).is_none());
    }

    #[test]
    fn kimi_credentials_require_fresh_access_token_and_default_issuer_context() {
        let fixture =
            br#"{"access_token":"fresh-token","expires_at":2000,"refresh_token":"NEVER_USE"}"#;
        assert_eq!(kimi_token(fixture, 1000.0).as_deref(), Some("fresh-token"));
        assert!(kimi_token(fixture, 1980.0).is_none());
        assert!(kimi_token(br#"{"refresh_token":"NEVER_USE"}"#, 0.0).is_none());
        assert!(default_kimi_oauth(None, None, None));
        assert!(!default_kimi_oauth(Some(KIMI_GLOBAL_BASE), None, None));
        assert!(!default_kimi_oauth(
            None,
            Some("https://custom.invalid"),
            None
        ));
        for endpoint in [
            "https://api.kimi.com.evil.test/coding/v1",
            "http://api.kimi.com/coding/v1",
            "https://secret@api.kimi.com/coding/v1",
            "https://api.kimi.com/coding/v1?key=secret",
        ] {
            assert!(kimi_endpoint(Some(endpoint)).is_none());
        }
    }

    #[test]
    fn kimi_toml_selects_only_the_default_models_provider() {
        let legacy = r#"
default_model = "coding-model"
[models.coding-model]
provider = "my-kimi"
[providers.my-kimi]
type = "kimi"
base_url = "https://api.kimi.com/coding/v1"
api_key = "selected-key"
[providers.other]
type = "openai"
base_url = "https://unrelated.invalid"
api_key = "PRIVATE_UNRELATED_KEY"
"#;
        let config: KimiConfig = toml::from_str(legacy).unwrap();
        let selected = selected_kimi_provider(config).unwrap();
        assert_eq!(selected.api_key.as_deref(), Some("selected-key"));
        assert_eq!(
            kimi_endpoint(selected.base_url.as_deref()),
            Some("https://api.kimi.com/coding/v1/usages")
        );
        let modern = r#"
defaultModel = "kimi-code/k3"
[models."kimi-code/k3"]
provider = "managed:kimi-code"
[providers."managed:kimi-code"]
type = "kimi"
baseUrl = "https://api.kimi.com/coding/v1"
apiKey = ""
[providers."managed:kimi-code".oauth]
storage = "file"
key = "oauth/kimi-code"
"#;
        let config: KimiConfig = toml::from_str(modern).unwrap();
        assert_eq!(
            selected_kimi_provider(config).unwrap().oauth.unwrap().key,
            "oauth/kimi-code"
        );
        for config in [
            json!({"providers":{"managed:kimi-code":{"type":"kimi","api_key":"UNSELECTED"}}}),
            json!({"default_model":"other","models":{"other":{"provider":"missing"}},"providers":{}}),
            json!({"default_model":"other","models":{"other":{"provider":"openai"}},"providers":{"openai":{"type":"openai","api_key":"WRONG_PROVIDER"}}}),
        ] {
            let result = selected_kimi_provider(serde_json::from_value(config).unwrap());
            let error = result.err().unwrap();
            assert!(error.windows.is_empty());
            let serialized = serde_json::to_string(&error).unwrap();
            assert!(!serialized.contains("UNSELECTED") && !serialized.contains("WRONG_PROVIDER"));
        }
    }

    #[tokio::test]
    async fn kimi_config_uses_toml_before_legacy_json_without_account_fallback_on_error() {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-kimi-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        assert!(read_kimi_config(&directory).await.unwrap().is_none());
        let json_config = json!({"default_model":"model","models":{"model":{"provider":"kimi"}},"providers":{"kimi":{"type":"kimi","base_url":KIMI_BASE,"api_key":"fixture-key"}}});
        std::fs::write(directory.join("config.json"), json_config.to_string()).unwrap();
        let config = read_kimi_config(&directory).await.unwrap().unwrap();
        assert_eq!(
            selected_kimi_provider(config).unwrap().api_key.as_deref(),
            Some("fixture-key")
        );
        std::fs::write(directory.join("config.toml"), "INVALID PRIVATE_DIAGNOSTIC").unwrap();
        let error = read_kimi_config(&directory).await.err().unwrap();
        assert!(!serde_json::to_string(&error)
            .unwrap()
            .contains("PRIVATE_DIAGNOSTIC"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn credential_reader_is_bounded_and_read_only() {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("auth.json");
        assert!(credential_bytes(&path).await.unwrap().is_none());
        std::fs::write(&path, b"{}\n").unwrap();
        assert_eq!(credential_bytes(&path).await.unwrap().unwrap(), b"{}\n");
        assert_eq!(std::fs::read(&path).unwrap(), b"{}\n");
        std::fs::write(&path, vec![b' '; CREDENTIAL_LIMIT as usize + 1]).unwrap();
        assert!(credential_bytes(&path).await.is_err());
        assert!(credential_bytes(&directory).await.is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn timestamps_are_utc_and_handle_leap_centuries_and_bounds() {
        assert_eq!(epoch_iso(0).as_deref(), Some("1970-01-01T00:00:00Z"));
        assert_eq!(
            epoch_iso(951_782_400).as_deref(),
            Some("2000-02-29T00:00:00Z")
        );
        assert_eq!(
            epoch_iso(4_107_542_400).as_deref(),
            Some("2100-03-01T00:00:00Z")
        );
        assert_eq!(
            epoch_iso(253_402_300_799).as_deref(),
            Some("9999-12-31T23:59:59Z")
        );
        assert!(epoch_iso(-1).is_none());
        assert!(epoch_iso(i64::MAX).is_none());
        assert!(reset(&json!("PRIVATE_TOKEN")).is_none());
    }

    #[test]
    fn antigravity_usage_refuses_custom_provider_gemini_dir() {
        let env = |name: &str, value: &str| vec![(name.to_string(), value.to_string())];
        assert!(has_custom_antigravity_gemini_dir(&env("GEMINI_DIR", "/custom")));
        assert!(has_custom_antigravity_gemini_dir(&env("gemini_dir", "/custom")));
        assert!(has_custom_antigravity_gemini_dir(&env("Antigravity_Gemini_Dir", "/custom")));
        assert!(!has_custom_antigravity_gemini_dir(&env("GEMINI_DIR", "  ")));
        assert!(!has_custom_antigravity_gemini_dir(&env("ANTIGRAVITY_GEMINI_DIR", "")));
        assert!(!has_custom_antigravity_gemini_dir(&env("HTTP_PROXY", "http://localhost:8080")));
        assert!(!has_custom_antigravity_gemini_dir(&[]));
    }

    #[test]
    fn antigravity_usage_guards_provider_settings_credentials_and_prefers_agy_only() {
        assert!(!has_explicit_antigravity_credentials(false, &[]));
        assert!(has_explicit_antigravity_credentials(true, &[]));
        assert!(has_explicit_antigravity_credentials(
            false,
            &[(
                "ANTIGRAVITY_OAUTH_CREDENTIALS_JSON".into(),
                "{}".into()
            )]
        ));
        assert!(!has_explicit_antigravity_credentials(
            false,
            &[("HTTP_PROXY".into(), "http://localhost:8080".into())]
        ));

        let custom_agy = PathBuf::from("/opt/custom/agy");
        let fallback_agy = PathBuf::from("/usr/local/bin/agy");
        let acp_server = PathBuf::from("/opt/antigravity/agy_acp_server.par");
        let windows_agy = PathBuf::from(if cfg!(windows) {
            r"C:\Tools\AGY.EXE"
        } else {
            "/tools/AGY.EXE"
        });
        let windows_acp = PathBuf::from(if cfg!(windows) {
            r"C:\Tools\agy_acp_server.exe"
        } else {
            "/tools/agy_acp_server.exe"
        });

        assert_eq!(
            select_antigravity_cli(Some(custom_agy.clone()), || Some(fallback_agy.clone())),
            Some(custom_agy)
        );
        assert_eq!(
            select_antigravity_cli(Some(windows_agy.clone()), || Some(fallback_agy.clone())),
            Some(windows_agy)
        );
        assert_eq!(
            select_antigravity_cli(Some(acp_server), || Some(fallback_agy.clone())),
            Some(fallback_agy.clone())
        );
        assert_eq!(
            select_antigravity_cli(Some(windows_acp), || None),
            None
        );
        assert_eq!(
            select_antigravity_cli(None, || Some(fallback_agy.clone())),
            Some(fallback_agy)
        );
    }

    #[test]
    fn antigravity_version_gate_rejects_older_and_ambiguous_versions() {
        for version in ["1.1.11", "1.2.2", "2.0.0", "1.1.11\n"] {
            assert!(
                antigravity_version_supported(version.as_bytes()),
                "{version}"
            );
        }
        for version in [
            "1.0.6",
            "1.1.10",
            "1.2.2-preview",
            "1.2.2.3",
            "+1.2.2",
            "",
            "unknown",
            "agy 1.2.2",
        ] {
            assert!(
                !antigravity_version_supported(version.as_bytes()),
                "{version}"
            );
        }
    }

    fn antigravity_fixture() -> Value {
        json!({"status":"SUCCESS","num_turns":0,"usage":{"total_tokens":0},"command":{"name":"usage","data":{"groups":[
            {"name":"Gemini Models","buckets":[{"id":"gemini-5h","remaining_fraction":0.95,"reset_time":"2026-09-23T03:48:04Z"},{"id":"gemini-weekly","remaining_fraction":0.86}]},
            {"name":"Claude and GPT models","buckets":[{"window":"5h","remaining_fraction":1.0},{"window":"weekly","remaining_fraction":0.89},{"window":"monthly","disabled":true,"remaining_fraction":0.0},{"window":"monthly","remaining_fraction":null}]}
        ]}}})
    }

    #[test]
    fn antigravity_uses_native_remaining_fractions_and_skips_unavailable_buckets() {
        let result = parse_antigravity(&antigravity_fixture());
        assert_eq!(result.status, "ready");
        assert_eq!(result.windows.len(), 4);
        assert!((result.windows[0].used_percent - 5.0).abs() < 0.0001);
        assert_eq!(result.windows[2].used_percent, 0.0);
        for replacement in [json!("ERROR"), json!("PENDING"), json!("success")] {
            let mut fixture = antigravity_fixture();
            fixture["status"] = replacement;
            assert_eq!(parse_antigravity(&fixture).status, "unavailable");
        }
        let mut fixture = antigravity_fixture();
        fixture["command"]["name"] = json!("models");
        assert!(parse_antigravity(&fixture).windows.is_empty());
        let mut fixture = antigravity_fixture();
        fixture["usage"]["total_tokens"] = json!(100);
        assert!(parse_antigravity(&fixture).windows.is_empty());
    }

    #[cfg(unix)]
    fn agy_script(directory: &Path, version: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join("agy");
        std::fs::write(&path, format!("#!/bin/sh\n[ \"${{AGY_CLI_DISABLE_AUTO_UPDATE:-}}\" = 'true' ] || exit 9\nif [ \"$1\" = '--version' ]; then printf '%s' '{version}'; exit 0; fi\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_old_cli_never_gets_a_prompt_and_new_cli_uses_exact_report_command() {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-agy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let path = agy_script(&directory, "1.0.6", "touch prompt-was-invoked; exit 7");
        assert_eq!(
            antigravity_report(&path, &directory, Duration::from_secs(1)).status,
            "unsupported"
        );
        assert!(!directory.join("prompt-was-invoked").exists());
        let body = format!("[ \"$*\" = '-p /usage --output-format json --print-timeout 12s' ] || exit 7\n[ -z \"${{ANTIGRAVITY_OAUTH_CREDENTIALS_JSON+x}}\" ] || exit 8\ncat <<'REPORT'\n{}\nREPORT", antigravity_fixture());
        let path = agy_script(&directory, "1.1.11", &body);
        assert_eq!(
            antigravity_report(&path, &directory, Duration::from_secs(1)).status,
            "ready"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_report_timeout_output_limit_and_stderr_are_bounded() {
        let directory =
            std::env::temp_dir().join(format!("pandacode-usage-agy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        for body in [
            "printf PRIVATE_DIAGNOSTIC >&2; exit 7",
            "/usr/bin/head -c 300000 /dev/zero",
            "exec /bin/sleep 10",
        ] {
            let started_file = directory.join("report-started");
            let path = agy_script(
                &directory,
                "1.1.11",
                &format!("printf ran > report-started\n{body}"),
            );
            let started = std::time::Instant::now();
            // A busy machine can take over 100 ms to start the script.
            let result = antigravity_report(&path, &directory, Duration::from_secs(1));
            assert!(
                started_file.exists(),
                "The report must run after the version check"
            );
            assert_eq!(result.status, "unavailable");
            assert!(!serde_json::to_string(&result)
                .unwrap()
                .contains("PRIVATE_DIAGNOSTIC"));
            // Includes the separate three-second version check and process
            // startup. Still fails if the ten-second fixture is not killed.
            assert!(started.elapsed() < Duration::from_secs(5));
            std::fs::remove_file(started_file).unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn opencode_test_db(rows: &str) -> (PathBuf, PathBuf) {
        let directory = std::env::temp_dir().join(format!("pandacode-opencode-db-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let db = directory.join("opencode.db");
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection
            .execute_batch(&format!(
                "CREATE TABLE credential (id TEXT, integration_id TEXT, label TEXT, value TEXT, active INTEGER, time_updated INTEGER); {rows}"
            ))
            .unwrap();
        (directory, db)
    }

    #[test]
    fn opencode_2_database_credentials_supply_the_go_key() {
        let (directory, db) = opencode_test_db(r#"
            INSERT INTO credential VALUES ('a', 'opencode', 'Default', '{"type":"oauth","access":"PRIVATE"}', 1, 1);
            INSERT INTO credential VALUES ('b', 'opencode-go', 'OpenCode Go', '{"type":"key","key":"go-db-key","extra":"PRIVATE"}', 1, 2);
            INSERT INTO credential VALUES ('c', 'openai', 'Other', '{"type":"key","key":"unrelated"}', 1, 3);
            INSERT INTO credential VALUES ('d', 'opencode-go', 'Off', '{"type":"key","key":"inactive"}', 0, 4);
        "#);
        let auth = opencode_db_auth(&db).unwrap();
        assert_eq!(opencode_usage_key(Some(&auth), None).unwrap().as_deref(), Some("go-db-key"));
        let text = String::from_utf8(auth).unwrap();
        for absent in ["unrelated", "inactive", "PRIVATE"] {
            assert!(!text.contains(absent), "{absent}");
        }
        assert!(opencode_db_auth(&directory.join("missing.db")).is_none());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn opencode_2_malformed_rows_fail_closed_without_an_older_key() {
        for bad in ["not json", "[1,2]", "7", r#"{"type":"key"}"#, r#"{"type":"key","key":9}"#] {
            let (directory, db) = opencode_test_db(&format!(
                r#"INSERT INTO credential VALUES ('a', 'opencode-go', '', '{{"type":"key","key":"older"}}', 1, 1);
                   INSERT INTO credential VALUES ('b', 'opencode-go', '', '{bad}', 1, 2);"#
            ));
            let auth = opencode_db_auth(&db).unwrap();
            assert!(opencode_usage_key(Some(&auth), Some("env".into())).is_err(), "{bad}");
            let _ = std::fs::remove_dir_all(&directory);
        }
    }

    #[test]
    fn opencode_2_database_rejects_oversized_values_foreign_files_and_links() {
        let huge = "x".repeat(CREDENTIAL_LIMIT as usize + 1);
        let (directory, db) = opencode_test_db(&format!(
            "INSERT INTO credential VALUES ('a', 'opencode-go', '', '{huge}', 1, 1);"
        ));
        assert!(opencode_db_auth(&db).is_none());
        let garbage = directory.join("garbage.db");
        std::fs::write(&garbage, b"this is not a database").unwrap();
        assert!(opencode_db_auth(&garbage).is_none());
        // An older database with no credential table.
        let other = directory.join("other.db");
        rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE t (a);").unwrap();
        assert!(opencode_db_auth(&other).is_none());
        #[cfg(unix)]
        {
            let (outside, target) = opencode_test_db(
                r#"INSERT INTO credential VALUES ('a', 'opencode-go', '', '{"type":"key","key":"linked"}', 1, 1);"#,
            );
            let link = directory.join("link.db");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(opencode_db_auth(&target).is_some());
            assert!(opencode_db_auth(&link).is_none());
            let _ = std::fs::remove_dir_all(&outside);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// A recorded Z.AI reset-inventory payload: the five-hour group has three
    /// available entries (an undated one counts but never displaces the
    /// earliest dated one, an unavailable one counts for nothing) and the
    /// weekly group names its record id as a digit string.
    #[test]
    fn glm_reset_inventory_reads_counts_earliest_expiry_and_record_ids() {
        let usage = parse_glm_resets(&json!({
            "success": true, "code": 200,
            "data": {
                "fiveHourResets": [
                    {"recordId": 101, "available": true, "expireTime": "2026-12-08 04:00:00"},
                    {"recordId": 102, "available": false, "expireTime": "2026-12-01 00:00:00"},
                    {"recordId": 103, "available": true, "expireTime": "2026-12-06 23:00:00"},
                    {"recordId": 104, "available": true}
                ],
                "weekResets": [
                    {"recordId": "207", "available": true, "expireTime": "2026-12-14 00:00:00"}
                ]
            }
        }));
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0].window, "5 hours");
        assert_eq!(usage[0].available, 3);
        assert_eq!(usage[0].id, "103");
        assert_eq!(usage[0].expires_at.as_deref(), Some("2026-12-06T15:00:00Z"));
        assert_eq!(usage[1].window, "7 days");
        assert_eq!(usage[1].available, 1);
        assert_eq!(usage[1].id, "207");
        assert_eq!(usage[1].expires_at.as_deref(), Some("2026-12-13T16:00:00Z"));
    }

    #[test]
    fn glm_reset_failures_and_garbage_leave_the_quota_card_untouched() {
        // A business refusal, wrong shapes and unavailable entries are no
        // inventory — and none of the upstream text survives anywhere.
        for body in [
            json!({"success": false, "code": 200, "msg": "PRIVATE_REFUSAL"}),
            json!({}),
            json!(null),
            json!({"success": true, "data": {"fiveHourResets": "soon"}}),
            json!({"success": true, "data": {"fiveHourResets": [
                {"recordId": "not-a-number", "available": true},
                {"recordId": 7, "available": null},
                {"recordId": 8, "available": 1}
            ]}}),
        ] {
            let resets = parse_glm_resets(&body);
            assert!(resets.is_empty(), "case: {body}");
            assert!(
                !serde_json::to_string(&resets).unwrap().contains("PRIVATE_REFUSAL"),
                "case: {body}"
            );
        }
        let mut ready = parse_glm(&json!({"success": true, "data": {"limits": [
            {"type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 40}
        ]}}));
        assert_eq!(ready.status, "ready");
        assert_eq!(ready.windows.len(), 1);
        // A failed read changes nothing at all.
        attach_glm_resets(&mut ready, Err(()));
        assert_eq!(ready.status, "ready");
        assert_eq!(ready.windows.len(), 1);
        assert!(ready.resets.is_empty());
        // A usable read adds exactly the resets, beside the untouched windows.
        attach_glm_resets(
            &mut ready,
            Ok(parse_glm_resets(&json!({"success": true, "data": {
                "fiveHourResets": [{"recordId": 5, "available": true, "expireTime": "2026-12-08 04:00:00"}]
            }}))),
        );
        assert_eq!(ready.resets.len(), 1);
        assert_eq!(ready.resets[0].window, "5 hours");
        assert_eq!(ready.windows.len(), 1);
        assert_eq!(ready.status, "ready");
        // A card that did not succeed never gains resets to spend.
        let mut failed = parse_glm(&json!({"success": false}));
        assert_eq!(failed.status, "unavailable");
        attach_glm_resets(
            &mut failed,
            Ok(vec![UsageReset {
                window: "5 hours".into(),
                available: 1,
                expires_at: None,
                id: "5".into(),
            }]),
        );
        assert!(failed.resets.is_empty());
    }

    #[test]
    fn glm_spend_maps_the_window_to_a_reset_type_and_refuses_foreign_ids() {
        assert_eq!(glm_reset_type("5 hours"), Some("FIVE_HOUR"));
        assert_eq!(glm_reset_type("7 days"), Some("WEEK"));
        for foreign in ["Monthly MCP tools", "5 Hours", "", "weekly"] {
            assert_eq!(glm_reset_type(foreign), None, "{foreign}");
        }
        assert_eq!(glm_record_for_spend("101"), Ok(101));
        assert_eq!(glm_record_for_spend(" 101 "), Ok(101));
        for refused in ["", " ", "abc", "10.0", "0", "-5", "9223372036854775808", "101; drop"] {
            assert!(glm_record_for_spend(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn zai_biz_auth_sends_bearer_then_the_raw_key_and_stops() {
        assert_eq!(zai_auth_header(0, "key-A"), Some("Bearer key-A".into()));
        assert_eq!(zai_auth_header(1, "key-A"), Some("key-A".into()));
        assert_eq!(zai_auth_header(2, "key-A"), None);
        assert_eq!(zai_auth_header(255, "key-A"), None);
    }

    #[test]
    fn glm_stamps_are_utc_plus_eight_and_convert_to_utc_iso() {
        assert_eq!(
            glm_stamp_seconds("2026-12-08 04:00:00")
                .and_then(epoch_iso)
                .as_deref(),
            Some("2026-12-07T20:00:00Z")
        );
        for malformed in [
            "",
            "2026-12-08T04:00:00",
            "2026-12-08 04:00",
            "2026/12/08 04:00:00",
            "2026-13-08 04:00:00",
            "2026-12-32 04:00:00",
            "2026-12-08 24:00:00",
            "2026-12-08 04:60:00",
            "2026-12-08 04:00:60",
            "abcd-12-08 04:00:00",
        ] {
            assert!(glm_stamp_seconds(malformed).is_none(), "{malformed}");
        }
    }

    #[test]
    fn glm_business_messages_are_bounded_scrubbed_and_never_empty() {
        let key = "secret-key-material";
        assert_eq!(glm_business_message(Some("plan declined"), key), "plan declined");
        let with_key = format!("bad key {key}!");
        assert_eq!(glm_business_message(Some(with_key.as_str()), key), "bad key …!");
        assert_eq!(glm_business_message(Some("a\nb"), key), "ab");
        assert_eq!(glm_business_message(Some("12345"), "12345"), "…");
        assert_eq!(glm_business_message(Some("   "), key), "Z.AI could not spend this reset.");
        assert_eq!(glm_business_message(None, key), "Z.AI could not spend this reset.");
        let long = "x".repeat(400);
        assert_eq!(glm_business_message(Some(long.as_str()), key).chars().count(), 160);
    }
}
