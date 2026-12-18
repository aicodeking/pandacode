//! Bambooed's OpenAI-compatible API and the two agent tools built on it:
//! `pandacode_bambooed_write` (panda-1 prose) and `pandacode_design_generate` (pandesign-1 page,
//! saved by the design host through `pandacode_design_write`'s own path, see `design::tools`).
use crate::agent_tools::{spec, validate_spec};
use crate::providers::ToolHost;
use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(crate) const WRITE_TOOL: &str = "pandacode_bambooed_write";
pub(crate) const DESIGN_TOOL: &str = "pandacode_design_generate";
const WRITE_MODEL: &str = "panda-1";
const DESIGN_MODEL: &str = "pandesign-1";
const WRITE_MAX_TOKENS: u64 = 8_192;
pub(super) const DEFAULT_WIDTH: u64 = 1280;
const MAX_PROMPT: u64 = 60_000;
const MAX_BRIEF: u64 = 16_000;
/// Largest gateway reply read, and the most prose handed back to the agent.
const MAX_REPLY: usize = 4 * 1024 * 1024;
const MAX_TEXT: usize = 96 * 1024;
/// HTTP limits, each inside the host's per-tool limit ([`host_timeout`]), which stays under
/// the 360 s Codex gives a PandaCode MCP tool.
const USAGE_TIMEOUT: Duration = Duration::from_secs(15);
const WRITE_TIMEOUT: Duration = Duration::from_secs(290);
const DESIGN_TIMEOUT: Duration = Duration::from_secs(340);
const CHAT_PATH: &str = "/v1/chat/completions";
/// How long a read of panda-1's thinking support (`GET /v1/models`) is trusted.
const THINKING_TTL: Duration = Duration::from_secs(600);
pub(super) const THINKING_NOTE: &str = "Panda-1 thinking is not available yet; wrote without it.";

/// How long the tool host lets a Bambooed tool run (the default is a minute).
pub(crate) fn host_timeout(name: &str) -> Option<Duration> {
    match name {
        WRITE_TOOL => Some(WRITE_TIMEOUT + Duration::from_secs(5)),
        DESIGN_TOOL => Some(DESIGN_TIMEOUT + Duration::from_secs(8)),
        _ => None,
    }
}

/// Plan and usage from `GET /v1/billing/usage`, camelCase for Settings.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub struct Usage {
    #[serde(default)]
    plan: String,
    #[serde(default)]
    month: String,
    #[serde(default)]
    requests: u64,
    #[serde(default)]
    flagship_words_used: u64,
    #[serde(default)]
    flagship_words_monthly: u64,
    #[serde(default)]
    flagship_words_remaining: u64,
    #[serde(default)]
    credits_usd: f64,
}

