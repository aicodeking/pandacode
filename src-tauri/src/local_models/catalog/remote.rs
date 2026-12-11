use super::*;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub(in crate::local_models) struct Overlay {
    pub refreshed_at_ms: Option<i64>,
    pub(super) stats: BTreeMap<String, HubStat>,
}

impl Overlay {
    pub fn load(dir: &std::path::Path) -> Result<Self> {
        secret_store::load(&dir.join(OVERLAY), LABEL)
    }

    pub(in crate::local_models) fn offers_model(&self, id: &str) -> bool {
        self.stats.get(id).is_some_and(|stat| stat.id == id
            && stat.offer.as_ref().and_then(|offer| dynamic_model(stat, offer)).is_some())
    }

}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct HubStat {
    pub(super) id: String,
    pub(super) trending_score: Option<f64>,
    #[serde(rename = "downloadsCount", alias = "downloads")]
    pub(super) downloads: Option<u64>,
    #[serde(default)]
    pub(super) fetched_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) offer: Option<HubOffer>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct HubOffer {
    pub(super) params: f64,
    pub(super) active: Option<f64>,
    pub(super) bits: u8,
    pub(super) bytes: u64,
    pub(super) license: String,
    pub(super) coding: bool,
}

#[derive(Deserialize)]
pub(super) struct HubTrend {
    #[serde(flatten)]
    pub(super) stat: HubStat,
    #[serde(default)]
    pub(super) private: Option<bool>,
    #[serde(default)]
    pub(super) gated: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) library_name: Option<String>,
    #[serde(default)]
    pub(super) pipeline_tag: Option<String>,
    #[serde(default)]
    pub(super) tags: Vec<String>,
    #[serde(default)]
    pub(super) safetensors: Option<HubTensors>,
}

#[derive(Deserialize)]
pub(super) struct HubTensors {
    pub(super) parameters: BTreeMap<String, u64>,
}

pub(super) fn trending_offer(trend: &HubTrend) -> Option<HubOffer> {
    let (_, name) = installer::parts(&trend.stat.id)?;
    if trend.private != Some(false)
        || trend.gated.as_ref().and_then(serde_json::Value::as_bool) != Some(false)
        || !trend.tags.iter().any(|tag| tag == "safetensors")
        || !(trend.library_name.as_deref() == Some("mlx") || trend.tags.iter().any(|tag| tag == "mlx"))
        || trend.pipeline_tag.as_deref() != Some("text-generation")
    {
        return None;
    }
    let name = name.to_ascii_lowercase();
    let coding = ["coder", "coding", "devstral", "codestral"].iter().any(|tag| name.contains(tag));
    if !coding && !["instruct", "chat"].iter().any(|tag| name.contains(tag))
        && !trend.tags.iter().any(|tag| tag == "conversational")
    {
        return None;
    }
    let fields: Vec<_> = name.split(['-', '_']).collect();
    let bits = fields.iter().enumerate().rev().find_map(|(index, part)| {
        let numeric = part.strip_suffix("bit")
            .or_else(|| fields.get(index + 1).filter(|next| **next == "bit").map(|_| *part))
            .or_else(|| part.strip_prefix("oq").map(|part| part.trim_end_matches(['e', 'm'])));
        numeric?.parse::<u8>().ok().filter(|bits| (2..=16).contains(bits))
    })?;
    let params = |field: &str| field.strip_suffix('b')?.parse::<f64>().ok()
        .filter(|value| (0.1..=1400.0).contains(value));
    let named_params = fields.iter().filter_map(|field| params(field)).max_by(f64::total_cmp);
    let tensor_bytes = trend.safetensors.as_ref().and_then(|tensors| {
        tensors.parameters.iter().try_fold(0u64, |total, (dtype, count)| {
            let width = match dtype.as_str() {
                "U8" | "I8" | "F8_E4M3" | "F8_E5M2" => 1,
                "BF16" | "F16" | "U16" | "I16" => 2,
                "F32" | "U32" | "I32" => 4,
                "F64" | "U64" | "I64" => 8,
                _ => return None,
            };
            total.checked_add(count.checked_mul(width)?)
        }).filter(|bytes| (10_000_000..=1_000_000_000_000).contains(bytes))
    });
    let bytes_per_param = (f64::from(bits) + 0.6) / 8.0;
    let params = named_params.or_else(|| tensor_bytes.map(|bytes| bytes as f64 / (1e9 * bytes_per_param)))?;
    let active = fields.iter().find_map(|field| {
        let field = field.strip_prefix('a')?;
        field.strip_suffix('b')?.parse::<f64>().ok().filter(|active| (0.1..=params).contains(active))
    });
    let estimate = (params * 1e9 * bytes_per_param).ceil() as u64;
    let bytes = tensor_bytes.filter(|&bytes| (estimate / 2..=estimate * 2).contains(&bytes)).unwrap_or(estimate);
    let license = trend.tags.iter().find_map(|tag| tag.strip_prefix("license:"))
        .filter(|license| license.len() <= 64 && license.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte)))
        .unwrap_or("unknown").to_owned();
    Some(HubOffer { params, active, bits, bytes, license, coding })
}

