//! Tests for `tunnel.rs`.
use super::*;

fn target(host: &str, user: &str) -> SshTarget {
    SshTarget { host: host.into(), user: user.into(), port: 2222, socket: None }
}

#[test]
fn ssh_forwards_to_the_relay_socket_and_never_reads_the_host_as_an_option() {
    let local = Path::new("/tmp/pandacode-ssh-x/relay.sock");
    let args = argv(&target("box.example", "panda"), None, Some(local));
    for flag in ["BatchMode=yes", "ExitOnForwardFailure=yes", "ServerAliveInterval=15"] {
        let at = args.iter().position(|a| a == flag).unwrap_or_else(|| panic!("{flag}"));
        assert_eq!(args[at - 1], "-o");
    }
    assert_eq!(args[0], "-N");
    let forwards: Vec<&str> = args.windows(2).filter(|w| w[0] == "-L").map(|w| w[1].as_str()).collect();
    assert_eq!(forwards, ["/tmp/pandacode-ssh-x/relay.sock:/run/panda-relay/tunnel.sock"], "only the private Unix end, to the server socket, never a TCP port");
    let windows = argv(&target("box.example", "panda"), Some(40123), None);
    let forwards: Vec<&str> = windows.windows(2).filter(|w| w[0] == "-L").map(|w| w[1].as_str()).collect();
    assert_eq!(forwards, ["127.0.0.1:40123:/run/panda-relay/tunnel.sock"], "without Unix sockets, one TCP forward");
    let port = args.iter().position(|a| a == "-p").unwrap();
    assert_eq!(args[port + 1], "2222");
    assert_eq!(&args[args.len() - 2..], ["--", "panda@box.example"], "the destination comes last, after --");
    assert_eq!(argv(&target("[2001:db8::1]", ""), Some(1), None).last().unwrap(), "2001:db8::1");
    let custom = SshTarget { socket: Some("/srv/relay/t.sock".into()), ..target("box.example", "") };
    assert!(argv(&custom, Some(9), None).contains(&"127.0.0.1:9:/srv/relay/t.sock".to_owned()));
}

/// A user `~/.ssh/config` with `StrictHostKeyChecking accept-new` (or `no`) must not make the tunnel
/// or the secret read trust a new or spoofed host key: the command line's `yes` wins over the file.
#[test]
fn every_tunnel_ssh_refuses_unknown_host_keys() {
    let t = target("box.example", "panda");
    let local = Path::new("/tmp/pandacode-ssh-x/relay.sock");
    for args in [argv(&t, None, Some(local)), argv(&t, Some(40123), None), id_argv(&t), secret_argv(&t)] {
        let at = args.iter().position(|a| a == "StrictHostKeyChecking=yes").expect("strict host keys");
        assert_eq!(args[at - 1], "-o");
        let dest = args.iter().position(|a| a == "--").unwrap();
        assert!(at < dest, "the option comes before the destination, so the server never reads it");
        assert!(
            !args.iter().any(|a| a.contains("accept-new") || a == "StrictHostKeyChecking=no"),
            "never accept-new: {args:?}"
        );
        assert!(args.contains(&"BatchMode=yes".to_owned()));
    }
}

#[test]
fn the_relay_id_is_read_with_cat_after_the_destination() {
    let args = id_argv(&target("box.example", "panda"));
    assert_eq!(&args[args.len() - 7..], ["--", "panda@box.example", "env", "LC_ALL=C", "cat", "--", "/run/panda-relay/relay-id"]);
    assert!(args.contains(&"BatchMode=yes".to_owned()));
    let args = secret_argv(&target("box.example", "panda"));
    assert_eq!(&args[args.len() - 7..], ["--", "panda@box.example", "env", "LC_ALL=C", "cat", "--", "/run/panda-relay/relay-secret"]);
}

/// Runs the remote half of [`cat_argv`] here as a login shell would (the words joined by
/// spaces, as `ssh` sends them), in a German locale, and classifies the result like [`ssh_cat`].
#[cfg(unix)]
fn run_remote_cat(path: &Path) -> std::result::Result<String, Option<String>> {
    let line = remote_cat(path.display().to_string()).join(" ");
    let output = std::process::Command::new("sh").arg("-c").arg(line).env("LANG", "de_DE.UTF-8").env("LC_ALL", "de_DE.UTF-8").env("LC_MESSAGES", "de_DE.UTF-8").env("LANGUAGE", "de").output().unwrap();
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    Err(cat_failure(&String::from_utf8_lossy(&output.stderr), output.status.code()))
}

