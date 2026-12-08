//! Model cards: embedded catalog, validation (rules of upstream `schemas/model_card.schema.json`), the
//! numeric view the matcher uses (`matcher/cards.py`) and name resolution (`resolve_alias` in `matcher/policy.py`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex};

use serde::Deserialize;
use serde_json::Value;

use super::profile::SKILL_AXES;

const DEFAULT_A: f64 = 1.2;
const MISSING_AXIS_SE: f64 = 2.0;
const MISSING_ALL_THETA: f64 = 5.0;
const MISSING_ALL_SE: f64 = 2.5;
const DEFAULT_TTFT_MS: f64 = 1500.0;
/// Upstream `FUZZY_CUTOFF` (policy.py): a misspelling must be at least this close.
const FUZZY_CUTOFF: f64 = 0.75;
/// Resolutions remembered per process; a team catalog lists up to 1000 models.
const RESOLVE_CACHE: usize = 8192;
const DEFAULT_TPS: f64 = 50.0;

/// Every schema field is parsed (unknown ones are refused); documentation fields are never read.
#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCard {
    id: String,
    provider: Option<String>,
    model: Option<String>,
    description: String,
    #[serde(default)]
    skills: BTreeMap<String, RawSkill>,
    discrimination: Option<f64>,
    #[serde(default)]
    modalities: Modalities,
    #[serde(default)]
    features: Features,
    limits: Limits,
    cost: Cost,
    #[serde(default)]
    latency: Latency,
    #[serde(default)]
    local: bool,
    #[serde(default)]
    supersedes: Vec<String>,
    provenance: Option<String>,
    #[serde(default)]
    field_provenance: BTreeMap<String, String>,
    // Documentation fields: accepted, not used for routing.
    strengths: Option<Vec<String>>,
    weaknesses: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    card_version: Option<String>,
    sources: Option<Vec<String>>,
    notes: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSkill {
    theta: f64,
    se: f64,
}

#[derive(Default, Deserialize)]
struct Modalities {
    #[serde(default)]
    input: Vec<String>,
    #[serde(default)]
    output: Vec<String>,
}

#[derive(Default, Deserialize)]
struct Features {
    #[serde(default)]
    tools: bool,
}

#[derive(Deserialize)]
struct Limits {
    context_tokens: Value,
}

#[derive(Deserialize)]
struct Cost {
    input_per_mtok: f64,
    output_per_mtok: f64,
    cached_input_per_mtok: Option<f64>,
    currency: Option<String>,
}

#[derive(Default, Deserialize)]
struct Latency {
    ttft_ms_p50: Option<f64>,
    tokens_per_sec: Option<f64>,
}

/// One card, compiled for the matcher.
pub(super) struct Card {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub theta: [f64; 10],
    pub se: [f64; 10],
    pub a: f64,
    pub cost_in: f64,
    pub cost_out: f64,
    pub context: f64,
    pub ttft_ms: f64,
    pub tps: f64,
    pub tools: bool,
    pub vision: bool,
    pub supersedes: Vec<String>,
    pub local: bool,
    /// Mean ability over the skill axes (v4 "strength").
    pub strength: f64,
    /// v4 provenance prior penalty in logits for cards the success head was not trained on.
    pub prior_penalty: f64,
}

