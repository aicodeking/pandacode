#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::cloud::http::mock;

    const TEST_KEY: &str = "bk_live_0123456789abcdef";

    fn boat() -> (Boat, mock::Seen) {
        let (base, seen) = mock::serve(|request, _| -> (u16, String) { match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/v1/sandboxes?limit=1") => (200, r#"{"sandboxes":[]}"#.into()),
            ("GET", "/v1/me") => (200, r#"{"ok":true,"user":{"login":"octocat"}}"#.into()),
            ("GET", "/v1/sandboxes?limit=200") => (200, r#"{"ok":true,"sandboxes":[{"id":"bx_1","name":"pc-a","state":"idle","vcpu":2,"memoryGB":4},{"id":"bx_2","name":"","state":"archived"}]}"#.into()),
            ("POST", "/v1/sandboxes") => (202, r#"{"ok":true,"sandbox":{"id":"bx_3","name":"Sandbox 1","state":"provisioning"}}"#.into()),
            ("PATCH", "/v1/sandboxes/bx_3") if request.body.contains("name") => (200, r#"{"ok":true,"sandbox":{"id":"bx_3","name":"pc-new","state":"provisioning"}}"#.into()),
            ("PATCH", "/v1/sandboxes/bx_1") if request.body.contains("86400") => (403, r#"{"ok":false,"message":"Free-trial auto-stop is 2 hours maximum. Set a TTL of 2 hours or less, or end the trial (first payment) to lift it."}"#.into()),
            ("PATCH", "/v1/sandboxes/bx_1") => (200, r#"{"ok":true,"sandbox":{"id":"bx_1"}}"#.into()),
            ("PATCH", "/v1/sandboxes/bx_5") => (500, r#"{"ok":false,"message":"internal error"}"#.into()),
            ("PATCH", "/v1/sandboxes/bx_6") => (403, r#"{"ok":false,"message":"This key may not change sandboxes."}"#.into()),
            ("POST", "/v1/sandboxes/bx_2/resume") => (202, r#"{"ok":true}"#.into()),
            ("DELETE", "/v1/sandboxes/bx_2") => (202, r#"{"ok":true}"#.into()),
            ("POST", "/v1/sandboxes/bx_1/commands") if request.body.contains("detached") => (200, r#"{"ok":true,"processId":77,"pid":77}"#.into()),
            ("POST", "/v1/sandboxes/bx_1/commands") => (200, r#"{"ok":true,"exitCode":2,"stdout":"out","stderr":"err","timedOut":false}"#.into()),
            ("GET", "/v1/sandboxes/bx_1/commands/77?stdoutOffset=0&stderrOffset=0") => (200, r#"{"running":false,"exitCode":0,"stdout":"long","stderr":"","stdoutNextOffset":4,"stderrNextOffset":0,"more":false}"#.into()),
            _ => (404, r#"{"ok":false,"message":"not found"}"#.into()),
        } });
        (Boat::new(Some(format!("{base}/v1/")), TEST_KEY.into()), seen)
    }

    #[tokio::test]
    async fn authenticated_requests_refuse_unsafe_literals_before_using_the_key() {
        for api in [
            "https://169.254.169.254/api/v1",
            "https://[fe80::1]/api/v1",
            "https://[fd00:ec2::254]/api/v1",
            "https://[::ffff:169.254.169.254]/api/v1",
            "https://224.0.0.1/api/v1",
            "https://0.0.0.0/api/v1",
        ] {
            let boat = Boat::new(Some(api.into()), TEST_KEY.into());
            let refused = crate::pandaos::PROBE_ADDRESS_ERROR;
            assert_eq!(boat.login().await.unwrap_err(), refused, "{api}");
            assert_eq!(boat.list().await.unwrap_err(), refused, "{api}");
            assert_eq!(boat.power("bx_1", "delete").await.unwrap_err(), refused, "{api}");
            assert!(!refused.contains(TEST_KEY));
        }
    }

    #[test]
    fn authenticated_client_allows_private_lan_https() {
        for api in [
            "https://10.0.0.5/api/v1",
            "https://192.168.1.50/api/v1",
            "https://[fd12:3456:789a::1]/api/v1",
        ] {
            let boat = Boat::new(Some(api.into()), TEST_KEY.into());
            assert!(boat.client(Duration::from_secs(1)).is_ok(), "{api}");
        }
    }

    #[tokio::test]
    async fn boat_client_clears_configured_proxies_and_checks_every_dns_result() {
        let builder = || reqwest::Client::builder().proxy(reqwest::Proxy::custom(|url| -> Option<&'static str> {
            panic!("Boat consulted a proxy for {url}");
        }));
        let timeout = Duration::from_secs(2);
        let (base, seen) = mock::serve(|_, _| (200, "{}"));
        let url = reqwest::Url::parse(&base.replacen("127.0.0.1", "localhost", 1)).unwrap();
        let client = http::boat_client_with(&url, timeout, builder()).unwrap();
        let request = client.get(url).bearer_auth(TEST_KEY);
        http::send_status_only_ok(SERVICE, request).await.unwrap();
        assert_eq!(seen.lock().unwrap()[0].authorization.as_deref(), Some(concat!("Bearer ", "bk_live_0123456789abcdef")));

        let url = reqwest::Url::parse("https://boat.example/api/v1").unwrap();
        for refused in [
            "169.254.169.254", "fe80::1", "fd00:ec2::254", "224.0.0.1", "::", "127.0.0.1", "::ffff:127.0.0.1",
        ] {
            let client = http::boat_client_with_lookup(&url, timeout, builder(), move |host| async move {
                assert_eq!(host, "boat.example");
                Ok(vec!["192.0.2.1:0".parse().unwrap(), std::net::SocketAddr::new(refused.parse().unwrap(), 0)])
            }).unwrap();
            let request = client.get(url.clone()).bearer_auth(TEST_KEY);
            let error = http::send_status_only_ok(SERVICE, request).await.unwrap_err();
            assert_eq!(error, crate::pandaos::PROBE_ADDRESS_ERROR, "{refused}");
        }
    }

    #[tokio::test]
    async fn lists_creates_and_controls_sandboxes() {
        let (boat, seen) = boat();
        assert_eq!(boat.login().await.unwrap().detail, "octocat");
        let listed = boat.list().await.unwrap();
        assert_eq!(listed.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.state.as_str())).collect::<Vec<_>>(), vec![("boat:bx_1", "pc-a", "running"), ("boat:bx_2", "bx_2", "stopped")]);
        assert!(listed[0].detail.contains("2 CPU"));
        let created = boat.create("pc-new").await.unwrap();
        assert_eq!((created.id.as_str(), created.name.as_str(), created.state.as_str()), ("boat:bx_3", "pc-new", "starting"));
        boat.power("bx_2", "start").await.unwrap();
        boat.power("bx_2", "delete").await.unwrap();
        assert!(boat.power("bx_2", "pause").await.is_err());
        boat.keep_alive("bx_1", 90).await.unwrap();
        let log = seen.lock().unwrap();
        let authorization = format!("Bearer {TEST_KEY}");
        assert!(log.iter().all(|r| r.authorization.as_deref() == Some(authorization.as_str())));
        assert!(log.iter().find(|r| r.method == "DELETE").unwrap().headers.iter().any(|(n, v)| n == "x-ascii-confirm-delete" && v == "bx_2"));
        let ttl: Value = serde_json::from_str(&log.iter().find(|r| r.path == "/v1/sandboxes/bx_1").unwrap().body).unwrap();
        assert_eq!(ttl, json!({"ttlSeconds": 5400}));
        let first: Value = serde_json::from_str(&log.iter().find(|r| r.method == "POST" && r.path == "/v1/sandboxes").unwrap().body).unwrap();
        assert_eq!(first, json!({"ttlSeconds": 900}));
    }

    #[tokio::test]
    async fn keep_alive_falls_back_to_the_free_trial_cap() {
        let (boat, seen) = boat();
        boat.keep_alive("bx_1", 24 * 60).await.unwrap();
        let log = seen.lock().unwrap();
        assert!(log.iter().any(|r| r.method == "PATCH" && r.body.contains("86400")));
        let retry = log.iter().find(|r| r.method == "PATCH" && r.body.contains("7200")).expect("no retry at the trial cap");
        assert_eq!(retry.path, "/v1/sandboxes/bx_1");
    }

    /// A paid account's outage or a plain refusal must not quietly shorten the TTL to 2 h.
    #[tokio::test]
    async fn keep_alive_takes_the_cap_only_for_the_trial_refusal() {
        let (boat, seen) = boat();
        assert!(boat.keep_alive("bx_5", 24 * 60).await.unwrap_err().contains("internal error"));
        assert!(boat.keep_alive("bx_6", 24 * 60).await.unwrap_err().contains("may not change"));
        let log = seen.lock().unwrap();
        assert_eq!(log.len(), 2, "no retry at the trial cap");
        assert!(log.iter().all(|r| r.body.contains("86400")));
    }

    #[tokio::test]
    async fn runs_short_commands_inline_and_long_ones_detached() {
        let (boat, seen) = boat();
        assert_eq!(boat.exec("bx_1", "ls", Duration::from_secs(30)).await.unwrap(), (Some(2), "outerr".into()));
        assert_eq!(boat.exec("bx_1", "build", Duration::from_secs(1800)).await.unwrap(), (Some(0), "long".into()));
        let log = seen.lock().unwrap();
        let sync: Value = serde_json::from_str(&log.iter().find(|r| r.body.contains("\"ls\"")).unwrap().body).unwrap();
        assert_eq!(sync, json!({"command": "ls", "timeoutSeconds": 30}));
    }

    #[tokio::test]
    async fn successful_exec_screens_reflected_keys_in_inline_and_detached_output() {
        let split = TEST_KEY.len() / 2;
        let (base, _) = mock::serve(move |request, _| {
            let response = match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/sandboxes/reflected/commands") if request.body.contains("detached") =>
                    json!({"processId": 77}),
                ("POST", "/sandboxes/reflected/commands") =>
                    json!({"exitCode": 0, "stdout": "hello", "stderr": format!("Bearer {TEST_KEY}")}),
                ("GET", "/sandboxes/reflected/commands/77?stdoutOffset=0&stderrOffset=0") =>
                    json!({"running": true, "more": true, "stdout": &TEST_KEY[..split], "stderr": "diagnostic", "stdoutNextOffset": split, "stderrNextOffset": 10}),
                _ => json!({"running": false, "exitCode": 0, "stdout": &TEST_KEY[split..]}),
            };
            (200, response.to_string())
        });
        let boat = Boat::new(Some(base), TEST_KEY.into());
        for seconds in [30, 1800] {
            assert_eq!(boat.exec("reflected", "echo", Duration::from_secs(seconds)).await.unwrap(),
                (Some(0), "[redacted]".into()));
        }
    }

    #[test]
    fn connect_refuses_plain_http_and_empty_keys() {
        assert!(connect("", &json!({})).is_err());
        assert!(connect("k", &json!({"apiUrl": "http://boat.example"})).unwrap_err().contains("https://"));
        assert!(connect("k", &json!({"apiUrl": "http://localhost:8080"})).unwrap_err().contains("https://"));
        assert!(connect("k", &json!({"apiUrl": "https://u:p@boat.example"})).unwrap_err().contains("user name or password"));
        assert!(connect("k", &json!({"apiUrl": "https://boat.example/api/v1?key=secret"})).unwrap_err().contains("query"));
        assert!(connect("k", &json!({"apiUrl": "https://boat.example/api/v1#key"})).unwrap_err().contains("fragment"));
        assert!(connect("k", &json!({"apiUrl": "https://boat.example/\napi"})).is_err());
    }

    #[test]
    fn saved_api_url_is_checked_again_before_use() {
        assert_eq!(saved_api(None).unwrap(), None);
        assert_eq!(saved_api(Some("  ")).unwrap(), None);
        assert_eq!(saved_api(Some(" https://boat.example.com/api/v1 ")).unwrap().as_deref(), Some("https://boat.example.com/api/v1"));
        for url in ["http://boat.example.com", "http://localhost:8080", "https://u:p@boat.example.com", "https://boat.example.com/api?key=x", "https://boat.example.com/$(id)", "https://boat.example.com/a;reboot", "https://b\u{43e}at.example.com", "https:\\\\boat.example.com", "not a url"] {
            assert!(saved_api(Some(url)).is_err(), "url {url:?}");
        }
    }

    #[test]
    fn atomic_record_round_trips_custom_and_default_endpoints() {
        for api in [Some("https://custom.example/api/v1"), None] {
            let boat = Boat::from_secret(encode_record("token", api, None, None), || panic!("legacy settings read")).unwrap();
            assert_eq!(boat.key, "token");
            assert_eq!(boat.api, api.unwrap_or(DEFAULT_API));
        }
    }

    #[test]
    fn legacy_key_uses_saved_endpoint() {
        let boat = Boat::from_secret("legacy-token".into(), || Some("https://legacy.example/".into())).unwrap();
        assert_eq!(boat.key, "legacy-token");
        assert_eq!(boat.api, "https://legacy.example");
    }

    #[test]
    fn invalid_records_fail_without_legacy_fallback() {
        for secret in [
            encode_record("token", Some("http://localhost:8080"), None, None),
            encode_record("token", Some("invalid"), None, None),
            encode_record("token", Some(" "), None, None),
            json!({"v": 1, "key": "token"}).to_string(),
            json!({"v": 2, "key": "token", "apiUrl": null}).to_string(),
            json!(["token"]).to_string(),
            "  {invalid".into(),
        ] {
            assert!(Boat::from_secret(secret, || panic!("legacy settings read")).is_err());
        }
    }

    #[test]
    fn replacement_record_uses_its_own_endpoint_even_with_stale_settings() {
        let server_a = "https://a.example/api/v1";
        let server_b = "https://b.example/api/v1";
        let stale_settings = || Some(server_a.into());
        let before = Boat::from_secret(encode_record("key-a", Some(server_a), None, None), stale_settings).unwrap();
        let after = Boat::from_secret(encode_record("key-b", Some(server_b), None, None), stale_settings).unwrap();
        assert_eq!((before.key.as_str(), before.api.as_str()), ("key-a", server_a));
        assert_eq!((after.key.as_str(), after.api.as_str()), ("key-b", server_b));
    }

    #[test]
    fn connect_refuses_shell_characters_in_the_host() {
        for url in ["https://a&reboot&b.example.com/api/v1", "https://a(b).example.com/api/v1", "https://a{b}.example.com", "https://a!b.example.com", "https://a*b.example.com", "https://a$b.example.com", "https://a;b.example.com"] {
            assert!(connect("k", &json!({"apiUrl": url})).unwrap_err().contains("host"), "url {url:?}");
        }
    }
}

#[cfg(test)]
mod connection_tests {
    use super::super::*;
    use crate::cloud::http::mock;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FailingStore {
        secret: RefCell<Option<String>>,
        settings: RefCell<crate::cloud::Settings>,
        fail_save: bool,
        fail_remove: bool,
    }

    impl ConnectionStore for FailingStore {
        fn secret(&self) -> Option<String> {
            self.secret.borrow().clone()
        }
        fn set_secret(&self, value: &str) -> Result<()> {
            self.secret.replace(Some(value.into()));
            Ok(())
        }
        fn remove_secret(&self) -> Result<()> {
            if self.fail_remove {
                return Err("credential deletion failed".into());
            }
            self.secret.replace(None);
            Ok(())
        }
        fn update_settings(&self, change: impl FnOnce(&mut crate::cloud::Settings) -> Result<()>) -> Result<()> {
            let mut current = self.settings.borrow_mut();
            let mut next = current.clone();
            change(&mut next)?;
            if next != *current {
                if self.fail_save {
                    return Err("settings write failed".into());
                }
                *current = next;
            }
            Ok(())
        }
    }

    #[test]
    fn disconnect_preserves_the_record_on_either_failure() {
        for (fail_save, fail_remove) in [(true, false), (false, true), (false, false)] {
            let store = FailingStore { fail_save, fail_remove, ..FailingStore::default() };
            let api = "https://custom.example/api/v1";
            let detail = "My account";
            let account = "id:u1|login:octocat";
            store.settings.borrow_mut().providers.insert(SERVICE.into(), BTreeMap::from([
                ("apiUrl".into(), "https://stale.example/api/v1".into()),
                ("detail".into(), "Stale detail".into()),
                ("inheritEnvironment".into(), "true".into()),
            ]));
            let record = encode_record("test-key", Some(api), Some(detail), Some(account));
            store.set_secret(&record).unwrap();
            let result = disconnect_from(&store);
            let options = &store.settings.borrow().providers[SERVICE];
            assert_eq!(options.get("inheritEnvironment").unwrap(), "true");
            assert_eq!(options.contains_key("detail"), fail_save);
            assert_eq!(options.contains_key("apiUrl"), fail_save);
            if fail_save || fail_remove {
                let expected = if fail_save { "settings write failed" } else { "credential deletion failed" };
                assert!(result.unwrap_err().contains(expected));
                assert_eq!(store.secret().as_deref(), Some(record.as_str()));
                assert_eq!(status_from_record(store.secret(), Some(options)), (true, Some(api.into()), Some(detail.into())));
            } else {
                result.unwrap();
                assert!(store.secret().is_none());
            }
        }
    }

    #[test]
    fn failed_removal_never_retargets_a_legacy_key() {
        for api in ["https://legacy.example/api/v1", "http://invalid.example/api/v1"] {
            let store = FailingStore { fail_remove: true, ..FailingStore::default() };
            store.set_secret("legacy-test-key").unwrap();
            store.settings.borrow_mut().providers.insert(SERVICE.into(), BTreeMap::from([("apiUrl".into(), api.into())]));
            assert!(disconnect_from(&store).is_err());
            assert!(store.settings.borrow().providers.is_empty());
            let status = status_from_record(store.secret(), None);
            assert_eq!(status.1.as_deref(), api.starts_with("https:").then_some(api));
        }
    }

    #[test]
    fn connect_uses_the_record_and_leaves_it_intact_if_legacy_cleanup_fails() {
        let mut store = FailingStore { fail_save: true, ..FailingStore::default() };
        let api = "https://custom.example/api/v1";
        let identity = || BoatIdentity { detail: "My account".into(), account: "id:u1|login:octocat".into() };
        // With no legacy settings, connecting requires only one secret write.
        save_connection(&store, "test-key", Some(api.into()), identity()).unwrap();
        let record = store.secret().unwrap();
        assert!(store.settings.borrow().providers.is_empty());
        let boat = Boat::from_options(record.clone(), None).unwrap();
        assert_eq!((boat.api.as_str(), boat.account.as_deref()), (api, Some("id:u1|login:octocat")));
        store.settings.borrow_mut().providers.insert(SERVICE.into(), BTreeMap::from([("apiUrl".into(), api.into())]));
        assert_eq!(save_connection(&store, "replacement-key", None, identity()).unwrap_err(), "settings write failed");
        assert_eq!(store.secret().as_deref(), Some(record.as_str()));
        store.fail_save = false;
        save_connection(&store, "replacement-key", None, identity()).unwrap();
        assert!(store.settings.borrow().providers.is_empty());
        assert_eq!(status_from_record(store.secret(), None), (true, Some(DEFAULT_API.into()), Some("My account".into())));
    }

    #[test]
    fn connect_refuses_non_string_api_urls_before_login() {
        for value in [json!(7), json!(false), json!({}), json!([])] {
            let options = json!({"apiUrl": value});
            assert!(connect("test\nkey", &options).unwrap_err().contains("URL string"), "{options}");
        }
        assert_eq!(requested_api(&json!({})).unwrap(), None);
        assert_eq!(requested_api(&json!({"apiUrl": null})).unwrap(), None);
    }

    #[test]
    fn connection_status_uses_record_over_stale_settings() {
        let settings = BTreeMap::from([
            ("apiUrl".into(), "http://stale.example".into()),
            ("detail".into(), "Stale account".into()),
        ]);
        let server_b = "https://current.example/api/v1";
        let record = encode_record("test-key", Some(server_b), Some("Current account"), None);
        assert_eq!(status_from_record(Some(record), Some(&settings)), (true, Some(server_b.into()), Some("Current account".into())));
        assert_eq!(status_from_record(None, Some(&settings)), (false, None, None));
        for secret in ["{", "legacy-test-key", &encode_record("test-key", Some("http://bad.example"), None, None)] {
            let status = status_from_record(Some(secret.into()), Some(&settings));
            assert!(!status.0 && status.1.is_none() && status.2.is_some());
        }
    }

    #[tokio::test]
    async fn login_requires_http_200_and_a_named_account() {
        let (base, _) = mock::serve(|request, _| {
            let (status, body) = match request.path.as_str() {
                "/compat/sandboxes?limit=1" => (200, r#"{"sandboxes":[]}"#),
                "/compat/me" => (200, r#"{"ok":true,"user":{"login":" octocat "}}"#),
                "/native/me" => (200, r#"{"user":{"id":"u"},"team":{"name":" My team "},"role":"owner"}"#),
                "/native-role/me" => (200, r#"{"user":{"login":" "},"role":"owner"}"#),
                "/native-team/me" => (200, r#"{"team":{"name":"My team"}}"#),
                "/created/me" => (201, r#"{"user":{"login":"octocat"}}"#),
                "/accepted/me" => (202, r#"{"user":{"login":"octocat"}}"#),
                "/no-content/me" => (204, ""),
                "/redirect/me" => (302, r#"{"user":{"login":"octocat"}}"#),
                "/unauthorized/me" => (401, r#"{"user":{"login":"octocat"}}"#),
                "/server-error/me" => (500, r#"{"user":{"login":"octocat"}}"#),
                "/empty/me" => (200, ""),
                "/null/me" => (200, "null"),
                "/refused/me" => (200, r#"{"ok":false}"#),
                "/refused-with-label/me" => (200, r#"{"ok":false,"user":{"login":"octocat"}}"#),
                "/unnamed/me" => (200, r#"{"ok":true,"user":{"login":" "}}"#),
                "/unrelated/me" => (200, r#"{"name":"octocat"}"#),
                _ => (200, "{}"),
            };
            (status, body)
        });
        let boat = |path| Boat::new(Some(format!("{base}/{path}")), "test-key".into());
        assert_eq!(boat("compat").login().await.unwrap().account, "key:c11abb78d7edd6bc5c975ff8de558e78|login:octocat");
        for path in ["native", "native-role", "native-team"] {
            let error = boat(path).login().await.unwrap_err();
            assert!(error.contains("/api/v1") && error.contains("/sandboxes"), "{error}");
        }
        for (path, status) in [("created", 201), ("accepted", 202), ("no-content", 204), ("redirect", 302), ("unauthorized", 401), ("server-error", 500)] {
            assert!(boat(path).login().await.unwrap_err().contains(&format!("HTTP {status}")), "{path}");
        }
        for path in ["empty", "null", "refused", "refused-with-label", "unnamed", "unrelated", "empty-object"] {
            assert!(boat(path).login().await.unwrap_err().contains("no signed-in account"), "{path}");
        }
    }

    #[tokio::test]
    async fn login_uses_native_team_for_the_same_compat_user_and_server() {
        let (base, seen) = mock::serve(|request, _| match request.path.as_str() {
            "/api/v1/me" => (200, r#"{"user":{"id":"u1","login":"octocat"}}"#.into()),
            "/v1/me" => {
                let team = if request.authorization.as_deref() == Some("Bearer key-a") { "alpha" } else { "beta" };
                (200, json!({"team":{"id":team},"role":"owner","key_id":"k1"}).to_string())
            }
            "/api/v1/sandboxes?limit=1" => (200, r#"{"sandboxes":[]}"#.into()),
            path => panic!("unexpected path: {path}"),
        });
        for (key, team) in [("key-a", "alpha"), ("key-b", "beta")] {
            let boat = Boat::new(Some(format!("{base}/api/v1")), key.into());
            assert_eq!(boat.login().await.unwrap().account, format!("id:u1|team:{team}|login:octocat"));
        }
        for (calls, bearer) in seen.lock().unwrap().as_chunks::<3>().0.iter().zip(["Bearer key-a", "Bearer key-b"]) {
            assert_eq!(calls.iter().map(|call| call.path.as_str()).collect::<Vec<_>>(), ["/api/v1/me", "/v1/me", "/api/v1/sandboxes?limit=1"]);
            assert!(calls.iter().all(|call| call.method == "GET" && call.authorization.as_deref() == Some(bearer)));
        }
        assert_eq!(seen.lock().unwrap().len(), 6);
    }

    #[tokio::test]
    async fn login_accepts_inline_team_or_a_missing_native_route() {
        for (inline, status, expected) in [
            (json!({"team":{"id":"alpha"}}), 500, "id:u1|team:alpha|login:octocat"),
            (json!({"teamId":"alpha"}), 500, "id:u1|team:alpha|login:octocat"),
            (json!({"team_id":"alpha"}), 500, "id:u1|team:alpha|login:octocat"),
            (json!({}), 404, "id:u1|key:c11abb78d7edd6bc5c975ff8de558e78|login:octocat"),
            (json!({}), 405, "id:u1|key:c11abb78d7edd6bc5c975ff8de558e78|login:octocat"),
            (json!({}), 200, "id:u1|key:c11abb78d7edd6bc5c975ff8de558e78|login:octocat"),
        ] {
            let mut me = inline;
            me["user"] = json!({"id":"u1","login":"octocat"});
            let (base, seen) = mock::serve(move |request, _| match request.path.as_str() {
                "/api/v1/me" => (200, me.to_string()),
                "/v1/me" => (status, "{}".into()),
                _ => (200, r#"{"sandboxes":[]}"#.into()),
            });
            let boat = Boat::new(Some(format!("{base}/api/v1")), "test-key".into());
            assert_eq!(boat.login().await.unwrap().account, expected);
            assert_eq!(seen.lock().unwrap().iter().any(|call| call.path == "/v1/me"), status != 500);
        }
    }

    #[tokio::test]
    async fn compat_only_login_binds_the_same_user_to_the_present_key() {
        let (base, _) = mock::serve(|request, _| match request.path.as_str() {
            "/api/v1/me" => (200, r#"{"user":{"id":"u1","login":"octocat"}}"#),
            "/v1/me" => (404, "{}"),
            "/api/v1/sandboxes?limit=1" => (200, r#"{"sandboxes":[]}"#),
            _ => panic!("unexpected Boat request: {}", request.path),
        });
        let key_a = "scope-alpha-ABCDEFGHIJK";
        let key_b = "scope-beta-ZYXWVUTSRQP";
        let boat = |key: &str| Boat::new(Some(format!("{base}/api/v1")), key.into());
        let a = boat(key_a).login().await.unwrap();
        let b = boat(key_b).login().await.unwrap();
        assert_ne!(a.account, b.account);
        assert_eq!(a.account, boat(key_a).login().await.unwrap().account);
        for (account, key) in [(&a.account, key_a), (&b.account, key_b)] {
            assert!(!http::echoes_secret(account, key));
        }
    }

    #[tokio::test]
    async fn login_refuses_a_malformed_or_failed_native_team_lookup() {
        const KEY: &str = "bk_live_0123456789abcdef";
        let mut cases = vec![(200, json!({"role":null})), (200, json!({"key_id":"k1"}))];
        for id in [Value::Null, json!(1), json!(""), json!(" "), json!("alpha|beta"), json!("alpha\u{7f}"), json!(KEY)] {
            cases.push((200, json!({"team":{"id":id}})));
        }
        for status in [302, 401, 403, 500] {
            cases.push((status, json!({"message":KEY})));
        }
        for (status, native) in cases {
            let (base, seen) = mock::serve(move |request, _| match request.path.as_str() {
                "/api/v1/me" => (200, r#"{"user":{"id":"u1","login":"octocat"}}"#.into()),
                "/v1/me" => (status, native.to_string()),
                _ => (200, r#"{"sandboxes":[]}"#.into()),
            });
            let boat = Boat::new(Some(format!("{base}/api/v1")), KEY.into());
            let error = boat.login().await.unwrap_err();
            assert!(!http::echoes_secret(&error, KEY));
            assert_eq!(seen.lock().unwrap().len(), 2, "{error}");
        }
    }

    #[tokio::test]
    async fn login_requires_read_access_to_a_sandbox_list() {
        let (base, seen) = mock::serve(|request, _| {
            let (status, body) = if request.path.ends_with("/me") {
                (200, r#"{"user":{"id":"u1","login":" octocat "}}"#)
            } else {
                assert_eq!(request.method, "GET");
                assert!(request.path.ends_with("/sandboxes?limit=1"));
                match request.path.split('/').nth(1).unwrap() {
                    "missing" => (404, "{}"),
                    "unauthenticated" => (401, "{}"),
                    "forbidden" => (403, "{}"),
                    "malformed" => (200, r#"{"sandboxes":{}}"#),
                    "refused" => (200, r#"{"ok":false,"sandboxes":[]}"#),
                    _ => (200, r#"{"sandboxes":[]}"#),
                }
            };
            (status, body)
        });
        let boat = |path| Boat::new(Some(format!("{base}/{path}")), "test-key".into());
        let identity = boat("valid").login().await.unwrap();
        assert_eq!((identity.detail.as_str(), identity.account.as_str()), ("octocat", "id:u1|key:c11abb78d7edd6bc5c975ff8de558e78|login:octocat"));
        for path in ["missing", "malformed", "refused"] {
            assert!(boat(path).login().await.unwrap_err().contains("/api/v1/sandboxes"), "{path}");
        }
        for path in ["unauthenticated", "forbidden"] {
            assert!(boat(path).login().await.unwrap_err().contains("vms:read"), "{path}");
        }
        assert_eq!(seen.lock().unwrap().len(), 12);
    }

    #[tokio::test]
    async fn list_and_delete_errors_never_echo_keys_or_fragments() {
        const KEY: &str = "bk_live_0123456789abcdef";
        let (base, seen) = mock::serve(|request, _| {
            let echo = if request.path.starts_with("/fragment/") { "56789ABC" } else { KEY };
            (500, json!({"message": format!("Bearer {echo} failed")}).to_string())
        });
        for api in [base.clone(), format!("{base}/fragment")] {
            let boat = Boat::new(Some(api), KEY.into());
            for error in [boat.list().await.unwrap_err(), boat.power("id", "delete").await.unwrap_err()] {
                assert_eq!(error, "boat returned an error that repeated part of the API key, so it is not shown.");
                assert!(!http::echoes_secret(&error, KEY));
            }
        }
        let seen = seen.lock().unwrap();
        assert_eq!(seen.iter().map(|request| request.method.as_str()).collect::<Vec<_>>(), ["GET", "DELETE", "GET", "DELETE"]);
        assert!(seen.iter().all(|request| request.authorization.as_deref() == Some(concat!("Bearer ", "bk_live_0123456789abcdef"))));
    }

    #[tokio::test]
    async fn login_redacts_reflected_keys_and_error_bodies() {
        const KEY: &str = "test-api-token_abcdefghijklmnopqrst";
        let (base, _) = mock::serve(|request, _| {
            let reply = |login: String| (200, json!({"user": {"login": login}}).to_string());
            match request.path.as_str() {
                "/exact/me" => reply(KEY.into()),
                "/embedded/me" => reply(format!("hi {}", KEY.to_ascii_uppercase())),
                "/fragment/me" => reply("hi abcdefghijkl".into()),
                "/id/me" => (200, json!({"user":{"login":"octocat","id":KEY}}).to_string()),
                _ => (500, json!({"message": format!("bad key {KEY}")}).to_string()),
            }
        });
        for path in ["exact", "embedded", "fragment", "id"] {
            let boat = Boat::new(Some(format!("{base}/{path}")), KEY.into());
            let error = boat.login().await.unwrap_err();
            assert!(error.contains("no signed-in account") && !http::echoes_secret(&error, KEY));
        }
        assert_eq!(Boat::new(Some(base), KEY.into()).login().await.unwrap_err(), "boat returned HTTP 500.");
    }

    #[test]
    fn legacy_key_without_an_explicit_endpoint_cannot_resolve_or_list() {
        const CHILD_DIR: &str = "PANDACODE_TEST_BOAT_ENDPOINT_CHILD_DIR";
        const TEST: &str = "cloud::boat::boat_tests::connection_tests::legacy_key_without_an_explicit_endpoint_cannot_resolve_or_list";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            crate::secret_store::setup(Path::new(&dir));
            SavedConnection.set_secret("legacy-test-key").unwrap();
            let expected = "Reconnect your Boat server so PandaCode can verify its API address before sending credentials.";
            for settings in [None, Some("{invalid"), Some(r#"{"providers":{"boat":{"detail":"legacy"}}}"#)] {
                if let Some(settings) = settings {
                    crate::cloud::set_secret("settings", settings).unwrap();
                }
                assert_eq!(crate::cloud::sandbox::connected("boat").err().as_deref(), Some(expected));
                let result = tauri::async_runtime::block_on(crate::cloud::commands::machines());
                assert!(result.machines.iter().all(|machine| machine.provider != "boat"));
                assert!(result.errors.iter().any(|error| error == expected));
            }
            return;
        }
        let dir = std::env::temp_dir().join(format!("pandacode-boat-endpoint-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST]).env(CHILD_DIR, &dir).output().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let output = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && output.contains("1 passed"), "{output}{}", String::from_utf8_lossy(&child.stderr));
    }

    #[test]
    fn legacy_migration_cannot_restore_inheritance_during_opt_out() {
        const CHILD_DIR: &str = "PANDACODE_TEST_BOAT_SETTINGS_CHILD_DIR";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            crate::secret_store::setup(Path::new(&dir));
            crate::cloud::update_settings(|settings| {
                settings.providers.insert(SERVICE.into(), BTreeMap::from([
                    ("apiUrl".into(), "https://legacy.example/api/v1".into()),
                    ("inheritEnvironment".into(), "true".into()),
                ]));
                Ok(())
            }).unwrap();
            SavedConnection.set_secret("legacy-token").unwrap();
            let (started, migration_started) = std::sync::mpsc::channel();
            let (finished, migration_finished) = std::sync::mpsc::channel();
            std::thread::scope(|scope| {
                crate::cloud::update_settings(|settings| {
                    scope.spawn(move || {
                        started.send(()).unwrap();
                        finished.send(strip_legacy_settings(&SavedConnection)).unwrap();
                    });
                    migration_started.recv().unwrap();
                    assert_eq!(migration_finished.recv_timeout(Duration::from_millis(100)), Err(std::sync::mpsc::RecvTimeoutError::Timeout));
                    settings.providers.get_mut(SERVICE).unwrap().remove("inheritEnvironment");
                    Ok(())
                }).unwrap();
                migration_finished.recv().unwrap().unwrap();
            });
            assert!(!crate::cloud::settings().providers.contains_key(SERVICE));
            assert_eq!(Boat::connected().unwrap().api, "https://legacy.example/api/v1");
            return;
        }

        let dir = std::env::temp_dir().join(format!("pandacode-boat-settings-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cloud::boat::boat_tests::connection_tests::legacy_migration_cannot_restore_inheritance_during_opt_out"])
            .env(CHILD_DIR, &dir).output().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        let output = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && output.contains("1 passed"), "{output}{}", String::from_utf8_lossy(&child.stderr));
    }

    #[test]
    fn boat_file_lock_serializes_rollback_and_replacement_between_processes() {
        const CHILD_DIR: &str = "PANDACODE_TEST_BOAT_LOCK_CHILD_DIR";
        const TEST: &str = "cloud::boat::boat_tests::connection_tests::boat_file_lock_serializes_rollback_and_replacement_between_processes";
        if let Some(dir) = std::env::var_os(CHILD_DIR) {
            let dir = Path::new(&dir);
            assert!(file_lock(dir).is_err(), "unfinished transaction holds the lock");
            std::fs::write(dir.join("attempted"), "").unwrap();
            let _lock = file_lock(dir).unwrap();
            assert_eq!(std::fs::read_to_string(dir.join("record")).unwrap(), "prior");
            std::fs::write(dir.join("record"), "replacement").unwrap();
            return;
        }
        let dir = std::env::temp_dir().join(format!("pandacode-boat-lock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let lock = file_lock(&dir).unwrap();
        std::fs::write(dir.join("record"), "uncommitted").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST])
            .env(CHILD_DIR, &dir)
            .spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !dir.join("attempted").exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        let attempted = dir.join("attempted").exists();
        std::fs::write(dir.join("record"), "prior").unwrap();
        drop(lock);
        let done = child.wait().unwrap();
        assert!(attempted && done.success());
        assert_eq!(std::fs::read_to_string(dir.join("record")).unwrap(), "replacement");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
