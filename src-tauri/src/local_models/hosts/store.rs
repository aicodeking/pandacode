use super::*;
use std::sync::Arc;

pub(in crate::local_models) fn normalized_endpoint(raw: &str) -> Result<String> {
    Ok(validate_endpoint_url(raw)?.url.as_str().trim_end_matches('/').to_owned())
}

pub(super) fn checked_input(input: &LocalHostInput, id: String) -> Result<Host> {
    let name = input.name.trim();
    if name.is_empty() || name.len() > 100 || name.chars().any(char::is_control) {
        return Err("Enter a host name up to 100 bytes.".into());
    }
    let endpoint = validate_endpoint_url(&input.url)?;
    if id == MLX {
        crate::local_models::mlx_runtime::managed_endpoint_url(&input.url)?;
    }
    let capacity = |value: Option<f64>| match value {
        Some(value) if !(1.0..=16_384.0).contains(&value) => {
            Err("Host RAM and bandwidth must each be between 1 and 16384.".to_owned())
        }
        value => Ok(value),
    };
    if input.hardware_vram_gb.is_some_and(|vram| !(1..=4096).contains(&vram)) {
        return Err("Host GPU VRAM must be between 1 and 4096 GiB.".into());
    }
    Ok(Host {
        id,
        name: name.into(),
        enabled: input.enabled,
        network_scope: None,
        endpoint_url_updated_at_ms: None,
        allow_unattended_ollama: input.runtime == LocalRuntime::Ollama && input.allow_unattended_ollama,
        hardware_ram_gb: capacity(input.hardware_ram_gb)?,
        hardware_bandwidth_gbs: capacity(input.hardware_bandwidth_gbs)?,
        hardware_vram_gb: input.hardware_vram_gb,
        runtime: input.runtime,
        url: endpoint.url.as_str().trim_end_matches('/').into(),
        has_api_key: false,
        secret_ref: None,
    })
}

pub(super) fn require_secure_auth(scope: EndpointScope, url: &Url, has_key: bool) -> Result<()> {
    if has_key && scope == EndpointScope::External && url.scheme() != "https" {
        return Err("External model hosts require HTTPS to use an API key.".into());
    }
    Ok(())
}

pub(super) fn checked_key(key: &str) -> Result<&str> {
    let key = key.trim();
    if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| (33..=126).contains(&b)) {
        return Err("Enter a valid API key.".into());
    }
    Ok(key)
}

pub(in crate::local_models) async fn save_host(state: &std::sync::Arc<LocalModelsState>, input: LocalHostInput) -> Result<LocalHostInfo> {
    let mut network_scope = None;
    let previous = input.id.as_deref().map(|id| state.host(id)).transpose()?;
    if previous.as_ref().is_none_or(|previous| !previous.builtin() && normalized_endpoint(&input.url).ok().as_deref() != Some(previous.url.as_str())) {
        let mut endpoint = validate_endpoint_url(&input.url)?;
        if endpoint.is_external_name() {
            if let Ok(addresses) = lookup_addrs(&endpoint).await {
                pin_addresses(&mut endpoint, addresses, true)?;
                network_scope = Some(endpoint.scope);
            }
        }
    }
    let state = state.clone();
    crate::blocking(move || save_host_info_with_cleanup(&state, input, network_scope, |reference| {
        secret_store::try_remove(SERVICE, reference)
    })).await
}

pub(super) fn save_host_info_with_cleanup(
    state: &LocalModelsState,
    input: LocalHostInput,
    network_scope: Option<EndpointScope>,
    remove: impl FnMut(&str) -> Result<()>,
) -> Result<LocalHostInfo> {
    save_host_with_cleanup(state, input, network_scope, remove).map(|(host, warning)| {
        let mut info = host_info(state, &host);
        info.warning = warning.or(info.warning);
        info
    })
}

#[cfg(test)]
pub(in crate::local_models) fn save_host_fixture(state: &LocalModelsState, input: LocalHostInput) -> Result<Host> {
    save_host_with_cleanup(state, input, None, |reference| {
        secret_store::try_remove(SERVICE, reference)
    })
    .map(|(host, _)| host)
}