/// The secret read tells "no file" (an older relay: pair with a code) from "not allowed" (the SSH
/// user is outside the connect group) whatever the server's language: `LC_ALL=C` forces it.
#[cfg(unix)]
#[test]
fn the_secret_read_tells_missing_from_refused_in_any_locale() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pc-cat-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("relay-secret");
    assert_eq!(run_remote_cat(&file), Err(None), "missing: an older relay");
    std::fs::write(&file, format!("{}\n", "a".repeat(43))).unwrap();
    assert_eq!(run_remote_cat(&file), Ok("a".repeat(43)));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads any file; there is no refusal to see.
    if std::fs::read(&file).is_err() {
        let refused = run_remote_cat(&file).unwrap_err().expect("a refusal is an error, not a missing file");
        assert!(refused.starts_with("relay_permission: "), "{refused}");
    }
    // A directory the user may not enter refuses the same way (cat says Permission denied, not No such file).
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::write(locked.join("relay-secret"), "x").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(locked.join("relay-secret")).is_err() {
        assert!(run_remote_cat(&locked.join("relay-secret")).unwrap_err().unwrap().starts_with("relay_permission: "));
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The classification itself: the C locale's texts, and only after the remote `cat` (not `ssh`) failed.
#[test]
fn cat_failures_are_classified_from_the_c_locale_text() {
    assert_eq!(cat_failure("cat: /run/panda-relay/relay-secret: No such file or directory\n", Some(1)), None);
    assert!(cat_failure("cat: /run/panda-relay/relay-secret: Permission denied\n", Some(1)).unwrap().starts_with("relay_permission: "));
    // Anything else from `cat` is reported as it is, not guessed at.
    let other = cat_failure("cat: /run/panda-relay/relay-secret: Input/output error\n", Some(1)).unwrap();
    assert!(!other.starts_with("relay_permission") && other.contains("Input/output error"), "{other}");
    assert!(cat_failure("", None).is_some(), "killed by a signal");
}

#[test]
fn errors_name_their_kind() {
    let missing = spawn_error(std::io::Error::from(std::io::ErrorKind::NotFound));
    assert!(missing.starts_with("ssh_missing: "), "{missing}");
    assert!(!spawn_error(std::io::Error::from(std::io::ErrorKind::PermissionDenied)).starts_with("ssh_missing"));
    // `cat` (exit 1) refused: the SSH user is not in the relay's group.
    let refused = cat_failure("cat: /run/panda-relay/relay-secret: Permission denied\n", Some(1)).unwrap();
    assert!(refused.starts_with("relay_permission: ") && refused.contains("services.panda-relay.connectUsers"), "{refused}");
    // `ssh` itself (exit 255) refused the login: not a relay permission problem.
    let login = cat_failure("panda@box: Permission denied (publickey).\n", Some(255)).unwrap();
    assert!(!login.starts_with("relay_permission") && login.contains("without a password prompt"), "{login}");
    assert_eq!(cat_failure("cat: /run/panda-relay/relay-secret: No such file or directory\n", Some(1)), None, "no file: an older relay");
    assert!(channel_refused("channel 2: open failed: connect failed: open failed\n"));
    assert!(channel_refused("channel 3: open failed: administratively prohibited: open failed"));
    assert!(!channel_refused("Warning: Permanently added 'box' to the list of known hosts."));
    assert_eq!(valid_secret(&"a".repeat(43)), Some("a".repeat(43).as_str()));
    for bad in ["", "short", &"a".repeat(44), &format!("{}+", "a".repeat(42)), &format!("{} ", "a".repeat(42))] {
        assert_eq!(valid_secret(bad), None, "{bad}");
    }
}

/// The approval page's TCP port exists only while its `BrowserForward` does, and pipes to the
/// Unix end (here a stand-in relay socket that echoes).
#[cfg(unix)]
#[tokio::test]
async fn the_browser_forward_is_open_only_while_held() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = private_dir().unwrap();
    let socket = dir.0.join("relay.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let _ = stream.write_all(&buf[..n]).await;
            });
        }
    });
    let path = socket.clone();
    let forward = forward_to(move || {
        let path = path.clone();
        async move { Some(path) }
    }, FORWARD_IDLE)
    .await
    .unwrap();
    let port = forward.port();
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tcp.write_all(b"GET /v1/relay").await.unwrap();
    let mut reply = [0u8; 13];
    tcp.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"GET /v1/relay", "piped to the Unix end");
    drop(forward);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err(), "the port is closed once the pairing ends");
    let mut buf = [0u8; 1];
    assert!(matches!(tcp.read(&mut buf).await, Ok(0) | Err(_)), "open connections end too");
}

