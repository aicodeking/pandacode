use super::*;

/// Reads and re-validates `pandaos.json` in `dir`, as the store does. Never writes.
pub(super) fn load_store(dir: &Path) -> Result<Vec<Target>> {
    parse_file(read_file(&dir.join(FILE_NAME))?.as_deref())
}

pub(super) fn input() -> TargetInput {
    serde_json::from_value(serde_json::json!({
        "name": "  lab-box ", "mode": "install-remote", "profile": "server",
        "host": "box.example.com", "sshUser": "root",
        "domain": "boat.example.com", "acmeEmail": "ops@example.com",
        "agentClis": ["codex", "claude-code", "codex"],
        "boatApiUrl": "https://boat.example.com:8443/api", "connectT3Code": true,
        "checkedSteps": ["ssh-ok", "kexec", "ssh-ok"]
    }))
    .unwrap()
}

pub(super) fn with(edit: impl FnOnce(&mut TargetInput)) -> Result<Target> {
    let mut value = input();
    edit(&mut value);
    upsert(&[], value, 1).map(|(_, saved)| saved)
}

pub(super) fn assert_no_temp_files(dir: &Path) {
    let leftovers: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "temp files left behind: {leftovers:?}");
}

/// Saves over whatever is on disk now (no concurrent writer in these tests).
pub(super) fn persist_now(path: &Path, targets: &[Target]) -> Vec<u8> {
    persist(path, targets, read_file(path).unwrap().as_deref()).unwrap()
}

pub(super) fn permit() -> ProbePermit {
    Arc::new(Arc::new(tokio::sync::Semaphore::new(1)).try_acquire_owned().unwrap())
}

pub(super) fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pandacode-pandaos-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A fresh folder and the `pandaos.json` path inside it.
pub(super) fn temp_store() -> (PathBuf, PathBuf) {
    let dir = temp_dir();
    let path = dir.join(FILE_NAME);
    (dir, path)
}

/// Asserts `check` gives `ok` for every value (the value is named on failure).
pub(super) fn assert_each<T: std::fmt::Debug>(values: &[&str], ok: bool, check: impl Fn(&str) -> Result<T>) {
    for value in values {
        let result = check(value);
        assert_eq!(result.is_ok(), ok, "{value:?} gave {result:?}");
    }
}

#[test]
fn defaults_trim_and_dedup() {
    let saved = with(|_| {}).unwrap();
    assert_eq!((saved.name.as_str(), saved.ssh_port, saved.install_method.as_str()), ("lab-box", 22, "kexec"));
    assert_eq!(saved.agent_clis, ["codex", "claude-code"]);
    assert_eq!(saved.checked_steps, ["ssh-ok", "kexec"]);
    assert!(!saved.id.is_empty());
    let unknown: std::result::Result<TargetInput, _> = serde_json::from_value(
        serde_json::json!({"name": "x", "mode": "connect", "profile": "server", "password": "hunter2"}),
    );
    assert!(unknown.is_err(), "secrets and unknown fields are refused");
}

#[test]
fn hosts_and_users_refuse_ssh_options_and_shell_syntax() {
    let long_host = "a".repeat(254);
    let bad_hosts = [
        "-oProxyCommand=touch /tmp/pwned", "-p22", "box;rm -rf /", "box$(id)", "box`id`", "a b", "box\n",
        "box|nc", "box&", "box'", "box\"", "a/b", &long_host,
        "]]a[[", "[::1", "::1]", "host:22", "box.example.com:22", "[box]", "1.2.3.4:22", "[::1]:22",
        "fe80::1%en0", "::g", "my_host-1", "a..b", "box.example.com.", ".box", "box-", "1.2.3.4.5:", ":::::",
    ];
    assert_each(&bad_hosts, false, validate_host);
    assert_each(&["", "box.example.com", "10.0.0.2", "::1", "[fe80::1]", "2001:db8::1", "srv-1"], true, validate_host);
    for user in ["-oProxyCommand=x", "root;id", "ro ot", "r\u{7}", "root@x", &"u".repeat(65)] {
        assert!(with(|t| t.ssh_user = user.into()).is_err(), "user {user:?}");
    }
    assert!(with(|t| t.host = "-oProxyCommand=sh".into()).is_err());
}

#[test]
fn rejects_control_chars_ports_and_unknown_choices() {
    type Edit = fn(&mut TargetInput);
    let rejected: [Edit; 17] = [
        |t| t.name = "bad\u{0}name".into(),
        |t| t.name = "name\n".into(),
        |t| t.domain = "example.com\r".into(),
        |t| t.acme_email = "a@example.com\n".into(),
        |t| t.ssh_user = "root\n".into(),
        |t| t.name = "   ".into(),
        |t| t.name = "n".repeat(61),
        |t| t.ssh_port = 0,
        |t| t.mode = "pwn".into(),
        |t| t.profile = "gaming".into(),
        |t| t.install_method = "dd".into(),
        |t| t.agent_clis = vec!["aider".into()],
        |t| t.domain = "-x.example.com".into(),
        |t| t.domain = ".example.com".into(),
        |t| t.domain = "ex ample.com".into(),
        |t| t.acme_email = "no-at-sign".into(),
        |t| t.acme_email = "a b@example.com".into(),
    ];
    rejected.into_iter().enumerate().for_each(|(index, edit)| assert!(with(edit).is_err(), "edit {index}"));
    let bad_emails = [
        "@example.com", "a@", "a@b@example.com", "a@localhost", "a@.example.com", "a@example.com.",
        "a@-x.example.com", "a@ex_ample.com", "a@example..com",
    ];
    assert_each(&bad_emails, false, validate_email);
    assert_eq!(validate_email(" ops+tls@mail.example.co.uk ").unwrap(), "ops+tls@mail.example.co.uk");
    assert!(with(|t| t.t3_direct = true).unwrap_err().contains("not both"));
    assert!(with(|t| t.checked_steps = vec!["Bad Step".into()]).is_err());
    assert!(with(|t| t.checked_steps = vec![String::new()]).is_err());
    assert!(with(|t| t.checked_steps = (0..33).map(|i| format!("s{i}")).collect()).is_err());
    assert!(with(|t| t.ssh_port = 65535).is_ok());
}

