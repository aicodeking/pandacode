//! The production client against a real `pandaos-relay` (relay/selfhost/dist/pandaos-relay.mjs,
//! built by `npm run build:selfhost` in relay/): codeless browser pairing over its SSH tunnel
//! socket with a proof of the connect secret (`--secret-file`; challenge-response, the secret itself
//! is never sent), the code that a request without it needs,
//! the relay WebSocket over that tunnel socket (`socket::connect_unix`), and headless enrollment
//! with an `enroll-host` code over loopback HTTP; and the server's own host enrolled through the
//! relay's host socket applying the Control grant an SSH approval bound. Not mocked: the relay
//! is the real Node server and the calls go through `auth`, `tunnel` and `relay_connect` as in
//! the app, the browser through the approval forward the app opens. Only `ssh` is stood in for:
//! the tunnel's Unix end is the relay's tunnel socket itself (what `ssh -L` forwards to), adopted
//! through the same check `ssh` tunnels get, and the secret file is read directly (what
//! `ssh … cat` returns).
//!
//! Needs `node` (22+) on PATH and the built bundle; skipped with a message otherwise, unless
//! `PANDACODE_REQUIRE_RELAY_TEST=1` (CI), which makes a missing one a failure.
use super::{attest, auth, config, crypto, grants, host_enroll, relay_connect, secrets, socket, tunnel};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const REQUIRE: &str = "PANDACODE_REQUIRE_RELAY_TEST";
const RELAY_NAME: &str = "Live relay";

fn bundle() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../relay/selfhost/dist/pandaos-relay.mjs")
}

/// Whether the test can run; `Err` is why not.
fn prerequisites() -> Result<(), String> {
    match std::process::Command::new("node").arg("--version").output() {
        Ok(output) if output.status.success() => {}
        Ok(_) => return Err("`node --version` failed".into()),
        Err(error) => return Err(format!("node is not on PATH ({error})")),
    }
    if !bundle().is_file() {
        return Err(format!("{} is missing: run `npm ci && npm run build:selfhost` in relay/", bundle().display()));
    }
    Ok(())
}