pub(super) fn dynamic_model(stat: &HubStat, offer: &HubOffer) -> Option<LocalCatalogModel> {
    let (_, name) = installer::parts(&stat.id)?;
    if !(0.1..=1400.0).contains(&offer.params) || !(2..=16).contains(&offer.bits)
        || !(10_000_000..=1_000_000_000_000).contains(&offer.bytes)
    {
        return None;
    }
    let mut found = hosts::Discovered::new(stat.id.clone());
    found.bytes = offer.bytes;
    let mut model = local_model(&found, LocalRuntime::Mlx);
    model.installed = false;
    model.custom_installed = false;
    model.name = name.replace(['-', '_'], " ");
    model.family = "MLX Community".into();
    model.description = "Public MLX Community model. Memory and model size may be estimated.".into();
    model.params_billions = offer.params;
    model.active_params_billions = offer.active;
    model.ram_required_bytes = offer.bytes.saturating_add(offer.bytes / 5).saturating_add(crate::local_models::hardware::GIB);
    model.quantization = format!("{}-bit", offer.bits);
    model.license.clone_from(&offer.license);
    if offer.coding {
        model.tags.push("sota-coding".into());
    }
    Some(model)
}

/// Only the explicit refresh IPC reaches this code.
pub(in crate::local_models) async fn refresh(state: &LocalModelsState) -> Result<LocalCatalogRefreshResult> {
    let client = hosts::client_builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let mut notes = Vec::new();
    let base = "https://huggingface.co/api/models";
    let mut trending_url = reqwest::Url::parse(base).expect("valid Hub API URL");
    trending_url.query_pairs_mut().extend_pairs([
        ("author", "mlx-community"),
        ("sort", "trendingScore"),
        ("limit", "100"),
        ("expand[]", "downloads"),
        ("expand[]", "trendingScore"),
        ("expand[]", "private"),
        ("expand[]", "gated"),
        ("expand[]", "library_name"),
        ("expand[]", "pipeline_tag"),
        ("expand[]", "tags"),
        ("expand[]", "safetensors"),
    ]);
    let top = hub_json::<Vec<HubTrend>>(client.get(trending_url))
        .await
        .unwrap_or_else(|error| {
            notes.push(format!("Hugging Face trending list: {error}"));
            Vec::new()
        });
    let mut live: BTreeMap<_, _> = top
        .into_iter()
        .take(100)
        .filter_map(|mut trend| {
            if matching(LocalRuntime::Mlx, &trend.stat.id).is_none() {
                trend.stat.offer = Some(trending_offer(&trend)?);
            } else {
                trend.stat.offer = None;
            }
            Some((trend.stat.id.clone(), trend.stat))
        })
        .collect();
    let mlx_ids: Vec<_> = curated()
        .iter()
        .filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .map(|entry| &entry.model.runtime_model_id)
        .collect();
    let missing: Vec<_> = mlx_ids
        .iter()
        .copied()
        .filter(|id| live.get(*id).is_none_or(|stat| !stat.complete()))
        .cloned()
        .collect();
    let mut lookups = stream::iter(missing.into_iter().map(|id| {
        let url = format!("{base}/{id}?expand%5B%5D=downloads&expand%5B%5D=trendingScore");
        let request = client.get(url).timeout(Duration::from_secs(5));
        async move { (id, hub_json::<HubStat>(request).await) }
    }))
    .buffer_unordered(6);
    while let Some((id, result)) = lookups.next().await {
        if let Ok(mut stat) = result {
            stat.offer = None;
            if stat.id == id {
                let entry = live.entry(id).or_insert_with(|| stat.clone());
                entry.downloads = stat.downloads.or(entry.downloads);
                entry.trending_score = stat.trending_score.or(entry.trending_score);
            }
        }
    }
    let curated_updated = mlx_ids.iter().filter(|id| live.get(**id).is_some_and(HubStat::complete)).count();
    let updated_count = live.values().filter(|stat| stat.complete()).count();
    let incomplete = mlx_ids.len() - curated_updated;
    notes.push(if incomplete == 0 {
        format!("Updated {curated_updated} of {} bundled MLX models.", mlx_ids.len())
    } else {
        format!("Updated {curated_updated} of {} bundled MLX models ({incomplete} incomplete or unavailable; prior download counts kept).", mlx_ids.len())
    });
    let new_offers = live.values().filter(|stat| stat.offer.is_some()).count();
    if new_offers > 0 { notes.push(format!("Found {new_offers} MLX Community offers.")); }
    notes.push("Hugging Face supplies the MLX trending and download rankings. Ollama uses bundled rankings.".into());
    let _write = crate::local_models::lock(&state.overlay_write);
    let overlay = state.overlay.load();
    let mut next = refreshed_overlay(
        &overlay,
        live.into_values().collect(),
        crate::storage::now(),
    );
    // Keep installed community models discoverable when they fall off the trending list.
    let mut unused: Vec<_> = next.stats.values().filter(|stat| {
        stat.offer.is_some() && state.mlx_inventory.model_path(&stat.id).is_none()
            && installer::managed_path(&state.dir, &stat.id).is_none_or(|path| !path.is_dir())
    }).map(|stat| (stat.fetched_at_ms, stat.id.clone())).collect();
    unused.sort_unstable_by(|a, b| b.cmp(a));
    for (_, id) in unused.into_iter().skip(100) {
        next.stats.remove(&id);
    }
    let refreshed_at_ms = next.refreshed_at_ms.unwrap_or_default();
    if *overlay != next {
        secret_store::update(&state.dir, OVERLAY, LABEL, |_: Overlay| next.clone())?;
        state.overlay.replace(next);
    }
    Ok(LocalCatalogRefreshResult {
        refreshed_at_ms,
        updated_count,
        source_notes: notes,
    })
}

