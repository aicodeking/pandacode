//! Channels connect a bot to where the user already talks: a local web page,
//! Telegram, Slack, Discord and WhatsApp. Each enabled channel runs one connection
//! loop. Senders must be paired before they can drive the bot; secrets stay in the
//! OS secure store.

pub(crate) mod bridge;
pub(crate) mod discord;
pub(crate) mod http;
pub(crate) mod slack;
pub(crate) mod telegram;
pub(crate) mod web;
pub(crate) mod whatsapp;

use super::{gateway, secrets};
use crate::{storage::Store, AppState, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{Emitter, Manager, State};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub bot_id: String,
    pub kind: String,
    pub label: String,
    /// Non-secret settings, such as a Slack respond mode or a WhatsApp phone number ID.
    pub config: Value,
    pub enabled: bool,
    pub status: String,
    /// Which secrets are saved, never their values. Recorded when saved, so listing never touches the keychain.
    pub secrets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PublicUrl {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub url: String,
    pub default: bool,
}

fn public_url(value: &str) -> Result<(String, String)> {
    let url = value.trim().trim_end_matches('/');
    let parsed = tauri::Url::parse(url).map_err(|_| "Paste the full address, starting with https://")?;
    let has_path = url.split_once("://").is_some_and(|(_, rest)| rest.split(['?', '#']).next().unwrap_or_default().contains(['/', '\\']));
    if parsed.scheme() != "https" || parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some() || parsed.fragment().is_some() || has_path || !matches!(parsed.path(), "" | "/") {
        return Err("Use the https:// address your tunnel or Tailscale shows, without a path or query.".into());
    }
    Ok((url.to_owned(), parsed.host_str().unwrap().trim_end_matches('.').to_ascii_lowercase()))
}

/// The longest address label kept, in characters: it is shown in the guide and on the phone.
const MAX_PUBLIC_URL_LABEL: usize = 120;

fn public_url_kind(kind: &str) -> bool {
    matches!(kind, "tailscale" | "cloudflared" | "ngrok" | "custom")
}

pub(crate) fn public_urls(config: &Value) -> Vec<PublicUrl> {
    let mut urls = Vec::new();
    let mut hosts = std::collections::HashSet::new();
    if let Some(entries) = config["publicUrls"].as_array() {
        for entry in entries {
            let Some(value) = entry.as_object().and_then(|entry| entry.get("url")).and_then(Value::as_str) else { continue };
            let Ok((url, host)) = public_url(value) else { continue };
            if !hosts.insert(host.clone()) {
                continue;
            }
            urls.push(PublicUrl {
                id: entry["id"].as_str().unwrap_or(&host).to_owned(),
                kind: entry["kind"].as_str().filter(|kind| public_url_kind(kind)).unwrap_or("custom").to_owned(),
                label: entry["label"].as_str().unwrap_or(&host).chars().take(MAX_PUBLIC_URL_LABEL).collect(),
                url,
                default: entry["default"].as_bool().unwrap_or(false),
            });
        }
    }
    if urls.is_empty() {
        if let Some((url, host)) = config["publicUrl"].as_str().and_then(|value| public_url(value).ok()) {
            urls.push(PublicUrl { id: host.clone(), kind: "custom".into(), label: host, url, default: true });
        }
    }
    urls
}

#[cfg(test)]
pub(crate) fn default_public_url(config: &Value) -> Option<PublicUrl> {
    let urls = public_urls(config);
    urls.iter().find(|url| url.default).or_else(|| urls.first()).cloned()
}

fn validate_public_urls(value: &Value) -> Result<Vec<PublicUrl>> {
    let entries = value.as_array().ok_or("Send addresses as an array.")?;
    if entries.len() > 10 {
        return Err("Save at most 10 addresses.".into());
    }
    let mut urls = Vec::new();
    let mut hosts = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    let mut defaults = 0;
    for entry in entries {
        let entry = entry.as_object().ok_or("Send each address as an object.")?;
        let value = entry.get("url").and_then(Value::as_str).filter(|url| !url.trim().is_empty()).ok_or("Paste the full address, starting with https://")?;
        let (url, host) = public_url(value)?;
        if !hosts.insert(host.clone()) {
            return Err("That address is already saved.".into());
        }
        let text = |name: &str| -> Result<Option<&str>> { entry.get(name).map(|value| value.as_str().ok_or_else(|| format!("{name} must be text."))).transpose() };
        let id = text("id")?.unwrap_or(&host);
        if id.is_empty() || id.chars().count() > 64 || !ids.insert(id.to_owned()) {
            return Err("Each address needs a unique ID of at most 64 characters.".into());
        }
        let kind = text("kind")?.unwrap_or("custom");
        if !public_url_kind(kind) {
            return Err("Choose tailscale, cloudflared, ngrok or custom.".into());
        }
        let default = entry.get("default").map(|value| value.as_bool().ok_or("Default is on or off.")).transpose()?.unwrap_or(false);
        defaults += usize::from(default);
        if defaults > 1 {
            return Err("Only one address can be the default.".into());
        }
        let label = text("label")?.unwrap_or(&host);
        if label.chars().count() > MAX_PUBLIC_URL_LABEL {
            return Err(format!("Keep each label to at most {MAX_PUBLIC_URL_LABEL} characters."));
        }
        urls.push(PublicUrl { id: id.to_owned(), kind: kind.to_owned(), label: label.to_owned(), url, default });
    }
    if defaults == 0 {
        if let Some(first) = urls.first_mut() {
            first.default = true;
        }
    }
    Ok(urls)
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub channel_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub status: String,
    pub code: String,
    pub created_at: i64,
}

/// Who the channel connects as, found by checking its credentials.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub name: String,
    /// Where to open the bot (t.me, wa.me, the Slack workspace).
    pub link: Option<String>,
    /// Discord: the link that adds the bot to a server.
    pub invite: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ChannelInput {
    pub kind: String,
    pub label: String,
    pub config: Value,
    /// Secrets to save, by name (token, app_token, signing_secret, access_token).
    pub secrets: HashMap<String, String>,
}

/// How a channel's messages arrive, which is what makes a kind pluggable: the
/// transport decides whether a connection loop runs or the shared HTTP server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transport {
    /// A page on this computer that the shared HTTP server serves (`web`).
    Page,
    /// A long-poll loop that dials out (`telegram`).
    Poll,
    /// A socket the service and this app keep open (`slack`, `discord`).
    Socket,
    /// The shared HTTP server receives a POST from the service (`whatsapp`).
    Webhook,
}