/// A running relay: the process (killed on drop), its TCP port, sockets and state directory.
struct Relay {
    _child: tokio::process::Child,
    port: u16,
    tunnel_socket: PathBuf,
    admin_socket: PathBuf,
    host_socket: PathBuf,
    id_file: PathBuf,
    secret_file: PathBuf,
    dir: PathBuf,
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Starts the relay on `127.0.0.1:0` (it picks the port and prints it: no port race) with a
/// tunnel socket and an id file, in a short private directory (Unix socket paths are short).
async fn start_relay() -> Relay {
    let dir = PathBuf::from("/tmp").join(format!("pcr-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    }
    let (tunnel_socket, admin_socket, id_file, secret_file) = (dir.join("tunnel.sock"), dir.join("admin.sock"), dir.join("relay-id"), dir.join("relay-secret"));
    let host_socket = dir.join("host.sock");
    let mut command = tokio::process::Command::new("node");
    command
        .arg(bundle())
        .args(["--listen", "127.0.0.1:0", "--name", RELAY_NAME])
        .arg("--state-dir")
        .arg(dir.join("state"))
        .arg("--admin-socket")
        .arg(&admin_socket)
        .arg("--tunnel-socket")
        .arg(&tunnel_socket)
        .arg("--host-socket")
        .arg(&host_socket)
        .arg("--id-file")
        .arg(&id_file)
        .arg("--secret-file")
        .arg(&secret_file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .kill_on_drop(true);
    let mut child = command.spawn().expect("node starts");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let port = tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            println!("relay: {line}");
            if let Some((_, address)) = line.split_once("listening on http://127.0.0.1:") {
                return address.trim().parse::<u16>().unwrap();
            }
        }
        panic!("the relay exited before listening");
    })
    .await
    .expect("the relay listens within 30 s");
    // Keep draining its log so a full pipe never stalls it.
    tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
    Relay { _child: child, port, tunnel_socket, admin_socket, host_socket, id_file, secret_file, dir }
}

/// One admin command (`pandaos-relay enroll-host` does the same over the admin socket).
async fn admin(relay: &Relay, cmd: &str) -> Value {
    admin_json(relay, json!({"cmd": cmd})).await
}

/// One admin socket command with arguments (`sign-in-host`'s device, say).
async fn admin_json(relay: &Relay, command: Value) -> Value {
    let mut stream = tokio::net::UnixStream::connect(&relay.admin_socket).await.unwrap();
    stream.write_all(format!("{command}\n").as_bytes()).await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    serde_json::from_str(reply.trim()).unwrap()
}

fn browser() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

/// What the user's browser does on the approval page the app opened, through the app's local
/// approval port: load the page (CSRF token and its SameSite cookie), type the confirmation the
/// dialog shows, then press `action`'s button (`approve` or `deny`). No code for a request started with the
/// connect secret, and never a host grant: that takes root on the server ([`approve_as_root`]).
async fn approve_in_browser(connect_url: &str, fingerprint: &str, key_fingerprint: &str, confirmation: &str, action: &str) {
    let browser = browser();
    let page = browser.get(connect_url).send().await.unwrap();
    assert_eq!(page.status(), 200);
    let cookie = page.headers().get("set-cookie").and_then(|v| v.to_str().ok()).and_then(|v| v.split(';').next()).expect("the CSRF cookie").to_owned();
    let html = page.text().await.unwrap();
    assert!(html.contains("needs no pairing code"), "the tunnel page is codeless: {html}");
    assert!(html.contains(fingerprint), "the page shows the relay ID label the app reported");
    // The value the dialog asks the user to match: the page's "Key fingerprint" is this device's key, as the app shows it.
    assert!(html.contains(&format!("<dt>Key fingerprint</dt><dd class=\"fp\">{key_fingerprint}</dd>")), "the page shows the app's key fingerprint {key_fingerprint}: {html}");
    assert!(!html.contains("name=\"code\""), "no code field on the tunnel");
    assert!(html.contains("name=\"confirmation\""), "the confirmation field the dialog's string goes into: {html}");
    assert!(html.contains(&format!("name=\"action\" value=\"{action}\"")), "the page offers {action}: {html}");
    let field = |name: &str| {
        let marker = format!("name=\"{name}\" value=\"");
        let start = html.find(&marker).unwrap_or_else(|| panic!("{name} field")) + marker.len();
        html[start..start + html[start..].find('"').unwrap()].to_owned()
    };
    let (request, csrf) = (field("request"), field("csrf"));
    let origin = connect_url.split("/connect").next().unwrap();
    let approved = browser
        .post(format!("{origin}/connect"))
        .header("Origin", origin)
        .header("Sec-Fetch-Site", "same-origin")
        .header("Cookie", cookie)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("request={request}&csrf={csrf}&confirmation={confirmation}&action={action}"))
        .send()
        .await
        .unwrap();
    let status = approved.status();
    let body = approved.text().await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Device approved"), "{body}");
}

#[tokio::test]
async fn pandaos_relay_pairs_over_the_tunnel_socket_and_enrolls_with_a_code() {
    if let Err(why) = prerequisites() {
        assert!(std::env::var(REQUIRE).as_deref() != Ok("1"), "{REQUIRE}=1 but the live relay test cannot run: {why}");
        return println!("skipped: the live PandaOS relay test needs node and the built relay: {why}");
    }
    tokio::time::timeout(Duration::from_secs(120), run()).await.expect("the live relay test finishes within 2 minutes");
}