pub(super) async fn hub_json<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T> {
    let response = hosts::send(request).await?;
    serde_json::from_value(hosts::response_json(response).await?)
        .map_err(|_| "Hugging Face returned invalid catalog data.".into())
}

pub(super) const TRENDING_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

impl HubStat {
    pub(super) fn complete(&self) -> bool {
        self.downloads.is_some() && self.trending_score.is_some()
    }
}

pub(super) fn refreshed_overlay(previous: &Overlay, stats: Vec<HubStat>, refreshed_at_ms: i64) -> Overlay {
    if stats
        .iter()
        .all(|stat| stat.downloads.is_none() && stat.trending_score.is_none())
    {
        return previous.clone();
    }
    let mut next = previous.clone();
    for stat in next.stats.values_mut() {
        stat.fetched_at_ms = stat.fetched_at_ms.or(previous.refreshed_at_ms);
    }
    for mut stat in stats {
        if stat.downloads.is_none() && stat.trending_score.is_none() {
            continue;
        }
        let prior = next.stats.get(&stat.id);
        stat.downloads = stat
            .downloads
            .or_else(|| prior.and_then(|prior| prior.downloads));
        if stat.trending_score.is_some() {
            stat.fetched_at_ms = Some(refreshed_at_ms);
        } else {
            stat.trending_score = prior.and_then(|prior| prior.trending_score);
            stat.fetched_at_ms = prior.and_then(|prior| prior.fetched_at_ms);
        }
        next.stats.insert(stat.id.clone(), stat);
    }
    next.refreshed_at_ms = Some(refreshed_at_ms);
    next
}

pub(super) fn live_score(stat: &HubStat, overlay: &Overlay, now_ms: i64) -> Option<f64> {
    let fetched = stat.fetched_at_ms.or(overlay.refreshed_at_ms)?;
    stat.trending_score
        .filter(|_| now_ms.saturating_sub(fetched) <= TRENDING_MAX_AGE_MS)
}