#[test]
fn boat_urls_must_be_https_or_loopback_without_credentials() {
    let bad = [
        "https://boat.example.com/api?key=secret", "https://boat.example.com/?", "https://boat.example.com/api#key",
        "http://localhost:8080/?token=x", "http://boat.example.com", "http://10.0.0.1:8080",
        "https://user:pw@boat.example.com", "https://token@boat.example.com", "ftp://boat.example.com",
        "file:///etc/passwd", "https://boat.example.com/\n", "https://boat\t.example.com", "not a url", "https://",
    ];
    assert_each(&bad, false, parse_boat_url);
    let good = ["https://boat.example.com", "http://127.0.0.1:8080", "http://localhost:3000", "http://[::1]:9000"];
    assert_each(&good, true, parse_boat_url);
    assert!(with(|t| t.boat_api_url = "http://boat.example.com".into()).is_err());
    assert!(parse_boat_url("https://boat.example.com?key=1").unwrap_err().contains("query parameters or fragments"));
    assert!(with(|t| t.boat_api_url = "https://boat.example.com/api?key=secret".into()).is_err());
    let health = |url: &str| health_url(&parse_boat_url(url).unwrap());
    assert_eq!(health("https://boat.example.com:8443/v1/x"), "https://boat.example.com:8443/healthz");
    assert_eq!(health("https://boat.example.com:443/"), "https://boat.example.com/healthz");
    assert_eq!(health("http://[::1]:9000"), "http://[::1]:9000/healthz");
}

pub(super) const FIXTURE: &str = include_str!("../../tests/fixtures/pandaos-validation.json");

/// The same accept/reject lists the settings form is tested against
/// (`tests/fixtures/pandaos-validation.json`).
#[test]
fn shared_validation_fixture_matches() {
    let fixture: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    type Check = fn(&str) -> Result<String>;
    let checks: [(&str, Check); 7] = [
        ("deviceName", |v| validate_name(v, "connect")),
        // The form sends an empty boat label as the boat's address, so only non-empty labels reach here.
        ("boatLabel", |v| if v.is_empty() { Ok(String::new()) } else { validate_name(v, "boat-server") }),
        ("host", |v| if v.is_empty() { Err("empty".into()) } else { validate_host(v) }),
        ("sshUser", validate_ssh_user),
        ("domain", validate_domain),
        ("acmeEmail", validate_email),
        ("boatApiUrl", |v| parse_boat_url(v).map(|u| u.to_string())),
    ];
    let categories = fixture.as_object().unwrap().len();
    assert_eq!(categories, checks.len() + 2, "crossField and malformedWireCases are checked separately");
    let mut total = 0;
    for (category, check) in checks {
        for (list, expect_ok) in [("accept", true), ("reject", false)] {
            let values = fixture[category][list].as_array().unwrap_or_else(|| panic!("{category}.{list} missing"));
            assert!(!values.is_empty(), "{category}.{list} is empty");
            for value in values {
                let value = value.as_str().unwrap();
                let result = check(value);
                assert_eq!(result.is_ok(), expect_ok, "{category}.{list}: {value:?} gave {result:?}");
                total += 1;
            }
        }
    }
    assert_eq!(total, 136, "every fixture entry is checked; update this count with the fixture");
    for mode in ["connect", "install-remote", "install-usb"] {
        assert!(validate_name("Lab box", mode).is_err(), "{mode}");
        assert_eq!(validate_name(" lab-box ", mode).unwrap(), "lab-box");
    }
    assert_eq!(validate_name("Lab box", "boat-server").unwrap(), "Lab box");
    assert!(with(|t| { t.mode = "boat-server".into(); t.name = "Lab box".into(); }).is_ok());
    assert!(with(|t| t.name = "Lab box".into()).is_err());
}

#[test]
fn caps_targets_at_fifty() {
    let mut targets = Vec::new();
    for _ in 0..MAX_TARGETS {
        targets = upsert(&targets, input(), 1).unwrap().0;
    }
    assert!(upsert(&targets, input(), 1).unwrap_err().contains("50"));
    // Updating an existing target is still allowed at the cap.
    assert!(upsert(&targets, TargetInput { id: Some(targets[0].id.clone()), ..input() }, 2).is_ok());
}

pub(super) fn write_targets(dir: &Path, targets: serde_json::Value) {
    let bytes = serde_json::to_vec(&serde_json::json!({ "targets": targets })).unwrap();
    std::fs::write(dir.join(FILE_NAME), bytes).unwrap()
}