pub(super) fn save_host_with_cleanup(
    state: &LocalModelsState,
    mut input: LocalHostInput,
    network_scope: Option<EndpointScope>,
    remove: impl FnMut(&str) -> Result<()>,
) -> Result<(Host, Option<String>)> {
    let builtin = input
        .id
        .as_ref()
        .and_then(|id| builtins().into_iter().find(|host| &host.id == id));
    let id = input
        .id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let gate = state.revocation_gate(&id);
    let mut revocation = gate.write().unwrap_or_else(|error| error.into_inner());
    let _write = crate::local_models::lock(&state.config_write);
    let mut config = crate::local_models::lock(&state.config).clone();
    if !config.staged_secret_refs.is_empty() {
        if let Ok(saved) = Config::load(&state.dir) {
            if saved.staged_secret_refs.is_empty() {
                return Err("A previous credential update could not be confirmed. Restart PandaCode before saving this host again.".into());
            }
        }
    }
    if let Err(error) = recover_credentials(&state.dir, &mut config) {
        eprintln!("{error}");
    }
    *crate::local_models::lock(&state.config) = config.clone();
    let all = config.hosts();
    let previous = input
        .id
        .as_ref()
        .map(|id| {
            all.iter()
                .find(|h| &h.id == id)
                .ok_or("That host is no longer configured.")
        })
        .transpose()?;
    if previous.is_none() && config.custom_hosts.len() >= 32 {
        return Err("At most 32 custom model hosts can be saved.".into());
    }
    if let Some(builtin) = &builtin {
        input.runtime = builtin.runtime;
        input.name = builtin.name.clone();
        if input.url.trim().is_empty() {
            input.url = previous.map_or(&builtin.url, |host| &host.url).clone();
        }
        if validate_endpoint_url(&input.url)?.scope != EndpointScope::Loopback {
            return Err("Built-in endpoints must use a loopback address. Add a separate host for LAN or external endpoints.".into());
        }
    }
    let mut host = checked_input(&input, id)?;
    let same_url = previous.filter(|prior| normalized_endpoint(&prior.url).ok().as_deref() == Some(host.url.as_str()));
    host.network_scope = match same_url {
        Some(prior) => prior.network_scope,
        None => network_scope.filter(|scope| *scope == EndpointScope::Lan),
    };
    let had_key = previous.is_some_and(|host| host.has_api_key);
    let old_ref = previous.and_then(Host::credential_ref).map(str::to_owned);
    let endpoint_changed = previous.is_some_and(|prior| {
        normalized_endpoint(&prior.url).ok().as_deref() != Some(host.url.as_str())
            || prior.runtime != host.runtime
    });
    if endpoint_changed {
        host.allow_unattended_ollama = false;
    }
    host.endpoint_url_updated_at_ms = previous.and_then(|prior| {
        if normalized_endpoint(&prior.url).ok().as_deref() != Some(host.url.as_str()) {
            Some(crate::storage::now())
        } else {
            prior.endpoint_url_updated_at_ms
        }
    });
    let new_key = input
        .api_key
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(checked_key)
        .transpose()?;
    let key_changed =
        new_key.is_some() || input.clear_api_key == Some(true) || had_key && endpoint_changed;
    host.has_api_key = if key_changed {
        new_key.is_some()
    } else {
        had_key
    };
    let endpoint = host.endpoint()?;
    require_secure_auth(endpoint.scope, &endpoint.url, host.has_api_key)?;
    host.secret_ref = if key_changed {
        new_key.map(|_| format!("{}{}", host.secret_prefix(), uuid::Uuid::new_v4()))
    } else {
        previous.and_then(|host| host.secret_ref.clone())
    };
    let mut next = config.clone();
    if endpoint_changed {
        next.inventory.remove(&host.id);
        if next
            .default_model_key
            .as_ref()
            .is_some_and(|key| key.starts_with(&format!("{}/", host.id)))
        {
            next.default_model_key = None;
        }
    }
    let retained_key = (!key_changed)
        .then(|| previous.and_then(Host::key))
        .flatten();
    let effective = new_key.or(retained_key.as_deref());
    let source = previous.map(|previous| (previous.id.as_str(), config.probe_epoch(&previous.id)));
    let draft = DraftProbe::take_if_matching(state, &host, effective, source).filter(|draft| {
        crate::local_models::lock(&state.probes)
            .get(&host.id)
            .is_none_or(|cached| draft.started() >= cached.started())
    });
    if let Some(probe) = &draft {
        if same_url.is_none() && validate_endpoint_url(&host.url)?.is_external_name() {
            if network_scope.is_some_and(|scope| scope != probe.result.scope) {
                return Err("The endpoint changed network scope after its test. Test the host again before saving.".into());
            }
            if probe.result.scope == EndpointScope::Lan {
                host.network_scope = Some(EndpointScope::Lan);
            }
        }
        next.inventory.insert(host.id.clone(), probe.models.clone());
    }
    if host.builtin() {
        next.builtin_overrides.insert(host.id.clone(), host.clone());
    } else if let Some(existing) = next.custom_hosts.iter_mut().find(|h| h.id == host.id) {
        *existing = host.clone();
    } else {
        next.custom_hosts.push(host.clone());
    }
    let staged_key = host.secret_ref.as_deref().zip(new_key);
    if let Some((reference, value)) = staged_key {
        let mut journal = config.clone();
        journal.staged_secret_refs.push(reference.to_owned());
        journal.save(&state.dir)?;
        *crate::local_models::lock(&state.config) = journal;
        secret_store::set(SERVICE, reference, value)?;
        // The commit publishes the new reference and clears its journal entry atomically.
    }
    if key_changed {
        next.pending_secret_deletions.extend(old_ref);
    }
    // A failed parent sync can follow a successful rename. Keep the staged key
    // until journal recovery can see which config reached the filesystem.
    let previous_revision = config.config_epoch(&host.id);
    next.change_host(&host.id);
    next.save(&state.dir)?;
    config = next;
    *crate::local_models::lock(&state.config) = config.clone();
    *revocation = config.config_epoch(&host.id);
    if previous.is_some_and(|prior| prior.same_config(&host)) {
        // A save invalidates prior authorization even when the endpoint and
        // credentials are unchanged. Its observed residency is still valid.
        state.preserve_host_residency(&host.id, previous_revision, *revocation);
    }
    state.cancel_turns_for_host(&host.id);
    crate::local_models::installer::cancel_host(state, &host.id);
    drop(revocation);
    if let Some(draft) = draft.filter(|_| host.enabled) {
        crate::local_models::lock(&state.probes).insert(host.id.clone(), draft);
        state.note_checked();
    } else if endpoint_changed || key_changed || !host.enabled {
        crate::local_models::lock(&state.probes).remove(&host.id);
    }
    if endpoint_changed || !host.enabled {
        state.clear_recent(&host.id, None);
    }
    if host.id == MLX && (endpoint_changed || !host.enabled) {
        if let Err(error) = state.mlx.shutdown() {
            eprintln!("{error}");
        }
    }
    state.publish_monitor(&crate::local_models::lock(&state.config));
    let warning = cleanup_credentials(&state.dir, &mut config, remove)
        .err()
        .map(|error| {
            format!(
                "Host saved, but removing the previous API key failed and will be retried: {error}"
            )
        });
    *crate::local_models::lock(&state.config) = config;
    Ok((host, warning))
}