async fn run() {
    let relay = start_relay().await;
    let relay_id = std::fs::read_to_string(&relay.id_file).unwrap().trim().to_owned();
    assert!(auth::valid_relay_id(&relay_id).is_some(), "the id file holds the relay id: {relay_id:?}");

    // Connect to PandaOS over SSH: the endpoint as the UI sends it, then the tunnel.
    let endpoint = json!({"kind": "ssh", "host": "relaylive.test", "user": "panda", "port": 22, "socket": relay.tunnel_socket.to_str().unwrap()});
    let (_, build) = relay_connect::parse_endpoint(endpoint).unwrap();
    let target = build.tunnel.clone().unwrap();
    assert_eq!(target.remote_socket(), relay.tunnel_socket.to_str().unwrap());
    assert_eq!(target.remote_secret_file(), relay.secret_file.to_str().unwrap(), "the secret file sits beside the socket");
    let route = tunnel::adopt(&target, relay.tunnel_socket.clone(), standin()).await.unwrap();
    assert_eq!(route.socket.as_deref(), Some(relay.tunnel_socket.as_path()), "relay calls go through the Unix socket");
    assert_eq!(route.base, "http://127.0.0.1", "no TCP port while nothing is pairing");
    // What `ssh … cat <secret file>` returns: 43 base64url characters, mode 0640.
    let secret = std::fs::read_to_string(&relay.secret_file).unwrap().trim().to_owned();
    assert!(secret.len() == 43 && secret.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&relay.secret_file).unwrap().permissions().mode() & 0o777, 0o640);
    }

    let info = auth::relay_info(&build).await.unwrap();
    assert_eq!((info.name.as_str(), info.id.as_str()), (RELAY_NAME, relay_id.as_str()));
    assert_eq!(info.fingerprint, auth::relay_fingerprint(&relay_id));
    let key = crypto::public_key(&crypto::generate());
    let device_id = uuid::Uuid::new_v4().to_string();
    let device = json!({"id": device_id, "name": "Live laptop", "platform": std::env::consts::OS, "publicKey": key});
    // Without the secret (a local process on the approval port could do this much), the page asks for a code.
    let (unsecret, _) = auth::pair_start(&build, json!({"id": uuid::Uuid::new_v4().to_string(), "name": "No secret", "platform": "linux", "publicKey": crypto::public_key(&crypto::generate())}), None, None).await.unwrap();
    assert!(!unsecret.codeless);
    let (pairing, expires_in) = auth::pair_start(&build, device, Some(&secret), None).await.unwrap();
    assert!(expires_in > 60);
    assert!(pairing.codeless, "the proof of the secret makes it codeless");
    // A wrong secret's proof is refused by the real relay (and nothing is retried: it is not a stale nonce).
    let wrong = auth::pair_start(&build, json!({"id": uuid::Uuid::new_v4().to_string(), "name": "Wrong secret", "platform": "linux", "publicKey": crypto::public_key(&crypto::generate())}), Some(&"x".repeat(43)), None).await.err().unwrap();
    assert_eq!(wrong, "Relay: the relay connect secret does not match");
    let confirmation = pairing.confirmation.clone().expect("a codeless start returns the confirmation the dialog shows");
    assert!(unsecret.confirmation.is_none(), "a request that needs a code has none");
    // The approval port exists only while the pairing waits.
    let (base, forward) = tunnel::browser_end(&build).await.unwrap();
    let forward = forward.expect("a local approval port over SSH");
    let port = forward.port();
    assert_ne!(port, relay.port);
    let url = auth::connect_url(&base, &pairing);
    assert_eq!(url, format!("http://127.0.0.1:{port}/connect?request={}", pairing.request_id));
    let code_page = browser().get(auth::connect_url(&base, &unsecret)).send().await.unwrap().text().await.unwrap();
    assert!(code_page.contains("name=\"code\""), "a request without the secret needs a code: {code_page}");
    // The app polls while the user approves in the browser.
    let poll = auth::pair_poll(&build, &pairing, Duration::from_millis(200));
    let approve = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        approve_in_browser(&url, &info.fingerprint, &auth::key_fingerprint_text(&crypto::fingerprint(&key)), &confirmation, "approve").await;
    };
    let (approved, ()) = tokio::join!(poll, approve);
    drop(forward);
    // The aborted accept task drops its listener when it is next scheduled, which a busy machine can delay.
    tokio::time::timeout(Duration::from_secs(10), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the approval port closes with the pairing");
    let (token, account) = approved.unwrap();
    assert_eq!(config::parse_token(&token).unwrap().dev, device_id);
    assert_eq!((account.id.clone(), account.login.as_str()), (format!("local:{relay_id}"), RELAY_NAME));
    let devices = auth::relay(&build, &token, reqwest::Method::GET, "/v1/devices").await.unwrap();
    assert!(devices["devices"].as_array().unwrap().iter().any(|d| d["id"] == device_id.as_str()), "{devices}");
    // A poll again with the same verifier, as after a reply lost on the way back (the tunnel restarting): the
    // same sign-in, not 410 with the device registered here and unknown to the app.
    let (again, _) = auth::pair_poll(&build, &pairing, Duration::from_millis(10)).await.expect("a retry of the approval is answered again");
    assert_eq!(again, token, "the same token: the device signed in once");
    assert_eq!(auth::pair_poll(&build, &pairing.with_another_verifier(), Duration::from_millis(10)).await.unwrap_err(), auth::PAIR_REFUSED, "only for the verifier's holder");
    websocket_over_the_tunnel(&route, &token, &device_id).await;
    tunnel::forget(&target).await;

    // Headless host enrollment at http://127.0.0.1:<port> (plain HTTP to loopback, any build).
    let enroll = admin(&relay, "enroll-host").await;
    let code = enroll["code"].as_str().expect("an enrollment code").to_owned();
    let home = relay.dir.join("host");
    std::fs::create_dir_all(&home).unwrap();
    let code_file = home.join("code.txt");
    std::fs::write(&code_file, format!("{code}\n")).unwrap();
    let headless = config::Build { relay: format!("http://127.0.0.1:{}", relay.port), auth: config::Auth::Pairing, tunnel: None, host_socket: None };
    let login = relay_connect::headless_sign_in_with(&headless, &home, Some("Rack 1".into()), Some(code_file.clone())).await.unwrap();
    assert_eq!(login, RELAY_NAME);
    let settings = config::load(&home);
    assert!(settings.host_enabled);
    let saved = secrets::read(&home).token.expect("the token is saved");
    assert_eq!(config::parse_token(&saved).unwrap().dev, settings.device_id);
    let again = relay_connect::headless_sign_in_with(&headless, &home, None, Some(code_file)).await.unwrap_err();
    assert_eq!(again, auth::BAD_CODE, "a code works once");
    let listed = admin(&relay, "devices").await;
    let names: Vec<&str> = listed["devices"].as_array().unwrap().iter().filter_map(|d| d["name"].as_str()).collect();
    assert!(names.contains(&"Live laptop") && names.contains(&"Rack 1"), "{names:?}");

    // The same host enrolls again under its registered id: the relay wants a proof of its key, which
    // PandaCode computes against the relay's proofKey (relay/selfhost/proof.ts, the real bundle here).
    let info = auth::relay_info(&headless).await.unwrap();
    assert!(info.proof_key.is_some(), "the relay publishes its proof key");
    let fresh = admin(&relay, "enroll-host").await["code"].as_str().unwrap().to_owned();
    let device = json!({"id": settings.device_id, "name": "Renamed", "platform": "linux", "publicKey": crypto::public_key(&config::load_or_create_key(secrets::read(&home).key, |_| Ok(())).unwrap())});
    let refused = auth::register_code(&headless, &fresh, device.clone(), None).await.unwrap_err();
    assert!(refused.starts_with(auth::ALREADY_REGISTERED) && refused.contains(&settings.device_id), "{refused}");
    let other_key = crypto::generate();
    let forged = info.prover(&other_key).unwrap();
    assert!(auth::register_code(&headless, &fresh, device.clone(), Some(&forged)).await.unwrap_err().starts_with(auth::ALREADY_REGISTERED), "another key's proof");
    let fresh_file = home.join("fresh.txt");
    std::fs::write(&fresh_file, &fresh).unwrap();
    relay_connect::headless_sign_in_with(&headless, &home, Some("Renamed".into()), Some(fresh_file)).await.unwrap();
    let listed = admin(&relay, "devices").await;
    let names: Vec<&str> = listed["devices"].as_array().unwrap().iter().filter_map(|d| d["name"].as_str()).collect();
    assert!(names.contains(&"Rack 1") && !names.contains(&"Renamed"), "a re-sign-in keeps the approved name: {names:?}");

    // The server's own host, with no code: --device-json, then the admin socket's sign-in-host, then --relay-token-file.
    let own = relay.dir.join("own-host");
    std::fs::create_dir_all(&own).unwrap();
    let device = super::host_enroll::device_json(&own, Some("PandaOS host".into())).unwrap();
    let mut signed = admin_json(&relay, json!({"cmd": "sign-in-host", "device": device})).await;
    assert_eq!(signed["ok"], true, "{signed}");
    signed.as_object_mut().unwrap().remove("ok");
    let token_file = own.join("token.json");
    std::fs::write(&token_file, signed.to_string()).unwrap();
    let settings = super::host_enroll::sign_in_with_token(&headless, &own, &token_file).await.unwrap();
    assert!(settings.host_enabled);
    assert_eq!(config::parse_token(&secrets::read(&own).token.unwrap()).unwrap().dev, device["id"].as_str().unwrap());
}

