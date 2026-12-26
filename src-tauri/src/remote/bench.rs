//! PandaConnect benchmarks (docs/connect-benchmark.md): how long Connect operations take and
//! where the time goes. Everything runs on this computer: a relay emulator that follows
//! `relay/src/account.ts` (forwarding, presence, the 20/s token bucket), two peers that seal
//! with the real `crypto.rs`, the real host page/chunk/image code, and local bare git repos.
//! Nothing reaches the production relay or GitHub.
//!
//! `cargo test --lib remote::bench -- --ignored --nocapture --test-threads=1`
#![cfg(test)]

use super::{crypto, host, images, mirror, start};
use crate::storage::Store;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::{
    self,
    client::IntoClientRequest,
    handshake::server::{ErrorResponse, Request as WsRequest, Response as WsResponse},
    Message,
};

// Production values that are private to their modules; keep them in sync.
/// images.rs `PACE` before the pipelined upload replaced it.
const PACE: Duration = Duration::from_millis(75);
/// The phone's first retry after a drop before it went at once (socket.ts `delay`, 1 s); the
/// "before" and "previous" 3G rows and `reconnect_resume` keep it. socket.rs `run` and now
/// socket.ts retry a dropped stable socket at once.
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
/// socket.rs `PING` and `SILENT`.
const PING_S: u64 = 30;
const SILENT_S: u64 = 75;
/// mirror.rs `MAX_PAGES`.
const MAX_PAGES: usize = 50;
/// start.rs `FETCH` and `GIT`.
const FETCH: Duration = Duration::from_secs(90);
const GIT: Duration = Duration::from_secs(15);
/// relay/src/limits.ts.
const RATE_PER_SEC: f64 = 20.0;
const RATE_BURST: f64 = 100.0;
const MAX_FRAME: usize = 256 * 1024;
/// One frame per this gap stays inside the relay's rate.
const RATE_GAP: Duration = Duration::from_millis(50);
const MB: usize = 1024 * 1024;

#[derive(Clone, Copy)]
struct Profile {
    name: &'static str,
    /// One way between a computer and the relay.
    one_way: Duration,
    /// Each computer's downlink, or None for unlimited.
    bytes_per_sec: Option<f64>,
}

const LOOPBACK: Profile = Profile { name: "loopback", one_way: Duration::ZERO, bytes_per_sec: None };
/// Modeled: each computer 20 ms from the relay (80 ms per request/response), 50 Mbit/s down.
const WAN: Profile = Profile { name: "wan", one_way: Duration::from_millis(20), bytes_per_sec: Some(50e6 / 8.0) };
const PROFILES: [Profile; 2] = [LOOPBACK, WAN];

/// One computer's link to the relay. Every device gets its profile's link unless the relay
/// is started with an override (the 3G viewer).
#[derive(Clone, Copy)]
struct Link {
    one_way: Duration,
    down: Option<f64>,
    up: Option<f64>,
}

impl Profile {
    fn link(self) -> Link {
        Link { one_way: self.one_way, down: self.bytes_per_sec, up: None }
    }
}

fn transfer(bytes: usize, rate: Option<f64>) -> Duration {
    rate.map_or(Duration::ZERO, |rate| Duration::from_secs_f64(bytes as f64 / rate))
}

// ---------------------------------------------------------------------------------------
// Reporting

struct Table {
    title: String,
    rows: Vec<(String, Vec<f64>, String)>,
}

impl Table {
    fn new(title: &str) -> Self {
        Self { title: title.into(), rows: Vec::new() }
    }

    fn add(&mut self, name: impl Into<String>, samples: &[Duration], note: impl Into<String>) {
        self.rows.push((name.into(), samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect(), note.into()));
    }

    fn print(&self) {
        println!("\n### {}\n\n| case | n | p50 ms | p95 ms | max ms | note |\n|---|---:|---:|---:|---:|---|", self.title);
        for (name, samples, note) in &self.rows {
            let mut s = samples.clone();
            s.sort_by(f64::total_cmp);
            if s.is_empty() {
                println!("| {name} | 0 | - | - | - | {note} |");
                continue;
            }
            let at = |p: f64| s[((s.len() - 1) as f64 * p).round() as usize];
            println!("| {name} | {} | {:.3} | {:.3} | {:.3} | {note} |", s.len(), at(0.5), at(0.95), s[s.len() - 1]);
        }
    }
}

fn time<T>(f: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let value = f();
    (value, started.elapsed())
}

fn median(samples: &[Duration]) -> Duration {
    let mut s = samples.to_vec();
    s.sort();
    s[s.len() / 2]
}

fn size(bytes: usize) -> String {
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{bytes} B")
    }
}