/// Everything that differs between channel kinds, in one place.
///
/// To add a kind: write its transport module, then add one entry to [`KINDS`].
/// Nothing else in this file should need to learn its name.
pub(crate) struct Kind {
    pub id: &'static str,
    /// How the kind's setup guide is labelled in the app.
    #[allow(dead_code)]
    pub label: &'static str,
    /// Transport, which decides whether `start` runs a loop or the shared server answers.
    pub transport: Transport,
    /// Secret names this kind cannot be saved without.
    pub secrets: &'static [&'static str],
    /// Longest reply this kind accepts before it is split.
    pub limit: usize,
    /// Discord addresses a direct message as `dm:<id>`; everything else as the raw thread.
    pub direct_thread_prefix: Option<&'static str>,
    /// The status shown while the kind waits for someone to call it.
    pub status_when_idle: &'static str,
    /// Catches pasted-in-the-wrong-box credentials before any network call.
    pub check: fn(&ChannelInput) -> Result<()>,
    /// Per-kind `config` defaults set at creation (the WhatsApp verify token).
    pub prepare: fn(&mut Value) -> Result<()>,
}

fn no_check(_: &ChannelInput) -> Result<()> {
    Ok(())
}

fn no_prepare(_: &mut Value) -> Result<()> {
    Ok(())
}

fn check_telegram(input: &ChannelInput) -> Result<()> {
    let token = input.secret("token");
    let valid = token.split_once(':').is_some_and(|(id, rest)| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && rest.len() >= 30);
    if !valid {
        return Err("That doesn't look like a Telegram bot token. It looks like 123456789:AAE… — copy the whole line BotFather sent.".into());
    }
    Ok(())
}

fn check_slack(input: &ChannelInput) -> Result<()> {
    let (bot, app) = (input.secret("token"), input.secret("app_token"));
    if bot.starts_with("xapp-") && app.starts_with("xoxb-") {
        return Err("The two Slack tokens are swapped: the bot token starts with xoxb-, the app-level token with xapp-.".into());
    }
    if !bot.starts_with("xoxb-") {
        return Err("The bot token starts with xoxb-. Find it under OAuth & Permissions → Bot User OAuth Token (install the app first).".into());
    }
    if !app.starts_with("xapp-") {
        return Err("The app-level token starts with xapp-. Create it under Basic Information → App-Level Tokens with the connections:write scope.".into());
    }
    Ok(())
}

fn check_discord(input: &ChannelInput) -> Result<()> {
    let token = input.secret("token");
    if token.split('.').count() != 3 || token.len() < 50 {
        return Err("That doesn't look like a Discord bot token. In the Developer Portal open Bot → Reset Token and copy the whole value. (The Client Secret and Public Key are different values.)".into());
    }
    Ok(())
}

fn check_whatsapp(input: &ChannelInput) -> Result<()> {
    if !input.config["phoneNumberId"].as_str().is_some_and(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())) {
        return Err("Enter the phone number ID (digits only) from WhatsApp → API Setup. It is not the phone number itself.".into());
    }
    Ok(())
}

