use super::*;

#[test]
fn lan_resolution_pins_only_expected_safe_addresses() {
    fn resolve(name: &str, ips: &[&str], draft: bool) -> Result<(EndpointScope, Vec<SocketAddr>)> {
        let mut endpoint = validate_endpoint_url(&format!("https://{name}"))?;
        let addresses = ips.iter().map(|ip| SocketAddr::new(ip.parse().unwrap(), 443)).collect();
        let addresses = pin_addresses(&mut endpoint, addresses, draft)?;
        Ok((endpoint.scope, addresses))
    }
    for (name, ip) in [
        ("studio.lan", "192.168.1.20"), ("nas.home.arpa", "10.0.0.5"),
        ("box.localdomain", "172.18.0.4"), ("gpu.ts.net", "100.64.1.5"),
        ("gpu.internal", "fd00:1::2"), ("gpu.home", "192.168.1.7"),
    ] {
        assert_eq!(resolve(name, &[ip], false).unwrap(), (EndpointScope::Lan, vec![SocketAddr::new(ip.parse().unwrap(), 443)]));
        assert!(resolve(name, &["2606:4700::1"], false).is_err());
    }
    let (scope, addresses) = resolve("mac-studio.local",
        &["192.168.1.20", "fe80::1", "169.254.10.5", "2606:4700::1"], false).unwrap();
    assert_eq!(scope, EndpointScope::Lan);
    assert_eq!(addresses, ["192.168.1.20:443".parse().unwrap()]);
    for link_local in ["fe80::1", "169.254.10.5"] {
        assert!(resolve("mac-studio.local", &[link_local], false).is_err());
        assert!(resolve("public.example", &["8.8.8.8", link_local], false).is_err());
    }
    assert!(validate_endpoint_url("http://169.254.10.5:11434").is_err());
    assert!(validate_endpoint_url("http://[fe80::1]:11434").is_err());
    for rejected in ["169.254.169.254", "169.254.170.2", "fd00:ec2::254", "0.0.0.0", "::", "127.0.0.1", "100.100.100.200", "8.8.8.8"] {
        assert!(resolve("mac-studio.local", &["192.168.1.20", rejected], false).is_err(), "{rejected}");
    }
    let custom = "gpu.office.company.com";
    assert_eq!(resolve(custom, &["192.168.1.20", "100.64.1.5"], true).unwrap().0, EndpointScope::Lan);
    assert!(resolve(custom, &["192.168.1.20"], false).is_err(), "a saved external host must not rebind to LAN");
    assert!(resolve(custom, &["192.168.1.20", "8.8.8.8"], true).is_err());
    assert!(resolve(custom, &["127.0.0.1"], true).is_err());
}

#[test]
fn ipv6_translation_prefixes_inherit_ipv4_endpoint_policy() {
    for (nat64, six_to_four, expected) in [
        ("64:ff9b::127.0.0.1", "2002:7f00:0001::", Some(EndpointScope::Loopback)),
        ("64:ff9b::192.168.1.20", "2002:c0a8:0114::", Some(EndpointScope::Lan)),
        ("64:ff9b::8.8.8.8", "2002:0808:0808::", Some(EndpointScope::External)),
        ("64:ff9b::169.254.10.5", "2002:a9fe:0a05::", None),
        ("64:ff9b::169.254.169.254", "2002:a9fe:a9fe::", None),
        ("64:ff9b::169.254.170.2", "2002:a9fe:aa02::", None),
        ("64:ff9b::0.0.0.0", "2002:0000:0000::", None),
    ] {
        for ip in [nat64, six_to_four] {
            assert_eq!(classify_ip(ip.parse().unwrap()).ok(), expected, "{ip}");
        }
    }
}

#[test]
fn learned_lan_scope_persists_for_custom_fqdns() {
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None, runtime: LocalRuntime::Ollama, name: "Office GPU".into(),
        url: "https://gpu.office.company.com".into(), enabled: true, api_key: None,
        clear_api_key: None, allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let (host, _) = save_host_with_cleanup(&state, input.clone(), Some(EndpointScope::Lan), |_| Ok(())).unwrap();
    let saved = Config::load(&state.dir).unwrap().custom_hosts.remove(0);
    assert_eq!(saved.endpoint().unwrap().scope, EndpointScope::Lan);
    let updated = save_host_fixture(&state, LocalHostInput { id: Some(host.id), ..input }).unwrap();
    let mut endpoint = updated.endpoint().unwrap();
    assert!(pin_addresses(&mut endpoint, vec!["8.8.8.8:443".parse().unwrap()], false).is_err());
}