fn validate(c: &RawCard) -> Result<(), String> {
    let fail = |msg: String| Err(format!("invalid model card {:?}: {msg}", c.id));
    let mut chars = c.id.chars();
    let id_ok = chars.next().is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || "._-".contains(ch));
    if !id_ok {
        return fail("id must match ^[a-z0-9][a-z0-9._-]*$".into());
    }
    if c.description.is_empty() {
        return fail("empty description".into());
    }
    for (axis, s) in &c.skills {
        if !SKILL_AXES.contains(&axis.as_str()) {
            return fail(format!("unknown skill axis {axis}"));
        }
        if !((0.0..=10.0).contains(&s.theta) && s.se > 0.0 && s.se <= 5.0) {
            return fail(format!("skill {axis} out of range"));
        }
    }
    if c.discrimination.is_some_and(|a| !(a > 0.0 && a <= 5.0)) {
        return fail("discrimination must be in (0, 5]".into());
    }
    let inputs_ok = c.modalities.input.iter().all(|m| ["text", "image", "audio", "video"].contains(&m.as_str()));
    let outputs_ok = c.modalities.output.iter().all(|m| ["text", "image", "audio"].contains(&m.as_str()));
    if !inputs_ok || !outputs_ok {
        return fail("unknown modality".into());
    }
    if c.limits.context_tokens.as_u64().is_none_or(|n| n < 1) {
        return fail("limits.context_tokens must be an integer >= 1".into());
    }
    let cost = &c.cost;
    if cost.input_per_mtok < 0.0 || cost.output_per_mtok < 0.0 || cost.cached_input_per_mtok.is_some_and(|v| v < 0.0) {
        return fail("negative cost".into());
    }
    if cost.currency.as_deref().is_some_and(|cur| cur != "USD") {
        return fail("cost.currency must be USD".into());
    }
    if c.latency.ttft_ms_p50.is_some_and(|v| v < 0.0) || c.latency.tokens_per_sec.is_some_and(|v| v <= 0.0) {
        return fail("latency out of range".into());
    }
    let provenance = ["verified", "benchmark-informed", "estimated"];
    if c.provenance.iter().chain(c.field_provenance.values()).any(|p| !provenance.contains(&p.as_str())) {
        return fail("unknown provenance".into());
    }
    Ok(())
}

fn compile(c: RawCard) -> Card {
    let known: Vec<&RawSkill> = SKILL_AXES.iter().filter_map(|a| c.skills.get(*a)).collect();
    let (theta, se) = if known.is_empty() {
        ([MISSING_ALL_THETA; 10], [MISSING_ALL_SE; 10])
    } else {
        let fill_theta = known.iter().map(|s| s.theta).sum::<f64>() / known.len() as f64 - 0.5;
        let fill_se = MISSING_AXIS_SE.max(known.iter().map(|s| s.se).fold(f64::MIN, f64::max) + 1.0);
        (
            std::array::from_fn(|k| c.skills.get(SKILL_AXES[k]).map_or(fill_theta, |s| s.theta)),
            std::array::from_fn(|k| c.skills.get(SKILL_AXES[k]).map_or(fill_se, |s| s.se)),
        )
    };
    let provenance = c.field_provenance.get("skills").or(c.provenance.as_ref()).map_or("estimated", String::as_str);
    Card {
        strength: super::policy::np_sum(&theta) / 10.0,
        prior_penalty: super::policy::provenance_penalty(provenance),
        local: c.local,
        theta,
        se,
        a: c.discrimination.unwrap_or(DEFAULT_A),
        cost_in: c.cost.input_per_mtok,
        cost_out: c.cost.output_per_mtok,
        context: c.limits.context_tokens.as_f64().unwrap_or(0.0),
        ttft_ms: c.latency.ttft_ms_p50.unwrap_or(DEFAULT_TTFT_MS),
        tps: c.latency.tokens_per_sec.unwrap_or(DEFAULT_TPS),
        tools: c.features.tools,
        vision: c.modalities.input.iter().any(|m| m == "image"),
        supersedes: c.supersedes,
        provider: c.provider.unwrap_or_default(),
        model: c.model.unwrap_or_default(),
        id: c.id,
    }
}

#[derive(Deserialize)]
struct HarnessEntry {
    provider: String,
    model: String,
    card: String,
}

pub(super) struct Catalog {
    pub cards: Vec<Card>,
    by_id: HashMap<String, usize>,
    /// Normalised id / model / slug tail -> card; None marks a key shared by several cards.
    index: HashMap<String, Option<usize>>,
    /// `index` keys in insertion order, like the Python dict the fuzzy step walks.
    keys: Vec<String>,
    harness: HashMap<(String, String), usize>,
    resolved: Mutex<HashMap<(String, String, String), Option<usize>>>,
}

pub(super) static CATALOG: LazyLock<Result<Catalog, String>> = LazyLock::new(|| {
    Catalog::build(
        &[include_str!("data/cards.json"), include_str!("data/pandacode_cards.json")],
        include_str!("data/harness_map.json"),
    )
});