/// The verify token only proves to Meta that the webhook is ours, so it is generated here.
fn prepare_whatsapp(config: &mut Value) -> Result<()> {
    config["verifyToken"] = json!(format!("pandacode-{}", &uuid::Uuid::new_v4().simple().to_string()[..16]));
    if config["phoneNumberId"].as_str().is_none_or(|id| id.trim().is_empty() || !id.chars().all(|c| c.is_ascii_digit())) {
        return Err("Enter the WhatsApp phone number ID from Meta's API setup page.".into());
    }
    Ok(())
}

/// Every channel kind, in the order the app lists them.
pub(crate) const KINDS: &[Kind] = &[
    Kind { id: "web", label: "Web chat", transport: Transport::Page, secrets: &[], limit: 20_000, direct_thread_prefix: None, status_when_idle: "Ready on this computer", check: no_check, prepare: no_prepare },
    Kind { id: "telegram", label: "Telegram", transport: Transport::Poll, secrets: &["token"], limit: 4000, direct_thread_prefix: None, status_when_idle: "", check: check_telegram, prepare: no_prepare },
    Kind { id: "slack", label: "Slack", transport: Transport::Socket, secrets: &["token", "app_token"], limit: 3500, direct_thread_prefix: None, status_when_idle: "", check: check_slack, prepare: no_prepare },
    Kind { id: "discord", label: "Discord", transport: Transport::Socket, secrets: &["token"], limit: 1900, direct_thread_prefix: Some("dm:"), status_when_idle: "", check: check_discord, prepare: no_prepare },
    Kind { id: "whatsapp", label: "WhatsApp", transport: Transport::Webhook, secrets: &["access_token", "signing_secret"], limit: 4000, direct_thread_prefix: None, status_when_idle: "Waiting for webhook calls", check: check_whatsapp, prepare: prepare_whatsapp },
    // One connector for every platform PandaCode does not speak natively: an adapter the
    // user already runs (signal-cli, a Mattermost bot, an ntfy subscriber) normalizes to the
    // bridge contract. Its token is minted at creation, like web chat's.
    Kind { id: "bridge", label: "Bridge", transport: Transport::Webhook, secrets: &[], limit: 20_000, direct_thread_prefix: None, status_when_idle: "Waiting for your bridge", check: no_check, prepare: no_prepare },
];

/// The kind with this id, or `None` for anything not registered.
pub(crate) fn kind(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|kind| kind.id == id)
}

/// The sentence shown when an unknown kind is submitted. It is kept as one literal so the
/// wording stays byte-identical to what the app and its tests expect; the registry still
/// decides which kinds are valid.
fn choose_channel() -> String {
    "Choose web, Telegram, Slack, Discord or WhatsApp.".to_owned()
}

/// Message size limits, so long replies are split instead of rejected.
pub(crate) fn limit(id: &str) -> usize {
    kind(id).map_or(20_000, |kind| kind.limit)
}

impl ChannelInput {
    /// One secret from the submitted form, trimmed; empty when absent.
    fn secret(&self, name: &str) -> &str {
        self.secrets.get(name).map(|value| value.trim()).unwrap_or_default()
    }
}

/// Splits text at paragraph, line or word boundaries to fit `limit` characters.
pub(crate) fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while rest.chars().count() > limit {
        let cut = rest.char_indices().nth(limit).map_or(rest.len(), |(i, _)| i);
        let window = &rest[..cut];
        let split = window.rfind("\n\n").or_else(|| window.rfind('\n')).or_else(|| window.rfind(' ')).filter(|i| *i > limit / 3).unwrap_or(cut);
        out.push(rest[..split].trim().to_owned());
        rest = rest[split..].trim_start();
    }
    if !rest.is_empty() {
        out.push(rest.to_owned());
    }
    out
}

/// Catches pasted-in-the-wrong-box and truncated tokens before any network call.
pub(crate) fn check_format(input: &ChannelInput) -> Result<()> {
    match kind(&input.kind) {
        Some(kind) => (kind.check)(input),
        None => Err(choose_channel()),
    }
}

/// Checks credentials with the service itself. Web chat has nothing to check.
pub(crate) async fn verify(input: &ChannelInput) -> Result<Identity> {
    check_format(input)?;
    let result = match input.kind.as_str() {
        // The transports are async, so the one call that differs per kind stays here
        // beside the registry: `Kind` carries what can be a plain fn pointer.
        "telegram" => telegram::verify(input.secret("token")).await,
        "slack" => slack::verify(input.secret("token"), input.secret("app_token")).await,
        "discord" => discord::verify(input.secret("token")).await,
        "whatsapp" => whatsapp::verify(input.config["phoneNumberId"].as_str().unwrap_or_default(), input.secret("access_token")).await,
        "web" => Ok(Identity { name: "Web chat on this computer".into(), ..Default::default() }),
        // A bridge has no remote service to check: its token is ours, and the adapter it
        // talks to is the user's own.
        "bridge" => Ok(Identity { name: "Bridge adapter".into(), ..Default::default() }),
        _ => Err(choose_channel()),
    };
    result.map_err(|error| error.trim_start_matches("auth:").to_owned())
}