/// gzip -6 size of `bytes`, to show what compressing before sealing would save.
fn gzip_len(bytes: &[u8]) -> Option<usize> {
    let mut child = Command::new("gzip").args(["-6", "-c"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    let input = bytes.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child.wait_with_output().ok()?;
    writer.join().ok()?.ok()?;
    Some(output.stdout.len())
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn temp_root(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pandacode-connect-bench-{label}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

// ---------------------------------------------------------------------------------------
// Relay emulator (relay/src/account.ts semantics, no TLS, no auth beyond a device id)

type Outbox = mpsc::UnboundedSender<(tokio::time::Instant, Message)>;

struct RelayState {
    devices: Vec<(String, String)>,
    sockets: HashMap<String, Outbox>,
    buckets: HashMap<String, (f64, Instant)>,
    links: HashMap<String, Link>,
    /// WebSocket payload bytes per device: (to it, from it).
    wire: HashMap<String, (usize, usize)>,
}

struct Relay {
    addr: SocketAddr,
    state: Arc<Mutex<RelayState>>,
    task: JoinHandle<()>,
}

impl Relay {
    fn link(&self, device: &str) -> Link {
        self.state.lock().unwrap().links[device]
    }

    fn wire(&self, device: &str) -> (usize, usize) {
        self.state.lock().unwrap().wire.get(device).copied().unwrap_or_default()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_relay(profile: Profile, devices: &[&Identity]) -> Relay {
    start_relay_with(profile, devices, &[]).await
}

async fn start_relay_with(profile: Profile, devices: &[&Identity], overrides: &[(&Identity, Link)]) -> Relay {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut links: HashMap<String, Link> = devices.iter().map(|d| (d.id.clone(), profile.link())).collect();
    links.extend(overrides.iter().map(|(d, link)| (d.id.clone(), *link)));
    let devices = devices.iter().map(|d| (d.id.clone(), d.public())).collect();
    let state = Arc::new(Mutex::new(RelayState { devices, sockets: HashMap::new(), buckets: HashMap::new(), links, wire: HashMap::new() }));
    let shared = state.clone();
    let task = tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            let _ = tcp.set_nodelay(true);
            tokio::spawn(serve(tcp, shared.clone()));
        }
    });
    Relay { addr, state, task }
}

/// Delivers frames after the modeled propagation, one at a time over the modeled downlink.
async fn write_delayed<S: Sink<Message> + Unpin>(mut write: S, mut rx: mpsc::UnboundedReceiver<(tokio::time::Instant, Message)>, down: Option<f64>) {
    let mut free = tokio::time::Instant::now();
    while let Some((at, message)) = rx.recv().await {
        free = free.max(at) + transfer(message.len(), down);
        // Tokio's timer rounds up to 1 ms, so a frame already due goes out at once.
        if free > tokio::time::Instant::now() {
            tokio::time::sleep_until(free).await;
        }
        if write.send(message).await.is_err() {
            break;
        }
    }
}

/// Presence reaches each socket one round trip of its own link later (the connecting one's
/// upgrade request and response).
fn broadcast_presence(state: &mut RelayState) {
    let now = tokio::time::Instant::now();
    let devices: Vec<Value> = state
        .devices
        .iter()
        .map(|(id, public)| {
            let online = state.sockets.contains_key(id);
            json!({"id": id, "name": "bench", "platform": "macos", "publicKey": public, "host": online, "online": online, "lastSeen": 0})
        })
        .collect();
    let frame = json!({"kind": "presence", "devices": devices}).to_string();
    for (id, out) in &state.sockets {
        let _ = out.send((now + state.links[id].one_way * 2, Message::text(frame.clone())));
        state.wire.entry(id.clone()).or_default().0 += frame.len();
    }
}

async fn serve(tcp: tokio::net::TcpStream, state: Arc<Mutex<RelayState>>) {
    let mut device = String::new();
    // tungstenite fixes this callback's error type; it cannot be boxed.
    #[allow(clippy::result_large_err)]
    let callback = |request: &WsRequest, response: WsResponse| -> Result<WsResponse, ErrorResponse> {
        device = request.headers().get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default().to_owned();
        Ok(response)
    };
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else { return };
    if !state.lock().unwrap().devices.iter().any(|(id, _)| *id == device) {
        return;
    }
    let link = state.lock().unwrap().links[&device];
    let (write, mut read) = ws.split();
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(write_delayed(write, rx, link.down));
    {
        let mut s = state.lock().unwrap();
        s.sockets.insert(device.clone(), tx.clone());
        s.buckets.entry(device.clone()).or_insert((RATE_BURST, Instant::now()));
        broadcast_presence(&mut s);
    }
    // The sender's uplink, one frame at a time; then its leg to the relay.
    let mut up_free = tokio::time::Instant::now();
    while let Some(Ok(message)) = read.next().await {
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        up_free = up_free.max(tokio::time::Instant::now()) + transfer(text.len(), link.up);
        let arrived = up_free + link.one_way;
        let at = arrived + link.one_way;
        // The relay's auto-response answers pings without spending a token.
        if text.as_str() == "ping" {
            let _ = tx.send((at, Message::text("pong")));
            continue;
        }
        let s = &mut *state.lock().unwrap();
        s.wire.entry(device.clone()).or_default().1 += text.len();
        // relay/src/bucket.ts: refill by elapsed time, then spend one token.
        let now = Instant::now();
        let bucket = s.buckets.get_mut(&device).unwrap();
        let tokens = (bucket.0 + now.duration_since(bucket.1).as_secs_f64() * RATE_PER_SEC).min(RATE_BURST);
        let allowed = tokens >= 1.0;
        *bucket = (if allowed { tokens - 1.0 } else { tokens }, now);
        let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        let to = frame["to"].as_str().unwrap_or_default().to_owned();
        let undeliverable = |reason: &str| Message::text(json!({"kind": "undeliverable", "to": to, "ref": frame["ref"], "reason": reason}).to_string());
        if !allowed {
            let _ = tx.send((at, undeliverable("rate")));
            continue;
        }
        match s.sockets.get(&to) {
            Some(target) => {
                let forwarded = json!({"from": device, "to": to, "body": frame["body"]}).to_string();
                let len = forwarded.len();
                let _ = target.send((arrived + s.links[&to].one_way, Message::text(forwarded)));
                s.wire.entry(to.clone()).or_default().0 += len;
            }
            None => {
                let _ = tx.send((at, undeliverable("offline")));
            }
        }
    }
    let mut s = state.lock().unwrap();
    if s.sockets.get(&device).is_some_and(|out| out.same_channel(&tx)) {
        s.sockets.remove(&device);
        broadcast_presence(&mut s);
    }
}

// ---------------------------------------------------------------------------------------
// Peers: sealed request/response/event over the relay, like socket.rs and client.rs

struct Identity {
    id: String,
    secret: x25519_dalek::StaticSecret,
}

impl Identity {
    fn new() -> Self {
        Self { id: uuid::Uuid::new_v4().to_string(), secret: crypto::generate() }
    }

    fn public(&self) -> String {
        crypto::public_key(&self.secret)
    }
}

struct Reply {
    result: Result<Value, String>,
    /// An event sent this long after the response (agent events after a prompt).
    event: Option<(Duration, Value)>,
}

fn ok(value: Value) -> Reply {
    Reply { result: Ok(value), event: None }
}

fn refuse(error: impl Into<String>) -> Reply {
    Reply { result: Err(error.into()), event: None }
}

/// The host's request handler: (from, method, params). Requests run one at a time in
/// arrival order, like socket.rs's ordered lane.
type Handler = Arc<dyn Fn(&str, &str, &Value) -> Reply + Send + Sync>;
type Answer = oneshot::Receiver<Result<Value, String>>;
type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// socket.rs `send_sealed`: stamp `ts` and `nonce`, seal, wrap as `{to, body, ref}`.
fn seal_frame(key: &crypto::Key, me: &str, to: &str, message: &Value) -> String {
    seal_packed(key, me, to, message, false)
}

/// `seal_frame`, packing the plaintext (socket.rs `outgoing`) when the peer asked with `"z": 1`.
fn seal_packed(key: &crypto::Key, me: &str, to: &str, message: &Value, pack: bool) -> String {
    let mut stamped = message.clone();
    stamped["ts"] = json!(now_ms());
    stamped["nonce"] = json!(uuid::Uuid::new_v4().simple().to_string());
    let plain = stamped.to_string().into_bytes();
    let body = crypto::seal(key, me, to, &if pack { crypto::pack(&plain) } else { plain }).unwrap();
    let mut frame = json!({"to": to, "body": body});
    if let Some(id) = message["id"].as_str() {
        frame["ref"] = json!(id);
    }
    frame.to_string()
}

struct Peer {
    id: String,
    keys: HashMap<String, crypto::Key>,
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    events: tokio::sync::Mutex<mpsc::UnboundedReceiver<(Instant, Value)>>,
    tasks: Vec<JoinHandle<()>>,
    /// Requests say `"z": 1` (this peer opens packed replies), as socket.rs `stamp` does now.
    z: bool,
    /// Plaintext JSON bytes this peer opened (after inflating).
    parsed: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Peer {
    /// Connects and returns once the first presence frame arrives. `nagle` keeps Nagle's
    /// algorithm on, as socket.rs does (`connect_async_with_config(.., false)`).
    async fn connect(relay: &Relay, me: &Identity, others: &[&Identity], handler: Option<Handler>, nagle: bool) -> (Peer, Duration) {
        let keys: HashMap<String, crypto::Key> = others.iter().map(|o| (o.id.clone(), crypto::pair_key(&me.secret, &me.id, &o.public(), &o.id).unwrap())).collect();
        let started = Instant::now();
        // Modeled TCP and TLS 1.3 set-up: two round trips that loopback can't show.
        tokio::time::sleep(relay.link(&me.id).one_way * 4).await;
        let mut request = format!("ws://{}/v1/connect?host=1", relay.addr).into_client_request().unwrap();
        request.headers_mut().insert("Authorization", format!("Bearer {}", me.id).parse().unwrap());
        let (stream, _) = tokio_tungstenite::connect_async_with_config(request, None, !nagle).await.unwrap();
        let peer = Self::over(stream, &me.id, keys, handler).await;
        (peer, started.elapsed())
    }

    /// A peer on an open socket, once the first presence frame arrives.
    async fn over(stream: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, me: &str, keys: HashMap<String, crypto::Key>, handler: Option<Handler>) -> Peer {
        let (mut write, read) = stream.split();
        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = outgoing.recv().await {
                if write.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
        });
        let pending: Pending = Arc::default();
        let (event_tx, events) = mpsc::unbounded_channel();
        let (presence_tx, mut presence) = mpsc::unbounded_channel();
        let worker = handler.map(|handler| {
            let (tx, rx) = std::sync::mpsc::channel::<(String, crypto::Key, Value)>();
            let (me, out) = (me.to_owned(), out.clone());
            tokio::task::spawn_blocking(move || {
                while let Ok((from, key, message)) = rx.recv() {
                    let reply = handler(&from, message["method"].as_str().unwrap_or_default(), &message["params"]);
                    let response = match reply.result {
                        Ok(result) => json!({"type": "res", "id": message["id"], "ok": true, "result": result}),
                        Err(error) => json!({"type": "res", "id": message["id"], "ok": false, "error": error}),
                    };
                    let pack = message["z"] == 1;
                    let _ = out.send(seal_packed(&key, &me, &from, &response, pack));
                    if let Some((delay, event)) = reply.event {
                        let (out, me) = (out.clone(), me.clone());
                        std::thread::spawn(move || {
                            std::thread::sleep(delay);
                            let _ = out.send(seal_packed(&key, &me, &from, &event, pack));
                        });
                    }
                }
            });
            tx
        });
        let parsed: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let reader = tokio::spawn(read_loop(read, me.to_owned(), keys.clone(), pending.clone(), event_tx, presence_tx, worker, parsed.clone()));
        presence.recv().await;
        Peer { id: me.to_owned(), keys, out, pending, events: tokio::sync::Mutex::new(events), tasks: vec![writer, reader], z: false, parsed }
    }

    /// Queues a request now (frames leave in call order) and returns its answer.
    fn request(&self, to: &str, method: &str, params: Value) -> Answer {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let mut message = json!({"type": "req", "id": id, "method": method, "params": params});
        if self.z {
            message["z"] = json!(1);
        }
        let frame = seal_frame(&self.keys[to], &self.id, to, &message);
        assert!(frame.len() <= MAX_FRAME, "frame too large: {}", frame.len());
        let _ = self.out.send(frame);
        rx
    }

    async fn call(&self, to: &str, method: &str, params: Value) -> Result<Value, String> {
        wait(self.request(to, method, params)).await
    }

    async fn next_event(&self) -> (Instant, Value) {
        self.events.lock().await.recv().await.unwrap()
    }
}

/// client.rs `TIMEOUT`.
async fn wait(answer: Answer) -> Result<Value, String> {
    match tokio::time::timeout(Duration::from_secs(20), answer).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("The connection to the relay was lost.".into()),
        Err(_) => Err("That computer did not answer in time.".into()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn read_loop<S: Stream<Item = Result<Message, tungstenite::Error>> + Unpin>(
    mut read: S,
    me: String,
    keys: HashMap<String, crypto::Key>,
    pending: Pending,
    events: mpsc::UnboundedSender<(Instant, Value)>,
    presence: mpsc::UnboundedSender<Instant>,
    worker: Option<std::sync::mpsc::Sender<(String, crypto::Key, Value)>>,
    parsed: Arc<std::sync::atomic::AtomicUsize>,
) {
    let mut replay = host::Replay::default();
    while let Some(Ok(message)) = read.next().await {
        let Message::Text(text) = message else { continue };
        let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue };
        match frame["kind"].as_str() {
            Some("presence") => {
                let _ = presence.send(Instant::now());
            }
            Some("undeliverable") => {
                let waiting = frame["ref"].as_str().and_then(|id| pending.lock().unwrap().remove(id));
                if let Some(tx) = waiting {
                    let _ = tx.send(Err(format!("undeliverable ({})", frame["reason"].as_str().unwrap_or_default())));
                }
            }
            _ => {
                let (Some(from), Some(body)) = (frame["from"].as_str(), frame["body"].as_str()) else { continue };
                let Some(key) = keys.get(from) else { continue };
                let Ok(plain) = crypto::open(key, from, &me, body) else { continue };
                parsed.fetch_add(plain.len(), std::sync::atomic::Ordering::Relaxed);
                let Ok(message) = serde_json::from_slice::<Value>(&plain) else { continue };
                if replay.check(message["ts"].as_i64(), message["nonce"].as_str(), now_ms()).is_err() {
                    continue;
                }
                match message["type"].as_str() {
                    Some("res") => {
                        let waiting = message["id"].as_str().and_then(|id| pending.lock().unwrap().remove(id));
                        if let Some(tx) = waiting {
                            let _ = tx.send(if message["ok"] == true { Ok(message["result"].clone()) } else { Err(message["error"].as_str().unwrap_or("refused").to_owned()) });
                        }
                    }
                    Some("event") => {
                        let _ = events.send((Instant::now(), message));
                    }
                    Some("req") => {
                        if let Some(worker) = &worker {
                            let _ = worker.send((from.to_owned(), *key, message));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

struct Pair {
    relay: Relay,
    host_identity: Identity,
    viewer_identity: Identity,
    host: Peer,
    viewer: Arc<Peer>,
}

async fn pair(profile: Profile, handler: Handler, nagle: bool) -> Pair {
    let (host_identity, viewer_identity) = (Identity::new(), Identity::new());
    let relay = start_relay(profile, &[&host_identity, &viewer_identity]).await;
    let (host, _) = Peer::connect(&relay, &host_identity, &[&viewer_identity], Some(handler), nagle).await;
    let (viewer, _) = Peer::connect(&relay, &viewer_identity, &[&host_identity], None, nagle).await;
    Pair { relay, host_identity, viewer_identity, host, viewer: Arc::new(viewer) }
}

// ---------------------------------------------------------------------------------------
// 1. Crypto

#[test]
#[ignore]
fn crypto_cost() {
    let (a, b) = (crypto::generate(), crypto::generate());
    let mut table = Table::new("Crypto (crypto.rs): X25519 + HKDF pair key; XChaCha20-Poly1305 seal/open incl. base64");
    let derive: Vec<_> = (0..200).map(|_| time(|| crypto::pair_key(&a, "dev-a", &crypto::public_key(&b), "dev-b").unwrap()).1).collect();
    table.add("pair_key (cached per peer by socket.rs)", &derive, "");
    let key = crypto::pair_key(&a, "dev-a", &crypto::public_key(&b), "dev-b").unwrap();
    for bytes in [256, 4 * 1024, 64 * 1024, host::PAGE_BUDGET] {
        let plain = vec![b'x'; bytes];
        let n = if bytes > 64 * 1024 { 200 } else { 1000 };
        let mut sealed = String::new();
        let seal: Vec<_> = (0..n)
            .map(|_| {
                let (body, took) = time(|| crypto::seal(&key, "dev-a", "dev-b", &plain).unwrap());
                sealed = body;
                took
            })
            .collect();
        let open: Vec<_> = (0..n).map(|_| time(|| crypto::open(&key, "dev-a", "dev-b", &sealed).unwrap()).1).collect();
        let message = json!({"type": "res", "id": uuid::Uuid::new_v4().to_string(), "ok": true, "result": {"blob": "x".repeat(bytes)}});
        let send: Vec<_> = (0..n).map(|_| time(|| seal_frame(&key, "dev-a", "dev-b", &message)).1).collect();
        let frame = seal_frame(&key, "dev-a", "dev-b", &message).len();
        let rate = |samples: &[Duration]| bytes as f64 / MB as f64 / median(samples).as_secs_f64();
        table.add(format!("seal {}", size(bytes)), &seal, format!("{:.0} MB/s", rate(&seal)));
        table.add(format!("open {}", size(bytes)), &open, format!("{:.0} MB/s", rate(&open)));
        table.add(format!("send path {} (stamp+JSON+seal+frame)", size(bytes)), &send, format!("frame {frame} B = {:.2}x payload", frame as f64 / bytes as f64));
    }
    table.print();
}

// ---------------------------------------------------------------------------------------
// 2. Connect and request round trips

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn connect_and_rpc() {
    let echo: Handler = Arc::new(|_, _, params| ok(json!({"blob": "x".repeat(params["size"].as_u64().unwrap_or(0) as usize)})));
    let mut table = Table::new("Connect (TCP+WS upgrade until first presence) and RPC round trip by reply size");
    for profile in PROFILES {
        for nagle in [true, false] {
            let label = if nagle { "nagle on (prod)" } else { "nodelay" };
            let Pair { relay, host_identity, viewer_identity, host, viewer } = pair(profile, echo.clone(), nagle).await;
            drop(viewer);
            let mut connects = Vec::new();
            let mut viewer = None;
            for _ in 0..20 {
                drop(viewer.take());
                let (peer, took) = Peer::connect(&relay, &viewer_identity, &[&host_identity], None, nagle).await;
                connects.push(took);
                viewer = Some(peer);
            }
            let viewer = viewer.unwrap();
            let note = if profile.one_way.is_zero() { "loopback, no TLS" } else { "3 modeled RTTs: TCP, TLS 1.3, upgrade" };
            table.add(format!("{} connect, {label}", profile.name), &connects, note);
            for bytes in [64, 4 * 1024, 64 * 1024, 180 * 1024] {
                for _ in 0..3 {
                    viewer.call(&host.id, "bench.echo", json!({"size": bytes})).await.unwrap();
                }
                let mut samples = Vec::new();
                for _ in 0..40 {
                    // Stay under the relay's 20 frames/s per computer.
                    tokio::time::sleep(RATE_GAP).await;
                    let started = Instant::now();
                    viewer.call(&host.id, "bench.echo", json!({"size": bytes})).await.unwrap();
                    samples.push(started.elapsed());
                }
                table.add(format!("{} rpc reply {}, {label}", profile.name, size(bytes)), &samples, "");
            }
        }
    }
    table.print();
}

// ---------------------------------------------------------------------------------------
// 3. Image upload (images.rs chunking and pacing)

/// A noise PNG close to `target` bytes and never above images.rs `MAX_BYTES`.
fn noise_png(target: usize, seed: u64) -> Vec<u8> {
    let mut side = ((target as f64) / 3.0).sqrt() as u32;
    loop {
        let mut rng = Rng(seed | 1);
        let image = image::RgbImage::from_fn(side, side, |_, _| {
            let v = rng.next();
            image::Rgb([v as u8, (v >> 8) as u8, (v >> 16) as u8])
        });
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        if bytes.len() <= images::MAX_BYTES {
            return bytes;
        }
        side = side * 98 / 100;
    }
}

/// images.rs `put` and `Uploads` on the host, storing through the real import.
fn image_host(dir: PathBuf) -> Handler {
    let uploads = Arc::new(Mutex::new(images::Uploads::default()));
    Arc::new(move |from, method, params| {
        if method != "image.put" {
            return refuse("Unknown remote method.");
        }
        let chunk = match images::parse_chunk(params) {
            Ok(chunk) => chunk,
            Err(error) => return refuse(error),
        };
        let whole = uploads.lock().unwrap().add(from, chunk, Instant::now());
        match whole {
            Err(error) => refuse(error),
            Ok(None) => ok(json!({})),
            Ok(Some(bytes)) => match images::store(&dir, &bytes) {
                Ok(id) => {
                    uploads.lock().unwrap().stored(from, &id, Instant::now()).unwrap();
                    ok(json!({"imageId": id}))
                }
                Err(error) => refuse(error),
            },
        }
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Pacing {
    /// images.rs before the fix: one chunk at a time, at most every 75 ms. Slow, so it
    /// runs only with `PANDACODE_BENCH_OLD=1`.
    Before,
    /// One chunk at a time, no pacing.
    Unpaced,
    /// What ships: `images::upload`, the relay's burst first, then 18 frames/s, with up to 8
    /// chunks in flight.
    Shipped,
}

/// Viewer side of images.rs `send`. Returns how many chunks went out, or the failure.
async fn upload(viewer: &Peer, host: &str, list: &[Vec<u8>], pacing: Pacing) -> Result<usize, (usize, String)> {
    if pacing == Pacing::Shipped {
        let total: usize = list.iter().map(|image| image.len().div_ceil(images::CHUNK)).sum();
        let budget = Mutex::new(images::Budget::new(Instant::now()));
        return images::upload(list, &budget, |params| wait(viewer.request(host, "image.put", params))).await.map(|_| total).map_err(|error| (0, error));
    }
    let (mut last, mut sent, mut stored) = (None::<Instant>, 0usize, 0usize);
    for image in list {
        let parts = images::chunks(&uuid::Uuid::new_v4().to_string(), image);
        let count = parts.len();
        for (index, params) in parts.into_iter().enumerate() {
            if let (Pacing::Before, Some(last)) = (pacing, last) {
                tokio::time::sleep_until((last + PACE).into()).await;
            }
            last = Some(Instant::now());
            sent += 1;
            let reply = wait(viewer.request(host, "image.put", params)).await.map_err(|error| (sent, error))?;
            stored += usize::from(index + 1 == count && reply["imageId"].is_string());
        }
    }
    if stored != list.len() {
        return Err((sent, format!("stored {stored} of {}", list.len())));
    }
    Ok(sent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn image_upload() {
    let root = temp_root("images");
    let one = noise_png(MB, 7);
    let five = noise_png(5 * MB - 64 * 1024, 11);
    let mut cost = Table::new("Image work on one computer (images.rs), per image");
    for (label, image) in [("1 MB", &one), ("5 MB", &five)] {
        let encode: Vec<_> = (0..3).map(|_| time(|| images::chunks("bench-upload", image)).1).collect();
        let parts = images::chunks("bench-upload", image);
        let assemble: Vec<_> = (0..3)
            .map(|_| {
                let mut uploads = images::Uploads::default();
                time(|| {
                    for part in &parts {
                        uploads.add("viewer", images::parse_chunk(part).unwrap(), Instant::now()).unwrap();
                    }
                })
                .1
            })
            .collect();
        let store: Vec<_> = (0..3).map(|_| time(|| images::store(&root, image).unwrap()).1).collect();
        cost.add(format!("{label} chunks() base64 encode"), &encode, format!("{} B, {} chunks", image.len(), parts.len()));
        cost.add(format!("{label} host parse_chunk + Uploads::add"), &assemble, "");
        cost.add(format!("{label} host store (decode, PNG kept, write)"), &store, "");
        cost.add(format!("{label} old pacing floor, {} chunks x 75 ms", parts.len()), &[PACE * (parts.len() as u32 - 1)], "images.rs PACE before the fix, serial");
    }
    cost.print();

    let mut table = Table::new("Image upload through the relay, viewer start to last imageId (Before = old images.rs, Shipped = images::upload)");
    for profile in PROFILES {
        for (count, label, image) in [(1usize, "1x1MB", &one), (4, "4x1MB", &one), (1, "1x5MB", &five), (4, "4x5MB", &five)] {
            let list = vec![image.clone(); count];
            let total = image.len() * count;
            let old = std::env::var_os("PANDACODE_BENCH_OLD").is_some();
            for pacing in [Pacing::Before, Pacing::Unpaced, Pacing::Shipped].into_iter().filter(|pacing| old || *pacing != Pacing::Before) {
                let runs = if image.len() > 2 * MB { 2 } else { 3 };
                let (mut samples, mut chunks, mut failure) = (Vec::new(), 0, None);
                for _ in 0..runs {
                    let dir = root.join(uuid::Uuid::new_v4().simple().to_string());
                    std::fs::create_dir_all(&dir).unwrap();
                    let session = pair(profile, image_host(dir), true).await;
                    let started = Instant::now();
                    match upload(&session.viewer, &session.host.id, &list, pacing).await {
                        Ok(sent) => {
                            samples.push(started.elapsed());
                            chunks = sent;
                        }
                        Err((sent, error)) => failure = Some(format!("FAILED after {sent} chunks: {error}")),
                    }
                }
                let note = failure.unwrap_or_else(|| format!("{chunks} chunks, {:.2} MB/s", total as f64 / MB as f64 / median(&samples).as_secs_f64()));
                table.add(format!("{} {label} {pacing:?}", profile.name), &samples, note);
            }
        }
    }
    table.print();
    let _ = std::fs::remove_dir_all(root);
}

// ---------------------------------------------------------------------------------------
// 4. task.start phases (start.rs) against a local bare repository

fn sh(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program).current_dir(dir).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// `git clone --progress` read the way start.rs `read_progress` reads it.
fn clone(url: &str, destination: &Path, extra: &[&str]) -> (Duration, usize) {
    let started = Instant::now();
    let mut child = Command::new("git").args(["clone", "--progress"]).args(extra).arg(url).arg(destination).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
    let mut stderr = String::new();
    child.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(child.wait().unwrap().success(), "{stderr}");
    let took = started.elapsed();
    (took, stderr.split(['\r', '\n']).filter_map(start::clone_percent).count())
}

fn dir_size(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(std::result::Result::ok)
                .map(|entry| match entry.file_type() {
                    Ok(kind) if kind.is_dir() => dir_size(&entry.path()),
                    Ok(kind) if kind.is_file() => entry.metadata().map(|m| m.len()).unwrap_or(0),
                    _ => 0,
                })
                .sum()
        })
        .unwrap_or(0)
}

#[test]
#[ignore]
fn task_start_phases() {
    let root = temp_root("start");
    let source = std::env::var("PANDACODE_BENCH_REPO").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(sh(Path::new(env!("CARGO_MANIFEST_DIR")), "git", &["rev-parse", "--show-toplevel"])));
    let bare = root.join("origin.git");
    let (_, setup) = time(|| sh(&root, "git", &["clone", "--quiet", "--bare", "--no-local", &source.to_string_lossy(), &bare.to_string_lossy()]));
    sh(&bare, "git", &["config", "uploadpack.allowFilter", "true"]);
    let branch = sh(&bare, "git", &["symbolic-ref", "--short", "HEAD"]);
    let commits = sh(&bare, "git", &["rev-list", "--count", "HEAD"]);
    let files = sh(&bare, "git", &["ls-tree", "-r", "--name-only", "HEAD"]).lines().count();
    let pack = dir_size(&bare);
    println!("\nBench repository: {commits} commits, {files} files at HEAD, {} on disk as a bare repo (made in {:.1} s, not counted)", size(pack as usize), setup.as_secs_f64());
    let url = format!("file://{}", bare.display());
    let mut table = Table::new("task.start phases (start.rs), local file:// origin instead of GitHub");

    // finding: every registered project's origin is read, then the harness list.
    let projects: Vec<PathBuf> = (0..10)
        .map(|n| {
            let dir = root.join(format!("project-{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            sh(&dir, "git", &["init", "--quiet"]);
            sh(&dir, "git", &["remote", "add", "origin", &format!("https://github.com/bench/p{n}.git")]);
            dir
        })
        .collect();
    let find: Vec<_> = (0..5).map(|_| time(|| projects.iter().filter_map(|p| crate::github_hub::project_repo(p)).count()).1).collect();
    table.add("finding: project_repo over 10 projects (before)", &find, "one `git config` per project, serial");
    let listed: Vec<crate::storage::Project> = projects.iter().enumerate().map(|(n, path)| crate::storage::Project { id: n.to_string(), name: n.to_string(), display_name: None, additional_folders: Vec::new(), path: path.to_string_lossy().into_owned(), added_order: n as i64 }).collect();
    let found: Vec<_> = (0..5).map(|_| time(|| start::origins(listed.clone()).into_iter().filter(|(_, origin)| origin.is_some()).count()).1).collect();
    table.add("finding: start::origins over 10 projects (now)", &found, "reads .git/config; git only for unusual configs");
    let mut installed = 0;
    let discover: Vec<_> = (0..3)
        .map(|_| {
            let (providers, took) = time(|| crate::providers::discover(None));
            installed = providers.iter().filter(|p| p.installed).count();
            took
        })
        .collect();
    table.add("finding: require_installed -> providers::discover() (before)", &discover, format!("{installed} harnesses installed; `--version` each, serial"));
    let lookup: Vec<_> = (0..20).map(|_| time(|| crate::providers::executable("claude").is_some()).1).collect();
    table.add("finding: require_installed -> providers::executable (now)", &lookup, "one harness, PATH lookup only");

    // downloading
    for (label, extra) in [("full", vec![]), ("--depth 1", vec!["--depth", "1"]), ("--filter=blob:none", vec!["--filter=blob:none"]), ("--no-checkout", vec!["--no-checkout"])] {
        let mut samples = Vec::new();
        let (mut lines, mut bytes, mut objects) = (0, 0, 0);
        for n in 0..5 {
            let destination = root.join(format!("clone-{}-{n}", label.replace(['-', '=', ' ', ':'], "")));
            let (took, progress) = clone(&url, &destination, &extra);
            samples.push(took);
            lines = progress;
            bytes = dir_size(&destination);
            objects = dir_size(&destination.join(".git"));
        }
        let note = match label {
            "full" => "what gh repo clone runs for an in-place start",
            "--no-checkout" => "what a worktree start runs now (the tree is filled in later)",
            _ => "not used",
        };
        let wire = objects as f64 / WAN.bytes_per_sec.unwrap();
        table.add(format!("downloading: git clone {label}"), &samples, format!("{note}; .git {} (~{wire:.1} s at 50 Mbit/s), {} on disk, {lines} progress lines", size(objects as usize), size(bytes as usize)));
    }

    // preparing, on the fresh full clones: pick_branch, then checkout or a worktree.
    let mut steps: Vec<(&str, Vec<Duration>)> = ["fetch origin (pick_branch)", "rev-parse origin/<branch> (on_origin)", "symbolic-ref origin/HEAD", "checkout: rev-parse refs/heads", "checkout: switch", "checkout: merge --ff-only", "worktree: create_worktree_with"].into_iter().map(|step| (step, Vec::new())).collect();
    let mut totals = Vec::new();
    for n in 0..5 {
        let clone_root = root.join(format!("clone-full-{n}"));
        let origin_branch = format!("refs/remotes/origin/{branch}");
        let local_branch = format!("refs/heads/{branch}");
        let upstream = format!("origin/{branch}");
        let worktree = format!("pandacode/remote-{n:08}");
        let commands: [&dyn Fn() -> Result<(), String>; 7] = [
            &|| start::git(&clone_root, &["fetch", "--quiet", "origin"], FETCH).map(drop),
            &|| start::git(&clone_root, &["rev-parse", "--verify", "--quiet", &origin_branch], GIT).map(drop),
            &|| start::git(&clone_root, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"], GIT).map(drop),
            &|| start::git(&clone_root, &["rev-parse", "--verify", "--quiet", &local_branch], GIT).map(drop),
            &|| start::git(&clone_root, &["switch", &branch], GIT).map(drop),
            &|| start::git(&clone_root, &["merge", "--ff-only", "--quiet", &upstream], GIT).map(drop),
            &|| crate::workspace::create_worktree_with(&clone_root, &worktree, Some(&upstream), false).map(drop),
        ];
        let mut total = Duration::ZERO;
        for (index, command) in commands.iter().enumerate() {
            let (result, took) = time(command);
            result.unwrap();
            steps[index].1.push(took);
            if index < 6 {
                total += took;
            }
        }
        totals.push(total);
    }
    for (step, samples) in &steps {
        table.add(format!("preparing: {step}"), samples, "");
    }
    table.add("preparing: total in-place path (6 git steps)", &totals, "fetch right after a fresh clone");

    // A fresh clone's whole start (clone, then the steps start.rs ran before and runs now), each on its own clone.
    let (mut in_place_before, mut in_place_now, mut tree_before, mut tree_now) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let upstream = format!("origin/{branch}");
    for n in 0..3 {
        let place = |name: &str| root.join(format!("start-{name}-{n}"));
        let origin_branch = format!("refs/remotes/origin/{branch}");
        let local_branch = format!("refs/heads/{branch}");
        let drop_all = |paths: &[&PathBuf]| {
            for path in paths {
                let _ = std::fs::remove_dir_all(path);
            }
        };
        let dir = place("ip-before");
        in_place_before.push(
            time(|| {
                clone(&url, &dir, &[]);
                start::git(&dir, &["fetch", "--quiet", "origin"], FETCH).unwrap();
                start::git(&dir, &["rev-parse", "--verify", "--quiet", &origin_branch], GIT).unwrap();
                start::git(&dir, &["rev-parse", "--verify", "--quiet", &local_branch], GIT).unwrap();
                start::git(&dir, &["switch", &branch], GIT).unwrap();
                start::git(&dir, &["merge", "--ff-only", "--quiet", &upstream], GIT).unwrap();
            })
            .1,
        );
        drop_all(&[&dir]);
        let dir = place("ip-now");
        in_place_now.push(
            time(|| {
                clone(&url, &dir, &[]);
                start::pick_branch(&dir, Some(&branch), false).unwrap();
                start::checkout(&dir, &branch).unwrap();
            })
            .1,
        );
        drop_all(&[&dir]);
        let dir = place("wt-before");
        tree_before.push(
            time(|| {
                clone(&url, &dir, &[]);
                start::git(&dir, &["fetch", "--quiet", "origin"], FETCH).unwrap();
                start::git(&dir, &["rev-parse", "--verify", "--quiet", &origin_branch], GIT).unwrap();
                crate::workspace::create_worktree_with(&dir, &format!("pandacode/remote-{n:08}"), Some(&upstream), false).unwrap();
            })
            .1,
        );
        drop_all(&[&dir, &root.join(format!("start-wt-before-{n}-worktrees"))]);
        let dir = place("wt-now");
        tree_now.push(
            time(|| {
                clone(&url, &dir, &["--no-checkout"]);
                start::pick_branch(&dir, Some(&branch), false).unwrap();
                start::worktree_while_restoring(&dir, &branch).unwrap();
            })
            .1,
        );
        assert_eq!(sh(&dir, "git", &["status", "--porcelain"]), "", "the main checkout is whole");
        drop_all(&[&dir, &root.join(format!("start-wt-now-{n}-worktrees"))]);
    }
    table.add("start, fresh clone, in place: clone + prepare (before)", &in_place_before, "clone, fetch, rev-parse origin/<branch> and refs/heads, switch, merge");
    table.add("start, fresh clone, in place: clone + prepare (now)", &in_place_now, "clone, rev-parse origin/<branch>, symbolic-ref HEAD");
    table.add("start, fresh clone, worktree: clone + prepare (before)", &tree_before, "clone, fetch, rev-parse origin/<branch>, worktree add");
    table.add("start, fresh clone, worktree: clone + prepare (now)", &tree_now, "clone --no-checkout, rev-parse origin/<branch>, worktree add in parallel with reset --hard");
    table.add("starting: create task + send_message", &[], "not measured: needs the app store and a harness");
    table.print();
    let _ = std::fs::remove_dir_all(root);
}

// ---------------------------------------------------------------------------------------
// 5. First event after task.send

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn first_event_after_send() {
    let event = json!({"type": "event", "name": "agent.events", "data": {"events": [{"sessionId": "h1", "kind": "text", "text": "Looking at the build"}]}});
    // The host's own pacing: host::flush_delay against when it last sent a frame and how
    // many frames this burst sent (host.rs enqueue/flush).
    let flushed: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));
    let handler: Handler = Arc::new(move |_, method, _| match method {
        "task.send" => {
            let mut flushed = flushed.lock().unwrap();
            let now = Instant::now();
            let delay = host::flush_delay(flushed.0, flushed.1, now);
            *flushed = (Some(now + delay), if delay.is_zero() { 1 } else { flushed.1.saturating_add(1) });
            Reply { result: Ok(json!({})), event: Some((delay, event.clone())) }
        }
        _ => Reply { result: Ok(json!({})), event: Some((Duration::ZERO, event.clone())) },
    });
    let mut table = Table::new("task.send: response and first agent.events frame (harness start and model latency excluded)");
    for profile in PROFILES {
        for nagle in [true, false] {
            let label = if nagle { "nagle on (prod)" } else { "nodelay" };
            let session = pair(profile, handler.clone(), nagle).await;
            let paced = format!("host.rs flush_delay: first event at once, then FLUSH = {} ms, SUSTAINED = {} ms after {} frames", host::FLUSH.as_millis(), host::SUSTAINED.as_millis(), host::BURST_FRAMES);
            for (method, note) in [("task.send", paced.as_str()), ("task.send.noflush", "model: flush at once")] {
                let (mut acks, mut firsts) = (Vec::new(), Vec::new());
                for _ in 0..30 {
                    // The host sends two frames per prompt: stay under 20 frames/s.
                    tokio::time::sleep(RATE_GAP * 2).await;
                    let started = Instant::now();
                    session.viewer.call(&session.host.id, method, json!({"sessionId": "h1", "text": "Fix the build"})).await.unwrap();
                    acks.push(started.elapsed());
                    let (at, _) = session.viewer.next_event().await;
                    firsts.push(at - started);
                }
                table.add(format!("{} {method} response, {label}", profile.name), &acks, "");
                table.add(format!("{} {method} first event, {label}", profile.name), &firsts, note);
            }
        }
    }
    table.print();
}

// ---------------------------------------------------------------------------------------
// 5b. machine_launch to the first look at its thread (docs/machine-orchestration.md)

/// The viewer's steps from `machine_launch` to the new thread's transcript, before and now, and
/// the host's real start steps on a checkout with a `file://` origin. Harness start and model
/// latency are excluded; `providers.models` runs the real local catalog (cold cache) of
/// `PANDACODE_BENCH_PROVIDER`, default claude.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn machine_launch_phases() {
    let root = temp_root("launch");
    let viewer_repo = std::env::var("PANDACODE_BENCH_REPO").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(sh(Path::new(env!("CARGO_MANIFEST_DIR")), "git", &["rev-parse", "--show-toplevel"])));
    let bare = root.join("origin.git");
    sh(&root, "git", &["clone", "--quiet", "--bare", "--no-local", &viewer_repo.to_string_lossy(), &bare.to_string_lossy()]);
    let checkout = root.join("checkout");
    sh(&root, "git", &["clone", "--quiet", &format!("file://{}", bare.display()), &checkout.to_string_lossy()]);
    let branch = sh(&checkout, "git", &["symbolic-ref", "--short", "HEAD"]);
    let projects: Vec<crate::storage::Project> = (0..10)
        .map(|n| {
            let dir = root.join(format!("project-{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            sh(&dir, "git", &["init", "--quiet"]);
            sh(&dir, "git", &["remote", "add", "origin", &format!("https://github.com/bench/p{n}.git")]);
            crate::storage::Project { id: n.to_string(), name: n.to_string(), display_name: None, additional_folders: Vec::new(), path: dir.to_string_lossy().into_owned(), added_order: n }
        })
        .collect();

    let provider = std::env::var("PANDACODE_BENCH_PROVIDER").unwrap_or_else(|_| "claude".into());
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&checkout).unwrap().id;
    let store = Arc::new(Mutex::new(store));
    let worktrees = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handler: Handler = {
        let (store, checkout, branch) = (store.clone(), checkout.clone(), branch.clone());
        Arc::new(move |_, method, params| match method {
            "providers.models" => {
                let models = tauri::async_runtime::block_on(crate::local_provider_models(None, params["provider"].as_str().unwrap_or_default(), true));
                ok(serde_json::to_value(models.unwrap_or_default()).unwrap())
            }
            "task.start" => {
                let Ok(host::Call::Start(request)) = host::parse(true, method, params) else { return refuse("bad start") };
                start::origins(projects.clone());
                start::pick_branch(&checkout, Some(&branch), true).unwrap();
                let name = format!("pandacode/bench-{}", worktrees.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
                crate::workspace::create_worktree_with(&checkout, &name, Some(&format!("origin/{branch}")), false).unwrap();
                let store = store.lock().unwrap();
                let task = start::create_task(&store, &project, &request).unwrap();
                store.begin_task_turn(&task.id, &request.prompt).unwrap();
                let event = json!({"type": "event", "name": "agent.events", "data": {"events": [{"sessionId": task.id, "kind": "status", "text": "running"}]}});
                Reply { result: Ok(json!({"sessionId": task.id})), event: Some((Duration::ZERO, event)) }
            }
            "subscribe" => {
                let id = params["sessionIds"][0].as_str().unwrap_or_default();
                let store = store.lock().unwrap();
                let status = store.session(id).map(|task| task.status).unwrap_or_default();
                ok(json!({"tasks": [{"sessionId": id, "status": status, "lastId": 1}]}))
            }
            "task.messages" => {
                let id = params["sessionId"].as_str().unwrap_or_default();
                let page = host::messages_page_with(&store.lock().unwrap().db, id, host::MessagePaging::Tail { limit: mirror::TAIL_PAGE }).unwrap();
                ok(page)
            }
            _ => refuse("Unknown method."),
        })
    };
    let mut table = Table::new("machine_launch to first look (harness start and model latency excluded)");
    let viewer_root = viewer_repo.clone();
    table.add("viewer: repo_status (before)", &(0..10).map(|_| time(|| mirror::repo_status(&viewer_root).unwrap()).1).collect::<Vec<_>>(), "5 git processes, git status among them");
    table.add("viewer: start_target (now)", &(0..10).map(|_| time(|| mirror::start_target(&viewer_root)).1).collect::<Vec<_>>(), "a config read and 1 git process");
    for profile in PROFILES {
        let session = pair(profile, handler.clone(), true).await;
        let target = session.host.id.clone();
        for (label, warm, before) in [("before", false, true), ("now", true, false)] {
            let (mut catalog_times, mut starts, mut events, mut looks) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for _ in 0..5 {
                tokio::time::sleep(RATE_GAP * 4).await;
                let started = Instant::now();
                if before {
                    mirror::repo_status(&viewer_root).unwrap();
                } else {
                    mirror::start_target(&viewer_root);
                }
                let at = Instant::now();
                if !warm {
                    session.viewer.call(&target, "providers.models", json!({"provider": provider})).await.unwrap();
                }
                catalog_times.push(at.elapsed());
                let params = json!({"repo": "bench/repo", "branch": branch, "worktree": true, "prompt": "Run the tests", "provider": provider, "model": "default", "startId": uuid::Uuid::new_v4().to_string()});
                let reply = session.viewer.call(&target, "task.start", params).await.unwrap();
                starts.push(started.elapsed());
                let (event_at, _) = session.viewer.next_event().await;
                events.push(event_at - started);
                let id = reply["sessionId"].as_str().unwrap();
                let subscribe = json!({"sessionIds": [id]});
                let page = json!({"sessionId": id, "tail": true, "limit": mirror::TAIL_PAGE, "budget": mirror::TAIL_BUDGET});
                if before {
                    // subscribe_soon's debounce, then the copy after the subscribe's reply.
                    tokio::time::sleep(mirror::SUBSCRIBE_DEBOUNCE).await;
                    session.viewer.call(&target, "subscribe", subscribe).await.unwrap();
                    session.viewer.call(&target, "task.messages", page).await.unwrap();
                } else {
                    // subscribe_reconnected: at once, the first page beside the subscribe.
                    let (subscribed, copied) = (session.viewer.request(&target, "subscribe", subscribe), session.viewer.request(&target, "task.messages", page));
                    wait(subscribed).await.unwrap();
                    wait(copied).await.unwrap();
                }
                looks.push(started.elapsed());
            }
            table.add(format!("{} {label}: catalog check", profile.name), &catalog_times, if warm { "warmed: no call" } else { "cold: providers.models round trip" });
            table.add(format!("{} {label}: task.start replied", profile.name), &starts, "from machine_launch");
            table.add(format!("{} {label}: first agent event", profile.name), &events, "from machine_launch");
            table.add(format!("{} {label}: first look (transcript copied)", profile.name), &looks, "from machine_launch");
        }
    }
    table.print();
    let _ = std::fs::remove_dir_all(root);
}

/// One launch between two real computers, for what `remote::loopback` can't run: the relay,
/// sealing, a host's own `run_cancellable` and harness. Never run by CI or the benches unless its
/// variables are set. Quit PandaCode on the viewer first (its socket would be replaced), pair the
/// viewer with `full` scope on the host, and read the host's task afterwards.
///
/// `PANDACODE_RELAY_URL` (https://…), `PANDACODE_LIVE_DIR` (the viewer's signed-in app data),
/// `PANDACODE_LIVE_HOST` (the host's device id), `PANDACODE_LIVE_REPO` (owner/name),
/// `PANDACODE_LIVE_PROVIDER` and `PANDACODE_LIVE_MODEL` (default `default`).
/// `cargo test --lib remote::bench::live_two_computers -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn live_two_computers() {
    let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    let (Some(relay), Some(dir), Some(target), Some(repo), Some(provider)) = (env("PANDACODE_RELAY_URL"), env("PANDACODE_LIVE_DIR"), env("PANDACODE_LIVE_HOST"), env("PANDACODE_LIVE_REPO"), env("PANDACODE_LIVE_PROVIDER")) else {
        return println!("skipped: set the PANDACODE_LIVE_* variables and PANDACODE_RELAY_URL");
    };
    let model = env("PANDACODE_LIVE_MODEL").unwrap_or_else(|| "default".into());
    let dir = PathBuf::from(dir);
    let secrets = super::secrets::read(&dir);
    let (token, secret) = (secrets.token.expect("signed in"), crypto::decode_secret(&secrets.key.expect("a device key")).expect("a device key"));
    let me = super::config::load(&dir).device_id;
    let build = super::config::Build::github(relay.clone(), String::new());
    let devices = super::auth::relay(&build, &token, reqwest::Method::GET, "/v1/devices").await.unwrap();
    let list = devices["devices"].as_array().expect("devices");
    let public = list.iter().find(|d| d["id"] == target.as_str()).expect("the host is on this account")["publicKey"].as_str().unwrap().to_owned();
    let keys = HashMap::from([(target.clone(), crypto::pair_key(&secret, &me, &public, &target).unwrap())]);
    let mut request = format!("wss://{}/v1/connect?host=0", relay.trim_start_matches("https://")).into_client_request().unwrap();
    request.headers_mut().insert("Authorization", format!("Bearer {token}").parse().unwrap());
    let (stream, _) = tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(super::socket::tls())).await.unwrap();
    let viewer = Peer::over(stream, &me, keys, None).await;

    let started = Instant::now();
    let start_id = uuid::Uuid::new_v4().to_string();
    let reply = viewer.call(&target, "task.start", json!({"repo": repo, "worktree": true, "prompt": "Reply with the word done and nothing else.", "provider": provider, "model": model, "mode": "ask", "startId": start_id})).await;
    println!("task.start after {:?}: {reply:?}", started.elapsed());
    // A timeout here (a long clone) is the lost reply: the status says how it went.
    let session = loop {
        let status = viewer.call(&target, "task.startStatus", json!({"startId": start_id})).await.unwrap();
        match status["state"].as_str() {
            Some("done") => break status["sessionId"].as_str().unwrap().to_owned(),
            Some("running") => tokio::time::sleep(Duration::from_secs(3)).await,
            other => panic!("the start ended {other:?}: {status}"),
        }
    };
    viewer.call(&target, "subscribe", json!({"sessionIds": [session]})).await.unwrap();
    let (at, event) = tokio::time::timeout(Duration::from_secs(120), viewer.next_event()).await.expect("an agent event");
    println!("first event after {:?}: {event}", at - started);
    viewer.call(&target, "task.stop", json!({"sessionId": session})).await.unwrap();
}

// ---------------------------------------------------------------------------------------
// 6. History sync (mirror.rs `sync` over host.rs `messages_page`)

const WORDS: [&str; 32] = [
    "the", "build", "fails", "because", "test", "module", "function", "returns", "error", "value", "update", "config", "check", "file", "line", "change", "agent", "branch", "commit", "review", "type", "string", "path", "remote", "message", "frame", "relay", "sync", "page", "should", "then", "with",
];

fn prose(rng: &mut Rng, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 16);
    while text.len() < bytes {
        text.push_str(WORDS[(rng.next() % WORDS.len() as u64) as usize]);
        text.push(if rng.next().is_multiple_of(12) { '\n' } else { ' ' });
    }
    text
}

fn code(rng: &mut Rng, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 64);
    while text.len() < bytes {
        let n = rng.next() % 1000;
        text.push_str(&format!("    let {}_{n} = {}(&{}, {n});\n", WORDS[(n % 32) as usize], WORDS[(rng.next() % 32) as usize], WORDS[(rng.next() % 32) as usize]));
    }
    text
}

/// A realistic mix: short prompts, prose replies, tool output, and now and then a long log.
fn add_history(store: &Store, session: &str, count: usize, rng: &mut Rng) {
    for n in 0..count {
        let jitter = rng.next() as usize;
        let (role, content) = match n % 4 {
            _ if n % 40 == 39 => ("tool", code(rng, 60 * 1024)),
            0 => ("user", prose(rng, 300 + jitter % 300)),
            2 => ("tool", code(rng, 4096 + jitter % 8192)),
            _ => ("assistant", prose(rng, 1024 + jitter % 2048)),
        };
        store.message(session, role, &content).unwrap();
    }
}

fn mirror_store(after: i64) -> (Store, String) {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
    store.db.execute("UPDATE sessions SET remote_device='host',remote_session='h1',remote_synced_id=?2 WHERE id=?1", rusqlite::params![task.id, after]).unwrap();
    (store, task.id)
}

fn synced(store: &Store, local: &str) -> i64 {
    store.db.query_row("SELECT remote_synced_id FROM sessions WHERE id=?1", [local], |r| r.get(0)).unwrap()
}

#[derive(Default)]
struct Synced {
    pages: usize,
    bytes: usize,
    store: Duration,
}

/// mirror.rs `sync`: page by page after the stored position, at most `MAX_PAGES`.
async fn sync(viewer: &Peer, host: &str, remote: &str, store: &Store, local: &str) -> Synced {
    sync_with(viewer, host, remote, store, local, None).await
}

/// [`sync`] asking for pages of `budget` JSON bytes, as mirror.rs does now.
async fn sync_with(viewer: &Peer, host: &str, remote: &str, store: &Store, local: &str, budget: Option<usize>) -> Synced {
    let mut stats = Synced::default();
    for _ in 0..MAX_PAGES {
        let after = synced(store, local);
        let page = viewer.call(host, "task.messages", budgeted(json!({"sessionId": remote, "afterId": after}), budget)).await.unwrap();
        stats.pages += 1;
        stats.bytes += page.to_string().len();
        let (more, took) = time(|| mirror::store_page(store, local, after, &page).unwrap());
        stats.store += took;
        if !more {
            break;
        }
    }
    stats
}

fn history_host(store: Arc<Mutex<Store>>, remote: String) -> Handler {
    Arc::new(move |_, method, params| {
        let store = store.lock().unwrap();
        match method {
            "task.messages" => {
                // host.rs `message_paging` (tail, beforeId, else afterId) and `page_budget`.
                let session = params["sessionId"].as_str().unwrap_or_default();
                let limit = params["limit"].as_i64().unwrap_or(100);
                let budget = host::page_budget(params).unwrap();
                let page = if params["tail"] == true {
                    host::messages_page_fit(&store.db, session, host::MessagePaging::Tail { limit }, budget)
                } else if let Some(before_id) = params["beforeId"].as_i64() {
                    host::messages_page_fit(&store.db, session, host::MessagePaging::Before { before_id, limit }, budget)
                } else {
                    host::messages_page_fit(&store.db, session, host::MessagePaging::After { after_id: params["afterId"].as_i64().unwrap_or(0), limit: 400 }, budget)
                };
                page.map_or_else(refuse, ok)
            }
            "subscribe" => {
                let last: i64 = store.db.query_row("SELECT COALESCE(MAX(id),0) FROM messages WHERE session_id=?1", [&remote], |r| r.get(0)).unwrap();
                ok(json!({"tasks": [{"sessionId": remote, "status": "idle", "lastId": last}]}))
            }
            _ => refuse("Unknown remote method."),
        }
    })
}

fn host_store() -> (Store, String) {
    let store = Store::open(Path::new(":memory:")).unwrap();
    let project = store.add_project(&std::env::temp_dir()).unwrap();
    let task = store.create_session(&project.id, "claude", "sonnet", "full").unwrap();
    (store, task.id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn history_sync() {
    let mut table = Table::new("History sync (mirror.rs sync, host.rs messages_page, PAGE_BUDGET 180 KB)");
    let mut local_table = Table::new("History sync, local work per page");
    for count in [200usize, 1000, 3000] {
        let (store, remote) = host_store();
        let mut rng = Rng(count as u64 * 31 + 1);
        add_history(&store, &remote, count, &mut rng);
        let total: i64 = store.db.query_row("SELECT COALESCE(SUM(LENGTH(content)),0) FROM messages WHERE session_id=?1", [&remote], |r| r.get(0)).unwrap();
        let first_page = host::messages_page(&store.db, &remote, 0).unwrap().to_string();
        let gzip = gzip_len(first_page.as_bytes()).map_or("gzip n/a".into(), |z| format!("gzip -6 page {:.0}% of raw", z as f64 * 100.0 / first_page.len() as f64));
        let build: Vec<_> = (0..5).map(|_| time(|| host::messages_page(&store.db, &remote, 0).unwrap()).1).collect();
        local_table.add(format!("{count} msgs host messages_page (first page)"), &build, gzip);
        // One more turn for the run-end case.
        let turn_from: i64 = store.db.query_row("SELECT MAX(id) FROM messages WHERE session_id=?1", [&remote], |r| r.get(0)).unwrap();
        add_history(&store, &remote, 30, &mut rng);
        let store = Arc::new(Mutex::new(store));
        for profile in PROFILES {
            let (mut full, mut turn) = (Vec::new(), Vec::new());
            let (mut stats, mut turn_stats, mut stores, mut copied) = (Synced::default(), Synced::default(), Vec::new(), 0);
            for _ in 0..3 {
                // A fresh pair per run, so earlier runs don't spend this one's relay burst.
                let session = pair(profile, history_host(store.clone(), remote.clone()), true).await;
                let (viewer, local) = mirror_store(0);
                let started = Instant::now();
                stats = sync(&session.viewer, &session.host.id, &remote, &viewer, &local).await;
                full.push(started.elapsed());
                stores.push(stats.store / stats.pages as u32);
                copied = viewer.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1", [&local], |r| r.get::<_, i64>(0)).unwrap();
                let (viewer, local) = mirror_store(turn_from);
                let started = Instant::now();
                turn_stats = sync(&session.viewer, &session.host.id, &remote, &viewer, &local).await;
                turn.push(started.elapsed());
            }
            table.add(
                format!("{} first sync, {count}+30 msgs", profile.name),
                &full,
                format!("{} raw content; {} pages, {} sent; copied {copied}/{}", size(total as usize), stats.pages, size(stats.bytes), count + 30),
            );
            table.add(format!("{} run-end sync, 30 new msgs", profile.name), &turn, format!("{} pages, {} sent", turn_stats.pages, size(turn_stats.bytes)));
            if profile.one_way.is_zero() {
                local_table.add(format!("{count} msgs viewer store_page per page"), &stores, "");
            }
        }
    }
    local_table.print();
    table.print();
}

// ---------------------------------------------------------------------------------------
// 7. Reconnect and resume

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn reconnect_resume() {
    let mut table = Table::new("Reconnect after a dropped socket: backoff, connect, subscribe, catch-up of 20 new messages");
    for profile in PROFILES {
        let (store, remote) = host_store();
        let mut rng = Rng(5);
        add_history(&store, &remote, 200, &mut rng);
        let store = Arc::new(Mutex::new(store));
        let Pair { relay, host_identity, viewer_identity, host, viewer } = pair(profile, history_host(store.clone(), remote.clone()), true).await;
        let (mirror, local) = mirror_store(0);
        sync(&viewer, &host.id, &remote, &mirror, &local).await;
        let mut viewer = Some(viewer);
        let (mut connects, mut subscribes, mut catchups, mut totals, mut without) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for _ in 0..5 {
            add_history(&store.lock().unwrap(), &remote, 20, &mut rng);
            let dropped = Instant::now();
            drop(viewer.take());
            tokio::time::sleep(FIRST_BACKOFF).await;
            let (peer, connect) = Peer::connect(&relay, &viewer_identity, &[&host_identity], None, true).await;
            let started = Instant::now();
            let reply = peer.call(&host.id, "subscribe", json!({"sessionIds": [remote]})).await.unwrap();
            subscribes.push(started.elapsed());
            let started = Instant::now();
            if reply["tasks"][0]["lastId"].as_i64().unwrap() > synced(&mirror, &local) {
                sync(&peer, &host.id, &remote, &mirror, &local).await;
            }
            catchups.push(started.elapsed());
            connects.push(connect);
            totals.push(dropped.elapsed());
            without.push(dropped.elapsed() - FIRST_BACKOFF);
            viewer = Some(Arc::new(peer));
        }
        table.add(format!("{} backoff before the first retry", profile.name), &[FIRST_BACKOFF], "socket.rs run(): delay starts at 1 s");
        table.add(format!("{} connect until presence", profile.name), &connects, "");
        table.add(format!("{} subscribe RPC", profile.name), &subscribes, "");
        table.add(format!("{} catch-up sync", profile.name), &catchups, "");
        table.add(format!("{} drop to caught up, excl. backoff", profile.name), &without, "");
        table.add(format!("{} drop to caught up, total", profile.name), &totals, "");
    }
    table.print();
    println!("\nHalf-open socket (no FIN): socket.rs pings every {PING_S} s and gives up after {SILENT_S} s silent, so a dead link is noticed after {SILENT_S}-{} s (computed from constants, not measured).", SILENT_S + PING_S);
}

// ---------------------------------------------------------------------------------------
// 8. A viewer on 3G: cold open, reconnect and thread opens, before (v0.3.49) and now

/// The viewer's 3G link: 400 kbit/s each way, 400 ms round trip to the relay. The host keeps
/// the WAN link.
const THREE_G: Link = Link { one_way: Duration::from_millis(200), down: Some(400e3 / 8.0), up: Some(400e3 / 8.0) };
use mirror::{OLDER_PAGE, PACKED_BUDGET, TAIL_BUDGET, TAIL_PAGE};
/// mobile/src/connect/client.ts `TAIL` and `TAIL_BUDGET`.
const PHONE_TAIL: i64 = 60;
const PHONE_TAIL_BUDGET: usize = 32 * 1024;

/// A request's params with `budget` set, when there is one.
fn budgeted(mut params: Value, budget: Option<usize>) -> Value {
    if let Some(budget) = budget {
        params["budget"] = json!(budget);
    }
    params
}

/// The 3G bench's viewers: v0.3.49 (plain frames, afterId from 0), the previous step (packed
/// frames, tail 30, pages of `PAGE_BUDGET`), and now (byte-capped tail, bigger packed pages).
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Before,
    Previous,
    Now,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Before => "before",
            Mode::Previous => "previous",
            Mode::Now => "now",
        }
    }

    /// (desktop tail, desktop afterId/older pages, phone tail) budgets.
    fn budgets(self) -> (Option<usize>, Option<usize>, Option<usize>) {
        match self {
            Mode::Now => (Some(TAIL_BUDGET), Some(PACKED_BUDGET), Some(PHONE_TAIL_BUDGET)),
            _ => (None, None, None),
        }
    }

    /// `PANDACODE_BENCH_MODES=previous,now` runs only those; all three by default.
    fn chosen() -> Vec<Mode> {
        let all = [Mode::Before, Mode::Previous, Mode::Now];
        match std::env::var("PANDACODE_BENCH_MODES") {
            Ok(list) => all.into_iter().filter(|mode| list.split(',').any(|name| name.trim() == mode.label())).collect(),
            Err(_) => all.to_vec(),
        }
    }
}

const VOCAB: &str = "a about above accept access account across action add after again agent ahead all allow already also always an and another answer any app apply approach are around array as ask async at attach auth await back background base be because been before begin behavior below better between binary both bound branch break browser buffer bug build but by cache call caller can cannot case catch cause change channel check child class clean clear client close code column command comment commit common compile complete config connect const context continue copy correct could count create current data database debug default define delete depend detail diff different directory does done down drop during each edge either else empty encode end enough entry error even event every example exist expect explicit export fail false fast feature fetch field file filter final find first fix flag focus follow for format found frame from full function get given global handle has have header here hold host how however if image implement import in index inside instead into issue it item its just keep key large last later layout leave length less let level library like limit line link list load local lock log long look loop main make many map match may memory merge message method might migration missing mode model module more most move must name need network never new next no node none not note nothing now null number object of off old on once one only open option or order other out output over own package page panel parse part pass path pattern pending per place plan point pool possible prefer present prevent previous print problem process project prompt property provide pull push query queue quick rather read ready real reason receive record reduce refactor reference relay release remote remove render replace reply report request require reset resolve response result return review right root route row rule run runtime safe same save scope screen search second section see select send separate server session set setting should show side signal simple since single size skip slow small so socket some source space split stack start state status step still stop storage store stream string struct style such support sure switch sync system table take target task test text than that the their them then there these they thing this those though thread through time timeout to token too tool top trace track tree true try turn type under unit until up update use user using value variable version via view wait want warning was watch way we what when where whether which while why will window with within without work worker would write wrong yet you";

fn pick<'a>(rng: &mut Rng, list: &[&'a str]) -> &'a str {
    list[(rng.next() % list.len() as u64) as usize]
}

fn between(rng: &mut Rng, low: usize, high: usize) -> usize {
    low + (rng.next() % (high - low) as u64) as usize
}

/// Realistic agent transcript text: a 400-word vocabulary, identifiers, paths, numbers and
/// hashes, so deflate sees what real threads give it rather than 32 repeated words.
struct Writer {
    rng: Rng,
    words: Vec<&'static str>,
}

impl Writer {
    fn word(&mut self) -> &'static str {
        pick(&mut self.rng, &self.words)
    }

    fn ident(&mut self) -> String {
        format!("{}_{}", self.word(), self.word())
    }

    fn path(&mut self) -> String {
        let ext = pick(&mut self.rng, &["rs", "ts", "tsx", "css", "md"]);
        format!("src/{}/{}_{}.{ext}", self.word(), self.word(), self.word())
    }

    fn hex(&mut self, len: usize) -> String {
        let mut out = String::new();
        while out.len() < len {
            out.push_str(&format!("{:016x}", self.rng.next()));
        }
        out.truncate(len);
        out
    }

    fn sentence(&mut self) -> String {
        let count = between(&mut self.rng, 6, 20);
        let mut words = Vec::new();
        for _ in 0..count {
            words.push(match self.rng.next() % 24 {
                0..=1 => format!("`{}`", self.ident()),
                2 => format!("`{}`", self.path()),
                3 => (self.rng.next() % 500).to_string(),
                _ => self.word().to_owned(),
            });
        }
        let mut text = words.join(" ");
        if let Some(first) = text.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        text.push('.');
        text
    }

    fn code_line(&mut self) -> String {
        let n = self.rng.next() % 1000;
        let ty = pick(&mut self.rng, &["String", "Value", "PathBuf", "Vec<u8>", "Store", "Session", "Message", "usize"]);
        match self.rng.next() % 10 {
            0 => format!("fn {}({}: &{ty}) -> Result<{ty}> {{", self.ident(), self.word()),
            1 => format!("    let {} = {}.{}(&{})?;", self.ident(), self.word(), self.ident(), self.word()),
            2 => format!("    if {}.is_empty() {{ return Err(\"{}\".into()); }}", self.word(), self.sentence()),
            3 => format!("    for {} in {}.iter().filter(|x| x.{} > {n}) {{", self.word(), self.ident(), self.word()),
            4 => format!("        {}.push({}::{}({n}));", self.ident(), self.word(), self.ident()),
            5 => format!("  const {} = await {}({}, {{ {}: {n} }});", self.ident(), self.ident(), self.word(), self.word()),
            6 => format!("    // {}", self.sentence()),
            7 => format!("const {}: usize = {n};", self.ident().to_uppercase()),
            8 => "    }".to_owned(),
            _ => format!("    {}.{}(\"{}\", {n})", self.word(), self.ident(), self.path()),
        }
    }

    fn code(&mut self, lines: usize) -> String {
        (0..lines).map(|_| self.code_line()).collect::<Vec<_>>().join("\n")
    }

    /// An assistant reply: paragraphs, lists, headings and code blocks.
    fn reply(&mut self, bytes: usize) -> String {
        let mut text = String::new();
        while text.len() < bytes {
            match self.rng.next() % 20 {
                0..=11 => text.push_str(&(0..between(&mut self.rng, 2, 5)).map(|_| self.sentence()).collect::<Vec<_>>().join(" ")),
                12..=15 => text.push_str(&(0..between(&mut self.rng, 3, 6)).map(|_| format!("- {}", self.sentence())).collect::<Vec<_>>().join("\n")),
                16 => text.push_str(&format!("## {}", self.sentence().trim_end_matches('.'))),
                _ => {
                    let lines = between(&mut self.rng, 5, 25);
                    text.push_str(&format!("```rust\n{}\n```", self.code(lines)));
                }
            }
            text.push_str("\n\n");
        }
        text
    }

    /// A tool call as PandaCode stores it: JSON with the tool, its input and its output.
    fn tool(&mut self, bytes: usize) -> String {
        let mut out = String::new();
        let kind = self.rng.next() % 5;
        let (tool, input) = match kind {
            0 => ("Bash", json!({"command": format!("cargo test -p {} {}", self.word(), self.ident())})),
            1 => ("Bash", json!({"command": "npm run build"})),
            2 => ("Read", json!({"file_path": self.path()})),
            3 => ("Grep", json!({"pattern": self.ident(), "path": "src"})),
            _ => ("Bash", json!({"command": "git log -p -3"})),
        };
        let mut line = 1;
        while out.len() < bytes {
            let next = match kind {
                0 => match self.rng.next() % 30 {
                    0 => format!("    Finished `test` profile [unoptimized + debuginfo] target(s) in {}.{:02}s", self.rng.next() % 90, self.rng.next() % 100),
                    1 => format!("thread '{}::{}' panicked at {}:{}:{}:\n{}", self.word(), self.ident(), self.path(), self.rng.next() % 900, self.rng.next() % 80, self.sentence()),
                    _ => format!("test {}::{}::{} ... {}", self.word(), self.word(), self.ident(), if self.rng.next().is_multiple_of(40) { "FAILED" } else { "ok" }),
                },
                1 => match self.rng.next() % 6 {
                    0 => format!("warning: unused variable: `{}`\n  --> {}:{}:{}", self.ident(), self.path(), self.rng.next() % 900, self.rng.next() % 80),
                    1 => format!("{} INFO {}: {} request_id={}", chrono::DateTime::from_timestamp(1_790_000_000 + (self.rng.next() % 100_000) as i64, 0).unwrap().to_rfc3339(), self.word(), self.sentence(), self.hex(16)),
                    _ => format!("   Compiling {}-{} v{}.{}.{}", self.word(), self.word(), self.rng.next() % 3, self.rng.next() % 40, self.rng.next() % 20),
                },
                2 => {
                    line += 1;
                    format!("{line:>6}\t{}", self.code_line())
                }
                3 => format!("{}:{}:{}", self.path(), self.rng.next() % 900, self.code_line().trim_start()),
                _ => match self.rng.next() % 12 {
                    0 => format!("commit {}\nAuthor: {} <{}@example.com>\n\n    {}", self.hex(40), self.word(), self.word(), self.sentence()),
                    1 => format!("diff --git a/{0} b/{0}\nindex {1}..{2} 100644", self.path(), self.hex(7), self.hex(7)),
                    2..=5 => format!("-{}", self.code_line()),
                    _ => format!("+{}", self.code_line()),
                },
            };
            out.push_str(&next);
            out.push('\n');
        }
        json!({"tool": tool, "input": input, "output": out}).to_string()
    }

    /// One turn: a prompt, tool calls with short notes between them, a final reply.
    fn turn(&mut self) -> Vec<(&'static str, String)> {
        let prompt = between(&mut self.rng, 150, 900);
        let mut turn = vec![("user", self.reply(prompt))];
        for _ in 0..between(&mut self.rng, 2, 8) {
            let note = between(&mut self.rng, 80, 400);
            turn.push(("assistant", self.sentence().chars().cycle().take(note).collect()));
            let size = match self.rng.next() % 20 {
                0 => between(&mut self.rng, 30_000, 90_000),
                1..=5 => between(&mut self.rng, 8_000, 30_000),
                _ => between(&mut self.rng, 500, 8_000),
            };
            turn.push(("tool", self.tool(size)));
        }
        let reply = between(&mut self.rng, 600, 4000);
        turn.push(("assistant", self.reply(reply)));
        turn
    }
}

fn writer(seed: u64) -> Writer {
    Writer { rng: Rng(seed | 1), words: VOCAB.split(' ').collect() }
}

/// Whole turns until the thread's task.messages JSON reaches about `target` bytes.
fn add_turns(store: &Store, session: &str, target: usize, writer: &mut Writer) {
    let mut total = 0;
    while total < target {
        for (role, content) in writer.turn() {
            // + the message's id, role, createdAt, attachments and separators.
            total += serde_json::to_string(&content).unwrap().len() + 170;
            store.message(session, role, &content).unwrap();
        }
    }
}

/// The thread's whole afterId read on the host: (task.messages JSON bytes, messages, packed bytes).
fn thread_size(store: &Store, session: &str) -> (usize, usize, usize) {
    let (mut after, mut json_bytes, mut count, mut packed) = (0, 0, 0, 0);
    loop {
        let page = host::messages_page(&store.db, session, after).unwrap();
        let text = page.to_string();
        json_bytes += text.len();
        packed += crypto::pack(text.as_bytes()).len();
        let messages = page["messages"].as_array().unwrap();
        count += messages.len();
        after = messages.last().and_then(|m| m["id"].as_i64()).unwrap_or(after);
        if page["hasMore"] != true {
            return (json_bytes, count, packed);
        }
    }
}

fn copied(store: &Store, local: &str) -> i64 {
    store.db.query_row("SELECT COUNT(*) FROM messages WHERE session_id=?1", [local], |r| r.get(0)).unwrap()
}

/// mirror.rs `oldest_copied`: (backfill base, oldest host id copied) while older pages remain.
fn oldest_copied(store: &Store, local: &str) -> Option<(i64, i64)> {
    let base: Option<i64> = store.db.query_row("SELECT remote_backfill_base FROM sessions WHERE id=?1", [local], |r| r.get(0)).unwrap();
    let oldest: Option<i64> = store.db.query_row("SELECT MIN(id) FROM messages WHERE session_id=?1 AND id>?2", rusqlite::params![local, base?], |r| r.get(0)).unwrap();
    oldest.map(|id| (base.unwrap(), id - base.unwrap()))
}

/// Elapsed time and the viewer's bytes at one moment of a run.
#[derive(Clone, Copy, Default)]
struct Point {
    at: Duration,
    down: usize,
    up: usize,
    parsed: usize,
}

struct Meter<'a> {
    relay: &'a Relay,
    viewer: String,
    started: Instant,
    base: (usize, usize),
}

impl<'a> Meter<'a> {
    fn start(relay: &'a Relay, viewer: &Identity) -> Self {
        Meter { relay, viewer: viewer.id.clone(), started: Instant::now(), base: relay.wire(&viewer.id) }
    }

    /// `parsed` is counted per peer; pass what the peers in this run have opened.
    fn mark(&self, parsed: usize) -> Point {
        let (down, up) = self.relay.wire(&self.viewer);
        Point { at: self.started.elapsed(), down: down - self.base.0, up: up - self.base.1, parsed }
    }
}

fn parsed(peer: &Peer) -> usize {
    peer.parsed.load(std::sync::atomic::Ordering::Relaxed)
}

/// v0.3.49 mirror.rs `sync` for a new mirror: afterId pages from 0, oldest first. The newest
/// messages show only with the last page.
async fn open_before(viewer: &Peer, host: &str, remote: &str, meter: &Meter<'_>, base: usize) -> (Point, Point, i64) {
    let (store, local) = mirror_store(0);
    sync(viewer, host, remote, &store, &local).await;
    let full = meter.mark(parsed(viewer) - base);
    (full, full, copied(&store, &local))
}

/// mirror.rs `sync` for a new mirror since newest-first paging: the newest page (tail 30), the
/// afterId catch-up after it, then `backfill`: beforeId pages of 200, newest first. `mode`
/// adds this step's budgets. `tail` is that page when it was already asked (with `subscribe`).
async fn open_now(viewer: &Peer, host: &str, remote: &str, meter: &Meter<'_>, base: usize, mode: Mode, tail: Option<Value>) -> (Point, Point, i64) {
    let (tail_budget, page_budget, _) = mode.budgets();
    let (store, local) = mirror_store(0);
    let tail = match tail {
        Some(tail) => tail,
        None => viewer.call(host, "task.messages", tail_params(remote, tail_budget)).await.unwrap(),
    };
    assert!(mirror::store_tail(&store, &local, &tail).unwrap());
    let visible = meter.mark(parsed(viewer) - base);
    // The tail's newest message, when the host cut it to fit (`cut: true`): (local id, host id).
    let cut = tail["messages"].as_array().and_then(|messages| messages.last()).filter(|message| message["cut"] == true).map(|message| {
        (store.db.query_row("SELECT MAX(id) FROM messages WHERE session_id=?1", [&local], |r| r.get::<_, i64>(0)).unwrap(), message["id"].as_i64().unwrap())
    });
    sync_with(viewer, host, remote, &store, &local, page_budget).await;
    // mirror.rs `uncut`: that message is fetched whole after the catch-up.
    if let Some((id, host_id)) = cut {
        let page = viewer.call(host, "task.messages", budgeted(json!({"sessionId": remote, "afterId": host_id - 1, "limit": 1}), page_budget)).await.unwrap();
        mirror::replace_cut(&store, &local, (id, host_id), &page).unwrap();
    }
    while let Some(oldest) = oldest_copied(&store, &local) {
        let page = viewer.call(host, "task.messages", budgeted(json!({"sessionId": remote, "beforeId": oldest.1, "limit": OLDER_PAGE}), page_budget)).await.unwrap();
        if !mirror::store_older(&store, &local, oldest, &page).unwrap() {
            break;
        }
    }
    (visible, meter.mark(parsed(viewer) - base), copied(&store, &local))
}

fn tail_params(remote: &str, budget: Option<usize>) -> Value {
    budgeted(json!({"sessionId": remote, "tail": true, "limit": TAIL_PAGE}), budget)
}

/// The phone's first open (client.ts `loadMessages` with nothing cached): one tail page of 60.
async fn open_phone(viewer: &Peer, host: &str, remote: &str, meter: &Meter<'_>, base: usize, mode: Mode) -> Point {
    let page = viewer.call(host, "task.messages", budgeted(json!({"sessionId": remote, "tail": true, "limit": PHONE_TAIL}), mode.budgets().2)).await.unwrap();
    assert!(!page["messages"].as_array().unwrap().is_empty());
    meter.mark(parsed(viewer) - base)
}

struct ThreeG {
    relay: Relay,
    host_identity: Identity,
    viewer_identity: Identity,
    host: Peer,
}

async fn three_g_relay(handler: Handler) -> ThreeG {
    let (host_identity, viewer_identity) = (Identity::new(), Identity::new());
    let relay = start_relay_with(WAN, &[&host_identity, &viewer_identity], &[(&viewer_identity, THREE_G)]).await;
    let (host, _) = Peer::connect(&relay, &host_identity, &[&viewer_identity], Some(handler), true).await;
    ThreeG { relay, host_identity, viewer_identity, host }
}

impl ThreeG {
    async fn viewer(&self, z: bool) -> Peer {
        let (mut peer, _) = Peer::connect(&self.relay, &self.viewer_identity, &[&self.host_identity], None, true).await;
        peer.z = z;
        peer
    }
}

/// Median of each field over the runs.
#[derive(Default)]
struct Runs {
    visible: Vec<Point>,
    full: Vec<Point>,
}

impl Runs {
    fn push(&mut self, visible: Point, full: Option<Point>) {
        self.visible.push(visible);
        self.full.extend(full);
    }

    fn median(points: &[Point]) -> Option<Point> {
        if points.is_empty() {
            return None;
        }
        let mid = |f: &dyn Fn(&Point) -> usize| {
            let mut v: Vec<usize> = points.iter().map(f).collect();
            v.sort();
            v[v.len() / 2]
        };
        let at = median(&points.iter().map(|p| p.at).collect::<Vec<_>>());
        Some(Point { at, down: mid(&|p| p.down), up: mid(&|p| p.up), parsed: mid(&|p| p.parsed) })
    }
}

fn runs() -> usize {
    std::env::var("PANDACODE_BENCH_RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(3)
}

struct Summary(Vec<String>);

impl Summary {
    fn add(&mut self, case: &str, target: &str, runs: &Runs) {
        let cell = |p: Option<Point>| p.map_or("-".to_owned(), |p| format!("{:.2} s", p.at.as_secs_f64()));
        let bytes = |p: Option<Point>| p.map_or("-".to_owned(), |p| format!("{} / {} / {}", size(p.down), size(p.up), size(p.parsed)));
        let (visible, full) = (Runs::median(&runs.visible), Runs::median(&runs.full));
        let samples: Vec<String> = runs.visible.iter().map(|p| format!("{:.2}", p.at.as_secs_f64())).collect();
        self.0.push(format!("| {case} | {target} | {} | {} | {} | {} | {} |", cell(visible), cell(full), bytes(visible), bytes(full), samples.join(", ")));
    }

    fn print(&self, title: &str) {
        println!("\n### {title}\n\n| case | target | newest visible | full history | bytes to newest (down / up / parsed) | bytes to full (down / up / parsed) | runs, newest s |\n|---|---|---:|---:|---|---|---|");
        for row in &self.0 {
            println!("{row}");
        }
    }
}

/// Builds threads A (5.4 MB), B (5.2 MB) and C (3.6 MB) of task.messages JSON on one host store.
fn three_g_threads() -> (Arc<Mutex<Store>>, Vec<(&'static str, String)>) {
    let (store, a) = host_store();
    let project = store.projects().unwrap()[0].id.clone();
    let mut threads = vec![("A", a)];
    threads.push(("B", store.create_session(&project, "claude", "sonnet", "full").unwrap().id));
    threads.push(("C", store.create_session(&project, "claude", "sonnet", "full").unwrap().id));
    let mut text = writer(0x3a);
    for ((name, session), target) in threads.iter().zip([5.4, 5.2, 3.6]) {
        add_turns(&store, session, (target * 1e6) as usize, &mut text);
        let (json_bytes, count, packed) = thread_size(&store, session);
        let tail = host::messages_page_with(&store.db, session, host::MessagePaging::Tail { limit: TAIL_PAGE }).unwrap().to_string();
        let phone = host::messages_page_with(&store.db, session, host::MessagePaging::Tail { limit: PHONE_TAIL }).unwrap().to_string();
        let capped = host::messages_page_fit(&store.db, session, host::MessagePaging::Tail { limit: TAIL_PAGE }, TAIL_BUDGET).unwrap();
        let packed_page = host::messages_page_fit(&store.db, session, host::MessagePaging::Tail { limit: OLDER_PAGE }, PACKED_BUDGET).unwrap();
        println!(
            "thread {name}: tail {TAIL_PAGE} in {}: {} msgs, {} JSON -> {} deflated; a {} packed page: {} msgs, {} JSON -> {} deflated",
            size(TAIL_BUDGET),
            capped["messages"].as_array().unwrap().len(),
            size(capped.to_string().len()),
            size(crypto::pack(capped.to_string().as_bytes()).len()),
            size(PACKED_BUDGET),
            packed_page["messages"].as_array().unwrap().len(),
            size(packed_page.to_string().len()),
            size(crypto::pack(packed_page.to_string().as_bytes()).len()),
        );
        println!(
            "thread {name}: {count} messages, task.messages JSON {:.2} MB, deflated {:.2} MB ({:.1}x); tail {TAIL_PAGE}: {} JSON -> {} deflated; tail {PHONE_TAIL}: {} -> {}",
            json_bytes as f64 / 1e6,
            packed as f64 / 1e6,
            json_bytes as f64 / packed as f64,
            size(tail.len()),
            size(crypto::pack(tail.as_bytes()).len()),
            size(phone.len()),
            size(crypto::pack(phone.as_bytes()).len()),
        );
    }
    (Arc::new(Mutex::new(store)), threads)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn three_g() {
    let n = runs();
    println!("\n3G viewer: 400 kbit/s down and up, 400 ms RTT to the relay; host on the WAN link (20 ms, 50 Mbit/s). Median of {n} runs.");
    let (store, threads) = three_g_threads();
    let a = threads[0].1.clone();
    let handler = history_host(store.clone(), a.clone());
    let expected: Vec<i64> = threads.iter().map(|(_, session)| thread_size(&store.lock().unwrap(), session).1 as i64).collect();
    let mut summary = Summary(Vec::new());

    // 1. Cold connect (TCP + TLS 1.3 + WS upgrade, presence), subscribe, open thread A.
    for mode in Mode::chosen() {
        let z = mode != Mode::Before;
        let mut desktop = Runs::default();
        let mut phone = Runs::default();
        for _ in 0..n {
            let net = three_g_relay(handler.clone()).await;
            let meter = Meter::start(&net.relay, &net.viewer_identity);
            let viewer = net.viewer(z).await;
            // Now: a mirror with nothing copied asks its tail right behind subscribe (mirror.rs `pipelined`).
            let tail = if mode == Mode::Now {
                let subscribe = viewer.request(&net.host.id, "subscribe", json!({"sessionIds": [a]}));
                let tail = viewer.request(&net.host.id, "task.messages", tail_params(&a, mode.budgets().0));
                wait(subscribe).await.unwrap();
                Some(wait(tail).await.unwrap())
            } else {
                viewer.call(&net.host.id, "subscribe", json!({"sessionIds": [a]})).await.unwrap();
                None
            };
            let (visible, full, count) = if z { open_now(&viewer, &net.host.id, &a, &meter, 0, mode, tail).await } else { open_before(&viewer, &net.host.id, &a, &meter, 0).await };
            assert_eq!(count, expected[0], "the whole thread was copied");
            desktop.push(visible, Some(full));
            drop(viewer);
            let net = three_g_relay(handler.clone()).await;
            let meter = Meter::start(&net.relay, &net.viewer_identity);
            let viewer = net.viewer(z).await;
            phone.push(open_phone(&viewer, &net.host.id, &a, &meter, 0, mode).await, None);
        }
        let label = mode.label();
        summary.add(&format!("1. desktop cold connect + open A, {label}"), "3.6 s", &desktop);
        summary.add(&format!("1. phone cold connect + open A (tail {PHONE_TAIL}), {label}"), "3.6 s / 490 KB parsed", &phone);
    }

    // 2. Reconnect: drop the socket, back off, connect, subscribe, copy 20 new messages. Now:
    // no backoff, and the afterId page leaves right behind subscribe (mirror.rs `follow_host`
    // on the socket's first presence; client.ts `earlyCopies` on the phone).
    let (reconnect_store, r) = host_store();
    let mut text = writer(0x51);
    add_turns(&reconnect_store, &r, 300_000, &mut text);
    let from: i64 = reconnect_store.db.query_row("SELECT MAX(id) FROM messages WHERE session_id=?1", [&r], |row| row.get(0)).unwrap();
    // The next 20 messages of the transcript: prompt, notes, tool calls and replies.
    for (role, content) in std::iter::repeat_with(|| text.turn()).flatten().take(20) {
        reconnect_store.message(&r, role, &content).unwrap();
    }
    let reconnect_store = Arc::new(Mutex::new(reconnect_store));
    let reconnect_handler = history_host(reconnect_store.clone(), r.clone());
    for mode in Mode::chosen() {
        let z = mode != Mode::Before;
        let (mut runs_without, mut runs_total) = (Runs::default(), Runs::default());
        for _ in 0..n {
            let net = three_g_relay(reconnect_handler.clone()).await;
            let viewer = net.viewer(z).await;
            let (mirror, local) = mirror_store(from);
            let meter = Meter::start(&net.relay, &net.viewer_identity);
            drop(viewer);
            let now = mode == Mode::Now;
            tokio::time::sleep(if now { Duration::ZERO } else { FIRST_BACKOFF }).await;
            let resumed = Instant::now();
            let viewer = net.viewer(z).await;
            let reply = if now {
                let after = synced(&mirror, &local);
                let subscribe = viewer.request(&net.host.id, "subscribe", json!({"sessionIds": [r]}));
                let early = viewer.request(&net.host.id, "task.messages", budgeted(json!({"sessionId": r, "afterId": after}), mode.budgets().1));
                let (reply, page) = (wait(subscribe).await.unwrap(), wait(early).await.unwrap());
                mirror::store_page(&mirror, &local, after, &page).unwrap();
                reply
            } else {
                viewer.call(&net.host.id, "subscribe", json!({"sessionIds": [r]})).await.unwrap()
            };
            if reply["tasks"][0]["lastId"].as_i64().unwrap() > synced(&mirror, &local) {
                sync_with(&viewer, &net.host.id, &r, &mirror, &local, mode.budgets().1).await;
            }
            assert_eq!(copied(&mirror, &local), 20);
            let total = meter.mark(parsed(&viewer));
            runs_total.push(total, None);
            runs_without.push(Point { at: resumed.elapsed(), ..total }, None);
        }
        let label = mode.label();
        summary.add(&format!("2. reconnect, 20 new msgs, excl. backoff, {label}"), "1.3 s", &runs_without);
        summary.add(&format!("2. reconnect, 20 new msgs, incl. backoff (1 s before, none now), {label}"), "1.3 s", &runs_total);
    }

    // 3. Open A, B and C on a connected viewer.
    for (index, ((name, session), target)) in threads.iter().zip(["2.3 s", "4.5 s", "1.6 s"]).enumerate() {
        for mode in Mode::chosen() {
            let z = mode != Mode::Before;
            let mut runs = Runs::default();
            for _ in 0..n {
                let net = three_g_relay(handler.clone()).await;
                let viewer = net.viewer(z).await;
                let meter = Meter::start(&net.relay, &net.viewer_identity);
                let base = parsed(&viewer);
                let (visible, full, count) = if z { open_now(&viewer, &net.host.id, session, &meter, base, mode, None).await } else { open_before(&viewer, &net.host.id, session, &meter, base).await };
                assert_eq!(count, expected[index], "the whole thread was copied");
                runs.push(visible, Some(full));
            }
            summary.add(&format!("3. open thread {name}, {}", mode.label()), target, &runs);
        }
    }
    summary.print("3G viewer: before (v0.3.49: plain frames, afterId from 0), previous (packed frames, newest page first), now (byte-capped first page, bigger packed pages)");
}