fn client(base: &str, timeout: Duration) -> Result<reqwest::Client> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .https_only(base.starts_with("https://"))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(timeout)
        .user_agent(concat!("PandaCode/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "Could not start a connection to Bambooed.".into())
}

/// One line of gateway text, bounded, with control characters removed.
pub(crate) fn clean(text: &str, limit: usize) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text = text.trim();
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The error an agent or Settings sees for a failed reply. 401 means the key is gone;
/// 402 and 429 carry the gateway's own reason (credit, plan or rate limits).
pub(crate) fn error_message(status: u16, body: Option<&Value>) -> String {
    let gateway = body
        .and_then(|b| b["error"]["message"].as_str().or_else(|| b["error"].as_str()).or_else(|| b["detail"].as_str()))
        .map(|message| clean(message, 300))
        .filter(|message| !message.is_empty());
    match status {
        401 => "Bambooed sign-in expired, reconnect in Settings.".into(),
        402 => gateway.unwrap_or_else(|| "Bambooed needs more credit or a plan upgrade for this request.".into()),
        429 => gateway.unwrap_or_else(|| "Bambooed is rate limiting requests. Try again shortly.".into()),
        _ => format!("Bambooed request failed (HTTP {status})."),
    }
}

/// One JSON exchange with the gateway: the status and parsed body, or a short network error.
pub(crate) async fn exchange(base: &str, key: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<(u16, Option<Value>)> {
    let client = client(base, timeout)?;
    let url = format!("{base}{path}");
    let builder = match body {
        Some(body) => client.post(url).json(body),
        None => client.get(url),
    };
    let unreachable = |error: reqwest::Error| if error.is_timeout() { "Bambooed took too long to answer. Try again.".to_owned() } else { "Could not reach Bambooed.".to_owned() };
    let mut response = builder.bearer_auth(key).send().await.map_err(unreachable)?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_REPLY {
            return Err("Bambooed's reply was too large.".into());
        }
    }
    Ok((status, serde_json::from_slice(&bytes).ok()))
}

/// The parsed body of a 2xx reply, else a short error.
fn reply_body(status: u16, parsed: Option<Value>) -> Result<Value> {
    if (200..300).contains(&status) {
        parsed.ok_or_else(|| "Bambooed returned an unreadable reply.".into())
    } else {
        Err(error_message(status, parsed.as_ref()))
    }
}

async fn request(base: &str, key: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value> {
    let (status, parsed) = exchange(base, key, path, body, timeout).await?;
    reply_body(status, parsed)
}

pub(super) async fn usage(base: &str, key: &str) -> Result<Usage> {
    let reply = request(base, key, "/v1/billing/usage", None, USAGE_TIMEOUT).await?;
    let mut usage: Usage = serde_json::from_value(reply).map_err(|_| "Bambooed returned unreadable usage.")?;
    usage.plan = clean(&usage.plan, 40);
    usage.month = clean(&usage.month, 20);
    Ok(usage)
}

/// `content` without reasoning that leaked into it: every `<think>…</think>` span, an unclosed
/// leading `<think>`, and text before an orphan `</think>` (a template-opened block).
pub(super) fn strip_think(content: &str) -> String {
    static SPAN: OnceLock<regex::Regex> = OnceLock::new();
    static OPEN: OnceLock<regex::Regex> = OnceLock::new();
    let text = regex(&SPAN, r"(?is)<think>.*?</think>").replace_all(content, "");
    let text = regex(&OPEN, r"(?is)^\s*<think>.*").replace(&text, "");
    match text.to_ascii_lowercase().rfind("</think>") {
        Some(at) => text[at + "</think>".len()..].trim().to_owned(),
        None => text.trim().to_owned(),
    }
}

/// The answer of one chat completion (`choices[0].message.content`), never the reasoning.
async fn chat(base: &str, key: &str, body: &Value, timeout: Duration) -> Result<String> {
    answer(&request(base, key, CHAT_PATH, Some(body), timeout).await?)
}

fn answer(reply: &Value) -> Result<String> {
    let choice = &reply["choices"][0];
    let content = strip_think(choice["message"]["content"].as_str().unwrap_or_default());
    if content.is_empty() {
        return Err(if choice["finish_reason"] == "length" {
            "Bambooed ran out of output tokens before answering. Shorten the request or raise max_tokens.".into()
        } else {
            "Bambooed returned an empty answer.".into()
        });
    }
    Ok(content)
}

/// Whether `GET /v1/models` lists panda-1 thinking as supported, cached per base for
/// [`THINKING_TTL`]. A failed read counts as unsupported and is not cached.
async fn thinking_supported(base: &str, key: &str, timeout: Duration) -> bool {
    // ponytail: one entry per base URL, which in the app is a single configured origin.
    static CACHE: Mutex<BTreeMap<String, (Instant, bool)>> = Mutex::new(BTreeMap::new());
    let cached = CACHE.lock().ok().and_then(|cache| cache.get(base).copied());
    if let Some((_, supported)) = cached.filter(|(at, _)| at.elapsed() < THINKING_TTL) {
        return supported;
    }
    let Ok(models) = request(base, key, "/v1/models", None, timeout.min(USAGE_TIMEOUT)).await else { return false };
    let Some(list) = models["data"].as_array() else { return false };
    let supported = list.iter().any(|model| model["id"] == WRITE_MODEL && model["thinking"]["supported"] == true);
    if let Ok(mut cache) = CACHE.lock() {
        cache.insert(base.to_owned(), (Instant::now(), supported));
    }
    supported
}

/// panda-1: prose for `prompt`, with optional system `instructions`. With `think`, asks for
/// `reasoning_effort: "high"` when the gateway supports it; otherwise (or on a 400 for it) writes
/// without and returns [`THINKING_NOTE`]. All requests share one [`WRITE_TIMEOUT`] deadline.
pub(super) async fn write(base: &str, key: &str, prompt: &str, instructions: Option<&str>, max_tokens: Option<u64>, think: bool) -> Result<(String, Option<&'static str>)> {
    let deadline = Instant::now() + WRITE_TIMEOUT;
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut messages = Vec::new();
    if let Some(instructions) = instructions.map(str::trim).filter(|s| !s.is_empty()) {
        messages.push(json!({"role":"system","content":instructions}));
    }
    messages.push(json!({"role":"user","content":prompt}));
    let mut body = json!({"model":WRITE_MODEL,"messages":messages});
    if let Some(limit) = max_tokens {
        body["max_tokens"] = json!(limit.clamp(1, WRITE_MAX_TOKENS));
    }
    let mut note = None;
    if think {
        if thinking_supported(base, key, left()).await {
            body["reasoning_effort"] = json!("high");
        } else {
            note = Some(THINKING_NOTE);
        }
    }
    let (status, parsed) = exchange(base, key, CHAT_PATH, Some(&body), left()).await?;
    let reply = if status == 400 && body.get("reasoning_effort").is_some() {
        body.as_object_mut().map(|fields| fields.remove("reasoning_effort"));
        note = Some(THINKING_NOTE);
        request(base, key, CHAT_PATH, Some(&body), left()).await?
    } else {
        reply_body(status, parsed)?
    };
    let text = answer(&reply)?;
    let text = match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}\n\n[Truncated by PandaCode at {MAX_TEXT} characters.]", &text[..end]),
        None => text,
    };
    Ok((text, note))
}