const COLUMNS: &str = "id,bot_id,kind,label,config,enabled,status,secret_names";
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Channel> {
    let secrets = serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default();
    Ok(Channel { id: r.get(0)?, bot_id: r.get(1)?, kind: r.get(2)?, label: r.get(3)?, config: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or(json!({})), enabled: r.get(5)?, status: r.get(6)?, secrets })
}

/// The web chat's access token. It guards a page on this computer only, like the
/// conversations in the same database, so it lives there rather than in the keychain,
/// where an access prompt after an app update would break every open link.
pub(crate) fn web_token(store: &Store, channel_id: &str) -> Option<String> {
    store.db.query_row("SELECT web_token FROM bot_channels WHERE id=?1 AND kind='web'", [channel_id], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

pub(crate) fn list(store: &Store, bot_id: &str) -> Result<Vec<Channel>> {
    let mut statement = store.db.prepare(&format!("SELECT {COLUMNS} FROM bot_channels WHERE bot_id=?1 ORDER BY created_at")).map_err(|e| e.to_string())?;
    let rows = statement.query_map([bot_id], row).map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn get(store: &Store, id: &str) -> Result<Channel> {
    store
        .db
        .query_row(&format!("SELECT {COLUMNS} FROM bot_channels WHERE id=?1"), [id], row)
        .optional()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "This channel no longer exists.".into())
}

pub(crate) fn kind_of(store: &Store, id: &str) -> Option<String> {
    store.db.query_row("SELECT kind FROM bot_channels WHERE id=?1", [id], |r| r.get(0)).ok()
}

pub(crate) fn add(store: &Store, bot_id: &str, input: &ChannelInput) -> Result<Channel> {
    super::get(store, bot_id)?;
    let kind = kind(&input.kind).ok_or_else(choose_channel)?;
    let mut config = if input.config.is_object() { input.config.clone() } else { json!({}) };
    (kind.prepare)(&mut config)?;
    for name in kind.secrets {
        if input.secrets.get(*name).is_none_or(|value| value.trim().is_empty()) {
            return Err(format!("Enter the {} for this channel.", name.replace('_', " ")));
        }
    }
    let id = crate::storage::id();
    let mut saved = Vec::new();
    for (name, value) in &input.secrets {
        if !secrets::NAMES.contains(&name.as_str()) {
            return Err("Unknown secret name.".into());
        }
        if !value.trim().is_empty() {
            secrets::set(&id, name, value)?;
            saved.push(name.clone());
        }
    }
    // A bridge token is minted here unless the caller supplied one (a headless import does),
    // and never listed back: only the setup action returns it.
    if input.kind == "bridge" && !saved.iter().any(|name| name == "token") {
        secrets::set(&id, "token", &bridge::new_token())?;
        saved.push("token".into());
    }
    saved.sort();
    let token = (input.kind == "web").then(web::new_token);
    let label = input.label.trim().chars().take(60).collect::<String>();
    store
        .db
        .execute(
            "INSERT INTO bot_channels(id,bot_id,kind,label,config,secret_names,web_token,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, bot_id, input.kind, label, config.to_string(), json!(saved).to_string(), token, crate::storage::now()],
        )
        .map_err(|e| e.to_string())?;
    web::channels_changed();
    super::log(store, bot_id, "channel", &format!("Added a {} channel", input.kind), json!({"channelId": id}))?;
    get(store, &id)
}

pub(crate) fn set_status(store: &Store, id: &str, status: &str) {
    let _ = store.db.execute("UPDATE bot_channels SET status=?2 WHERE id=?1", params![id, status.chars().take(200).collect::<String>()]);
}

pub(crate) fn pairings(store: &Store, bot_id: &str) -> Result<Vec<Pairing>> {
    let mut statement = store
        .db
        .prepare("SELECT p.channel_id,p.sender_id,p.sender_name,p.status,p.code,p.created_at FROM bot_pairings p JOIN bot_channels c ON c.id=p.channel_id WHERE c.bot_id=?1 ORDER BY p.created_at DESC")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([bot_id], |r| Ok(Pairing { channel_id: r.get(0)?, sender_id: r.get(1)?, sender_name: r.get(2)?, status: r.get(3)?, code: r.get(4)?, created_at: r.get(5)? }))
        .map_err(|e| e.to_string())?;
    rows.collect::<rusqlite::Result<_>>().map_err(|e| e.to_string())
}

pub(crate) fn is_approved(store: &Store, channel_id: &str, sender_id: &str) -> Result<bool> {
    store
        .db
        .query_row("SELECT status='approved' FROM bot_pairings WHERE channel_id=?1 AND sender_id=?2", params![channel_id, sender_id], |r| r.get(0))
        .optional()
        .map(|found| found.unwrap_or(false))
        .map_err(|e| e.to_string())
}

fn pairing_code() -> String {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    format!("{:04}", u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) % 10_000)
}

/// Records an unknown sender as pending (once) and returns its code, or `None` if blocked.
pub(crate) fn request_pairing(store: &Store, channel_id: &str, sender_id: &str, sender_name: &str) -> Result<Option<String>> {
    let existing: Option<(String, String)> = store
        .db
        .query_row("SELECT status,code FROM bot_pairings WHERE channel_id=?1 AND sender_id=?2", params![channel_id, sender_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    match existing {
        Some((status, _)) if status == "blocked" => Ok(None),
        Some((_, code)) => Ok(Some(code)),
        None => {
            let pending: i64 = store.db.query_row("SELECT COUNT(*) FROM bot_pairings WHERE channel_id=?1 AND status='pending'", [channel_id], |r| r.get(0)).map_err(|e| e.to_string())?;
            if pending >= 20 {
                return Ok(None);
            }
            let code = pairing_code();
            store
                .db
                .execute("INSERT INTO bot_pairings(channel_id,sender_id,sender_name,status,code,created_at) VALUES(?1,?2,?3,'pending',?4,?5)", params![channel_id, sender_id, sender_name.chars().take(80).collect::<String>(), code, crate::storage::now()])
                .map_err(|e| e.to_string())?;
            Ok(Some(code))
        }
    }
}

pub(crate) fn decide_pairing(store: &Store, channel_id: &str, sender_id: &str, decision: &str) -> Result<()> {
    if !matches!(decision, "approved" | "blocked" | "removed") {
        return Err("Approve, block or remove the sender.".into());
    }
    if decision == "removed" {
        store.db.execute("DELETE FROM bot_pairings WHERE channel_id=?1 AND sender_id=?2", params![channel_id, sender_id]).map_err(|e| e.to_string())?;
    } else {
        store.db.execute("UPDATE bot_pairings SET status=?3 WHERE channel_id=?1 AND sender_id=?2", params![channel_id, sender_id, decision]).map_err(|e| e.to_string())?;
    }
    let channel = get(store, channel_id)?;
    super::log(store, &channel.bot_id, "pairing", &format!("Sender {decision} on {}", channel.kind), json!({"channelId": channel_id}))
}

/// Entry point for every chat channel: pairing first, then the gateway.
pub(crate) async fn handle_inbound(app: &tauri::AppHandle, channel_id: &str, sender_id: &str, sender_name: &str, thread: &str, text: &str) {
    let state = app.state::<AppState>();
    let decision = {
        let Ok(store) = state.store.lock() else { return };
        let Ok(channel) = get(&store, channel_id) else { return };
        if !channel.enabled {
            return;
        }
        match is_approved(&store, channel_id, sender_id) {
            Ok(true) => Ok(channel),
            _ => Err((channel.clone(), request_pairing(&store, channel_id, sender_id, sender_name).ok().flatten(), super::get(&store, &channel.bot_id).map(|bot| bot.name).unwrap_or_default())),
        }
    };
    match decision {
        Ok(channel) => {
            let inbound = gateway::Inbound { bot_id: channel.bot_id, channel_id: channel_id.into(), thread: thread.into(), sender_id: sender_id.into(), sender_name: sender_name.into(), text: text.into(), trusted: false, image_ids: None, moodboard_ids: None };
            if let Err(error) = gateway::deliver(app, inbound).await {
                let _ = send(app, channel_id, thread, &format!("I couldn't start on that: {error}")).await;
            }
        }
        Err((channel, Some(code), bot)) => {
            let _ = app.emit("bots-changed", ());
            let _ = app.emit("bot-pairing", json!({"botId": channel.bot_id, "channelId": channel_id, "senderName": sender_name, "code": code}));
            let _ = send(app, channel_id, thread, &format!("Hi! I'm {bot}. To talk with me, the owner needs to approve pairing code {code} in PandaCode (Bots → {bot} → Channels).")).await;
        }
        Err(_) => {}
    }
}

/// Sends one reply through the kind's transport, splitting it to the registry's limit.
///
/// `Kind` cannot carry this as a fn pointer: the transports are `async`, and Rust has no
/// plain fn-pointer form for them. So the two async operations (`send` here, `verify`
/// above, and the loop in `start`) each keep one dispatch match beside the registry.
/// Everything that is only data — limits, required secrets, idle status, the direct-thread
/// prefix, config defaults, credential checks — comes from [`KINDS`], so adding a kind
/// means one entry plus its own match arm here.
pub(crate) async fn send(app: &tauri::AppHandle, channel_id: &str, thread: &str, text: &str) -> Result<()> {
    let channel = get(&*app.state::<AppState>().store.lock().map_err(|e| e.to_string())?, channel_id)?;
    for part in chunks(text, limit(&channel.kind)) {
        match channel.kind.as_str() {
            "web" => web::send(&channel, thread, &part),
            "bridge" => bridge::send(app, &channel, thread, &part),
            "telegram" => telegram::send(&channel, thread, &part).await,
            "slack" => slack::send(&channel, thread, &part).await,
            "discord" => discord::send(&channel, thread, &part).await,
            "whatsapp" => whatsapp::send(&channel, thread, &part).await,
            _ => Err("Unknown channel.".into()),
        }?;
    }
    Ok(())
}
// --- Connection loops ---------------------------------------------------------

type Running = HashMap<String, tokio::sync::watch::Sender<bool>>;
fn running() -> &'static Mutex<Running> {
    static RUNNING: std::sync::OnceLock<Mutex<Running>> = std::sync::OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// Shared HTTP client for channel APIs: HTTPS only, bounded time.
pub(crate) fn client() -> Result<reqwest::Client> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(70))
        .user_agent(concat!("PandaCode/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

pub(crate) fn update_status(app: &tauri::AppHandle, channel_id: &str, status: &str) {
    if let Ok(store) = app.state::<AppState>().store.lock() {
        set_status(&store, channel_id, status);
    }
    let _ = app.emit("bots-changed", ());
}

/// Whether the kind's setup can point at a public address: the kinds whose traffic
/// arrives over HTTP from a tunnel rather than over a loop this app dialled out.
fn accepts_public_url(kind: &Kind) -> bool {
    matches!(kind.transport, Transport::Page | Transport::Webhook)
}

/// Starts (or restarts) one channel's connection loop. Web channels share the local server.
pub(crate) fn start(app: &tauri::AppHandle, channel: Channel) {
    stop(&channel.id);
    if !channel.enabled {
        update_status(app, &channel.id, "Off");
        return;
    }
    // A page or a webhook is answered by the shared HTTP server; only kinds that dial
    // out need a connection loop of their own.
    if let Some(kind) = kind(&channel.kind) {
        if matches!(kind.transport, Transport::Page | Transport::Webhook) {
            http::ensure_server(app.clone());
            update_status(app, &channel.id, kind.status_when_idle);
            return;
        }
    }
    let (tx, rx) = tokio::sync::watch::channel(false);
    if let Ok(mut map) = running().lock() {
        map.insert(channel.id.clone(), tx);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Reconnect with backoff until stopped; a bad token stops after the first clear error.
        let mut delay = 2u64;
        loop {
            if *rx.borrow() {
                break;
            }
            let result = match channel.kind.as_str() {
                "telegram" => telegram::run(&app, &channel, rx.clone()).await,
                "slack" => slack::run(&app, &channel, rx.clone()).await,
                "discord" => discord::run(&app, &channel, rx.clone()).await,
                _ => Err("Unknown channel.".into()),
            };
            if *rx.borrow() {
                break;
            }
            match result {
                Err(error) if error.starts_with("auth:") => {
                    update_status(&app, &channel.id, error.trim_start_matches("auth:").trim());
                    break;
                }
                Err(error) => update_status(&app, &channel.id, &format!("Reconnecting: {error}")),
                Ok(()) => update_status(&app, &channel.id, "Reconnecting"),
            }
            let mut stop = rx.clone();
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(delay)) => {},
                _ = stop.changed() => break,
            }
            delay = (delay * 2).min(120);
        }
    });
}

pub(crate) fn stop(channel_id: &str) {
    if let Some(tx) = running().lock().ok().and_then(|mut map| map.remove(channel_id)) {
        let _ = tx.send(true);
    }
}

pub(crate) fn start_all(app: tauri::AppHandle) {
    let channels: Vec<Channel> = {
        let state = app.state::<AppState>();
        let Ok(store) = state.store.lock() else { return };
        super::list(&store).unwrap_or_default().iter().flat_map(|bot| list(&store, &bot.id).unwrap_or_default()).collect()
    };
    for channel in channels {
        start(&app, channel);
    }
}

pub(crate) async fn stop_bot_channels(app: &tauri::AppHandle, bot_id: &str) {
    let ids: Vec<String> = app.state::<AppState>().store.lock().ok().and_then(|store| list(&store, bot_id).ok()).unwrap_or_default().into_iter().map(|c| c.id).collect();
    for id in ids {
        stop(&id);
    }
}

// --- Desktop commands -----------------------------------------------------------

#[tauri::command]
pub async fn bot_channel_add(app: tauri::AppHandle, state: State<'_, AppState>, bot_id: String, input: ChannelInput) -> Result<Channel> {
    // Check credentials first, so a typo is caught here rather than as a silent connection failure.
    let identity = verify(&input).await?;
    let mut input = input;
    if !input.config.is_object() {
        input.config = json!({});
    }
    input.config["identity"] = json!(identity);
    let channel = add(&*state.store.lock().map_err(|e| e.to_string())?, &bot_id, &input)?;
    start(&app, channel.clone());
    let _ = app.emit("bots-changed", ());
    Ok(channel)
}

/// Settings the setup guide may change after connecting: reaching web chat through a
/// tunnel, and the public HTTPS address used to build webhook and phone links.
pub(crate) fn configure(store: &Store, channel_id: &str, patch: &Value) -> Result<Channel> {
    let channel = get(store, channel_id)?;
    let mut config = channel.config.clone();
    for (key, value) in patch.as_object().ok_or("Send settings as an object.")? {
        match key.as_str() {
            "remote" if channel.kind == "web" || channel.kind == "bridge" => config["remote"] = json!(value.as_bool().ok_or("Remote access is on or off.")?),
            "publicUrl" if kind(&channel.kind).is_some_and(accepts_public_url) => {
                let url = value.as_str().unwrap_or_default().trim().trim_end_matches('/');
                let entries = if url.is_empty() { json!([]) } else { json!([{ "url": url, "default": true }]) };
                config["publicUrls"] = json!(validate_public_urls(&entries)?);
                config.as_object_mut().unwrap().remove("publicUrl");
            }
            "publicUrls" if matches!(channel.kind.as_str(), "web" | "whatsapp") => {
                config["publicUrls"] = json!(validate_public_urls(value)?);
                config.as_object_mut().unwrap().remove("publicUrl");
            }
            _ => return Err(format!("{key} cannot be changed for this channel.")),
        }
    }
    let written = store.db.execute("UPDATE bot_channels SET config=?2 WHERE id=?1", params![channel_id, config.to_string()]);
    web::channels_changed();
    written.map_err(|e| e.to_string())?;
    get(store, channel_id)
}

#[tauri::command]
pub async fn bot_channel_configure(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String, config: Value) -> Result<Channel> {
    let channel = configure(&*state.store.lock().map_err(|e| e.to_string())?, &channel_id, &config)?;
    let _ = app.emit("bots-changed", ());
    Ok(channel)
}

/// A tunnel tool found on this computer, with the command that exposes the chat server.
/// Nothing is started: the guide offers the command for the user to run themselves.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TunnelCandidate {
    /// `tailscale` or `cloudflared`.
    pub id: &'static str,
    pub label: &'static str,
    /// True when the address survives a restart, so the saved link keeps working.
    pub stable: bool,
    pub command: String,
    /// Where the user reads the address after running `command`, as the guide's hint.
    pub hint: &'static str,
}