/// The server's own host (enrolled through the admin socket's `sign-in-host`, its calls through the
/// relay's host socket) applies the Control grant root's `approve --grant control` bound to an SSH
/// request (the page itself grants nothing), and only once its relay attested with the `proofKey`
/// recorded at enrollment.
#[tokio::test]
async fn pandaos_relay_host_applies_an_ssh_control_grant_after_attesting() {
    if let Err(why) = prerequisites() {
        assert!(std::env::var(REQUIRE).as_deref() != Ok("1"), "{REQUIRE}=1 but the live relay test cannot run: {why}");
        return println!("skipped: the live PandaOS relay test needs node and the built relay: {why}");
    }
    tokio::time::timeout(Duration::from_secs(120), run_host_grant()).await.expect("the live host grant test finishes within 2 minutes");
}

/// The server's own host as PandaOS sets it up: `--device-json`, the admin socket's `sign-in-host`,
/// then `--sign-in --relay-token-file` through the host socket. Returns its app dir, build and settings.
async fn enroll_own_host(relay: &Relay) -> (PathBuf, config::Build, config::Settings) {
    let own = relay.dir.join("own-host");
    std::fs::create_dir_all(&own).unwrap();
    let device = host_enroll::device_json(&own, Some("PandaOS host".into())).unwrap();
    let mut signed = admin_json(relay, json!({"cmd": "sign-in-host", "device": device})).await;
    assert_eq!(signed["ok"], true, "{signed}");
    signed.as_object_mut().unwrap().remove("ok");
    let token_file = own.join("token.json");
    std::fs::write(&token_file, signed.to_string()).unwrap();
    let socket = relay.host_socket.to_str().unwrap().to_owned();
    let build = config::with_host_socket(config::Build::pairing(format!("http://127.0.0.1:{}", relay.port)), Some(socket)).expect("the host socket validates");
    let settings = host_enroll::sign_in_with_token(&build, &own, &token_file).await.unwrap();
    assert!(settings.own_relay.is_some(), "enrolled through the host socket: the relay is recorded as this host's own");
    (own, build, settings)
}