/// An echo server on a fresh Unix socket: every connection echoes what it reads until closed.
#[cfg(unix)]
fn echo_socket() -> (PrivateDir, PathBuf) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = private_dir().unwrap();
    let socket = dir.0.join("relay.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                while let Ok(n) = stream.read(&mut buf).await {
                    if n == 0 || stream.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (dir, socket)
}

/// Past the connection cap a browser connection waits for a slot instead of being dropped, and
/// idle connections close, so slots free up on their own.
#[cfg(unix)]
#[tokio::test]
async fn the_forward_queues_past_its_cap_and_closes_idle_connections() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_dir, socket) = echo_socket();
    let forward = forward_to(move || {
        let socket = socket.clone();
        async move { Some(socket) }
    }, Duration::from_millis(300))
    .await
    .unwrap();
    let mut held = Vec::new();
    for _ in 0..FORWARD_CONNECTIONS {
        let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", forward.port())).await.unwrap();
        tcp.write_all(b"x").await.unwrap();
        let mut one = [0u8; 1];
        tcp.read_exact(&mut one).await.unwrap();
        held.push(tcp);
    }
    // One more: accepted only once an idle one closes, then served normally (not reset).
    let mut extra = tokio::net::TcpStream::connect(("127.0.0.1", forward.port())).await.unwrap();
    extra.write_all(b"queued").await.unwrap();
    let mut reply = [0u8; 6];
    tokio::time::timeout(Duration::from_secs(5), extra.read_exact(&mut reply)).await.expect("served once a slot frees").unwrap();
    assert_eq!(&reply, b"queued");
    let mut buf = [0u8; 1];
    assert!(matches!(tokio::time::timeout(Duration::from_secs(5), held[0].read(&mut buf)).await, Ok(Ok(0) | Err(_))), "an idle connection was closed");
}

#[test]
fn ssh_retries_for_the_forward_back_off() {
    assert_eq!([1, 2, 3, 5, 6, 40].map(Backoff::pause), [1, 2, 4, 16, 30, 30].map(Duration::from_secs));
    let backoff = Backoff::default();
    assert!(backoff.ready());
    backoff.record(false);
    assert!(!backoff.ready(), "a failed start waits before the next");
    backoff.record(true);
    assert!(backoff.ready(), "a success resets it");
}