#[test]
fn saving_a_tested_hostname_refuses_a_dns_scope_change() {
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None, runtime: LocalRuntime::Ollama, name: "Office GPU".into(),
        url: "https://gpu.office.company.com".into(), enabled: true, api_key: Some("fixture-key".into()),
        clear_api_key: None, allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let mut probe = Probe::default();
    probe.result.ok = true;
    probe.result.scope = EndpointScope::Lan;
    *crate::local_models::lock(&state.draft_probe) = Some(DraftProbe {
        url: input.url.clone(), runtime: input.runtime, fingerprint: fingerprint(input.api_key.as_deref()),
        expires: Instant::now() + Duration::from_secs(30), probe, source: None,
    });
    let error = save_host_with_cleanup(&state, input, Some(EndpointScope::External), |_| Ok(())).unwrap_err();
    assert!(error.contains("changed network scope after its test"));
    assert!(crate::local_models::lock(&state.config).custom_hosts.is_empty());
}

#[test]
fn ollama_ps_disables_unload_for_cloud_aliases_and_external_hosts() {
    let host = &builtins()[0];
    let ps = serde_json::json!({"models":[{"name":"cloud-alias:latest"},{"name":"normal:latest"},{"name":"named:cloud"}]});
    let mut models = ollama_loaded(host, EndpointScope::Lan, &ps).unwrap();
    let mut alias = Discovered::new("cloud-alias".into());
    alias.remote = true;
    restrict_ollama_residency(&mut models, &[alias]);
    assert_eq!(models.iter().map(|model| model.can_unload).collect::<Vec<_>>(), [false, true, false]);
    assert!(ollama_loaded(host, EndpointScope::External, &ps).unwrap().iter().all(|model| !model.can_unload));
}

#[cfg(test)]
#[test]
fn failed_credential_deletion_is_reported_and_retried_after_reloading_config() {
    let dir = crate::local_models::tests::Temp::new();
    let mut config = Config {
        pending_secret_deletions: vec!["old-reference".into(), "new-reference".into()],
        ..Config::default()
    };
    config.save(&dir.0).unwrap();
    let error = cleanup_credentials(&dir.0, &mut config, |reference| {
        assert!(Config::load(&dir.0)
            .unwrap()
            .pending_secret_deletions
            .contains(&reference.to_owned()));
        if reference == "old-reference" {
            Err("fixture error".into())
        } else {
            Ok(())
        }
    })
    .unwrap_err();
    assert!(error.contains("unused credential could not be removed"));
    let mut reloaded = Config::load(&dir.0).unwrap();
    assert_eq!(reloaded.pending_secret_deletions, ["old-reference"]);
    cleanup_credentials(&dir.0, &mut reloaded, |reference| {
        assert_eq!(reference, "old-reference");
        Ok(())
    })
    .unwrap();
    assert!(Config::load(&dir.0)
        .unwrap()
        .pending_secret_deletions
        .is_empty());
}

#[cfg(test)]
#[test]
fn startup_removes_an_orphaned_staged_credential() {
    let dir = crate::local_models::tests::Temp::new();
    let reference = format!("fixture-{}", uuid::Uuid::new_v4());
    let config = Config {
        staged_secret_refs: vec![reference.clone()],
        ..Config::default()
    };
    config.save(&dir.0).unwrap();
    secret_store::set(SERVICE, &reference, "fixture-secret").unwrap();

    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    assert!(secret_store::get(SERVICE, &reference).is_none());
    let saved = Config::load(&state.dir).unwrap();
    assert!(saved.staged_secret_refs.is_empty());
    assert!(saved.pending_secret_deletions.is_empty());
}