pub(super) fn live_trending_max(overlay: &Overlay, now_ms: i64) -> f64 {
    overlay
        .stats
        .values()
        .filter_map(|stat| live_score(stat, overlay, now_ms))
        .fold(0.0, f64::max)
}

pub(super) fn live_ranks(overlay: &Overlay) -> BTreeMap<&str, u32> {
    let mut downloads: Vec<_> = curated()
        .iter()
        .filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .filter_map(|entry| {
            let model = &entry.model;
            let id = model.runtime_model_id.as_str();
            let count = overlay.stats.get(id)?.downloads?;
            Some((id, count, model.popularity_rank))
        })
        .collect();
    // Keep the refreshed models in their original slots in the cross-runtime ranking.
    let mut slots: Vec<_> = downloads.iter().map(|&(_, _, rank)| rank).collect();
    let dynamic = overlay.stats.values().filter(|stat| stat.offer.is_some()).filter_map(|stat| {
        Some((stat.id.as_str(), stat.downloads?, u32::MAX))
    });
    let first_rank = curated().iter().map(|entry| entry.model.popularity_rank).max().unwrap_or_default() + 1;
    for (entry, rank) in dynamic.zip(first_rank..) {
        downloads.push(entry);
        slots.push(rank);
    }
    slots.sort_unstable();
    downloads.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    downloads
        .into_iter()
        .zip(slots)
        .map(|((id, _, _), rank)| (id, rank))
        .collect()
}

pub(super) fn apply_hub_stat(
    model: &mut LocalCatalogModel,
    overlay: &Overlay,
    ranks: &BTreeMap<&str, u32>,
    now_ms: i64,
    max: f64,
) {
    if model.runtime == LocalRuntime::Mlx {
        if let Some(stat) = overlay.stats.get(&model.runtime_model_id) {
            model.downloads_count = stat.downloads;
            if stat.trending_score.is_some() {
                model.trending_score = live_score(stat, overlay, now_ms)
                    .filter(|_| max > 0.0)
                    .map_or(0.0, |score| (score / max * 100.0).clamp(0.0, 100.0));
            }
        }
        if let Some(rank) = ranks.get(model.runtime_model_id.as_str()) {
            model.popularity_rank = *rank;
        }
    }
}

#[cfg(test)]
#[test]
pub(super) fn partial_catalog_refresh_preserves_counts_and_expires_old_trending_scores() {
    let entry = curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx)
        .unwrap();
    let stat = |id: &str, score: Option<f64>, downloads: Option<u64>| HubStat {
        id: id.into(),
        trending_score: score,
        downloads,
        fetched_at_ms: None,
        offer: None,
    };
    let id = &entry.model.runtime_model_id;
    let prior = refreshed_overlay(&Overlay::default(), vec![stat(id, Some(25.0), Some(20))], 1);
    let next = refreshed_overlay(&prior, vec![stat("another-model", Some(20.0), Some(30))], 2);
    let mut model = entry.model.clone();
    apply_hub_stat(
        &mut model,
        &next,
        &live_ranks(&next),
        2,
        live_trending_max(&next, 2),
    );
    assert_eq!(model.trending_score, 100.0);
    assert_eq!(model.downloads_count, Some(20));
    apply_hub_stat(
        &mut model,
        &next,
        &live_ranks(&next),
        TRENDING_MAX_AGE_MS + 2,
        live_trending_max(&next, TRENDING_MAX_AGE_MS + 2),
    );
    assert_eq!(model.trending_score, 0.0);
    assert_eq!(model.downloads_count, Some(20));
    let no_downloads = refreshed_overlay(
        &next,
        vec![stat(id, Some(42.0), None)],
        TRENDING_MAX_AGE_MS + 2,
    );
    apply_hub_stat(
        &mut model,
        &no_downloads,
        &live_ranks(&no_downloads),
        TRENDING_MAX_AGE_MS + 2,
        live_trending_max(&no_downloads, TRENDING_MAX_AGE_MS + 2),
    );
    assert_eq!(model.trending_score, 100.0);
    assert_eq!(model.downloads_count, Some(20));
}