/// Right before the connect secret goes out: no tunnel or a dead `ssh` is refused, a Unix end
/// with a live `ssh` passes, and a TCP end must still answer as the relay it was checked as.
#[cfg(unix)]
#[tokio::test]
async fn the_tunnel_is_rechecked_before_the_secret_is_sent() {
    let id = "0123456789abcdef0123456789abcdef";
    let relay = |answer: &'static str| {
        crate::cloud::http::mock::serve(move |_, _| (200, json_relay(answer))).0
    };
    fn json_relay(id: &str) -> String {
        serde_json::json!({"kind": "pandaos-relay", "name": "x", "id": id, "fingerprint": super::super::auth::relay_fingerprint(id)}).to_string()
    }
    let live = || tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    let add = |t: &SshTarget, base: Option<String>, child: tokio::process::Child| {
        let port = base.as_ref().map(|b| b.rsplit(':').next().unwrap().parse::<u16>().unwrap());
        let route = Route::direct(base.unwrap_or_else(|| "http://127.0.0.1".into()));
        Running { target: t.clone(), port, relay_id: port.map(|_| id.to_owned()), route, child, _dir: None }
    };
    let (missing, unix, same, moved, dead) =
        (target("recheckmissing.test", "u"), target("recheckunix.test", "u"), target("rechecksame.test", "u"), target("recheckmoved.test", "u"), target("recheckdead.test", "u"));
    let mut exited = tokio::process::Command::new("true").spawn().unwrap();
    exited.wait().await.unwrap();
    {
        let mut tunnels = tunnels().lock().await;
        tunnels.running.push(add(&unix, None, live()));
        tunnels.running.push(add(&same, Some(relay(id)), live()));
        tunnels.running.push(add(&moved, Some(relay("ffffffffffffffffffffffffffffffff")), live()));
        tunnels.running.push(add(&dead, None, exited));
    }
    assert_eq!(recheck(&missing).await.unwrap_err(), TUNNEL_GONE);
    assert_eq!(recheck(&dead).await.unwrap_err(), TUNNEL_GONE);
    recheck(&unix).await.unwrap();
    recheck(&same).await.unwrap();
    assert!(recheck(&moved).await.unwrap_err().contains("changed hands"));
    // A token-bearing call over a TCP end is re-checked the same way (Windows); a moved port refuses it.
    let tcp_build = |t: &SshTarget| Build { relay: "http://127.0.0.1".into(), auth: super::super::config::Auth::Pairing, tunnel: Some(t.clone()), host_socket: None };
    assert!(secret_route(&tcp_build(&same)).await.unwrap().socket.is_none());
    assert!(secret_route(&tcp_build(&moved)).await.unwrap_err().contains("changed hands"));
    tunnels().lock().await.running.retain(|t| ![&unix, &same, &moved, &dead].contains(&&t.target));
}

/// `retain` keeps every listed tunnel (the active relay's and a pairing attempt's).
#[cfg(unix)]
#[tokio::test]
async fn retain_keeps_each_listed_tunnel() {
    let (a, b, c) = (target("a.test", "u"), target("b.test", "u"), target("c.test", "u"));
    let mut list: Vec<Running> = [&a, &b, &c]
        .into_iter()
        .map(|t| {
            let child = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
            Running { target: t.clone(), port: None, relay_id: None, route: Route::direct("http://127.0.0.1"), child, _dir: None }
        })
        .collect();
    retain_in(&mut list, &[a.clone(), c.clone()]);
    assert_eq!(list.iter().map(|t| t.target.host.as_str()).collect::<Vec<_>>(), ["a.test", "c.test"]);
    retain_in(&mut list, &[]);
    assert!(list.is_empty());
}

#[test]
fn only_a_matching_nonempty_id_confirms_the_port() {
    let id = "0123456789abcdef0123456789abcdef";
    assert!(ids_match(id, id));
    assert!(!ids_match(id, "ffffffffffffffffffffffffffffffff"));
    assert!(!ids_match("", ""), "an unreadable id never matches");
}

#[tokio::test]
async fn option_like_and_invalid_targets_are_refused_before_ssh_runs() {
    for (host, user) in [("-oProxyCommand=touch /tmp/x", "panda"), ("-host", "panda"), ("", "panda"), ("box.example", "-oX"), ("box example", "panda")] {
        assert!(ensure(&target(host, user)).await.is_err(), "{host} {user}");
    }
    assert!(ensure(&SshTarget { port: 0, ..target("box.example", "panda") }).await.is_err());
    assert!(ensure(&SshTarget { socket: Some("/run/x;id".into()), ..target("box.example", "panda") }).await.is_err());
    assert!(!tunnels().lock().await.running.iter().any(|t| t.target.host.contains("box") || t.target.host.contains('-')), "nothing was started");
}

#[cfg(unix)]
#[test]
fn the_local_socket_directory_is_private_and_removed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = private_dir().unwrap();
    let path = dir.0.clone();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o700);
    assert!(path.join(LOCAL_SOCKET).as_os_str().len() < 104);
    drop(dir);
    assert!(!path.exists());
}