pub(super) fn stored_target(id: &str) -> serde_json::Value {
    serde_json::to_value(validated(input(), id.into(), 1, 1).unwrap()).unwrap()
}

pub(super) fn with_stored(edit: impl FnOnce(&mut serde_json::Value)) -> Result<Vec<Target>> {
    let dir = temp_dir();
    let mut target = stored_target("t1");
    edit(&mut target);
    write_targets(&dir, serde_json::json!([target]));
    let before = std::fs::read(dir.join(FILE_NAME)).unwrap();
    let result = load_store(&dir);
    assert_eq!(std::fs::read(dir.join(FILE_NAME)).unwrap(), before, "loading never rewrites the file");
    std::fs::remove_dir_all(dir).unwrap();
    result
}

#[test]
fn load_revalidates_hand_edited_targets() {
    assert_eq!(with_stored(|_| {}).unwrap().len(), 1);
    assert!(with_stored(|t| t["host"] = "-oProxyCommand=touch /tmp/pwned".into()).unwrap_err().contains("target 1"));
    assert!(with_stored(|t| t["sshUser"] = "-oProxyCommand=x".into()).is_err());
    assert!(with_stored(|t| t["sshPort"] = 0.into()).is_err());
    assert!(with_stored(|t| t["password"] = "hunter2".into()).is_err(), "unknown fields are refused");
    assert!(with_stored(|t| t["t3Direct"] = true.into()).unwrap_err().contains("not both"));
    assert!(with_stored(|t| t["mode"] = "pwn".into()).is_err());
    assert!(with_stored(|t| t["boatApiUrl"] = "https://boat.example.com/?key=x".into()).is_err());
    assert!(with_stored(|t| t["acmeEmail"] = "nope@".into()).is_err());
    assert!(with_stored(|t| t["checkedSteps"] = serde_json::json!(["Bad Step"])).is_err());
    assert!(with_stored(|t| t["agentClis"] = serde_json::json!(["aider"])).is_err());
    assert!(with_stored(|t| t["id"] = "".into()).is_err());
    assert!(with_stored(|t| t["id"] = "a\nb".into()).is_err());
    assert!(with_stored(|t| t["id"] = "i".repeat(MAX_ID + 1).into()).is_err());
    let nameless = with_stored(|t| {
        t.as_object_mut().unwrap().remove("name");
        t["mode"] = "connect".into();
    });
    assert!(nameless.is_err(), "a missing name defaults to empty and is refused");
    let dir = temp_dir();
    write_targets(&dir, serde_json::json!([stored_target("same"), stored_target("same")]));
    assert!(load_store(&dir).unwrap_err().contains("repeats the id"));
    std::fs::write(dir.join(FILE_NAME), br#"{"targets": [], "extra": 1}"#).unwrap();
    assert!(load_store(&dir).is_err(), "unknown top-level fields are refused");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn load_refuses_more_than_fifty_targets() {
    let dir = temp_dir();
    write_targets(&dir, (0..=MAX_TARGETS).map(|i| stored_target(&format!("t{i}"))).collect());
    assert!(load_store(&dir).unwrap_err().contains("more than 50"));
    write_targets(&dir, (0..MAX_TARGETS).map(|i| stored_target(&format!("t{i}"))).collect());
    assert_eq!(load_store(&dir).unwrap().len(), MAX_TARGETS);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn target_ids_are_plain_ascii_tokens() {
    let too_long = "i".repeat(MAX_ID + 1);
    let bad = [
        "\"><img/src=x>", "a\"b", "a'b", "<script>", "a b", "-lead", "_lead", "a/b", "a.b", "caf\u{e9}", "", &too_long,
    ];
    for id in bad {
        assert!(validate_id(id).is_err(), "id {id:?}");
        assert!(with_stored(|t| t["id"] = id.into()).is_err(), "stored id {id:?}");
    }
    for id in ["t1", "A", "0", "a_b-c", &"i".repeat(MAX_ID), &uuid::Uuid::new_v4().to_string()] {
        assert_eq!(validate_id(id).unwrap(), id);
    }
    let injected = TargetInput { id: Some("\"><img/src=x>".into()), ..input() };
    assert!(upsert(&[], injected, 1).unwrap_err().contains("id is not valid"));
}

#[test]
fn edge_unicode_spaces_are_refused_not_trimmed() {
    let labels = [
        "\u{00A0}box", "box\u{00A0}", "box\u{3000}", "\u{3000}box", "\u{2028}box", "box\u{2029}", "\u{2065}box",
        "box\u{2065}name",
    ];
    for label in labels {
        assert!(validate_name(label, "boat-server").is_err(), "label {label:?}");
        assert!(validate_name(label, "connect").is_err(), "device {label:?}");
        let stored = with_stored(|t| {
            t["mode"] = "boat-server".into();
            t["name"] = label.into();
        });
        assert!(stored.is_err(), "stored {label:?}");
    }
    assert!(is_unsafe_label_char('\u{2065}'));
    assert!(validate_host("\u{00A0}box.example.com").is_err() && validate_email("ops@example.com\u{3000}").is_err());
    assert_eq!(validate_name("  Lab box  ", "boat-server").unwrap(), "Lab box", "ASCII spaces are still trimmed");
}

#[test]
fn choices_refuse_control_chars_and_non_ascii_padding() {
    let modes = ["connect\n", "connect\r", "\tconnect", "connect\u{a0}", "connect\u{2028}"];
    assert_each(&modes, false, |mode| one_of(mode, MODES, "mode"));
    assert_eq!(one_of("  connect ", MODES, "mode").unwrap(), "connect");
    let clis = ["claude-code\n", "claude-code\r", "codex\t", "\u{3000}codex"];
    assert_each(&clis, false, |cli| validate_agent_clis(&[cli.to_owned()]));
    assert_eq!(validate_agent_clis(&[" codex ".into()]).unwrap(), ["codex"]);
    assert!(with(|t| t.mode = "install-remote\n".into()).is_err());
}

#[test]
fn huge_malformed_value_is_not_echoed_whole() {
    let dir = temp_dir();
    std::fs::write(dir.join(FILE_NAME), format!(r#"{{"targets":"{}é"}}"#, "x".repeat(100_000))).unwrap();
    let error = load_store(&dir).unwrap_err();
    assert!(error.chars().count() <= 400 && error.contains('…'), "{} chars", error.chars().count());
    assert_eq!(cap_chars("éé", 1), "é…");
    assert_eq!(cap_chars("ab", 2), "ab");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stored_boat_urls_are_canonical() {
    let cases = [
        ("https://1.2.3/api/v1", "https://1.2.0.3/api/v1"),
        ("https://0x7f.1", "https://127.0.0.1"),
        ("HTTPS://Boat.Example.COM:443/", "https://boat.example.com"),
        ("https://boat.example.com/a/../api/v1", "https://boat.example.com/api/v1"),
        ("https://api.example.com/api/v1", "https://api.example.com/api/v1"),
        ("https://api.example.com", "https://api.example.com"),
        ("http://[0:0::1]:9000/", "http://[::1]:9000"),
    ];
    for (raw, canonical) in cases {
        assert_eq!(validate_boat_url(raw).unwrap(), canonical, "{raw}");
        assert_eq!(validate_boat_url(canonical).unwrap(), canonical, "canonical form is stable: {canonical}");
    }
    let saved = with(|t| t.boat_api_url = "https://1.2.3/api/v1".into()).unwrap();
    assert_eq!(saved.boat_api_url, "https://1.2.0.3/api/v1");
    assert_eq!(validate_https_boat_url("https://0x7f.1/api").unwrap(), "https://127.0.0.1/api");
}

#[test]
fn schema_version_defaults_refuses_future_files_and_old_targets_load() {
    let dir = temp_dir();
    let target = stored_target("t1");
    for (version, ok) in [(None, true), (Some(1), true), (Some(0), false), (Some(SCHEMA_VERSION + 1), false)] {
        let mut file = serde_json::json!({ "targets": [target.clone()] });
        if let Some(v) = version { file["schemaVersion"] = v.into(); }
        std::fs::write(dir.join(FILE_NAME), serde_json::to_vec(&file).unwrap()).unwrap();
        let result = load_store(&dir);
        assert_eq!(result.is_ok(), ok, "{version:?}: {result:?}");
        if !ok { assert!(result.unwrap_err().contains("schema version"), "{version:?}"); }
    }
    persist_now(&dir.join(FILE_NAME), &[]);
    assert!(std::fs::read_to_string(dir.join(FILE_NAME)).unwrap().contains("\"schemaVersion\": 1"));
    std::fs::remove_dir_all(dir).unwrap();
    // A target written before the optional fields existed still loads and is re-validated (it still needs a
    // way in).
    let old = with_stored(|t| {
        *t = serde_json::json!({
            "id": "t1", "name": "box", "mode": "connect", "profile": "headless", "connectPandaCode": true,
            "createdAt": 1, "updatedAt": 1
        })
    });
    let old = old.unwrap();
    assert_eq!((old[0].ssh_port, old[0].install_method.as_str(), old[0].host.as_str()), (22, "kexec", ""));
    let untimed = with_stored(|t| drop(t.as_object_mut().unwrap().remove("createdAt")));
    assert!(untimed.is_err(), "timestamps stay required");
    assert!(with_stored(|t| t["apiKey"] = "x".into()).is_err(), "secrets still never load");
}

#[test]
fn timestamps_beyond_js_safe_integers_are_refused() {
    const RANGE: &str = "Timestamp is out of range";
    assert!(with_stored(|t| t["createdAt"] = MAX_SAFE_JS_INT.into()).is_ok());
    assert!(with_stored(|t| t["createdAt"] = (MAX_SAFE_JS_INT + 1).into()).unwrap_err().contains(RANGE));
    assert!(with_stored(|t| t["updatedAt"] = u64::MAX.into()).unwrap_err().contains(RANGE));
    let (_, fresh) = upsert(&[], input(), u64::MAX).unwrap();
    let clamped = (fresh.created_at, fresh.updated_at);
    assert_eq!(clamped, (MAX_SAFE_JS_INT, MAX_SAFE_JS_INT), "a far-future clock is clamped");
    let dir = temp_dir();
    let mut target = stored_target("t1");
    target["updatedAt"] = MAX_SAFE_JS_INT.into();
    write_targets(&dir, serde_json::json!([target]));
    let update = TargetInput { id: Some("t1".into()), ..input() };
    let saved = save_in(&mut Store::open(dir.join(FILE_NAME)), update, 5).unwrap().saved;
    assert_eq!(saved.updated_at, MAX_SAFE_JS_INT, "updatedAt stops at 2^53 - 1 instead of overflowing");
    assert_eq!(load_store(&dir).unwrap(), vec![saved], "the saved file still loads");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn acme_email_is_optional_on_every_profile_but_checked_when_given() {
    for profile in ["server", "headless", "desktop"] {
        let with_email = |email: &str| with(|t| (t.profile, t.acme_email) = (profile.into(), email.into()));
        assert_eq!(with_email("  ").unwrap().acme_email, "", "{profile}");
        assert!(with_email("nope@").is_err(), "{profile}");
        assert!(with_email("\n").is_err(), "control chars refused first");
    }
    assert_eq!(with(|t| t.acme_email = " ops@example.com ".into()).unwrap().acme_email, "ops@example.com");
    assert!(with(|t| t.acme_email = "-x@example.com".into()).is_err());
    assert_eq!(with_stored(|t| t["acmeEmail"] = "".into()).unwrap()[0].acme_email, "");
    // Emails never start with a dash.
    assert_each(&["-ops@example.com", "--acme@example.com", " -x@example.com "], false, validate_email);
    let injected = with_stored(|t| t["acmeEmail"] = "-ops@example.com".into());
    assert!(injected.is_err(), "a hand-edited file cannot inject an option");
    assert_eq!(validate_email("ops-1@example.com").unwrap(), "ops-1@example.com", "an inner dash is fine");
}

#[test]
fn raw_lists_are_capped_before_dedup() {
    let steps = vec!["ssh-ok".to_owned(); MAX_STEPS + 1];
    assert!(validate_steps(&steps).unwrap_err().contains("Track up to 32"), "33 repeats are refused, not collapsed");
    assert_eq!(validate_steps(&steps[..MAX_STEPS]).unwrap(), ["ssh-ok"]);
    let clis = vec!["codex".to_owned(); MAX_CLIS_RAW + 1];
    assert!(validate_agent_clis(&clis).unwrap_err().contains("up to 16 agent CLIs"));
    assert_eq!(validate_agent_clis(&clis[..MAX_CLIS_RAW]).unwrap(), ["codex"]);
    assert!(with(|t| t.checked_steps = vec!["kexec".into(); 10_000]).unwrap_err().contains("Track up to"));
    let stored = with_stored(|t| t["agentClis"] = serde_json::json!(vec!["codex"; MAX_CLIS_RAW + 1]));
    assert!(stored.unwrap_err().contains("agent CLIs"));
}

/// Saves the stored-form JSON (`stored_target` edited) through `upsert`, as the settings would send it.
pub(super) fn save_json(edit: impl FnOnce(&mut serde_json::Value)) -> Result<Target> {
    let mut target = stored_target("t1");
    edit(&mut target);
    ["id", "createdAt", "updatedAt"].into_iter().for_each(|key| drop(target.as_object_mut().unwrap().remove(key)));
    upsert(&[], serde_json::from_value(target).unwrap(), 1).map(|(_, saved)| saved)
}

/// Overlays `fields` (JSON pairs) on a stored target.
pub(super) fn set(t: &mut serde_json::Value, fields: serde_json::Value) {
    fields.as_object().unwrap().iter().for_each(|(key, value)| t[key] = value.clone());
}

#[test]
fn cross_field_rules_apply_on_save_and_load() {
    use serde_json::json;
    const ACCESS: &str = ACCESS_REQUIRED_ERROR;
    type Edit = fn(&mut serde_json::Value);
    let rejected: [(Edit, &str); 9] = [
        (|t| t["host"] = "".into(), "SSH host"),
        (|t| t["sshUser"] = " ".into(), "SSH user"),
        (
            |t| set(t, json!({"mode": "connect", "profile": "desktop", "connectT3Code": false, "t3Direct": true,
                "sshUser": ""})),
            "SSH user",
        ),
        (
            |t| set(t, json!({"mode": "install-usb", "connectT3Code": false, "t3Direct": true, "sshUser": ""})),
            "SSH user",
        ),
        (|t| set(t, json!({"mode": "boat-server", "boatApiUrl": ""})), URL_ERROR),
        (|t| t["domain"] = "".into(), "domain for this server install"),
        (|t| set(t, json!({"mode": "install-usb", "domain": " "})), "domain for this server install"),
        (|t| set(t, json!({"mode": "connect", "profile": "headless", "connectT3Code": false})), ACCESS),
        (|t| set(t, json!({"mode": "install-usb", "profile": "desktop", "connectT3Code": false})), ACCESS),
    ];
    for (index, (edit, error)) in rejected.into_iter().enumerate() {
        assert!(save_json(edit).unwrap_err().contains(error), "save {index}: {:?}", save_json(edit));
        assert!(with_stored(edit).unwrap_err().contains(error), "load {index}: {:?}", with_stored(edit));
    }
    let accepted: [Edit; 6] = [
        |t| set(t, json!({"mode": "connect", "domain": "", "host": "", "connectT3Code": false})),
        |t| set(t, json!({"mode": "install-usb", "profile": "headless", "host": "", "sshUser": ""})),
        // A USB install with Direct T3 is set up on the box itself: no SSH host needed.
        |t| set(t, json!({"mode": "install-usb", "connectT3Code": false, "t3Direct": true, "host": ""})),
        |t| set(t, json!({"mode": "boat-server", "profile": "headless", "host": "", "connectT3Code": false})),
        |t| set(t, json!({"mode": "connect", "profile": "headless", "connectT3Code": false, "t3Direct": true})),
        |t| {
            set(t, json!({"mode": "connect", "profile": "desktop", "connectT3Code": false, "host": ""}));
            t["connectPandaCode"] = true.into();
        },
    ];
    for (index, edit) in accepted.into_iter().enumerate() {
        assert!(save_json(edit).is_ok(), "save {index}: {:?}", save_json(edit));
        assert_eq!(with_stored(edit).map(|t| t.len()), Ok(1), "load {index}");
    }
    let bad_host = |t: &mut serde_json::Value| {
        set(t, json!({"mode": "install-usb", "connectT3Code": false, "t3Direct": true, "host": "-oProxyCommand=x"}))
    };
    assert!(save_json(bad_host).is_err() && with_stored(bad_host).is_err(), "a given USB host is still checked");
}

#[test]
fn connect_to_a_server_needs_access_or_an_agent_cli_but_server_installs_do_not() {
    let none = |mode: &'static str, clis: serde_json::Value| move |t: &mut serde_json::Value| {
        t["mode"] = mode.into();
        t["profile"] = "server".into();
        ["connectPandaCode", "connectT3Code", "t3Direct"].into_iter().for_each(|key| t[key] = false.into());
        t["agentClis"] = clis;
    };
    let bare = none("connect", serde_json::json!([]));
    assert_eq!(save_json(bare.clone()).unwrap_err(), ACCESS_REQUIRED_ERROR);
    assert!(with_stored(bare).unwrap_err().contains(ACCESS_REQUIRED_ERROR));
    for mode in ["install-remote", "install-usb"] {
        assert!(save_json(none(mode, serde_json::json!([]))).is_ok(), "save {mode}");
        assert_eq!(with_stored(none(mode, serde_json::json!([]))).map(|t| t.len()), Ok(1), "load {mode}");
    }
    let cli_only = none("connect", serde_json::json!(["codex"]));
    assert!(save_json(cli_only.clone()).is_ok());
    assert_eq!(with_stored(cli_only).map(|t| t.len()), Ok(1));
    let panda_only = with(|t| {
        (t.mode, t.connect_t3_code, t.connect_panda_code, t.agent_clis) = ("connect".into(), false, true, vec![]);
    });
    assert!(panda_only.is_ok());
}

#[test]
fn dot_lock_serializes_writers_and_cleans_up() {
    let (dir, path) = temp_store();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for name in ["first", "second"] {
            let (path, start) = (&path, &start);
            scope.spawn(move || {
                let mut store = Store::open(path.clone());
                start.wait();
                let _lock = DotLock::acquire(path, LOCK_TIMEOUT).unwrap();
                let mut target = input();
                target.name = name.into();
                let (next, _) = upsert(&refresh(&mut store).unwrap(), target, 1).unwrap();
                commit(&mut store, next).unwrap();
            });
        }
    });
    let targets = load_store(&dir).unwrap();
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|target| target.name == "first"));
    assert!(targets.iter().any(|target| target.name == "second"));
    assert!(!path.with_extension("json.dotlock").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dot_lock_release_ignores_a_contended_reclaim_guard() {
    let (dir, path) = temp_store();
    let lock = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
    let dotlock = path.with_added_extension("dotlock");
    let reclaim = dotlock.with_added_extension("reclaim");
    std::fs::copy(&dotlock, &reclaim).unwrap();
    drop(lock);
    assert!(!dotlock.exists());
    assert!(reclaim.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn held_dot_lock_times_out_and_can_be_reacquired_after_drop() {
    let (dir, path) = temp_store();
    let lock = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
    let lock_path = path.with_extension("json.dotlock");
    assert!(lock_path.exists());
    assert!(std::fs::read_to_string(&lock_path).unwrap().starts_with(&format!("pid={}\nts=", std::process::id())));
    let start = Instant::now();
    assert_eq!(DotLock::acquire(&path, LOCK_TIMEOUT).unwrap_err(), LOCK_TIMEOUT_ERROR);
    assert!(start.elapsed() >= LOCK_TIMEOUT);
    assert!(lock_path.exists());
    drop(lock);
    assert!(!lock_path.exists());
    drop(DotLock::acquire(&path, LOCK_TIMEOUT).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dot_lock_publishes_the_complete_owner_and_never_overwrites() {
    let (dir, path) = temp_store();
    let path = path.with_added_extension("dotlock");
    let lock = DotLock::publish(&path, |temp, published| {
        assert!(!published.exists());
        let owner = std::fs::read_to_string(temp).unwrap();
        let lines: Vec<_> = owner.lines().collect();
        assert_eq!(lines[0], format!("pid={}", std::process::id()));
        assert!(lines[1].strip_prefix("ts=").unwrap().parse::<u64>().is_ok());
        assert!(uuid::Uuid::parse_str(lines[2].strip_prefix("token=").unwrap()).is_ok());
        assert_eq!(lines[3], format!("host={}", current_host()));
        if let Some(start) = process_start_time(std::process::id()) {
            assert_eq!(lines[4], format!("start={start}"));
        }
        std::fs::hard_link(temp, published)
    }).unwrap();
    let owner = std::fs::read(&path).unwrap();
    assert_eq!(DotLock::publish(&path, |from, to| std::fs::hard_link(from, to)).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&path).unwrap(), owner);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    drop(lock);
    assert!(!path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn dot_lock_falls_back_to_exclusive_rename_only_when_linking_is_unsupported() {
    let (dir, path) = temp_store();
    let path = path.with_added_extension("dotlock");
    let unsupported = |_: &Path, _: &Path| Err(std::io::ErrorKind::Unsupported.into());
    let lock = DotLock::publish(&path, unsupported).unwrap();
    let owner = std::fs::read(&path).unwrap();
    assert_eq!(DotLock::publish(&path, unsupported).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&path).unwrap(), owner);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    drop(lock);
    assert!(!path.exists());

    let denied = |_: &Path, _: &Path| Err(std::io::ErrorKind::PermissionDenied.into());
    assert_eq!(DotLock::publish(&path, denied).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dropping_a_dot_lock_preserves_its_replacement() {
    let (dir, path) = temp_store();
    let lock_path = path.with_added_extension("dotlock");
    let original = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
    std::fs::remove_file(&lock_path).unwrap();
    let replacement = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
    let owner = std::fs::read(&lock_path).unwrap();
    drop(original);
    assert_eq!(std::fs::read(&lock_path).unwrap(), owner);
    drop(replacement);
    assert!(!lock_path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_wire_fixture_is_rejected() {
    let fixture: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let cases = fixture["malformedWireCases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    for patch in cases {
        assert!(with_stored(|target| {
            target.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
        }).is_err(), "{patch}");
    }
}

#[cfg(unix)]
#[test]
fn dot_lock_recovers_orphans_and_allows_a_save() {
    let (dir, path) = temp_store();
    let lock_path = path.with_added_extension("dotlock");
    let mut child = std::process::Command::new("sh").args(["-c", "exit 0"]).spawn().unwrap();
    let pid = child.id();
    assert!(child.wait().unwrap().success());
    std::fs::write(&lock_path, format!("pid={pid}\nhost={}\n", current_host())).unwrap();
    assert!(stale_dotlock(&lock_path, false).unwrap().is_some());
    {
        let _lock = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
        let mut store = Store::open(path);
        let (next, _) = upsert(&refresh(&mut store).unwrap(), input(), 1).unwrap();
        commit(&mut store, next).unwrap();
    }
    assert_eq!(load_store(&dir).unwrap().len(), 1);
    assert!(!lock_path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn concurrent_dot_lock_reclaimers_keep_writers_exclusive() {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Barrier};

    let (dir, path) = temp_store();
    let dotlock = path.with_added_extension("dotlock");
    let reclaim = dotlock.with_added_extension("reclaim");
    let old = SystemTime::now() - Duration::from_secs(31);
    let pid = std::process::id();
    let start = process_start_time(pid).unwrap();
    let owner = format!("host={}\npid={pid}\nstart={}\n", current_host(), if start == 1 { 2 } else { 1 });
    for orphan in [&dotlock, &reclaim] {
        std::fs::write(orphan, &owner).unwrap();
        std::fs::OpenOptions::new().write(true).open(orphan).unwrap().set_modified(old).unwrap();
    }

    let threads = 12;
    let start = Barrier::new(threads);
    let active = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                start.wait();
                let _lock = DotLock::acquire(&path, LOCK_TIMEOUT).unwrap();
                assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
                std::thread::sleep(Duration::from_millis(10));
                assert_eq!(active.fetch_sub(1, Ordering::SeqCst), 1);
            });
        }
    });
    for lock in [&dotlock, &reclaim, &reclaim.with_added_extension("reclaim")] {
        assert!(!lock.exists(), "{lock:?} was left behind");
    }
    std::fs::remove_dir_all(dir).unwrap();
}


#[test]
fn dot_lock_preserves_aged_unverifiable_owners() {
    let (dir, path) = temp_store();
    let lock_path = path.with_added_extension("dotlock");
    let old = SystemTime::now() - Duration::from_secs(61);
    for owner in ["host=other-host.local\npid=999999\n", "host=unknown\npid=999999\n", "malformed"] {
        std::fs::write(&lock_path, owner).unwrap();
        std::fs::OpenOptions::new().write(true).open(&lock_path).unwrap().set_modified(old).unwrap();
        assert!(stale_dotlock(&lock_path, true).unwrap().is_none());
        assert!(DotLock::acquire(&path, Duration::from_millis(50)).is_err());
        assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), owner);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn dot_lock_checks_host_and_process_start_before_reclaiming() {
    let (dir, path) = temp_store();
    let lock_path = path.with_added_extension("dotlock");
    let pid = std::process::id();
    let host = current_host();
    let start = process_start_time(pid).unwrap();
    let timeout = Duration::from_millis(50);
    let foreign = "host=other-machine\npid=2147483647\nstart=1\n";
    assert_eq!(owner_is_gone(foreign), None);
    std::fs::write(&lock_path, foreign).unwrap();
    assert!(DotLock::acquire(&path, timeout).is_err());
    let matching = format!("host={host}\npid={pid}\nstart={start}\n");
    assert_eq!(owner_is_gone(&matching), Some(false));
    std::fs::write(&lock_path, matching).unwrap();
    std::fs::OpenOptions::new().write(true).open(&lock_path).unwrap().set_modified(SystemTime::now() - Duration::from_secs(61)).unwrap();
    assert!(DotLock::acquire(&path, timeout).is_err());
    let reused = format!("host={host}\npid={pid}\nstart={}\n", if start == 1 { 2 } else { 1 });
    assert_eq!(owner_is_gone(&reused), Some(true));
    std::fs::write(&lock_path, reused).unwrap();
    drop(DotLock::acquire(&path, LOCK_TIMEOUT).unwrap());
    assert!(!lock_path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

/// The pure validators, checked without a store (`pandaos_tests.rs` covers save and load).
#[cfg(test)]
mod pure_validation {
    use super::*;

    #[test]
    fn numeric_hosts_must_be_real_ipv4_and_labels_refuse_invisible_chars() {
        assert_each(&["999.999.999.999", "1.2.3", "256.1.1.1", "1.2.3.4.", "01.2.3.4.5"], false, validate_host);
        assert!(validate_host("203.0.113.10").is_ok() && validate_host("10a.example.com").is_ok());
        assert!(parse_boat_url("https://999.999.999.999/api").is_err());
        let invisible = [
            "My\u{200B}Box", "\u{FEFF}Box", "a\u{00AD}b", "a\u{034F}b", "a\u{2060}b", "a\u{200D}b", "a\u{2066}b",
            "a\u{206F}b",
        ];
        assert_each(&invisible, false, |label| validate_name(label, "boat-server"));
        assert!(validate_name("Café 1", "boat-server").is_ok());
    }

    #[test]
    fn labels_refuse_every_invisible_or_spoofing_char() {
        let bad = [
            '\u{115F}', '\u{1160}', '\u{17B4}', '\u{17B5}', '\u{180B}', '\u{180E}', '\u{180F}', '\u{202F}', '\u{2800}',
            '\u{3164}', '\u{FE00}', '\u{FE0F}', '\u{FFA0}', '\u{FFF0}', '\u{FFF9}', '\u{FFFC}', '\u{FFFF}', '\u{E0000}',
            '\u{E0041}', '\u{E007F}', '\u{E0100}', '\u{E01EF}',
        ];
        for c in bad {
            assert!(is_unsafe_label_char(c), "{c:?}");
            assert!(validate_name(&format!("Bo{c}x"), "boat-server").is_err(), "{c:?}");
        }
        for c in ['é', 'ß', '中', '\u{1161}', '\u{2801}', '\u{FE10}', '\u{E01F0}', ' ', '-'] {
            assert!(!is_unsafe_label_char(c), "{c:?}");
        }
    }

    #[test]
    fn labels_refuse_non_ascii_spaces_and_unicode_format_controls() {
        let spaces = ['\u{00A0}', '\u{1680}', '\u{2000}', '\u{200A}', '\u{202F}', '\u{205F}', '\u{3000}'];
        let format = [
            '\u{0600}', '\u{0605}', '\u{06DD}', '\u{070F}', '\u{0890}', '\u{08E2}', '\u{110BD}', '\u{110CD}',
            '\u{13430}', '\u{1343F}', '\u{1BCA0}', '\u{1BCA3}', '\u{1D173}', '\u{1D17A}',
        ];
        for c in spaces.into_iter().chain(format) {
            assert!(is_unsafe_label_char(c), "{c:?}");
            assert!(validate_name(&format!("Box{c}A"), "boat-server").is_err(), "{c:?}");
        }
        for c in ['\u{0606}', '\u{13440}', '\u{1BCA4}', '\u{1D172}', '\u{1D17B}', '\u{110BE}'] {
            assert!(!is_unsafe_label_char(c), "{c:?}");
        }
        assert!(validate_name("Box A", "boat-server").is_ok(), "an ASCII space is fine");
    }
}

/// `ownRelay` (the server's own relay) round-trips through save, the file and a reload; a file written before the
/// field existed loads it as off; it counts as a way to reach a connect box.
#[test]
fn own_relay_round_trips_and_defaults_off() {
    let (dir, path) = temp_store();
    let saved = with(|t| t.own_relay = true).unwrap();
    assert!(saved.own_relay);
    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(json["ownRelay"], serde_json::Value::Bool(true));
    persist_now(&path, std::slice::from_ref(&saved));
    assert_eq!(load_store(&dir).unwrap(), std::slice::from_ref(&saved));

    let mut old = serde_json::to_value(&saved).unwrap();
    old.as_object_mut().unwrap().remove("ownRelay");
    let reloaded: Target = serde_json::from_value(old).unwrap();
    assert!(!reloaded.own_relay, "a file from before ownRelay loads it as off");
    assert!(with(|_| {}).is_ok_and(|t| !t.own_relay));

    let connect_only_own_relay = |own_relay: bool| with(|t| {
        (t.mode, t.profile, t.connect_t3_code, t.connect_panda_code, t.agent_clis) = ("connect".into(), "headless".into(), false, false, vec![]);
        t.own_relay = own_relay;
    });
    assert!(connect_only_own_relay(true).is_ok());
    assert!(connect_only_own_relay(false).unwrap_err().contains("way to reach"));
    let _ = std::fs::remove_dir_all(dir);
}