#[cfg(test)]
#[test]
pub(super) fn retained_and_fresh_mlx_trending_scores_share_one_scale() {
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let mut entries = curated()
        .iter()
        .filter(|entry| entry.runtime == LocalCatalogRuntime::Mlx);
    let low = &entries.next().unwrap().model;
    let high = &entries.next().unwrap().model;
    let stat = |entry: &LocalCatalogModel, score| HubStat {
        id: entry.runtime_model_id.clone(),
        trending_score: Some(score),
        downloads: Some(1),
        fetched_at_ms: None,
        offer: None,
    };
    let now = crate::storage::now();
    let previous = refreshed_overlay(&Overlay::default(), vec![stat(low, 10.0)], now - 1_000);
    state.overlay.replace(refreshed_overlay(&previous, vec![stat(high, 90.0)], now));
    let catalog = models(&state, &SystemHardware::default());
    let score = |id: &str| {
        catalog
            .iter()
            .find(|entry| entry.id == id)
            .unwrap()
            .trending_score
    };
    assert!((score(&low.id) - 100.0 / 9.0).abs() < 1e-8);
    assert_eq!(score(&high.id), 100.0);
}

#[cfg(test)]
#[test]
pub(super) fn failed_empty_mlx_refresh_keeps_the_last_success_and_bundled_scores() {
    let entry = curated()
        .iter()
        .find(|entry| entry.runtime == LocalCatalogRuntime::Mlx && entry.model.trending_score > 0.0)
        .unwrap();
    let mut model = entry.model.clone();
    let bundled = model.trending_score;
    let empty = refreshed_overlay(&Overlay::default(), vec![], 42);
    assert_eq!(empty.refreshed_at_ms, None);
    apply_hub_stat(&mut model, &empty, &live_ranks(&empty), 42, 0.0);
    assert_eq!(model.trending_score, bundled);

    let previous = refreshed_overlay(
        &empty,
        vec![HubStat {
            id: "another-model".into(),
            downloads: Some(10),
            trending_score: Some(20.0),
            fetched_at_ms: None,
            offer: None,
        }],
        43,
    );
    let expired = TRENDING_MAX_AGE_MS + 44;
    let next = refreshed_overlay(&previous, vec![], expired);
    assert_eq!(next.refreshed_at_ms, Some(43));
    assert_eq!(live_trending_max(&next, expired), 0.0);
    apply_hub_stat(&mut model, &next, &live_ranks(&next), expired, 0.0);
    assert_eq!(model.trending_score, bundled);
}

#[test]
pub(super) fn explicit_trending_refresh_can_add_a_public_installable_mlx_offer() {
    let id = "mlx-community/Fixture-Coder-20B-A3B-4bit";
    let fixture = serde_json::json!({
        "id": id, "downloads":1234, "trendingScore":42.0,
        "private":false, "gated":false, "library_name":"mlx", "pipeline_tag":"text-generation",
        "tags":["mlx","safetensors","license:apache-2.0"],
        "safetensors":{"parameters":{"U32":2_900_000_000u64}}
    });
    assert!(matching(LocalRuntime::Mlx, id).is_none());
    let mut trend: HubTrend = serde_json::from_value(fixture.clone()).unwrap();
    let offer = trending_offer(&trend).unwrap();
    assert_eq!((offer.params, offer.active, offer.bits), (20.0, Some(3.0), 4));
    assert_eq!(offer.bytes, 11_600_000_000);
    trend.stat.offer = Some(offer);
    let directory = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(directory.0.clone()).unwrap();
    let overlay = refreshed_overlay(&Overlay::default(), vec![trend.stat], crate::storage::now());
    assert!(overlay.offers_model(id));
    state.overlay.replace(overlay);
    let row = models(&state, &SystemHardware::default()).into_iter()
        .find(|model| model.runtime_model_id == id).unwrap();
    assert_eq!(row.host_id, hosts::MLX);
    assert_eq!(row.downloads_count, Some(1234));
    assert!(row.trending_score > 0.0);
    assert!(!row.installed && !row.custom_installed);
    for (field, value) in [
        ("id", serde_json::json!("stranger/Fixture-Coder-20B-4bit")),
        ("gated", serde_json::json!("manual")),
        ("private", serde_json::json!(true)),
        ("pipeline_tag", serde_json::json!("image-to-text")),
    ] {
        let mut unsafe_offer = fixture.clone();
        unsafe_offer[field] = value;
        assert!(trending_offer(&serde_json::from_value(unsafe_offer).unwrap()).is_none());
    }
}