#[test]
fn failures_explain_the_last_ssh_line() {
    assert_eq!(failure("debug\nssh: connect to host box port 22: Connection refused\n", Some(255)), "SSH could not open the tunnel: ssh: connect to host box port 22: Connection refused.");
    assert!(failure("panda@box: Permission denied (publickey).", Some(255)).contains("without a password prompt"));
    assert_eq!(failure("", Some(255)), "SSH could not open the tunnel (exit 255).");
    assert!(!failure("bad \u{1b}[31mcolor", None).contains('\u{1b}'));
}

#[test]
fn host_key_stops_name_their_kind_and_never_suggest_a_terminal() {
    let unknown = "No ED25519 host key is known for box.example and you have requested strict checking.\r\nHost key verification failed.\r\n";
    assert!(failure(unknown, Some(255)).starts_with("host_key_unknown: "));
    assert!(cat_failure(unknown, Some(255)).unwrap().starts_with("host_key_unknown: "), "the id or secret read reports it the same way");
    let changed = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nOffending ED25519 key in /home/me/.ssh/known_hosts:3\nHost key for box.example has changed and you have requested strict checking.\nHost key verification failed.\n";
    assert!(failure(changed, Some(255)).starts_with("host_key_changed: "));
    assert!(failure("Host key for box.example is marked as revoked.\nHost key verification failed.\n", Some(255)).starts_with("host_key_changed: "));
    for text in [unknown, changed] {
        assert!(!failure(text, Some(255)).contains("terminal"));
    }
    assert_eq!(host_key_kind("ssh: connect to host box port 22: Connection refused"), None);
}

#[test]
fn https_relays_are_called_directly() {
    let build = Build::github("https://relay.example".into(), "Iv1.a".into());
    assert_eq!(crate::cloud::http::block(route(&build)).unwrap(), Route::direct("https://relay.example"));
}

/// A stand-in tunnel to `target`: a live child, no real `ssh`.
#[cfg(unix)]
fn fake_running(target: SshTarget, base: &str) -> Running {
    let child = tokio::process::Command::new("sleep").arg("30").kill_on_drop(true).spawn().unwrap();
    Running { target, port: None, relay_id: None, route: Route::direct(base), child, _dir: None }
}

#[cfg(unix)]
fn leaked<T: Default>() -> &'static T {
    Box::leak(Box::default())
}