/// The candidates for a given set of installed tools, so the command's shape is testable
/// without depending on what this machine happens to have installed.
///
/// The port is a parameter for the same reason it matters at all: `http::ensure_server`
/// falls back to a free port when the preferred one is taken, so a hard-coded 47321 would
/// hand the user a command that forwards to nothing.
pub(crate) fn tunnel_candidates(port: u16, tailscale: bool, cloudflared: bool) -> Vec<TunnelCandidate> {
    let mut candidates = Vec::new();
    if tailscale {
        candidates.push(TunnelCandidate {
            id: "tailscale",
            label: "Tailscale",
            stable: true,
            command: format!("tailscale serve --bg {port}"),
            hint: "It prints an address like https://your-mac.tailnet.ts.net.",
        });
    }
    if cloudflared {
        candidates.push(TunnelCandidate {
            id: "cloudflared",
            label: "Cloudflare Tunnel",
            stable: false,
            command: format!("cloudflared tunnel --url http://127.0.0.1:{port}"),
            hint: "It prints an address ending in trycloudflare.com, which changes every time it starts.",
        });
    }
    candidates
}

#[tauri::command]
pub async fn bot_tunnel_candidates(app: tauri::AppHandle) -> Result<Vec<TunnelCandidate>> {
    let port = http::ensure_server(app);
    if port == 0 {
        return Err("The web chat server could not start. Turn web chat on again.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        tunnel_candidates(
            port,
            crate::providers::tool_path("tailscale").is_some(),
            crate::providers::tool_path("cloudflared").is_some(),
        )
    })
    .await
    .map_err(|e| e.to_string())
}