pub(super) fn catalog() -> Result<&'static Catalog, String> {
    CATALOG.as_ref().map_err(Clone::clone)
}

fn alias_key(name: &str) -> String {
    name.chars().flat_map(char::to_lowercase).filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).collect()
}

fn tail(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn card_keys(card: &Card) -> Vec<String> {
    let mut keys: Vec<String> = [card.id.as_str(), card.model.as_str()]
        .into_iter()
        .filter(|n| !n.is_empty())
        .flat_map(|n| [alias_key(n), alias_key(tail(n))])
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

impl Catalog {
    fn build(card_sources: &[&str], harness: &str) -> Result<Self, String> {
        let mut cards = Vec::new();
        let mut by_id = HashMap::new();
        for source in card_sources {
            let raw: Vec<RawCard> = serde_json::from_str(source).map_err(|e| format!("model cards: {e}"))?;
            for card in raw {
                validate(&card)?;
                if by_id.insert(card.id.clone(), cards.len()).is_some() {
                    return Err(format!("duplicate card id {:?}", card.id));
                }
                cards.push(compile(card));
            }
        }
        let mut index: HashMap<String, Option<usize>> = HashMap::new();
        let mut keys = Vec::new();
        for (i, card) in cards.iter().enumerate() {
            for key in card_keys(card) {
                if !index.contains_key(&key) {
                    keys.push(key.clone());
                }
                let entry = index.entry(key).or_insert(Some(i));
                if *entry != Some(i) {
                    *entry = None;
                }
            }
        }
        let entries: Vec<HarnessEntry> = serde_json::from_str(harness).map_err(|e| format!("harness map: {e}"))?;
        let mut map = HashMap::new();
        for e in entries {
            let card = *by_id.get(&e.card).ok_or_else(|| format!("harness map names unknown card {:?}", e.card))?;
            map.insert((e.provider, e.model), card);
        }
        Ok(Self { cards, by_id, index, keys, harness: map, resolved: Mutex::new(HashMap::new()) })
    }

    pub fn by_id(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// Upstream `resolve_alias`: exact id, exact model (also after a `vendor/` prefix), then
    /// case/separator-insensitive id, model or slug tail, then the closest spelling with the same
    /// version digits ('gpt-6-sol' never becomes 'gpt-6.1-sol'). Ambiguous -> None.
    fn resolve_alias(&self, name: &str) -> Option<usize> {
        if let Some(i) = self.by_id(name) {
            return Some(i);
        }
        let short = tail(name);
        let by_model: Vec<usize> =
            (0..self.cards.len()).filter(|&i| self.cards[i].model == name || self.cards[i].model == short).collect();
        if by_model.len() == 1 {
            return Some(by_model[0]);
        }
        let mut keys = vec![alias_key(name), alias_key(short)];
        keys.dedup();
        for key in keys.iter().filter(|k| !k.is_empty()) {
            match self.index.get(key) {
                None => continue,
                Some(Some(i)) => return Some(*i),
                Some(None) => {
                    // Shared key: a vendor prefix ('ollama/...', 'openrouter/...') may pick one card.
                    let prefix = name.split_once('/').map(|(p, _)| alias_key(p)).unwrap_or_default();
                    let hits: Vec<usize> = (0..self.cards.len())
                        .filter(|&i| {
                            let c = &self.cards[i];
                            let vendor = alias_key(c.id.split('-').next().unwrap_or(""));
                            !prefix.is_empty()
                                && (prefix == alias_key(&c.provider) || prefix == vendor)
                                && card_keys(c).contains(key)
                        })
                        .collect();
                    return if hits.len() == 1 { Some(hits[0]) } else { None };
                }
            }
        }
        let (mut best, mut best_score) = (None, FUZZY_CUTOFF);
        for key in keys.iter().filter(|k| !k.is_empty()) {
            for cand in &self.keys {
                let Some(Some(card)) = self.index.get(cand) else { continue };
                if digits(cand) != digits(key) || tier_differs(name, &self.cards[*card]) {
                    continue;
                }
                let score = ratio(key, cand);
                if score > best_score {
                    (best, best_score) = (Some(*card), score);
                } else if score == best_score && best != Some(*card) {
                    best = None; // tie between different cards: refuse to guess
                }
            }
        }
        best
    }

    /// `resolve_uncached`, remembered: prompts and pools resolve the same catalog every turn.
    pub fn resolve(&self, provider: &str, model: &str, name: &str) -> Option<usize> {
        let key = (provider.to_string(), model.to_string(), name.to_string());
        if let Some(hit) = self.resolved.lock().ok().and_then(|cache| cache.get(&key).copied()) {
            return hit;
        }
        let card = self.resolve_uncached(provider, model, name);
        if let Ok(mut cache) = self.resolved.lock() {
            if cache.len() >= RESOLVE_CACHE {
                cache.clear();
            }
            cache.insert(key, card);
        }
        card
    }

    fn resolve_uncached(&self, provider: &str, model: &str, name: &str) -> Option<usize> {
        if let Some(i) = self.harness.get(&(provider.to_string(), model.to_string())) {
            return Some(*i);
        }
        if unrated_route(provider, model) {
            return None;
        }
        if model != "default" {
            return self.resolve_alias(model).or_else(|| model.strip_prefix("openrouter/").and_then(|m| self.resolve_alias(m)));
        }
        // "Default · Claude Opus 5.5 · Claude Code": exactly one segment of the display name must name a card.
        let mut hits: Vec<usize> = name.split('·').filter_map(|part| self.resolve_alias(part.trim())).collect();
        hits.sort_unstable();
        hits.dedup();
        if hits.len() == 1 { Some(hits[0]) } else { None }
    }
}

/// Devin names that are not one model: `adaptive` routes each request, the family aliases always
/// follow the newest version, `fusion-*` pairs a lead with a sidekick, and the Fast/priority/Ultrafast
/// ids are billed above every card's standard price. They stay unrated rather than borrow a card.
const DEVIN_DYNAMIC: [&str; 9] = ["adaptive", "swe", "opus", "sonnet", "claude", "fable", "gpt", "codex", "gemini"];

fn unrated_route(provider: &str, model: &str) -> bool {
    provider == "devin"
        && (DEVIN_DYNAMIC.contains(&model)
            || model.starts_with("fusion-")
            || ["-fast", "-priority", "-lightning"].iter().any(|s| model.ends_with(s)))
}

/// Size and speed tiers are different models, not misspellings: `gpt-6-luna-mini` must not borrow
/// `gpt-6-luna`'s card (a PandaCode guard on top of upstream's digit check).
const TIERS: [&str; 14] = ["mini", "nano", "micro", "tiny", "small", "lite", "flash", "air", "turbo", "pro", "max", "ultra", "plus", "highspeed"];

/// Model-family variant tokens that identify distinct sibling models sharing the same version digits:
/// `gemini-4-neon`, `gemini-4-carbon`, `gemini-4-hydrogen` and `gemini-pro-orchestrator-neon` must
/// never fuzz into `openrouter-gemini-4-argon`, and `gpt-6.1-terra-pro` must never borrow `gpt-6.1-sol-pro`.
const VARIANTS: [&str; 9] = ["neon", "carbon", "argon", "hydrogen", "orchestrator", "sol", "terra", "luna", "astra"];

/// Compares whole name tokens, so a tier or variant word inside another word ("mini" in "gemini") never counts.
fn tier_differs(name: &str, card: &Card) -> bool {
    let tokens = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_ascii_alphanumeric()).map(str::to_ascii_lowercase).filter(|t| !t.is_empty()).collect()
    };
    let wanted = tokens(name);
    let have: Vec<String> = tokens(&card.id).into_iter().chain(tokens(&card.model)).collect();
    TIERS.iter().chain(&VARIANTS).any(|t| wanted.iter().any(|w| w == t) != have.iter().any(|h| h == t))
}

fn digits(key: &str) -> String {
    key.chars().filter(char::is_ascii_digit).collect()
}

/// `difflib.SequenceMatcher(None, a, b).ratio()` for short keys (no junk; autojunk needs 200+ chars).
pub(super) fn ratio(a: &str, b: &str) -> f64 {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut b2j: HashMap<u8, Vec<usize>> = HashMap::new();
    for (j, c) in b.iter().enumerate() {
        b2j.entry(*c).or_default().push(j);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| {
        let (mut besti, mut bestj, mut best) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next = HashMap::new();
            for &j in b2j.get(c).map_or(&[][..], Vec::as_slice) {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                next.insert(j, k);
                if k > best {
                    (besti, bestj, best) = (i + 1 - k, j + 1 - k, k);
                }
            }
            j2len = next;
        }
        (besti, bestj, best)
    };
    let (mut matched, mut queue) = (0, vec![(0, a.len(), 0, b.len())]);
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            matched += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    2.0 * matched as f64 / (a.len() + b.len()) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_health;
    use crate::panda_router::{resolve_card, tier_key, PoolModel};

    #[test]
    fn gemini_4_variants_never_collide_with_argon() {
        let catalog = catalog().unwrap();
        let argon = catalog.by_id("openrouter-gemini-4-argon").expect("argon card exists");

        // Gemini 4 Neon, Carbon and Hydrogen resolve to their own cards, never fuzzy-matched into
        // openrouter-gemini-4-argon; an unprofiled Neon-named model stays unrated.
        for (provider, model, name, want) in [
            ("antigravity", "gemini-4-neon", "Gemini 4 Neon", Some("gemini-4-neon")),
            ("antigravity", "gemini-4-carbon", "Gemini 4 Carbon", Some("gemini-4-carbon")),
            ("antigravity", "gemini-4-hydrogen", "Gemini 4 Hydrogen", Some("gemini-4-hydrogen")),
            ("antigravity", "gemini-pro-orchestrator-neon", "Gemini Pro Orchestrator Neon", None),
            ("opencode", "google/gemini-4-neon", "Gemini 4 Neon", Some("gemini-4-neon")),
            ("opencode", "google/gemini-4-carbon", "Gemini 4 Carbon", Some("gemini-4-carbon")),
            ("opencode", "google/gemini-4-hydrogen", "Gemini 4 Hydrogen", Some("gemini-4-hydrogen")),
            ("opencode", "openrouter/google/gemini-4-neon", "Gemini 4 Neon", Some("gemini-4-neon")),
            ("opencode", "openrouter/google/gemini-4-carbon", "Gemini 4 Carbon", Some("gemini-4-carbon")),
            ("antigravity", "default", "Default · Gemini 4 Neon · Antigravity", Some("gemini-4-neon")),
            ("antigravity", "default", "Default · Gemini 4 Carbon · Antigravity", Some("gemini-4-carbon")),
            ("antigravity", "default", "Default · Gemini 4 Hydrogen · Antigravity", Some("gemini-4-hydrogen")),
        ] {
            let resolved = catalog.resolve(provider, model, name);
            assert_ne!(resolved, Some(argon), "{provider} {model} ({name}) falsely resolved to argon");
            assert_eq!(resolved, want.and_then(|id| catalog.by_id(id)), "{provider} {model} ({name})");
            assert_eq!(resolve_card(provider, model, name), want);
        }

        // Argon itself still resolves cleanly across harnesses and minor typos.
        for (provider, model, name) in [
            ("antigravity", "gemini-4-argon", "Gemini 4 Argon"),
            ("opencode", "gemini-4-argon", "Gemini 4 Argon"),
            ("opencode", "google/gemini-4-argon", "Gemini 4 Argon"),
            ("opencode", "openrouter/google/gemini-4-argon", "Gemini 4 Argon"),
            ("commandcode", "google/gemini-4-argon", "Gemini 4 Argon"),
            ("opencode", "gemni-4-argon", "typo"),
        ] {
            assert_eq!(catalog.resolve(provider, model, name), Some(argon), "{provider} {model}");
            assert_eq!(resolve_card(provider, model, name), Some("openrouter-gemini-4-argon"));
        }
    }

    #[test]
    fn antigravity_harness_mappings_resolve_current_and_legacy_models() {
        let cases = [
            // Current Antigravity models with catalog cards
            ("gemini-4-argon", Some("openrouter-gemini-4-argon")),
            ("claude-opus-5-5", Some("claude-opus-5.5")),
            ("claude-sonnet-5-5", Some("claude-sonnet-5.5")),
            ("gpt-oss-120b-medium", Some("openrouter-gpt-oss-120b")),
            // Legacy Antigravity models preserved
            ("gemini-3.1-pro", Some("openrouter-gemini-3.1-pro-preview")),
            ("gemini-3.1-pro-preview", Some("openrouter-gemini-3.1-pro-preview")),
            ("gemini-3.5-flash", Some("openrouter-gemini-3.5-flash")),
            ("claude-sonnet-4-6", Some("claude-sonnet-4.6")),
            ("claude-opus-4-6", Some("claude-opus-4.6")),
            ("gpt-oss-120b", Some("openrouter-gpt-oss-120b")),
        ];
        for (model, want) in cases {
            assert_eq!(resolve_card("antigravity", model, model), want, "antigravity {model}");
        }
    }

    #[test]
    fn model_health_and_resolve_keep_neon_carbon_distinct_from_argon() {
        let pm = |provider: &str, model: &str, name: &str| PoolModel {
            provider: provider.into(),
            model: model.into(),
            name: name.into(),
        };
        let ag_neon = pm("antigravity", "gemini-4-neon", "Gemini 4 Neon");
        let ag_carbon = pm("antigravity", "gemini-4-carbon", "Gemini 4 Carbon");
        let ag_argon = pm("antigravity", "gemini-4-argon", "Gemini 4 Argon");
        let cc_argon = pm("commandcode", "google/gemini-4-argon", "Gemini 4 Argon");
        let oc_argon = pm("opencode", "openrouter/google/gemini-4-argon", "Gemini 4 Argon");
        let oc_neon = pm("opencode", "gemini-4-neon", "Gemini 4 Neon");
        let oc_carbon = pm("opencode", "gemini-4-carbon", "Gemini 4 Carbon");

        // Distinct tier keys: Neon and Carbon keep their own cards, never merged into Argon.
        assert_eq!(tier_key("antigravity", "gemini-4-neon", "Gemini 4 Neon"), ("gemini-4-neon".into(), Some("gemini-4-neon")));
        assert_eq!(tier_key("antigravity", "gemini-4-carbon", "Gemini 4 Carbon"), ("gemini-4-carbon".into(), Some("gemini-4-carbon")));
        assert_eq!(
            tier_key("antigravity", "gemini-4-argon", "Gemini 4 Argon"),
            ("openrouter-gemini-4-argon".into(), Some("openrouter-gemini-4-argon"))
        );

        let pool = vec![
            ag_neon.clone(),
            ag_carbon.clone(),
            ag_argon.clone(),
            cc_argon.clone(),
            oc_argon.clone(),
            oc_neon.clone(),
            oc_carbon.clone(),
        ];

        // Neon only fails over to another Neon, never to Argon or Carbon.
        assert_eq!(model_health::same_model_alternatives(&ag_neon, &pool), vec![oc_neon]);
        // Carbon only fails over to another Carbon, never to Argon or Neon.
        assert_eq!(model_health::same_model_alternatives(&ag_carbon, &pool), vec![oc_carbon]);
        // Argon fails over only to Argon cards on other providers, never to Neon or Carbon.
        assert_eq!(model_health::same_model_alternatives(&ag_argon, &pool), vec![cc_argon, oc_argon]);
    }

    #[test]
    fn devin_live_catalog_resolves_exactly_and_dynamic_routes_stay_unrated() {
        // Every non-Fusion model Devin's ACP `session/new` listed on 2026-11-29 (CLI 3000.14.30825).
        for (model, want) in [
            ("swe-2-1-medium", "devin-swe-2.1"),
            ("swe-2-high", "devin-swe-2"),
            ("swe-2-flash-medium", "devin-swe-2-flash"),
            ("claude-fable-5-2-medium", "claude-fable-5.2"),
            ("claude-opus-5-5-medium", "claude-opus-5.5"),
            ("gpt-6-2-astra-medium", "codex-gpt-6.2-astra"),
            ("gpt-6-astra-medium", "openrouter-gpt-6-astra"),
            ("gpt-6-sol-medium", "openrouter-gpt-6-sol"),
            ("gpt-6-luna-medium", "codex-gpt-6-luna"),
            ("gemini-4-carbon-medium", "gemini-4-carbon"),
            ("kimi-k3-1-pro-max", "openrouter-kimi-k3.1-pro"),
            ("glm-5-3-max", "openrouter-glm-5.3"),
            ("claude-sonnet-5-5-medium", "claude-sonnet-5.5"),
            ("gemini-3-8-flash-medium", "openrouter-gemini-3.8-flash"),
            ("claude-opus-4-7-medium", "claude-opus-4.7"),
            ("claude-opus-4-8-medium", "claude-opus-4.8"),
            ("claude-opus-5-medium", "claude-opus-5"),
            ("claude-5-fable-medium", "claude-fable-5"),
            ("claude-fable-5-1-medium", "claude-fable-5.1"),
            ("claude-sonnet-5-medium", "claude-sonnet-5"),
            ("claude-haiku-5-5-medium", "claude-haiku-5.5"),
            ("gemini-3-5-flash-medium", "openrouter-gemini-3.5-flash"),
            ("gemini-3-6-flash-medium", "openrouter-gemini-3.6-flash"),
            ("gemini-3-7-flash-medium", "openrouter-gemini-3.7-flash"),
            ("gemini-4-argon-medium", "openrouter-gemini-4-argon"),
            ("gemini-4-hydrogen-medium", "gemini-4-hydrogen"),
            ("gemini-4-neon-high", "gemini-4-neon"),
            ("gpt-5-6-sol-medium", "openrouter-gpt-5.6-sol"),
            ("gpt-5-6-terra-medium", "codex-gpt-5.6-terra"),
            ("gpt-5-6-luna-medium", "codex-gpt-5.6-luna"),
            ("gpt-6-2-sol-medium", "codex-gpt-6.2-sol"),
            ("gpt-6-1-sol-medium", "openrouter-gpt-6.1-sol"),
            ("gpt-6-1-terra-medium", "openrouter-gpt-6.1-terra"),
            ("glm-5-2", "openrouter-glm-5.2"),
            ("glm-5-2-1m", "openrouter-glm-5.2"),
            ("grok-4-6-medium", "grok-4.6"),
            ("grok-4-7-medium", "openrouter-grok-4.7"),
            ("muse-wonder-1-0-high", "muse-wonder-1.0"),
            ("nemotron-3-5-super-high", "openrouter-nemotron-3.5-super-vl"),
            ("nemotron-3-5-lightning-high", "openrouter-nemotron-3.5-lightning"),
            ("kimi-k3-high", "kimi-k3"),
            ("glm-5-3-flash-max", "openrouter-glm-5.3-flash"),
            ("deepseek-v4-flash-high", "openrouter-deepseek-v4-flash"),
            ("deepseek-v4-1-flash-1017-high", "openrouter-deepseek-v4.1-flash-1017"),
            ("swe-1-7-medium", "devin-swe-1.7"),
            ("claude-opus-4-6", "claude-opus-4.6"),
            ("claude-opus-4-6-thinking", "claude-opus-4.6"),
            ("claude-opus-4-6-1m", "claude-opus-4.6"),
            ("claude-opus-4-6-thinking-1m", "claude-opus-4.6"),
            ("gpt-5-4-none", "openrouter-gpt-5.4"),
            ("gpt-5-5-low", "openrouter-gpt-5.5"),
            ("gpt-5-4-mini-low", "openrouter-gpt-5.4-mini"),
            ("claude-sonnet-4-6", "claude-sonnet-4.6"),
            ("claude-sonnet-4-6-thinking", "claude-sonnet-4.6"),
            ("claude-sonnet-4-6-1m", "claude-sonnet-4.6"),
            ("claude-sonnet-4-6-thinking-1m", "claude-sonnet-4.6"),
            ("kimi-k2-6", "kimi-k2.6"),
            ("kimi-k2-7", "kimi-k2.7-code"),
            ("nemotron-3-ultra-high", "openrouter-nemotron-3-ultra"),
            ("swe-1-6", "devin-swe-1.6"),
            ("deepseek-v4-pro-high", "openrouter-deepseek-v4-pro"),
        ] {
            assert_eq!(resolve_card("devin", model, model), Some(want), "devin {model}");
        }
        // Exact SWE effort variants share their family card.
        for (model, want) in [
            ("swe-2-1", "devin-swe-2.1"),
            ("swe-2-1-low", "devin-swe-2.1"),
            ("swe-2-1-high", "devin-swe-2.1"),
            ("swe-2-1-xhigh", "devin-swe-2.1"),
            ("swe-2-1-max", "devin-swe-2.1"),
            ("swe-2-medium", "devin-swe-2"),
            ("swe-2-max", "devin-swe-2"),
            ("swe-2-flash-high", "devin-swe-2-flash"),
            ("swe-2-flash-max", "devin-swe-2-flash"),
            ("swe-1-7", "devin-swe-1.7"),
        ] {
            assert_eq!(resolve_card("devin", model, model), Some(want), "devin {model}");
        }
        // Adaptive, family aliases, Fusion pairs and pricier speed tiers never borrow a card.
        for model in [
            "adaptive",
            "swe",
            "opus",
            "sonnet",
            "gpt",
            "gemini",
            "fusion-claude-opus-5-5-medium-sidekick-swe-2-1-medium",
            "fusion-gemini-4-neon-high-sidekick-claude-haiku-5-5-medium",
            "swe-2-1-medium-lightning",
            "swe-2-high-lightning",
            "claude-opus-5-5-low-fast",
            "gpt-6-sol-medium-priority",
        ] {
            assert_eq!(resolve_card("devin", model, model), None, "devin {model}");
        }

        // Promotional free windows are never encoded: SWE cards carry list prices and tools.
        let catalog = catalog().unwrap();
        for (id, cost_in, cost_out) in [
            ("devin-swe-2.1", 2.0, 10.0),
            ("devin-swe-2", 3.0, 15.0),
            ("devin-swe-2-flash", 0.1, 0.5),
            ("devin-swe-1.7", 0.5, 2.5),
            ("devin-swe-1.6", 0.5, 2.5),
        ] {
            let card = &catalog.cards[catalog.by_id(id).unwrap()];
            assert_eq!((card.cost_in, card.cost_out, card.tools), (cost_in, cost_out, true), "{id}");
        }
        assert!(!catalog.cards[catalog.by_id("devin-swe-2-flash").unwrap()].vision);
    }

    #[test]
    fn audited_harness_gaps_resolve_and_unidentified_previews_stay_unrated() {
        for (provider, model, want) in [
            ("muse", "muse-ember-1.0", Some("muse-ember-1.0")),
            ("opencode", "meta/muse-ember-1.0", Some("muse-ember-1.0")),
            ("opencode", "zai-coding-plan/glm-5.4", Some("openrouter-glm-5.4")),
            ("zcode", "glm-5.4", Some("openrouter-glm-5.4")),
            ("opencode", "alibaba-token-plan/qwen4-max", Some("openrouter-qwen4-max")),
            ("opencode", "kilo/qwen/qwen4-max", Some("openrouter-qwen4-max")),
            ("opencode", "openrouter/qwen/qwen4-max", Some("openrouter-qwen4-max")),
            ("opencode", "openrouter/openai/gpt-6.1-terra", Some("openrouter-gpt-6.1-terra")),
            ("cursor", "cursor-grok-4.5", Some("grok-4.5")),
            ("cursor", "cursor-grok-4.6", Some("grok-4.6")),
            // Only third parties tie the early-access label to GLM-5.4; Pro tiers are other models.
            ("opencode", "bigmodel-glmx/glm-x-preview", None),
            ("zcode", "glm-x-preview[1m]", None),
            ("opencode", "openrouter/openai/gpt-6.1-terra-pro", None),
        ] {
            assert_eq!(resolve_card(provider, model, model), want, "{provider} {model}");
        }
    }
}