/// The reviewed stall: `ssh` starting (up to 20 s) held the global lock, so Cancel waited for it.
/// Now a cancel (`retain`) goes at once; a quick retry for the same host waits for the start in
/// flight and reuses its tunnel instead of starting another, and a start whose target the latest
/// retain dropped is never kept.
#[cfg(unix)]
#[tokio::test]
async fn a_slow_start_never_blocks_cancel_and_a_quick_retry_reuses_it() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (state, gates) = (leaked::<Mutex<Tunnels>>(), leaked::<Gates>());
    let host = target("slowstart.test", "u");
    let starts = Arc::new(AtomicUsize::new(0));
    let (go, release) = tokio::sync::oneshot::channel::<()>();
    let first = {
        let (host, starts) = (host.clone(), starts.clone());
        tokio::spawn(async move {
            ensure_in(state, gates, &host, move |t, _| async move {
                starts.fetch_add(1, Ordering::SeqCst);
                let _ = release.await;
                Ok(fake_running(t, "http://127.0.0.1:1"))
            })
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Cancel, then the retry's settle keeping the host again: neither waits for `ssh`.
    tokio::time::timeout(Duration::from_millis(500), retain_at(state, &[])).await.expect("cancel never waits for a start");
    tokio::time::timeout(Duration::from_millis(500), retain_at(state, std::slice::from_ref(&host))).await.expect("nor does the retry's settle");
    let second = {
        let (host, starts) = (host.clone(), starts.clone());
        tokio::spawn(async move {
            ensure_in(state, gates, &host, move |t, _| async move {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(fake_running(t, "http://127.0.0.1:2"))
            })
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!second.is_finished(), "the retry waits for the start in flight to the same host");
    go.send(()).unwrap();
    let (first, second) = (first.await.unwrap().unwrap(), second.await.unwrap().unwrap());
    assert_eq!((first.base.as_str(), second.base.as_str()), ("http://127.0.0.1:1", "http://127.0.0.1:1"), "one tunnel, reused");
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(state.lock().await.running.len(), 1);

    // Cancelled while starting, with no retry: the finished start is dropped, not kept.
    let other = target("slowdrop.test", "u");
    let (go, release) = tokio::sync::oneshot::channel::<()>();
    let dropped = {
        let other = other.clone();
        tokio::spawn(async move {
            ensure_in(state, gates, &other, move |t, _| async move {
                let _ = release.await;
                Ok(fake_running(t, "http://127.0.0.1:3"))
            })
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    retain_at(state, std::slice::from_ref(&host)).await;
    go.send(()).unwrap();
    assert_eq!(dropped.await.unwrap().unwrap_err(), TUNNEL_DROPPED);
    assert!(!state.lock().await.running.iter().any(|t| t.target == other), "never kept");
}

/// Windows' TCP forward: a port another process took first (ssh cannot bind it, or something else
/// answers there) is retried on a fresh port, each checked again; other failures stop at once.
#[tokio::test]
async fn a_tcp_forward_retries_a_raced_port_and_nothing_else() {
    use std::sync::atomic::{AtomicU16, Ordering};
    let next = AtomicU16::new(41000);
    let pick = || Ok(next.fetch_add(1, Ordering::SeqCst));
    let tried = std::sync::Mutex::new(Vec::new());
    let raced = |ok_on: u16| {
        let tried = &tried;
        move |port: u16| {
            tried.lock().unwrap().push(port);
            async move {
                match port {
                    p if p == ok_on => Ok(p),
                    41000 => Err("SSH could not open the tunnel: Could not request local forwarding.".to_owned()),
                    _ => Err(format!("{PORT_TAKEN}, so nothing was sent. Try connecting again.")),
                }
            }
        }
    };
    assert_eq!(start_tcp(Some(40999), pick, raced(41002)).await, Ok(41002));
    assert_eq!(*tried.lock().unwrap(), [40999, 41000, 41001, 41002], "the old port, then fresh ones");
    tried.lock().unwrap().clear();
    assert!(start_tcp(None, pick, raced(0)).await.unwrap_err().contains(PORT_TAKEN), "gives up after a few ports");
    assert_eq!(tried.lock().unwrap().len(), BIND_TRIES);
    tried.lock().unwrap().clear();
    let refused = |port: u16| {
        tried.lock().unwrap().push(port);
        async { Err::<u16, _>("SSH could not open the tunnel: panda@box: Permission denied (publickey).".to_owned()) }
    };
    assert!(start_tcp(None, pick, refused).await.unwrap_err().contains("Permission denied"));
    assert_eq!(tried.lock().unwrap().len(), 1, "a sign-in failure is not a port race");
}

#[test]
fn only_passing_tunnel_failures_are_transient() {
    for passing in ["The SSH connection to the server timed out.", "SSH could not open the tunnel: ssh: connect to host box port 22: Connection refused.", TUNNEL_GONE, TUNNEL_DROPPED, "The SSH tunnel closed while it was being checked."] {
        assert!(transient(passing), "{passing}");
    }
    let changed = format!("{PORT_CHANGED}, so nothing secret was sent.");
    let taken = format!("{PORT_TAKEN}, so nothing was sent.");
    let stops = [spawn_error(std::io::Error::from(std::io::ErrorKind::NotFound)), relay_permission_error(), failure("Host key verification failed.", Some(255)), failure("panda@box: Permission denied (publickey).", Some(255)), changed, taken];
    for stop in stops {
        assert!(!transient(&stop), "{stop}");
    }
}

/// The rollback's best-effort DELETE asks for the live tunnel only: no tunnel running means no route,
/// and nothing is started.
#[tokio::test]
async fn a_live_route_never_starts_ssh() {
    let gone = target("liveroute-none.test", "u");
    let build = Build { relay: "http://127.0.0.1".into(), auth: super::super::config::Auth::Pairing, tunnel: Some(gone.clone()), host_socket: None };
    assert_eq!(live_route(&build).await, None);
    assert!(!tunnels().lock().await.running.iter().any(|t| t.target == gone), "nothing was started");
    let https = Build::github("https://relay.example".into(), "Iv1.a".into());
    assert_eq!(live_route(&https).await, Some(Route::direct("https://relay.example")));
}