/// Checks credentials without saving anything, for the setup guide's Test button.
#[tauri::command]
pub async fn bot_channel_test(input: ChannelInput) -> Result<Identity> {
    verify(&input).await
}

#[tauri::command]
pub async fn bot_channel_set_enabled(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String, enabled: bool) -> Result<Channel> {
    let channel = {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        store.db.execute("UPDATE bot_channels SET enabled=?2 WHERE id=?1", params![channel_id, enabled]).map_err(|e| e.to_string())?;
        get(&store, &channel_id)?
    };
    start(&app, channel.clone());
    let _ = app.emit("bots-changed", ());
    Ok(channel)
}

#[tauri::command]
pub async fn bot_channel_remove(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String) -> Result<()> {
    stop(&channel_id);
    secrets::remove_all(&channel_id);
    let store = state.store.lock().map_err(|e| e.to_string())?;
    let channel = get(&store, &channel_id)?;
    let removed = store.db.execute("DELETE FROM bot_channels WHERE id=?1", [&channel_id]);
    web::channels_changed();
    removed.map_err(|e| e.to_string())?;
    super::log(&store, &channel.bot_id, "channel", &format!("Removed a {} channel", channel.kind), json!({}))?;
    let _ = app.emit("bots-changed", ());
    Ok(())
}

