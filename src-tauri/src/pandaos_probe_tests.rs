//! Store persistence, file locking, concurrency, Boat URL validation and network probe tests for `pandaos` (split from
//! `pandaos_tests.rs`, whose helpers they share).
use super::tests::*;
use super::*;
use std::sync::atomic::AtomicBool;
use tokio::io::AsyncWriteExt;

#[test]
fn remote_iso_accepts_console_first_but_kexec_requires_ssh() {
    let console_first = |method: &str| with(|target| {
        target.install_method = method.into();
        target.host.clear();
        target.ssh_user.clear();
    });
    let iso = console_first("iso").unwrap();
    assert!(iso.host.is_empty() && iso.ssh_user.is_empty());
    assert_eq!(console_first("kexec").unwrap_err(), "Enter the SSH host for this setup.");
    assert!(with(|target| target.install_method = "iso".into()).is_ok());
    assert!(with(|target| {
        target.install_method = "iso".into();
        target.host = "invalid/host".into();
    }).is_err());
    assert_eq!(with(|target| {
        target.install_method = "iso".into();
        target.ssh_user.clear();
    }).unwrap_err(), "Enter the SSH user for this setup.");
}

/// The settings fixture overlays fields on a valid server install with SSH and a domain.
#[test]
fn shared_cross_field_fixture_matches_on_save_and_load() {
    let fixture: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let cross_field = fixture["crossField"].as_object().expect("crossField must be an object");
    let invalid_user = format!("Enter an SSH user of up to {MAX_USER} letters, digits, dots, dashes or underscores, starting with a letter or underscore.");
    // Reasons follow the order in crossField.reject.
    let rejection_reasons = [
        Some(ACCESS_REQUIRED_ERROR),
        Some(ACCESS_REQUIRED_ERROR),
        Some(ACCESS_REQUIRED_ERROR),
        Some("Enter the SSH host for this setup."),
        Some("Enter the SSH user for this setup."),
        Some(invalid_user.as_str()),
    ];
    let expected: [(&str, &[Option<&str>]); 2] = [("accept", &[None; 7]), ("reject", &rejection_reasons)];
    assert_eq!(cross_field.len(), expected.len(), "every crossField list is checked");

    for (list, reasons) in expected {
        let cases = cross_field[list].as_array().unwrap_or_else(|| panic!("crossField.{list} must be an array"));
        assert_eq!(cases.len(), reasons.len(), "every crossField.{list} case needs an expected result");
        for (case, &reason) in cases.iter().zip(reasons) {
            let overlay = |t: &mut serde_json::Value| set(t, case.clone());
            let saved = save_json(overlay);
            assert_eq!(saved.as_ref().err().map(String::as_str), reason, "save crossField.{list}: {case}");
            let load_error = reason.map(|reason| format!("PandaOS target 1 in {FILE_NAME} is not valid: {reason}"));
            assert_eq!(with_stored(overlay).err(), load_error, "load crossField.{list}: {case}");
        }
    }
}

