use super::*;

pub(super) fn clean_text(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.len() <= max && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

pub(in crate::local_models) fn is_explicit_ollama_cloud_model(name: &str) -> bool {
    let model = name.trim().rsplit('/').next().unwrap_or_default();
    let model = model.to_ascii_lowercase();
    if let Some((base, tag)) = model.rsplit_once(':') {
        let tag = tag.trim();
        return tag == "cloud"
            || tag.ends_with("-cloud")
            || tag == "latest" && base.ends_with("-cloud");
    }
    model.ends_with("-cloud")
}

pub(in crate::local_models) fn ollama_tag(model: &Value) -> Option<Discovered> {
    let id = clean_text(&model["model"], 256).or_else(|| clean_text(&model["name"], 256))?;
    let explicit_cloud = is_explicit_ollama_cloud_model(&id);
    let id = catalog::ollama_runtime_id(&id).to_owned();
    Some(Discovered {
        id,
        bytes: model["size"].as_u64().unwrap_or_default(),
        context: model["context_length"].as_u64().filter(|value| *value > 0),
        family: clean_text(&model["details"]["family"], 64),
        params: model["details"]["parameter_size"]
            .as_str()
            .and_then(|s| s.strip_suffix('B'))
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|n| n.is_finite() && *n > 0.0),
        quantization: clean_text(&model["details"]["quantization_level"], 64),
        remote: explicit_cloud
            || model["remote_host"]
                .as_str()
                .is_some_and(|value| !value.trim().is_empty()),
        remote_host: clean_text(&model["remote_host"], 256).map(|host| redact_error(&host, None)),
        tools: None,
        artifact: model_digest(model["digest"].as_str().unwrap_or_default()),
        wire_tools_rejected: false,
        show_artifact: None,
    })
}

pub(in crate::local_models) async fn ollama_inventory_entry(conn: &Connection, id: &str) -> Result<Option<Discovered>> {
    let response = conn.json("/api/tags").await?;
    let models = response["models"].as_array().ok_or("Ollama did not return its model inventory.")?;
    let mut incomplete = false;
    for model in models {
        match ollama_tag(model) {
            Some(found) if found.id == catalog::ollama_runtime_id(id) => return Ok(Some(found)),
            Some(_) => {}
            None => incomplete = true,
        }
    }
    if incomplete {
        return Err("Ollama returned incomplete model inventory.".into());
    }
    Ok(None)
}