/// The page of a codeless request with the server's host enrolled: Approve and Deny only, and the exact root
/// command that approves with Control instead (`panda-connect approve`).
async fn assert_page_names_the_root_grant(connect_url: &str, request_id: &str) {
    let html = browser().get(connect_url).send().await.unwrap().text().await.unwrap();
    assert!(!html.contains("approve-grant") && !html.contains("Approve and grant Control"), "no page grants: {html}");
    assert!(html.contains(&format!("<code>sudo panda-connect approve {request_id} --grant control</code>")), "the root command: {html}");
}

/// Root on the server approves request `request_id` with a Control grant over the admin socket
/// (`panda-connect approve <id> --grant control`): the only way an approval binds a host grant.
async fn approve_as_root(relay: &Relay, request_id: &str) {
    let reply = admin_json(relay, json!({"cmd": "approve", "id": request_id, "grant": "control"})).await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["granted"], true, "the host is enrolled: {reply}");
}

/// A laptop connects to PandaOS over SSH with the connect secret; its page names the root command, and
/// root runs it. Returns its device id, key and what the app's poll got back.
async fn pair_with_grant(relay: &Relay) -> (String, String, auth::Approved) {
    let endpoint = json!({"kind": "ssh", "host": "relaygrant.test", "user": "panda", "port": 22, "socket": relay.tunnel_socket.to_str().unwrap()});
    let (_, build) = relay_connect::parse_endpoint(endpoint).unwrap();
    let target = build.tunnel.clone().unwrap();
    let _route = tunnel::adopt(&target, relay.tunnel_socket.clone(), standin()).await.unwrap();
    let secret = std::fs::read_to_string(&relay.secret_file).unwrap().trim().to_owned();
    let info = auth::relay_info(&build).await.unwrap();
    let key = crypto::public_key(&crypto::generate());
    let laptop_id = uuid::Uuid::new_v4().to_string();
    let device = json!({"id": laptop_id, "name": "Granted laptop", "platform": "macos", "publicKey": key});
    let (pairing, _) = auth::pair_start(&build, device, Some(&secret), None).await.unwrap();
    let confirmation = pairing.confirmation.clone().expect("codeless over the tunnel");
    let (base, forward) = tunnel::browser_end(&build).await.unwrap();
    let forward = forward.expect("a local approval port over SSH");
    let url = auth::connect_url(&base, &pairing);
    let poll = auth::pair_poll_approved(&build, &pairing, Duration::from_millis(200));
    let approve = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!confirmation.is_empty() && !info.fingerprint.is_empty());
        assert_page_names_the_root_grant(&url, &pairing.request_id).await;
        approve_as_root(relay, &pairing.request_id).await;
    };
    let (approved, ()) = tokio::join!(poll, approve);
    drop(forward);
    tunnel::forget(&target).await;
    (laptop_id, key, approved.expect("approved with the grant"))
}