#[cfg(test)]
#[test]
fn committed_host_save_returns_cleanup_warning_and_keeps_retry_record() {
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    let input = LocalHostInput {
        id: None,
        name: "Office".into(),
        runtime: LocalRuntime::Ollama,
        url: "http://192.168.1.23:11434".into(),
        enabled: true,
        api_key: Some("old-fixture-value".into()),
        clear_api_key: None,
        allow_unattended_ollama: false, hardware_ram_gb: None, hardware_bandwidth_gbs: None, hardware_vram_gb: None,
    };
    let previous = save_host_fixture(&state, input.clone()).unwrap();
    let reference = previous.credential_ref().unwrap();
    let info = save_host_info_with_cleanup(
        &state,
        LocalHostInput {
            id: Some(previous.id.clone()),
            api_key: Some("new-fixture-value".into()),
            ..input
        },
        None,
        |_| Err("fixture cleanup error".into()),
    )
    .unwrap();
    assert_eq!(info.id, previous.id);
    assert_eq!(info.warning.as_deref(), Some("Host saved, but removing the previous API key failed and will be retried: An unused credential could not be removed: fixture cleanup error"));
    let config = Config::load(&dir.0).unwrap();
    assert_eq!(config.custom_hosts.len(), 1);
    assert_eq!(config.pending_secret_deletions, [reference]);
    assert_eq!(
        config.custom_hosts[0].key().as_deref(),
        Some("new-fixture-value")
    );
    secret_store::try_remove(SERVICE, reference).unwrap();
    secret_store::try_remove(SERVICE, config.custom_hosts[0].credential_ref().unwrap())
        .unwrap();
}

#[test]
fn nat64_local_and_teredo_obey_embedded_ip_scope() {
    assert_eq!(classify_ip("64:ff9b:1:808:8:808:808:808".parse().unwrap()), Ok(EndpointScope::Lan));
    for ip in [
        "64:ff9b:1::a9fe:a9fe", "64:ff9b:1::7f00:1", "64:ff9b:1::",
        "64:ff9b:1::a9fe:101", "64:ff9b:1::f000:1", "64:ff9b:1::c000:1",
        "2001:0:808:808:0:0:5601:5601", "2001:0:808:808:0:0:80ff:fffe",
        "2001:0:a9fe:a9fe:0:0:f7f7:f7f7", "2001:0::f7f7:f7f7",
    ] {
        assert!(classify_ip(ip.parse().unwrap()).is_err(), "{ip}");
    }
    assert_eq!(classify_ip("2001:0:808:808:0:0:fefe:fefe".parse().unwrap()), Ok(EndpointScope::External));
}

#[tokio::test]
async fn external_http_cannot_save_or_connect_with_a_key() {
    let input: LocalHostInput = serde_json::from_value(serde_json::json!({
        "name": "Public model server", "url": "http://8.8.8.8", "runtime": "openai",
        "enabled": true, "apiKey": "test-only-key",
    })).unwrap();
    let dir = crate::local_models::tests::Temp::new();
    let state = LocalModelsState::new(dir.0.clone()).unwrap();
    assert!(save_host_fixture(&state, input.clone()).unwrap_err().contains("require HTTPS"));
    let mut host = checked_input(&input, "fixture".into()).unwrap();
    assert!(Connection::connect(&host, input.api_key.clone(), false).await.err().unwrap().contains("require HTTPS"));
    for url in ["http://192.168.1.20", "http://127.0.0.1", "https://8.8.8.8"] {
        host.url = url.into();
        let connection = Connection::connect(&host, input.api_key.clone(), false).await.unwrap();
        assert!(connection.request(reqwest::Method::GET, "/v1/models").build().unwrap().headers().contains_key("authorization"));
        assert!(connection.check_executable_preview("echo \u{202E}hidden").unwrap_err().contains("U+202E"));
    }
}

#[test]
fn local_nat64_and_siit_check_every_translation_layout() {
    for positions in [[6, 7, 9, 10], [7, 9, 10, 11], [9, 10, 11, 12], [12, 13, 14, 15]] {
        for forbidden in [[169, 254, 169, 254], [127, 0, 0, 1], [0, 0, 0, 0], [192, 0, 2, 1]] {
            let mut octets = "64:ff9b:1:808:8:808:808:808".parse::<Ipv6Addr>().unwrap().octets();
            for (position, byte) in positions.into_iter().zip(forbidden) {
                octets[position] = byte;
            }
            assert!(classify_ip(Ipv6Addr::from(octets).into()).is_err());
        }
    }
    for (literal, scope) in [
        ("::ffff:0:7f00:1", EndpointScope::Loopback),
        ("::ffff:0:c0a8:1", EndpointScope::Lan),
        ("::ffff:0:808:808", EndpointScope::External),
    ] {
        assert_eq!(classify_ip(literal.parse().unwrap()), Ok(scope));
    }
    for literal in ["::ffff:0:a9fe:a9fe", "fec0::1", "feff::1"] {
        assert!(classify_ip(literal.parse().unwrap()).is_err());
    }
}