#[tauri::command]
pub async fn bot_pairing_decide(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String, sender_id: String, decision: String) -> Result<()> {
    decide_pairing(&*state.store.lock().map_err(|e| e.to_string())?, &channel_id, &sender_id, &decision)?;
    if decision == "approved" {
        let kind = kind_of(&*state.store.lock().map_err(|e| e.to_string())?, &channel_id).unwrap_or_default();
        let _ = send(&app, &channel_id, &direct_thread(&kind, &sender_id), "You're paired. Send me a message to get started.").await;
    }
    let _ = app.emit("bots-changed", ());
    Ok(())
}

/// Where to message a sender directly: their chat on most channels, a DM on Discord.
pub(crate) fn direct_thread(id: &str, sender_id: &str) -> String {
    match kind(id).and_then(|kind| kind.direct_thread_prefix) {
        Some(prefix) => format!("{prefix}{sender_id}"),
        None => sender_id.to_owned(),
    }
}

/// What an adapter needs to reach one bridge channel, assembled into copyable exports.
///
/// The token is only ever returned from here and from [`bot_bridge_new_token`], never from
/// [`list`]: a channel listing must not be able to leak it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeSetup {
    pub url: String,
    pub channel_id: String,
    pub token: String,
    /// Ready to paste into a shell: the three variables the helper reads.
    pub env: String,
    /// True when the address is a public tunnel rather than this computer.
    pub remote: bool,
}