#[test]
fn install_lock_survives_sidecar_deletion_and_database_reopen() {
    let dir = temp_dir();
    let path = dir.join(INSTALL_LOCK_FILE);
    let db = dir.join("test.sqlite");
    let store = crate::Store::open(&db).unwrap();
    let task = crate::create_pandaos_install_chat(&store, &dir.join("chats"), "claude", "default", Some("Install PandaOS".into()), "box.example.com", "install-remote").unwrap();
    assert_eq!((task.title.as_str(), task.mode.as_str()), ("Install PandaOS", "ask"));
    let (host, op): (String, String) = store.db.query_row(
        "SELECT pandaos_install_host,pandaos_install_op FROM sessions WHERE id=?1", [&task.id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!((host.as_str(), op.as_str()), ("box.example.com", "install-remote"));
    let legacy = store.create_session(&task.project_id, "claude", "default", "ask").unwrap();
    let ordinary = store.create_session(&task.project_id, "claude", "default", "ask").unwrap();
    assert!(!store.is_pandaos_install_locked(&legacy.id).unwrap());
    std::fs::write(&path, serde_json::json!([
        {"session_id":task.id, "host":"box.example.com", "operation":"install-remote"},
        {"session_id":legacy.id, "host":"", "operation":"install-usb"}
    ]).to_string()).unwrap();
    assert!(store.is_pandaos_install_locked(&legacy.id).unwrap());
    assert!(!store.is_pandaos_install_locked(&ordinary.id).unwrap());
    store.db.pragma_update(None, "user_version", 37).unwrap();
    drop(store);
    let store = crate::Store::open(&db).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(store.is_pandaos_install_locked(&task.id).unwrap());
    assert!(store.is_pandaos_install_locked(&legacy.id).unwrap());
    assert!(!store.is_pandaos_install_locked(&ordinary.id).unwrap());
    std::fs::write(&path, "{corrupt").unwrap();
    assert!(store.is_pandaos_install_locked(&ordinary.id).unwrap());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_chat_creation_rolls_back_when_lock_write_fails() {
    let dir = temp_dir();
    let chats = dir.join("chats");
    let store = crate::Store::open(&dir.join("test.sqlite")).unwrap();
    store.db.execute_batch("CREATE TRIGGER fail_lock BEFORE UPDATE OF pandaos_install_locked ON sessions BEGIN SELECT RAISE(ABORT, 'failed to write lock'); END;").unwrap();
    let error = crate::create_pandaos_install_chat(&store, &chats, "claude", "default", Some("Install".into()), "", "install-usb").err().unwrap();
    assert!(error.contains("failed to write lock"));
    assert!(store.sessions().unwrap().is_empty());
    assert!(store.projects().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(&chats).unwrap().count(), 0);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn install_chats_require_a_prompting_harness_and_an_install_operation() {
    for provider in ["claude", "glm", "mimo", "alibaba", "grok", "pi", "omp", "cline", "kilo", "hermes", "antigravity", "github-copilot", "vibe"] {
        assert!(enforce_install_provider_lock(provider, || Ok(true)).is_ok(), "{provider}");
    }
    for provider in ["codex", "cursor", "devin", "deepseek", "muse", "zcode", "kimi", "opencode", "commandcode", "unknown", ""] {
        assert!(enforce_install_provider_lock(provider, || Ok(true)).is_err(), "{provider}");
        assert!(enforce_install_provider_lock(provider, || Ok(false)).is_ok(), "{provider}");
    }
    for operation in ["connect", "boat-server", "install", "", "install-remote "] {
        assert!(validate_install_operation(operation).is_err(), "{operation}");
    }
}

#[test]
fn database_install_lock_guards_reconfiguration_and_run_admission() {
    let (state, project) = crate::concurrent_task_tests::test_state();
    let provider_error = enforce_install_provider_lock("codex", || Ok(true)).unwrap_err();
    let sid = {
        let store = state.store.lock().unwrap();
        let task = store.create_session(&project, "claude", "default", "ask").unwrap();
        store.mark_pandaos_install_locked(&task.id, "", "install-usb").unwrap();
        for mode in ["auto", "full", "review"] {
            assert_eq!(store.update(&task.id, None, None, None, Some(mode.into()), None).unwrap_err(), INSTALL_MODE_ERROR);
        }
        assert_eq!(store.update(&task.id, None, None, None, None, Some(true)).unwrap_err(), INSTALL_MODE_ERROR);
        store.update(&task.id, None, None, None, None, Some(false)).unwrap();
        assert_eq!(store.configure(&task.id, "codex", "default", None).err().unwrap(), provider_error);
        store.update(&task.id, Some("Install".into()), None, None, None, None).unwrap();
        store.update(&task.id, None, None, None, Some("ask".into()), None).unwrap();
        store.configure(&task.id, "vibe", "default", None).unwrap();
        store.configure(&task.id, "glm", "default", None).unwrap();
        task.id
    };
    let run = || {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        crate::prepare_task_run(&state, sid.clone(), Some("Install".into()), vec![], tx, Arc::new(AtomicBool::new(false)))
    };
    for (mode, provider, error) in [("full", "glm", INSTALL_MODE_ERROR), ("ask", "codex", &provider_error)] {
        state.store.lock().unwrap().db.execute(
            "UPDATE sessions SET mode=?2,provider=?3 WHERE id=?1", rusqlite::params![sid, mode, provider],
        ).unwrap();
        assert_eq!(run().err().unwrap(), error);
    }
    state.store.lock().unwrap().db.execute("UPDATE sessions SET provider='glm',auto_writes=1 WHERE id=?1", [&sid]).unwrap();
    assert_eq!(run().err().unwrap(), INSTALL_MODE_ERROR);
    {
        let store = state.store.lock().unwrap();
        assert!(store.messages(&sid, None).unwrap().is_empty());
        store.db.execute("UPDATE sessions SET provider='glm' WHERE id=?1", [&sid]).unwrap();
        store.db.execute_batch("ALTER TABLE sessions RENAME COLUMN pandaos_install_locked TO unavailable;").unwrap();
    }
    assert!(run().err().unwrap().contains("no such column"));
}

#[test]
fn save_update_delete_round_trip_persists() {
    let (dir, path) = temp_store();
    assert!(load_store(&dir).unwrap().is_empty());
    let (targets, saved) = upsert(&[], input(), 1_000).unwrap();
    persist_now(&path, &targets);
    assert_eq!(load_store(&dir).unwrap(), targets);
    let edit = TargetInput { id: Some(saved.id.clone()), name: "Renamed".into(), ..input() };
    let (targets, updated) = upsert(&load_store(&dir).unwrap(), edit, 500).unwrap();
    persist_now(&path, &targets);
    assert_eq!((updated.id.as_str(), updated.created_at), (saved.id.as_str(), 1_000));
    assert!(updated.updated_at > saved.updated_at, "updatedAt always moves forward");
    let reloaded = load_store(&dir).unwrap();
    assert_eq!(reloaded, std::slice::from_ref(&updated));
    let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
    assert!(text.contains("\"sshUser\"") && text.contains("\"createdAt\""));
    assert_no_temp_files(&dir);
    assert!(upsert(&reloaded, TargetInput { id: Some("gone".into()), ..input() }, 1).is_err());
    assert!(remove(&reloaded, "gone").is_err());
    let empty = remove(&reloaded, &updated.id).unwrap();
    persist_now(&path, &empty);
    assert!(load_store(&dir).unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_device_id_round_trips_on_save_and_load() {
    let (dir, path) = temp_store();
    let raw = "  device:01@connect/~  ";
    let input: TargetInput = serde_json::from_value(serde_json::json!({
        "name": "Lab", "mode": "connect", "profile": "server", "connectPandaCode": true,
        "remoteDeviceId": raw,
    })).unwrap();
    let mut store = Store::open(path.clone());
    let saved = save_in(&mut store, input, 1).unwrap();
    assert_eq!(serde_json::to_value(&saved.saved).unwrap()["remoteDeviceId"], "device:01@connect/~");
    assert_eq!(load_store(&dir).unwrap(), vec![saved.saved]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_device_id_defaults_and_empty_values_are_omitted() {
    let (dir, path) = temp_store();
    let legacy = stored_target("legacy");
    assert!(legacy.get("remoteDeviceId").is_none());
    write_targets(&dir, serde_json::json!([legacy]));
    assert!(load_store(&dir).unwrap()[0].remote_device_id.is_empty());

    let mut edit = input();
    assert!(edit.remote_device_id.is_empty());
    edit.id = Some("legacy".into());
    edit.remote_device_id = "   ".into();
    let mut store = Store::open(path.clone());
    let saved = save_in(&mut store, edit, 8_000).unwrap();
    assert!(saved.saved.remote_device_id.is_empty());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("remoteDeviceId"));
    assert!(load_store(&dir).unwrap()[0].remote_device_id.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_device_id_rejects_invalid_values_on_save_and_load() {
    const ERROR: &str = "Remote device ID must be 128 printable ASCII characters or fewer, with no spaces.";
    let at_limit = "!".repeat(128);
    assert_eq!(with(|target| target.remote_device_id = at_limit.clone()).unwrap().remote_device_id, at_limit);
    let (dir, _) = temp_store();
    for invalid in ["a b", "a\tb", "a\nb", "a\u{7f}b", "aéb", &"x".repeat(129)] {
        assert_eq!(with(|target| target.remote_device_id = invalid.into()).unwrap_err(), ERROR);
        let mut stored = stored_target("invalid");
        stored["remoteDeviceId"] = serde_json::json!(invalid);
        write_targets(&dir, serde_json::json!([stored]));
        assert!(load_store(&dir).unwrap_err().contains(ERROR), "{invalid:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn load_refuses_corrupt_or_oversized_files() {
    let dir = temp_dir();
    std::fs::write(dir.join(FILE_NAME), b"{not json").unwrap();
    assert!(load_store(&dir).is_err());
    std::fs::write(dir.join(FILE_NAME), vec![b' '; usize::try_from(MAX_FILE_BYTES).unwrap() + 1]).unwrap();
    assert!(load_store(&dir).unwrap_err().contains("too large"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn damaged_file_keeps_its_error_refuses_saves_and_recovers_on_retry() {
    let (dir, path) = temp_store();
    std::fs::write(&path, b"{not json").unwrap();
    let mut store = Store::open(path.clone());
    let error = store.state.clone().unwrap_err();
    assert!(error.contains("not valid"), "{error}");
    assert_eq!(refresh(&mut store).unwrap_err(), error, "retry reports the real error while still damaged");
    assert_eq!(save_in(&mut store, input(), 1).unwrap_err(), error);
    assert_eq!(delete_in(&mut store, "t1").unwrap_err(), error);
    assert_eq!(std::fs::read(&path).unwrap(), b"{not json", "a damaged file is never overwritten");
    write_targets(&dir, serde_json::json!([stored_target("t1")]));
    assert_eq!(refresh(&mut store).unwrap().len(), 1, "fixing the file works without a restart");
    let saved = save_in(&mut store, input(), 2).unwrap();
    assert_eq!(saved.snapshot.targets.len(), 2);
    assert_eq!(delete_in(&mut store, "t1").unwrap().targets, vec![saved.saved.clone()]);
    assert_eq!(load_store(&dir).unwrap(), vec![saved.saved]);
    std::fs::remove_file(&path).unwrap();
    let mut removed = Store { state: Err("old".into()), path, disk: None, lock_timeout: LOCK_TIMEOUT };
    assert!(refresh(&mut removed).unwrap().is_empty(), "removing the file also recovers");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn external_edit_is_reloaded_before_save_and_delete() {
    let (dir, path) = temp_store();
    let mut store = Store::open(path.clone());
    let first = save_in(&mut store, input(), 1).unwrap().saved;
    // Another instance (or a hand edit) adds a target behind this store's back.
    let outside = validated(input(), "added-outside".into(), 5, 5).unwrap();
    write_targets(&dir, serde_json::json!([first, outside]));
    let second = save_in(&mut store, input(), 9).unwrap();
    assert_eq!(second.snapshot.targets.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), [first.id.as_str(), "added-outside", second.saved.id.as_str()]);
    assert_eq!(load_store(&dir).unwrap(), second.snapshot.targets, "the outside target survives the save");
    // An outside delete is honoured too: deleting a target removed elsewhere reports it gone.
    write_targets(&dir, serde_json::json!([outside]));
    assert!(delete_in(&mut store, &first.id).unwrap_err().contains("no longer exists"));
    assert_eq!(delete_in(&mut store, "added-outside").unwrap().targets, Vec::<Target>::new());
    assert!(load_store(&dir).unwrap().is_empty());
    // The store's own writes are not mistaken for outside edits.
    let own = save_in(&mut store, input(), 10).unwrap();
    assert_eq!(store.disk.as_deref(), Some(std::fs::read(&path).unwrap().as_slice()));
    assert_eq!(refresh(&mut store).unwrap(), own.snapshot.targets);
    assert_no_temp_files(&dir);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn external_corruption_refuses_save_and_delete_without_overwriting() {
    let (dir, path) = temp_store();
    let mut store = Store::open(path.clone());
    let saved = save_in(&mut store, input(), 1).unwrap().saved;
    std::fs::write(&path, b"{\"targets\": [ broken").unwrap();
    let error = save_in(&mut store, input(), 2).unwrap_err();
    assert!(error.contains("not valid"), "{error}");
    assert!(store.state.is_err(), "the load error is kept for the settings");
    assert_eq!(delete_in(&mut store, &saved.id).unwrap_err(), error);
    assert_eq!(refresh(&mut store).unwrap_err(), error);
    assert_eq!(std::fs::read(&path).unwrap(), b"{\"targets\": [ broken", "a corrupted file is never overwritten");
    // A hand-edited but invalid target is refused the same way.
    let mut bad = stored_target("t1");
    bad["host"] = "-oProxyCommand=id".into();
    write_targets(&dir, serde_json::json!([bad]));
    let tampered = std::fs::read(&path).unwrap();
    assert!(save_in(&mut store, input(), 3).unwrap_err().contains("target 1"));
    assert_eq!(std::fs::read(&path).unwrap(), tampered);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn uninitialized_or_poisoned_store_is_handled() {
    static EMPTY: OnceLock<Mutex<Store>> = OnceLock::new();
    assert_eq!(lock_store(&EMPTY).unwrap_err(), STORE_UNINITIALIZED);
    static POISONED: OnceLock<Mutex<Store>> = OnceLock::new();
    POISONED.set(Mutex::new(Store { path: PathBuf::new(), state: Ok(Vec::new()), disk: None, lock_timeout: LOCK_TIMEOUT })).unwrap();
    let _ = std::thread::spawn(|| { let _guard = POISONED.get().unwrap().lock().unwrap(); panic!("poison the lock") }).join();
    assert!(POISONED.get().unwrap().is_poisoned());
    assert!(lock_store(&POISONED).unwrap().state.is_ok(), "a poisoned lock is recovered");
}

#[cfg(unix)]
#[test]
fn saved_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, path) = temp_store();
    std::fs::write(&path, b"{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    persist_now(&path, &upsert(&[], input(), 1).unwrap().0);
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_no_temp_files(&dir);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn banner_keeps_printable_first_line_only() {
    assert_eq!(sanitize_banner(b"SSH-2.0-OpenSSH_9.9\r\n\x1b[31mevil\x07").as_deref(), Some("SSH-2.0-OpenSSH_9.9"));
    assert_eq!(sanitize_banner(b"SSH-2.0-x\x1b\x00y\xff").as_deref(), Some("SSH-2.0-xy"));
    assert_eq!(sanitize_banner(&[b"SSH-".as_slice(), &[b'A'; 300]].concat()).map(|s| s.len()), Some(120));
    assert_eq!(sanitize_banner(&[b'A'; 300]), None);
    assert_eq!(sanitize_banner(b"\x00\x01"), None);
    assert_eq!(sanitize_banner(b"Welcome\r\n\x1b[1mnotice\r\nSSH-2.0-OpenSSH_9.9\r\n").as_deref(), Some("SSH-2.0-OpenSSH_9.9"));
    assert_eq!(sanitize_banner(b"\r\nHTTP/1.1 400\r\n"), None, "non-SSH text is never returned");
    assert_eq!(sanitize_banner(b"220 smtp ready\r\nX-SSH-2.0\r\n"), None);
    assert!(!has_ssh_line(b"SSH-2.0-partial") && has_ssh_line(b"hi\nSSH-2.0-x\r\n") && !has_ssh_line(b"hi\n"));
}

#[tokio::test]
async fn ssh_probe_reads_a_clean_banner() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(b"SSH-2.0-OpenSSH_9.9\x1b[2J\x07\r\n\x00\x1b]0;pwn\x07").await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
    });
    let probe = probe_ssh_inner("127.0.0.1", port, &permit()).await.unwrap();
    assert!(probe.reachable && probe.latency_ms.is_some() && probe.error.is_none());
    assert_eq!(probe.banner.as_deref(), Some("SSH-2.0-OpenSSH_9.9[2J"));
    server.await.unwrap();
}

#[tokio::test]
async fn ssh_probe_skips_an_rfc4253_preamble() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket.write_all(b"Authorized use only.\r\n").await.unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        socket.write_all(b"Second \x1b[31mline\r\nSSH-2.0-OpenSSH_9.9\r\n").await.unwrap();
        // Keeps the socket open: the probe must stop at the SSH line, not wait for the timeout.
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let start = Instant::now();
    let probe = probe_ssh_inner("127.0.0.1", port, &permit()).await.unwrap();
    assert!(start.elapsed() < SSH_READ_TIMEOUT, "stops at the SSH line");
    assert!(probe.reachable && probe.error.is_none());
    assert_eq!(probe.banner.as_deref(), Some("SSH-2.0-OpenSSH_9.9"));
    server.abort();
}

/// One-shot TCP server that writes `greeting` (possibly empty) and then closes.
async fn tcp_once(greeting: &'static [u8]) -> (u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        if !greeting.is_empty() { socket.write_all(greeting).await.unwrap(); }
        socket.shutdown().await.unwrap();
    });
    (port, handle)
}

#[tokio::test]
async fn ssh_probe_flags_a_non_ssh_greeting_or_a_silent_port() {
    for (greeting, expected) in [(&b"HTTP/1.1 400 Bad Request\r\n\r\n"[..], "not with an SSH greeting"), (&b""[..], "sent no SSH greeting")] {
        let (port, server) = tcp_once(greeting).await;
        let probe = probe_ssh_inner("127.0.0.1", port, &permit()).await.unwrap();
        assert!(probe.reachable && probe.latency_ms.is_some());
        assert_eq!(probe.banner, None, "a non-SSH service's text is not echoed back");
        assert!(probe.error.unwrap().contains(expected));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn ssh_probe_reports_a_closed_port_and_rejects_unsafe_input() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let probe = probe_ssh_inner("127.0.0.1", port, &permit()).await.unwrap();
    assert!(!probe.reachable && probe.latency_ms.is_none() && probe.banner.is_none());
    assert!(probe.error.unwrap().contains("refused"));
    for (host, port) in [("-oProxyCommand=id", 22), ("box;id", 22), ("", 22), ("127.0.0.1", 0)] { assert!(probe_ssh_inner(host, port, &permit()).await.is_err(), "{host:?}:{port}"); }
}

/// One-shot HTTP server: answers `response` and reports the request line it got.
async fn http_once(response: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = vec![0_u8; 4096];
        let mut filled = 0;
        while !buffer[..filled].windows(4).any(|w| w == b"\r\n\r\n") {
            let n = socket.read(&mut buffer[filled..]).await.unwrap();
            if n == 0 { break; }
            filled += n;
        }
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
        String::from_utf8_lossy(&buffer[..filled]).lines().next().unwrap_or_default().to_owned()
    });
    (port, handle)
}

#[tokio::test]
async fn boat_probe_hits_healthz_only_and_does_not_follow_redirects() {
    let (port, server) = http_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await;
    let probe = probe_boat_inner(&format!("http://127.0.0.1:{port}/api/v1"), &permit()).await.unwrap();
    assert!(probe.reachable && probe.latency_ms.is_some() && probe.error.is_none());
    assert_eq!(probe.status_code, Some(200));
    assert_eq!(probe.health_url, format!("http://127.0.0.1:{port}/healthz"));
    assert_eq!(server.await.unwrap(), "GET /healthz HTTP/1.1");
    let (port, server) = http_once("HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    let probe = probe_boat_inner(&format!("http://localhost:{port}"), &permit()).await.unwrap();
    assert!(!probe.reachable && probe.status_code == Some(302));
    assert!(probe.error.unwrap().contains("redirect"));
    server.await.unwrap();
}

#[tokio::test]
async fn boat_probe_requires_strict_http_200() {
    let (port, server) = http_once("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").await;
    let probe = probe_boat_inner(&format!("http://127.0.0.1:{port}"), &permit()).await.unwrap();
    assert!(!probe.reachable && probe.status_code == Some(204) && probe.latency_ms.is_some());
    assert!(probe.error.unwrap().contains("HTTP 204 (expected 200 OK)"));
    server.await.unwrap();
    for (response, code) in [("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", 404), ("HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", 500)] {
        let (port, server) = http_once(response).await;
        let probe = probe_boat_inner(&format!("http://127.0.0.1:{port}"), &permit()).await.unwrap();
        assert!(!probe.reachable && probe.status_code == Some(code));
        assert!(probe.error.unwrap().contains(&format!("HTTP {code}")));
        server.await.unwrap();
    }
}

#[tokio::test]
async fn boat_probe_rejects_unsafe_urls_and_reports_unreachable() {
    assert!(probe_boat_inner("http://boat.example.com", &permit()).await.is_err());
    assert!(probe_boat_inner("https://u:p@boat.example.com", &permit()).await.is_err());
    assert!(probe_boat_inner("http://127.0.0.1:9/api?token=x", &permit()).await.unwrap_err().contains("query"));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let probe = probe_boat_inner(&format!("http://127.0.0.1:{port}"), &permit()).await.unwrap();
    assert!(!probe.reachable && probe.status_code.is_none() && probe.error.is_some());
}

#[test]
fn rename_is_refused_when_the_file_changed_after_validation() {
    let (dir, path) = temp_store();
    let mut store = Store::open(path.clone());
    let first = save_in(&mut store, input(), 1).unwrap();
    // Another process rewrites the file after this store validated it but before it renames.
    let outside = serde_json::to_vec(&Stored { schema_version: SCHEMA_VERSION, targets: vec![validated(input(), "outside".into(), 2, 2).unwrap()] }).unwrap();
    std::fs::write(&path, &outside).unwrap();
    let next = upsert(&first.snapshot.targets, input(), 3).unwrap().0;
    let error = commit(&mut store, next.clone()).unwrap_err();
    assert!(error.contains("changed outside PandaCode"), "{error}");
    assert_eq!(std::fs::read(&path).unwrap(), outside, "the outside edit survives");
    assert_eq!(store.state.as_deref().unwrap(), first.snapshot.targets.as_slice(), "the store is unchanged");
    assert_no_temp_files(&dir);
    // A file created or removed underneath is a conflict too.
    std::fs::remove_file(&path).unwrap();
    assert!(persist(&path, &next, Some(&outside)).unwrap_err().contains("changed outside"));
    assert!(!path.exists());
    assert!(persist(&path, &next, None).is_ok());
    assert!(persist(&path, &next, None).unwrap_err().contains("changed outside"));
    assert_no_temp_files(&dir);
    // The usual path re-reads first, so the retry the error asks for succeeds.
    assert_eq!(save_in(&mut store, input(), 4).unwrap().snapshot.targets.len(), next.len() + 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn load_refuses_fifos_symlinks_and_folders_without_blocking() {
    let (dir, path) = temp_store();
    let status = std::process::Command::new("mkfifo").arg(&path).status().unwrap();
    assert!(status.success(), "mkfifo failed");
    let start = Instant::now();
    assert!(load_store(&dir).unwrap_err().contains("not a regular file"));
    assert!(start.elapsed() < Duration::from_secs(2), "a FIFO never blocks the load");
    let mut store = Store::open(path.clone());
    assert!(save_in(&mut store, input(), 1).unwrap_err().contains("not a regular file"), "a FIFO is never replaced");
    std::fs::remove_file(&path).unwrap();
    let real = dir.join("real.json");
    write_targets(&dir, serde_json::json!([stored_target("t1")]));
    std::fs::rename(&path, &real).unwrap();
    std::os::unix::fs::symlink(&real, &path).unwrap();
    assert!(load_store(&dir).unwrap_err().contains("not a regular file"), "a symlink is not followed");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(load_store(&dir).unwrap_err().contains("not a regular file"));
    assert_no_temp_files(&dir);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn save_sweeps_stale_temp_files_only() {
    let (dir, path) = temp_store();
    let old = SystemTime::now() - STALE_TEMP_AGE - Duration::from_secs(60);
    let make = |name: &str, modified: SystemTime| std::fs::File::create(dir.join(name)).unwrap().set_modified(modified).unwrap();
    make("pandaos.crashed.tmp", old);
    make("pandaos.recent.tmp", SystemTime::now());
    make("other.tmp", old);
    persist_now(&path, &upsert(&[], input(), 1).unwrap().0);
    assert!(!dir.join("pandaos.crashed.tmp").exists(), "an hour-old crashed temp file is removed");
    assert!(dir.join("pandaos.recent.tmp").exists(), "a recent temp file (another writer) is kept");
    assert!(dir.join("other.tmp").exists(), "unrelated files are never touched");
    assert_eq!(load_store(&dir).unwrap().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saves_hold_a_private_lock_and_concurrent_stores_lose_no_update() {
    let (dir, path) = temp_store();
    save_in(&mut Store::open(path.clone()), input(), 1).unwrap();
    let lock = dir.join(LOCK_FILE_NAME);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let held = lock_dir(&path, true).unwrap();
    assert!(std::fs::File::open(&lock).unwrap().try_lock().is_err(), "the lock is exclusive while held");
    drop(held);
    // Long-lived stores, like separate app instances: each one's cached bytes go stale between saves.
    let mut stores: Vec<Store> = (0..4).map(|_| Store::open(path.clone())).collect();
    std::thread::scope(|scope| stores.iter_mut().for_each(|store| drop(scope.spawn(|| (0..8).for_each(|n| drop(save_in(store, input(), n).unwrap()))))));
    assert_eq!(load_store(&dir).unwrap().len(), 33, "every save from every instance survives");
    assert_eq!(load_in(&mut Store::open(path)).unwrap().len(), 33);
    assert_no_temp_files(&dir);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_held_lock_fails_load_and_save_fast_instead_of_hanging() {
    let (dir, path) = temp_store();
    let mut store = Store { lock_timeout: Duration::from_millis(100), ..Store::open(path.clone()) };
    let held = lock_dir(&path, true).unwrap();
    let start = Instant::now();
    assert_eq!(load_in(&mut store).unwrap_err(), LOCK_TIMEOUT_ERROR);
    assert_eq!(save_in(&mut store, input(), 1).unwrap_err(), LOCK_TIMEOUT_ERROR);
    assert_eq!(delete_in(&mut store, "t1").unwrap_err(), LOCK_TIMEOUT_ERROR);
    assert!(start.elapsed() < Duration::from_secs(2), "took {:?}", start.elapsed());
    assert!(!path.exists(), "nothing was written while locked");
    drop(held);
    assert_eq!(save_in(&mut store, input(), 1).unwrap().snapshot.targets.len(), 1, "works once released");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reads_and_writes_go_unlocked_only_where_locking_is_unsupported() {
    use std::io::{Error, ErrorKind};
    assert!(is_lock_unsupported(&Error::from(ErrorKind::Unsupported)));
    #[cfg(unix)]
    for code in [libc::ENOLCK, libc::ENOSYS, libc::ENOTSUP, libc::EOPNOTSUPP] {
        let eacces = Error::from_raw_os_error(libc::EACCES);
        assert!(is_lock_unsupported(&Error::from_raw_os_error(code)) && !is_lock_unsupported(&eacces), "errno {code}");
        assert_eq!(acquire_lock_or_unsupported(Err(Error::from_raw_os_error(code)), true), Ok(false), "errno {code}");
    }
    assert!(!is_lock_unsupported(&Error::from(ErrorKind::PermissionDenied)));
    let unsupported = || Err(Error::from(ErrorKind::Unsupported));
    // Loads, saves and deletes (`allow_unsupported`) go ahead unlocked only on an unsupported-lock error.
    assert_eq!(acquire_lock_or_unsupported(Ok(true), true), Ok(true));
    assert_eq!(acquire_lock_or_unsupported(unsupported(), true), Ok(false), "unsupported locks degrade");
    assert_eq!(acquire_lock_or_unsupported(Ok(false), true).unwrap_err(), LOCK_TIMEOUT_ERROR, "a held lock fails");
    let denied = acquire_lock_or_unsupported(Err(Error::from(ErrorKind::PermissionDenied)), true);
    assert!(denied.unwrap_err().starts_with("Could not lock"), "any other lock error fails");
    #[cfg(unix)]
    let eacces = acquire_lock_or_unsupported(Err(Error::from_raw_os_error(libc::EACCES)), true);
    #[cfg(unix)]
    assert!(eacces.unwrap_err().starts_with("Could not lock"));
    let strict = acquire_lock_or_unsupported(unsupported(), false);
    assert!(strict.unwrap_err().starts_with("Could not lock"), "without `allow_unsupported` it never degrades");
    // Where locking works, saves and deletes hold the exclusive lock.
    let (dir, path) = temp_store();
    let store = Store::open(path.clone());
    let held = lock_for_write(&store).unwrap();
    assert!(held.is_some(), "a lockable folder is locked");
    let busy = Store { lock_timeout: Duration::from_millis(50), ..Store::open(path) };
    assert_eq!(lock_for_write(&busy).unwrap_err(), LOCK_TIMEOUT_ERROR, "a lock held elsewhere still times out");
    drop(held);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn boat_probes_clear_proxies_for_http_and_https() {
    let builder = || {
        reqwest::Client::builder().proxy(reqwest::Proxy::custom(|url| -> Option<&'static str> {
            panic!("PandaOS probe consulted a proxy for {url}");
        }))
    };
    let permit = permit();
    let (port, server) = http_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
    let probe = probe_boat_with(&format!("http://127.0.0.1:{port}"), &permit, builder()).await.unwrap();
    assert_eq!(probe.status_code, Some(200));
    assert_eq!(server.await.unwrap(), "GET /healthz HTTP/1.1");

    // Resolve the explicit loopback host and check that TLS connects directly.
    let (port, server) = tcp_once(b"").await;
    let probe = probe_boat_with(&format!("https://localhost:{port}"), &permit, builder()).await.unwrap();
    assert!(probe.status_code.is_none(), "the test origin does not speak TLS");
    tokio::time::timeout(Duration::from_secs(2), server).await.unwrap().unwrap();
}

#[tokio::test]
async fn probes_are_throttled_and_a_timed_out_lookup_keeps_its_permit() {
    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PROBES));
    let held: Vec<_> = (0..MAX_CONCURRENT_PROBES).map(|_| Arc::clone(&sem).try_acquire_owned().unwrap()).collect();
    let start = Instant::now();
    assert_eq!(probe_permit(&sem, Duration::from_millis(50)).await.unwrap_err(), PROBE_BUSY_ERROR);
    assert!(start.elapsed() < Duration::from_secs(2), "a fifth probe fails fast");
    drop(held);
    assert!(probe_permit(&sem, Duration::from_millis(50)).await.is_ok());
    assert_eq!(PROBE_SEMAPHORE.available_permits(), MAX_CONCURRENT_PROBES);
    // A timed-out lookup keeps its permit until its blocking thread finishes, then releases it.
    let sem = Arc::new(tokio::sync::Semaphore::new(1));
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let mut lookup = spawn_lookup(&probe_permit(&sem, PROBE_WAIT).await.unwrap(), move || blocked.recv().is_ok());
    assert!(tokio::time::timeout(Duration::from_millis(30), &mut lookup).await.is_err(), "the lookup timed out");
    drop(lookup);
    assert_eq!(probe_permit(&sem, Duration::from_millis(30)).await.unwrap_err(), PROBE_BUSY_ERROR, "still held by the thread");
    release.send(()).unwrap();
    assert!(probe_permit(&sem, Duration::from_secs(5)).await.is_ok(), "released once the thread finished");
}

#[test]
fn opened_handles_must_be_plain_files_and_links_are_never_followed() {
    let dir = temp_dir();
    let plain = dir.join("plain.json");
    std::fs::write(&plain, b"{}").unwrap();
    assert!(ensure_plain_file(std::fs::File::open(&plain).unwrap()).is_ok());
    let link = dir.join(FILE_NAME);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&plain, &link).unwrap();
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(&plain, &link).is_err() {
        return std::fs::remove_dir_all(dir).unwrap(); // creating symlinks needs Developer Mode
    }
    assert!(load_store(&dir).unwrap_err().contains("not a regular file"), "the link itself is opened and refused");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn boat_probe_checks_every_resolved_destination() {
    let check = |url: &str, ips: &[&str]| {
        let addrs = ips.iter().map(|ip| SocketAddr::new(ip.parse().unwrap(), 0)).collect();
        validate_probe_addrs(&Url::parse(url).unwrap(), addrs)
    };
    let http = "http://localhost";
    assert_eq!(check(http, &["127.0.0.1", "::1"]).unwrap().len(), 2);
    for bad in ["10.0.0.5", "93.184.216.34", "::ffff:127.0.0.1"] {
        assert!(check(http, &["127.0.0.1", bad]).is_err(), "{bad}");
    }
    assert_eq!(check("https://localhost", &["127.0.0.1", "::1"]).unwrap().len(), 2);
    let https = "https://boat.example";
    let allowed = ["192.168.1.50", "10.0.0.10", "100.64.0.5", "93.184.216.34", "fd12:3456:789a::1"];
    assert_eq!(check(https, &allowed).unwrap().len(), allowed.len());
    for bad in [
        "169.254.169.254", "fd00:ec2::254", "fe80::1", "::ffff:169.254.169.254", "0.0.0.0", "::",
        "::ffff:0.0.0.0", "224.0.0.1", "ff02::1", "255.255.255.255", "::ffff:255.255.255.255",
        "127.0.0.1", "::1", "::ffff:127.0.0.1",
    ] {
        let error = check(https, &["93.184.216.34", bad]).unwrap_err();
        assert!(probe_address_refused(&error), "{bad}");
    }
}

#[tokio::test]
async fn boat_probe_reports_literal_address_refusal() {
    let permit = probe_permit(&PROBE_SEMAPHORE, PROBE_WAIT).await.unwrap();
    for url in ["https://[::ffff:169.254.169.254]", "https://[fd00:ec2::254]/"] {
        let probe = probe_boat_inner(url, &permit).await.unwrap();
        assert!(!probe.reachable, "{url}");
        assert_eq!(probe.error.as_deref(), Some(PROBE_ADDRESS_ERROR), "{url}");
    }
    assert!(validate_probe_literal(&Url::parse("https://[fd12:3456:789a::1]/").unwrap()).is_ok());
}

#[test]
fn https_boat_url_for_cloud_connect_is_strict() {
    let bad = [
        "http://boat.example.com", "http://localhost:8080", "https://user@boat.example.com",
        "https://u:p@boat.example.com", "https://boat.example.com/api?key=x", "https://boat.example.com/#x",
        "https://boat.example.com/\u{7}", "https://boat\n.example.com", "ftp://boat.example.com", "",
    ];
    assert_each(&bad, false, validate_https_boat_url);
    let trimmed = validate_https_boat_url(" https://boat.example.com/api/v1 ").unwrap();
    assert_eq!(trimmed, "https://boat.example.com/api/v1");
    assert!(validate_https_boat_url("http://localhost:8080").unwrap_err().contains("https://"));
}

/// Asserts every URL is refused by the parser with `error`, and by both stored-form validators.
fn assert_urls_refused(urls: &[&str], error: &str) {
    for url in urls {
        assert!(parse_boat_url(url).unwrap_err().contains(error), "url {url:?}");
        assert!(validate_boat_url(url).is_err() && validate_https_boat_url(url).is_err(), "url {url:?}");
    }
}

#[test]
fn boat_urls_refuse_shell_characters_and_non_ascii_anywhere() {
    let urls = [
        "https://boat.example.com/$(id)", "https://boat.example.com/a'b;reboot", "https://boat.example.com/`id`",
        "https://boat.example.com/a|b&c", "https:\\\\boat.example.com\\x",
        "https://boat.example.com\\@evil.example",
        "https://b\u{43e}at.example.com/api/v1", "https://boat.example.com/a\"b", "https://boat.example.com/{x}",
        "https://boat.example.com/a^b", "https://boat.example.com/a*b", "https://boat.example.com/a!b",
        "https://boat.example.com/a<b>", "http://localhost:8080/$HOME",
    ];
    assert_urls_refused(&urls, "");
    assert!(parse_boat_url("https://b\u{43e}at.example.com").unwrap_err().contains("ASCII"));
    let fine = [
        "https://xn--bat-ued.example.com/api/v1", "https://boat.example.com/api/v1/a-b_c.d~e%20f",
        "https://boat.example.com:8443/api/v1",
    ];
    assert_each(&fine, true, validate_https_boat_url);
}

#[test]
fn boat_urls_need_a_literal_scheme_and_no_raw_at_in_the_authority() {
    let at_signs = ["https://@evil.com", "https://:@evil.com", "https://@boat.example.com/api"];
    assert_urls_refused(&["HTTPS://:@evil.com"], "user name or password");
    assert_urls_refused(&at_signs, "user name or password");
    assert_urls_refused(&["http://@localhost:8080"], "user name or password");
    let schemes = [
        "https:boat.example.com", "https:/boat.example.com", "http:localhost:8080", "//boat.example.com",
        "https//boat.example.com", "htt", "boat.example.com",
    ];
    assert_urls_refused(&schemes, "must start with https://");
    let fine = ["HTTPS://boat.example.com/api/v1", "https://boat.example.com/a@b", "Http://localhost:3000"];
    assert_each(&fine, true, validate_boat_url);
    let at_in_path = validate_https_boat_url("https://boat.example.com/users/@me");
    assert!(at_in_path.is_ok(), "an @ in the path is not user info");
}

#[test]
fn boat_urls_refuse_extra_slashes_and_percent_encoded_hosts() {
    let slashes = [
        "https:///evil.com", "https:///@evil.com", "https:////@evil.com/api/v1", "http:///@localhost:8080",
        "HTTPS:///boat.example.com",
    ];
    assert_urls_refused(&slashes, "Enter the boat API address");
    let encoded = ["https://exa%6dple.com/api/v1", "https://boat%2eexample.com", "http://localhost%3A8080"];
    assert_urls_refused(&encoded, "Enter the boat API address");
    assert_urls_refused(&["https://%40evil.com"], "Enter the boat API address");
    assert!(parse_boat_url("https://%@evil.com").unwrap_err().contains("user name or password"));
    let percent_in_path = validate_https_boat_url("https://boat.example.com/api/a%20b");
    assert!(percent_in_path.is_ok(), "a % in the path is not the host");
}

#[tokio::test]
async fn ssh_probe_refuses_unsafe_literals_and_resolved_candidates() {
    let permit = permit();
    for host in ["169.254.169.254", "[fe80::1]", "[fd00:ec2::254]", "0.0.0.0", "[::]", "255.255.255.255", "224.0.0.1", "[ff02::1]", "[::ffff:169.254.169.254]"] {
        let probe = probe_ssh_inner(host, 22, &permit).await.unwrap();
        assert!(!probe.reachable, "{host}");
        assert_eq!(probe.error.as_deref(), Some(SSH_PROBE_ADDRESS_ERROR), "{host}");
        assert!(validate_ssh_probe_addrs(vec!["127.0.0.1:22".parse().unwrap(), format!("{host}:22").parse().unwrap()]).is_err(), "{host}");
    }
    for host in ["127.0.0.1", "[::1]", "192.168.1.10", "100.64.0.1", "[fd12:3456:789a::1]", "8.8.8.8", "[2001:4860::1]"] {
        assert!(validate_ssh_probe_literal(host.trim_matches(['[', ']'])).is_ok(), "{host}");
        assert!(validate_ssh_probe_addrs(vec![format!("{host}:22").parse().unwrap()]).is_ok(), "{host}");
    }
}