pub(in crate::local_models) fn recover_credentials(dir: &std::path::Path, config: &mut Config) -> Result<()> {
    if !config.staged_secret_refs.is_empty() {
        let mut next = config.clone();
        let hosts = next.hosts();
        for reference in std::mem::take(&mut next.staged_secret_refs) {
            if !hosts
                .iter()
                .any(|host| host.credential_ref() == Some(&reference))
                && !next.pending_secret_deletions.contains(&reference)
            {
                next.pending_secret_deletions.push(reference);
            }
        }
        next.save(dir)?;
        *config = next;
    }
    cleanup_credentials(dir, config, |reference| {
        secret_store::try_remove(SERVICE, reference)
    })
}

pub(super) fn cleanup_credentials(
    dir: &std::path::Path,
    config: &mut Config,
    mut remove: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    secret_store::sweep_abandoned_credentials()?;
    if config.pending_secret_deletions.is_empty() {
        return Ok(());
    }
    let mut next = config.clone();
    let mut failure = None;
    next.pending_secret_deletions
        .retain(|reference| match remove(reference) {
            Ok(()) => false,
            Err(error) => {
                failure.get_or_insert(error);
                true
            }
        });
    if next.pending_secret_deletions != config.pending_secret_deletions {
        next.save(dir).map_err(|error| {
            format!(
                "Host settings were saved, but credential cleanup could not be recorded: {error}"
            )
        })?;
        *config = next;
    }
    if let Some(error) = failure {
        return Err(format!(
            "An unused credential could not be removed: {error}"
        ));
    }
    Ok(())
}