/// pandesign-1 with thinking on and no system message, so the gateway adds the prompt the
/// model was trained with. No `max_tokens`: the gateway's uncapped budget for pandesign-1
/// (context minus input minus a margin) applies, so long pages are not cut at 12K tokens.
/// Returns the page without Markdown fences.
pub(super) async fn design(base: &str, key: &str, brief: &str) -> Result<String> {
    let body = json!({
        "model": DESIGN_MODEL,
        "messages": [{"role":"user","content":brief}],
        "reasoning_effort": "high",
    });
    let page = strip_fences(&chat(base, key, &body, DESIGN_TIMEOUT).await?).to_owned();
    if page.is_empty() {
        return Err("Bambooed returned an empty page.".into());
    }
    Ok(page)
}

/// The page inside a Markdown fence. Text that already starts with markup is left alone,
/// so a page that shows ``` in its own content is never cut.
pub(super) fn strip_fences(text: &str) -> &str {
    let text = text.trim();
    if text.starts_with('<') {
        return text;
    }
    let Some(open) = text.find("```") else { return text };
    let after = &text[open + 3..];
    let body = after.find('\n').map_or("", |line_end| &after[line_end + 1..]);
    let end = body.rfind("```").unwrap_or(body.len());
    body[..end].trim()
}

fn regex(slot: &'static OnceLock<regex::Regex>, pattern: &str) -> &'static regex::Regex {
    slot.get_or_init(|| regex::Regex::new(pattern).expect("valid pattern"))
}

/// `html` with `<meta name="artboard-width">`: an explicit `width` always wins; otherwise a
/// width the page set itself is kept and a missing one becomes [`DEFAULT_WIDTH`].
pub(super) fn ensure_width_meta(html: &str, width: Option<u64>) -> String {
    static META: OnceLock<regex::Regex> = OnceLock::new();
    static HEAD: OnceLock<regex::Regex> = OnceLock::new();
    static ROOT: OnceLock<regex::Regex> = OnceLock::new();
    let meta = regex(&META, r#"(?i)<meta\b[^>]*\bname\s*=\s*["']?artboard-width\b[^>]*>"#);
    let tag = format!("<meta name=\"artboard-width\" content=\"{}\">", width.unwrap_or(DEFAULT_WIDTH));
    if meta.is_match(html) {
        return match width {
            Some(_) => meta.replace(html, regex::NoExpand(&tag)).into_owned(),
            None => html.to_owned(),
        };
    }
    for opener in [regex(&HEAD, r"(?i)<head\b[^>]*>"), regex(&ROOT, r"(?i)<html\b[^>]*>")] {
        if let Some(found) = opener.find(html) {
            return format!("{}{tag}{}", &html[..found.end()], &html[found.end()..]);
        }
    }
    format!("{tag}\n{html}")
}

fn write_spec() -> Value {
    spec("bambooed_write", "Write or rewrite prose with Bambooed's panda-1 writing model and return the text. Use it when the user wants prose written or rewritten: emails, posts, docs copy, stories, scripts, release notes, landing-page copy. Put the facts, audience and tone in prompt; instructions sets a system style.",
        json!({"prompt":{"type":"string","maxLength":MAX_PROMPT},"instructions":{"type":"string","maxLength":8000},"max_tokens":{"type":"integer","minimum":1,"maximum":WRITE_MAX_TOKENS},"think":{"type":"boolean","description":"Think harder before writing (slower); use it for long or structured pieces."}}), &["prompt"])
}

pub(crate) fn design_spec() -> Value {
    spec("design_generate", "First draft of a NEW artboard by Bambooed's PanDesign-1: give a full brief (purpose, content, sections, style, tokens to use). Saves it as name like design_write (fails if it exists) and returns only name, size and modified; refine with design_patch. Takes a few minutes.",
        json!({"name":{"type":"string","maxLength":72},"brief":{"type":"string","maxLength":MAX_BRIEF},"width":{"type":"integer"}}), &["name", "brief"])
}

/// The generate tool for a design catalog that lists the write tools: present only while connected.
pub(crate) fn design_catalog(connected: bool) -> Vec<Value> {
    if connected { vec![design_spec()] } else { Vec::new() }
}

/// The write tool for a run's catalog: present only while connected.
pub(super) fn write_catalog(connected: bool) -> Vec<Value> {
    if connected { vec![write_spec()] } else { Vec::new() }
}

fn not_connected() -> String {
    "Bambooed is not connected. Connect it in Settings → Agents → Providers.".into()
}

/// Adds `pandacode_bambooed_write` to a run's tools while Bambooed is connected.
pub(crate) fn with_write(base: Option<ToolHost>, stopped: Arc<AtomicBool>) -> Option<ToolHost> {
    let own = write_catalog(super::connected());
    if own.is_empty() {
        return base;
    }
    let mut tools = base.as_ref().map_or_else(Vec::new, |host| host.tools.clone());
    let approval_tools = base.as_ref().map_or_else(Default::default, |host| host.approval_tools.clone());
    tools.extend(own);
    Some(ToolHost { tools, approval_tools, handler: Arc::new(move |name, mut args| {
        let (base, stopped) = (base.clone(), stopped.clone());
        Box::pin(async move {
            if name != WRITE_TOOL {
                return match base { Some(base) => (base.handler)(name, args).await, None => Err("Unknown PandaCode tool.".into()) };
            }
            if stopped.load(Ordering::SeqCst) {
                return Err("Task has stopped.".into());
            }
            crate::agent_tools::drop_nulls(&mut args);
            validate_spec(&[write_spec()], &name, &args)?;
            let key = super::key().ok_or_else(not_connected)?;
            let prompt = args["prompt"].as_str().unwrap_or_default().trim();
            if prompt.is_empty() {
                return Err("Give prompt some text to write from.".into());
            }
            let think = args["think"].as_bool().unwrap_or(false);
            let (text, note) = write(&super::base_url()?, &key, prompt, args["instructions"].as_str(), args["max_tokens"].as_u64(), think).await?;
            let mut result = json!({"model": WRITE_MODEL, "text": text});
            if let Some(note) = note {
                result["note"] = json!(note);
            }
            Ok(result)
        })
    }) })
}

/// A validated `pandacode_design_generate` call.
pub(crate) struct DesignRequest {
    name: String,
    brief: String,
    width: Option<u64>,
}

impl DesignRequest {
    pub(crate) fn parse(args: &Value) -> Result<Self> {
        let mut args = args.clone();
        crate::agent_tools::drop_nulls(&mut args);
        validate_spec(&[design_spec()], DESIGN_TOOL, &args)?;
        let brief = args["brief"].as_str().unwrap_or_default().trim().to_owned();
        if brief.is_empty() {
            return Err("Give brief a description of the page to design.".into());
        }
        Ok(Self { name: args["name"].as_str().unwrap_or_default().trim().to_owned(), brief, width: args["width"].as_u64() })
    }

    /// `pandacode_design_write` arguments that save `html` under this request's name and width.
    pub(crate) fn write_args(&self, html: &str) -> Value {
        let mut args = json!({"name": self.name, "html": html});
        if let Some(width) = self.width {
            args["width"] = json!(width);
        }
        args
    }

    /// Generates the page with pandesign-1, its artboard width set.
    pub(crate) async fn generate(&self) -> Result<String> {
        let key = super::key().ok_or_else(not_connected)?;
        self.generate_at(&super::base_url()?, &key).await
    }

    pub(crate) async fn generate_at(&self, base: &str, key: &str) -> Result<String> {
        Ok(ensure_width_meta(&design(base, key, &self.brief).await?, self.width))
    }
}

/// The short reply for a generated board: the saved name, its size and revision (for
/// design_patch), and any save warning; never the page itself.
pub(crate) fn design_summary(result: &Value) -> Value {
    let saved = &result["saved"];
    let mut summary = json!({
        "saved": saved["name"],
        "bytes": saved["size"],
        "modified": saved["modified"],
        "model": DESIGN_MODEL,
        "next": "Review with pandacode_design_screenshot or pandacode_design_inspect; refine with pandacode_design_patch (expected_modified = modified).",
    });
    if let Some(warning) = result["warning"].as_str() {
        summary["warning"] = json!(warning);
    }
    summary
}