async fn run_host_grant() {
    let relay = start_relay().await;
    let (own, host_build, settings) = enroll_own_host(&relay).await;
    let own_relay = settings.own_relay.clone().unwrap();
    let host_token = secrets::read(&own).token.expect("the host's token is saved");
    let host_key = secrets::read(&own).key.and_then(|text| crypto::decode_secret(&text)).expect("the host's key");

    // The host online and hosting on the relay WebSocket through its host socket, as `socket::session` connects.
    let route = tunnel::route(&host_build).await.unwrap();
    let request = socket::connect_request(&route.base, true, &host_token).unwrap();
    let mut ws = socket::connect_unix(route.socket.as_deref().expect("the host socket"), request).await.unwrap_or_else(|error| panic!("the host connects through its socket: {error:?}"));
    next_frame(&mut ws, "the host's first presence", |text| presence_of(text, &settings.device_id)).await;

    let (laptop_id, laptop_key, approved) = pair_with_grant(&relay).await;
    assert_eq!(approved.host, Some(auth::ServerHost { id: settings.device_id.clone(), name: "PandaOS host".into(), granted: true }), "the approval names the host and the grant");

    // The host's presence lists the laptop with the relay's Control offer.
    let frame = next_frame(&mut ws, "presence with the laptop's offer", |text| {
        let entry = presence_of(text, &laptop_id)?;
        entry.get("hostGrant").is_some().then(|| serde_json::from_str::<Value>(text).ok()).flatten()
    })
    .await;
    let devices = socket::parse_devices(frame["devices"].as_array().unwrap());
    let laptop = devices.iter().find(|device| device.id == laptop_id).cloned().expect("the laptop is listed");
    assert_eq!(laptop.public_key, laptop_key);

    // Not attested, attested with another key, or over TCP even with the right one: no offer counts.
    let other_key = crypto::public_key(&crypto::generate());
    let tcp = config::Build::pairing(host_build.relay.clone());
    assert!(grants::apply_offers_in(&own, &devices, &settings, Some(&host_build), None).is_empty(), "no attestation");
    assert!(grants::apply_offers_in(&own, &devices, &settings, Some(&host_build), Some(&other_key)).is_empty(), "another key");
    assert!(grants::apply_offers_in(&own, &devices, &settings, Some(&tcp), Some(&own_relay.proof_key)).is_empty(), "over TCP");
    assert_eq!(grants::scope_in(&own, &laptop), None, "the laptop still waits");

    // The host attests this connection's relay (its host socket, the real bundle) against the recorded key, then applies the offer.
    attest::attest(&host_build, &own_relay, &host_token, &host_key, &settings.device_id).await.expect("the real relay attests with the recorded proofKey");
    assert_eq!(grants::apply_offers_in(&own, &devices, &settings, Some(&host_build), Some(&own_relay.proof_key)), vec![laptop_id.clone()]);
    assert_eq!(grants::scope_in(&own, &laptop), Some("control"), "Control, never Full");
    assert!(grants::apply_offers_in(&own, &devices, &settings, Some(&host_build), Some(&own_relay.proof_key)).is_empty(), "an offer applies once");
    ws.close(None).await.unwrap();
}