pub(super) fn model_digest(value: &str) -> Option<String> {
    let digest = value.strip_prefix("sha256:").unwrap_or(value);
    (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
}

pub(in crate::local_models) fn apply_ollama_show(model: &mut Discovered, show: &Value) {
    if let Some(artifact) = show["digest"].as_str().and_then(model_digest) {
        if model.artifact.as_ref().is_some_and(|previous| previous != &artifact) {
            model.wire_tools_rejected = false;
            model.tools = None;
        }
        model.artifact = Some(artifact);
    }
    let weights = show["modelfile"].as_str().and_then(|file| {
        file.lines().find_map(|line| {
            let path = line.strip_prefix("FROM ")?.trim();
            model_digest(path.rsplit_once("sha256-")?.1)
        })
    });
    if let Some(weights) = weights {
        if model.show_artifact.as_ref().is_some_and(|previous| previous != &weights) {
            model.wire_tools_rejected = false;
            model.tools = None;
        }
        model.show_artifact = Some(weights);
    }
    if let Some(capabilities) = show["capabilities"].as_array() {
        model.tools = Some(capabilities.iter().any(|capability| capability == "tools"));
    }
    if let Some(context) = show["model_info"]
        .as_object()
        .and_then(|info| {
            let architecture = info.get("general.architecture").and_then(Value::as_str);
            architecture
                .and_then(|arch| info.get(&format!("{arch}.context_length")))
                .and_then(Value::as_u64)
                .or_else(|| {
                    info.iter()
                        .filter(|(field, _)| field.ends_with(".context_length"))
                        .filter_map(|(_, value)| value.as_u64())
                        .max()
                })
        })
        .filter(|value| *value > 0)
    {
        model.context = Some(context);
    }
    match ollama_locality(show) {
        OllamaLocality::Cloud(host) => {
            model.remote = true;
            model.remote_host = host.or_else(|| model.remote_host.take());
        }
        OllamaLocality::Local | OllamaLocality::Unknown => {}
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::local_models) enum OllamaLocality {
    Local,
    Cloud(Option<String>),
    Unknown,
}

pub(in crate::local_models) fn ollama_locality(show: &Value) -> OllamaLocality {
    match show.get("remote_host") {
        Some(Value::String(host)) if !host.trim().is_empty() => {
            return OllamaLocality::Cloud(
                clean_text(&show["remote_host"], 256).map(|host| redact_error(&host, None)),
            );
        }
        None => {}
        Some(Value::String(host)) if host.is_empty() => {}
        _ => return OllamaLocality::Unknown,
    }
    if show.get("error").is_some()
        || show
            .get("remote_model")
            .is_some_and(|value| value.as_str() != Some(""))
    {
        return OllamaLocality::Unknown;
    }
    if show["model_info"].as_object().is_some_and(|info| {
        clean_text(&show["model_info"]["general.architecture"], 64).is_some()
            || info.iter().any(|(key, value)| {
                key.ends_with(".context_length") && value.as_u64().is_some_and(|n| n > 0)
            })
    }) {
        OllamaLocality::Local
    } else {
        OllamaLocality::Unknown
    }
}

pub(in crate::local_models) fn ollama_reported_context(show: &Value) -> Option<u64> {
    show["serving_context_length"]
        .as_u64()
        .filter(|&value| value > 0)
}

pub(in crate::local_models) fn ollama_num_ctx(show: &Value) -> Option<u64> {
    ollama_reported_context(show)
        .or_else(|| ollama_parameter_context(show))
        .or_else(|| configured_num_ctx(&show["modelfile"], true))
}

pub(in crate::local_models) fn ollama_parameter_context(show: &Value) -> Option<u64> {
    let parameters = &show["parameters"];
    parameters["num_ctx"]
        .as_u64()
        .filter(|&value| value > 0)
        .or_else(|| configured_num_ctx(parameters, false))
}

pub(super) fn configured_num_ctx(text: &Value, modelfile: bool) -> Option<u64> {
    text.as_str()?.lines().rev().find_map(|line| {
        let mut fields = line.split_whitespace();
        if modelfile && !fields.next()?.eq_ignore_ascii_case("PARAMETER") {
            return None;
        }
        if fields.next()? != "num_ctx" {
            return None;
        }
        fields
            .next()?
            .parse::<u64>()
            .ok()
            .filter(|&value| value > 0)
    })
}

pub(in crate::local_models) async fn ollama_show(conn: &Connection, id: &str) -> Result<Value> {
    let request = conn
        .request(reqwest::Method::POST, "/api/show")
        .json(&serde_json::json!({"model":id}));
    conn.request_json(request.timeout(Duration::from_millis(450)))
        .await
}

pub(super) fn ollama_loaded(host: &Host, scope: EndpointScope, ps: &Value) -> Option<Vec<LocalLoadedModel>> {
    Some(
        ps["models"]
            .as_array()?
            .iter()
            .take(512)
            .filter_map(|model| {
                let id =
                    clean_text(&model["model"], 256).or_else(|| clean_text(&model["name"], 256))?;
                let name = catalog::matching(host.runtime, &id)
                    .map_or_else(|| id.clone(), |entry| entry.model.name.clone());
                Some(LocalLoadedModel {
                    can_unload: scope != EndpointScope::External
                        && !is_explicit_ollama_cloud_model(&id)
                        && model["remote_host"].as_str().is_none_or(|remote| remote.trim().is_empty()),
                    model_id: catalog::model_key(&host.id, catalog::ollama_runtime_id(&id)),
                    name,
                    runtime: host.runtime,
                    host_id: host.id.clone(),
                    host_name: host.name.clone(),
                    memory_bytes: model["size"].as_u64().unwrap_or_default(),
                    vram_bytes: model["size_vram"].as_u64(),
                    context_window: model["context_length"].as_u64().filter(|&value| value > 0),
                    expires_at_ms: model["expires_at"]
                        .as_str()
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|when| when.timestamp_millis()),
                })
            })
            .collect(),
    )
}

pub(in crate::local_models) fn restrict_ollama_residency(models: &mut [LocalLoadedModel], inventory: &[Discovered]) {
    fn latest_alias(id: &str) -> &str {
        id.strip_suffix(":latest").unwrap_or(id)
    }
    for model in models.iter_mut().filter(|model| model.can_unload && model.runtime == LocalRuntime::Ollama) {
        let Some((_, runtime_id)) = model.model_id.split_once('/') else { continue; };
        model.can_unload = !is_explicit_ollama_cloud_model(runtime_id)
            && !inventory.iter().any(|found| found.remote && latest_alias(&found.id) == latest_alias(runtime_id));
    }
}