fn bridge_setup(app: &tauri::AppHandle, channel: &Channel) -> Result<BridgeSetup> {
    if channel.kind != "bridge" {
        return Err("Only bridge channels have a setup.".into());
    }
    let port = http::ensure_server(app.clone());
    let token = secrets::get(&channel.id, "token").ok_or("This bridge's token is missing. Create a new one.")?;
    let public = channel.config["publicUrl"].as_str().unwrap_or_default().trim_end_matches('/').to_owned();
    let remote = !public.is_empty();
    let url = if remote { public } else { format!("http://127.0.0.1:{port}") };
    let env = format!(
        "export PANDACODE_BRIDGE_URL='{url}'\nexport PANDACODE_BRIDGE_CHANNEL='{}'\nexport PANDACODE_BRIDGE_TOKEN='{token}'",
        channel.id
    );
    Ok(BridgeSetup { url, channel_id: channel.id.clone(), token, env, remote })
}

#[tauri::command]
pub async fn bot_bridge_setup(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String) -> Result<BridgeSetup> {
    let channel = get(&*state.store.lock().map_err(|e| e.to_string())?, &channel_id)?;
    bridge_setup(&app, &channel)
}

/// Replaces a bridge channel's token; adapters still using the old one stop working.
#[tauri::command]
pub async fn bot_bridge_new_token(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String) -> Result<BridgeSetup> {
    {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let channel = get(&store, &channel_id)?;
        if channel.kind != "bridge" {
            return Err("Only bridge channels have a token.".into());
        }
        secrets::set(&channel.id, "token", &bridge::new_token())?;
        super::log(&store, &channel.bot_id, "channel", "Created a new bridge token; old adapters stopped working", json!({"channelId": channel.id}))?;
    }
    bot_bridge_setup(app, state, channel_id).await
}

/// The web chat link for a web channel, including its access token.
#[tauri::command]
pub async fn bot_web_link(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String) -> Result<String> {
    let channel = get(&*state.store.lock().map_err(|e| e.to_string())?, &channel_id)?;
    if channel.kind != "web" {
        return Err("Only web channels have a chat link.".into());
    }
    let port = http::ensure_server(app.clone());
    let token = web_token(&*state.store.lock().map_err(|e| e.to_string())?, &channel.id).ok_or("This channel's link is missing. Create a new link.")?;
    Ok(format!("http://127.0.0.1:{port}/chat/{}#{token}", channel.id))
}

/// Replaces the web chat link; pages opened with the old one stop working.
#[tauri::command]
pub async fn bot_web_new_link(app: tauri::AppHandle, state: State<'_, AppState>, channel_id: String) -> Result<String> {
    {
        let store = state.store.lock().map_err(|e| e.to_string())?;
        let channel = get(&store, &channel_id)?;
        if channel.kind != "web" {
            return Err("Only web channels have a chat link.".into());
        }
        store.db.execute("UPDATE bot_channels SET web_token=?2 WHERE id=?1", params![channel_id, web::new_token()]).map_err(|e| e.to_string())?;
        super::log(&store, &channel.bot_id, "channel", "Created a new web chat link; old links stopped working", json!({}))?;
    }
    bot_web_link(app, state, channel_id).await
}