pub(in crate::local_models) fn delete_host(state: &LocalModelsState, id: &str) -> Result<()> {
    let gate = state.revocation_gate(id);
    let mut revocation = gate.write().unwrap_or_else(|error| error.into_inner());
    let _write = crate::local_models::lock(&state.config_write);
    let mut config = crate::local_models::lock(&state.config).clone();
    let Some(entry) = config.custom_hosts.iter().find(|host| host.id == id) else {
        let cleaned = cleanup_credentials(&state.dir, &mut config, |reference| {
            secret_store::try_remove(SERVICE, reference)
        });
        *crate::local_models::lock(&state.config) = config;
        cleaned?;
        return Err("Only a saved custom host can be deleted.".into());
    };
    let previous = entry.credential_ref().map(str::to_owned);
    let mut next = config.clone();
    next.custom_hosts.retain(|host| host.id != id);
    next.inventory.remove(id);
    if next
        .default_model_key
        .as_ref()
        .is_some_and(|key| key.starts_with(&format!("{id}/")))
    {
        next.default_model_key = None;
    }
    next.pending_secret_deletions.extend(previous);
    next.change_host(id);
    next.save(&state.dir)?;
    config = next;
    *crate::local_models::lock(&state.config) = config.clone();
    *revocation = config.config_epoch(id);
    state.cancel_turns_for_host(id);
    drop(revocation);
    crate::local_models::lock(&state.probes).remove(id);
    state.clear_recent(id, None);
    crate::local_models::installer::cancel_host(state, id);
    state.publish_monitor(&crate::local_models::lock(&state.config));
    let cleaned = cleanup_credentials(&state.dir, &mut config, |reference| {
        secret_store::try_remove(SERVICE, reference)
    });
    *crate::local_models::lock(&state.config) = config;
    cleaned
}

pub(in crate::local_models) async fn test_host(
    state: &Arc<LocalModelsState>,
    host_id: Option<String>,
    origin_host_id: Option<String>,
    input: Option<LocalHostInput>,
) -> Result<LocalHostTestResult> {
    if host_id.as_ref().zip(origin_host_id.as_ref()).is_some_and(|(host, origin)| host != origin) {
        return Err("The saved host and the source of this draft do not match.".into());
    }
    let saved = host_id
        .as_deref()
        .or(origin_host_id.as_deref())
        .or_else(|| input.as_ref().and_then(|value| value.id.as_deref()))
        .map(|id| state.host(id))
        .transpose()?;
    let mut host = match input.as_ref() {
        Some(input) => checked_input(
            input,
            saved
                .as_ref()
                .map_or_else(|| "draft".into(), |host| host.id.clone()),
        )?,
        None => saved
            .clone()
            .ok_or("Choose a saved host or enter its endpoint.")?,
    };
    if host.id == MLX {
        crate::local_models::mlx_runtime::managed_endpoint_url(&host.url)?;
    }
    let same_endpoint = saved.as_ref().filter(|saved| {
        validate_endpoint_url(&saved.url).ok().zip(validate_endpoint_url(&host.url).ok())
                .is_some_and(|(saved, draft)| saved.url == draft.url)
    });
    if let Some(saved) = same_endpoint {
        host.network_scope = saved.network_scope;
    }
    let same_host = same_endpoint.is_some_and(|saved| {
        host_id.as_deref() == Some(saved.id.as_str()) && saved.runtime == host.runtime
    });
    let supplied_key = input
        .as_ref()
        .and_then(|input| input.api_key.as_deref())
        .filter(|key| !key.trim().is_empty());
    let clear_key = input
        .as_ref()
        .is_some_and(|input| input.clear_api_key == Some(true));
    let key = if let Some(key) = supplied_key {
        Some(checked_key(key)?.to_owned())
    } else if same_host && !clear_key {
        let saved = saved.as_ref().ok_or("The saved host is unavailable.")?;
        state.key_for_host(saved)?
    } else {
        None
    };
    let start_epoch = saved.as_ref().map(|saved| {
        state.probe_epoch(saved).ok_or("The saved host changed or was disabled before the test.")
    }).transpose()?;
    let active = saved.as_ref().zip(start_epoch).map(|(saved, epoch)| {
        state.register_host_request(&crate::local_models::HostRevision { host: saved.clone(), epoch: epoch.0 })
    }).transpose()?;
    let test = async {
        let fingerprint = fingerprint(key.as_deref());
        let probe = probe_host_with_policy(&host, key, same_endpoint.is_none()).await;
        let result = probe.result.clone();
        if let Some((saved, epoch)) = saved.as_ref().zip(start_epoch)
            .filter(|_| same_host && supplied_key.is_none() && !clear_key)
        {
            let (state, saved) = (state.clone(), saved.clone());
            crate::blocking(move || state.record_probe(&saved, epoch, probe)).await?;
        } else if result.ok {
            let mut draft = crate::local_models::lock(&state.draft_probe);
            if draft.as_ref().is_none_or(|cached| cached.probe.started() <= probe.started()) {
                *draft = Some(DraftProbe {
                    runtime: host.runtime,
                    url: host.url,
                    fingerprint,
                    expires: Instant::now() + Duration::from_secs(300),
                    probe,
                    source: saved.as_ref().zip(start_epoch)
                        .map(|(host, epoch)| (host.id.clone(), epoch)),
                });
            }
        }
        Ok(result)
    };
    match active.as_ref() {
        Some(active) => active.cancellable(test).await,
        None => test.await,
    }
}