type Ws = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

/// The next text frame for which `pick` returns something, within 10 s (other frames are skipped).
async fn next_frame<T>(ws: &mut Ws, what: &str, mut pick: impl FnMut(&str) -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(message) = ws.next().await {
            if let tokio_tungstenite::tungstenite::Message::Text(text) = message.expect("the socket stays up") {
                if let Some(found) = pick(text.as_str()) {
                    return found;
                }
            }
        }
        panic!("the socket closed before {what}");
    })
    .await
    .unwrap_or_else(|_| panic!("no {what} within 10 s"))
}

/// This device's entry in a presence frame, if `text` is one.
fn presence_of(text: &str, device_id: &str) -> Option<Value> {
    let frame: Value = serde_json::from_str(text).ok()?;
    (frame["kind"] == "presence").then(|| frame["devices"].as_array()?.iter().find(|d| d["id"] == device_id).cloned()).flatten()
}

/// The relay WebSocket as `socket::session` opens it over an SSH tunnel: the same upgrade request,
/// through the tunnel's Unix end (plain `ws://`, SSH protects the link). The relay lists the
/// device online, answers pings, refuses a host frame from a device that is not the server's own host
/// (relay/selfhost/hub.ts `mayHost`: a paired laptop never poses as the host), keeps `?host=1` from it a
/// client, and refuses a bad token at the upgrade.
async fn websocket_over_the_tunnel(route: &tunnel::Route, token: &str, device_id: &str) {
    use tokio_tungstenite::tungstenite::{Error, Message};
    let unix = route.socket.as_deref().expect("the tunnel's Unix end");
    let request = socket::connect_request(&route.base, false, token).unwrap();
    assert_eq!(request.uri().to_string(), "ws://127.0.0.1/v1/connect?host=0");
    let mut ws = socket::connect_unix(unix, request).await.unwrap_or_else(|error| panic!("the relay upgrades over the tunnel socket: {error:?}"));
    let me = next_frame(&mut ws, "presence listing this device", |text| presence_of(text, device_id).filter(|d| d["online"] == true)).await;
    assert_eq!((me["name"].as_str(), me["host"].as_bool()), (Some("Live laptop"), Some(false)));
    ws.send(Message::text("ping")).await.unwrap();
    next_frame(&mut ws, "pong", |text| (text == "pong").then_some(())).await;
    ws.send(Message::text(json!({"kind": "host", "enabled": true}).to_string())).await.unwrap();
    let refused = next_frame(&mut ws, "the host frame's refusal", |text| serde_json::from_str::<Value>(text).ok().filter(|frame| frame["kind"] == "error")).await;
    assert_eq!(refused["error"], "only this server's own host may host; other devices stay clients");
    ws.close(None).await.unwrap();

    // `?host=1` (socket.rs asks for it when hosting is on) from a device that is not the server's host: a client.
    let request = socket::connect_request(&route.base, true, token).unwrap();
    let mut ws = socket::connect_unix(unix, request).await.unwrap_or_else(|error| panic!("the relay upgrades over the tunnel socket: {error:?}"));
    let me = next_frame(&mut ws, "presence listing this device again", |text| presence_of(text, device_id).filter(|d| d["online"] == true)).await;
    assert_eq!(me["host"].as_bool(), Some(false), "never listed as a host");
    ws.close(None).await.unwrap();

    let refused = socket::connect_unix(unix, socket::connect_request(&route.base, true, "not-a-token").unwrap()).await;
    match refused {
        Err(Some(Error::Http(response))) => assert_eq!(response.status().as_u16(), 401, "a bad token is refused at the upgrade"),
        other => panic!("a bad token must be refused with HTTP 401, got {:?}", other.map(|_| "an open socket")),
    }
    assert!(matches!(socket::connect_request(&route.base, false, "bad\ntoken"), Err(socket::Outcome::Unauthorized)));
}

/// What stands in for `ssh` while the adopted tunnel is live: any long-running process.
fn standin() -> tokio::process::Child {
    tokio::process::Command::new("sleep").arg("300").kill_on_drop(true).spawn().expect("sleep starts")
}
