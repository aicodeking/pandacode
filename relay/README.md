# PandaCode Connect relay

A Cloudflare Worker with one SQLite-backed Durable Object per account. It signs devices in with
GitHub, keeps the device list, and forwards end-to-end encrypted frames between an account's
devices. It stores no task content. The contract is in [docs/remote-access.md](../docs/remote-access.md).

## Deploy

1. Create a GitHub OAuth App (Settings → Developer settings → OAuth Apps) and tick **Enable Device Flow**.
   Generate a client secret too: the relay uses it only to check that a sign-in token was issued to this app (`POST /applications/{client_id}/token`). The desktop app never sees it. The client ID also goes into the desktop build as `PANDACODE_GITHUB_CLIENT_ID`.
2. From this folder:
   ```sh
   npm install
   openssl rand -base64 48 | npx wrangler secret put SESSION_SECRET
   npx wrangler secret put GITHUB_CLIENT_ID
   npx wrangler secret put GITHUB_CLIENT_SECRET
   npx wrangler deploy
   ```
   Each `secret put` takes the secret's name and asks for its value (paste the OAuth App's client ID,
   then its client secret). Run them one line at a time.
   The deploy creates the `Account` Durable Object (SQLite migration `v1`) and the `AUTH_LIMITER` (10/min per IP) `ACCOUNT_LIMITER` (30/min per account) and `GLOBAL_AUTH_LIMITER` (300/min across all sign-ins, checked after the per-IP one) rate-limit bindings.
3. Build the desktop app with `PANDACODE_RELAY_URL` set to the Worker URL (or set it as an environment variable at run time).

Rotating `SESSION_SECRET` signs everyone out. `SESSION_SECRET` must be at least 32 characters; with it missing or shorter (or the GitHub ID/secret missing, for sign-in) every request gets a generic `500 server error`.

Hardening notes:
- Sign-in bodies are read through a streaming cap of 256 KiB (`src/body.ts`), so chunked uploads get 413 too.
- Tokens carry `gen`, a random value stored on the device row when it is first registered. The Durable Object rejects a token whose `gen` differs from the row's, so a revoke followed by a re-register in the same second kills old tokens. A plain re-sign-in of a still-registered device keeps its `gen` (its other tokens stay valid; same device, same key). Tokens without `gen` (issued before schema 2) fall back to the `iat >= registered_at` check; `/v1/token` upgrades them. Schema 2 adds `devices.gen` (existing rows get 0).
- A rate-limited WebSocket frame over 4 KiB is answered `rate limit exceeded` without parsing it.
- **Push** (`src/push.ts`): a signed-in phone can register a device push token with
  `POST /v1/push/devices` (`{ platform: "ios" | "android", token }`; one device keeps up to
  3 per platform). A host with remote control on can send a `{ kind: "notify", body: { kind:
  "waiting" | "finished", count } }` frame on its socket; the object coalesces bursts (30 s
  window, halved when the waiting count grows) and forwards the notice to every registered
  token via APNs/FCM. Payloads carry counts and a deep link, never task text. The bridge is
  env-gated: with none of `APNS_KEY`/`APNS_KEY_ID`/`APNS_TEAM_ID`/`APNS_TOPIC` (iOS, the .p8
  provider key) or `FCM_SERVICE_ACCOUNT`/`FCM_PROJECT_ID` (Android) set, registrations are
  stored and notify frames answered, but nothing is sent.

## Behaviour

- `GET /v1/connect?host=0|1` opens the socket and sets the host flag and `last_seen` in one write, then broadcasts presence once. A `{kind:"host"}` frame still works; repeating the stored value writes and broadcasts nothing.
- `POST /v1/token` (Bearer relay token) returns `{ token }`: a fresh 30-day token for the same account and device, `iat` = now. It passes the same checks as `/v1/devices` (signature and expiry, `ACCOUNT_LIMITER`, device still registered, `iat` not before registration), so a revoked device gets 401 and cannot refresh. Other failures are the usual 401/429 JSON errors; other methods get 405.
- Frames are `{ to, body, ref? }` (`ref`: opaque, at most 64 chars). When a frame can't go out, the sender gets `{ kind: "undeliverable", to, ref?, reason: "offline" | "rate" }` with `ref` echoed. Malformed frames get `{ kind: "error", error }`.
- Presence is `{ kind: "presence", devices: [{ id, name, platform, publicKey, host, online, lastSeen }] }`, the full registered list, the same shape as `GET /v1/devices`.
- Clients send `ping` every 30 s (answered by the runtime without waking the object). A socket is online only while its last ping, or its join before the first ping, is under 75 s old; stale sockets are closed (code 4002) when found and presence is broadcast.
- A reconnect keeps the device's rate bucket (20/s, burst 100), seeded from the old socket before it closes.
- The schema migrates once, gated on `PRAGMA user_version`.

## Self-hosted relay (PandaOS)

`selfhost/` is the same relay for one account, as a plain Node 22 server: a PandaOS server runs it, and
PandaCode's **Connect to PandaOS** pairs with it in the browser instead of signing in with GitHub. It
speaks the [Behaviour](#behaviour) contract above (register, connect, presence, forwarding,
undeliverable, revoke → 4001, `/v1/token`, reaping at 75 s, push) with three differences for a
server's single account: `DELETE /v1/account` is refused (403; the admin socket's `delete-account`
deletes it), `DELETE /v1/devices/:id` with a device token removes only that device itself (403 for
any other; the admin's `revoke` removes others), and a device id that is already registered signs in
again through the code and pairing routes only with a [device-key proof](#device-key-proof). It reuses `src/token.ts`,
`frames.ts`, `policy.ts`, `bucket.ts`, `validate.ts`, `limits.ts`, `body.ts` and `push.ts` as they are.
Its only runtime dependency is `ws`, bundled in.

It also applies per-recipient backpressure: a forwarded frame is not queued on a socket that already
holds 4 MiB unsent (`MAX_RECIPIENT_BUFFERED_BYTES`, 16 full-size frames: the peer is not reading, or its
link is slower than the sender). The sender gets `{ kind: "undeliverable", reason: "rate" }` with its
`ref`, which clients already treat as "slow down", and delivery resumes once that socket drains.

```sh
npm ci
npm run build:selfhost        # -> selfhost/dist/pandaos-relay.mjs (also a release asset, with .sha256)
npm run test:selfhost         # builds, then black-box tests against a running server
node selfhost/dist/pandaos-relay.mjs --state-dir /var/lib/pandaos-relay --name "my-box"
sudo node selfhost/dist/pandaos-relay.mjs pending                 # waiting requests and their ids
sudo node selfhost/dist/pandaos-relay.mjs approve-code <request-id> # PandaOS ships this as `sudo panda-connect approve-code`
```

| Flag | Environment | Default |
|---|---|---|
| `--listen host:port` | `PANDAOS_RELAY_LISTEN` | `127.0.0.1:8790` |
| `--state-dir dir` | `PANDAOS_RELAY_STATE_DIR` | `/var/lib/pandaos-relay` (created `0700`) |
| `--admin-socket path` | `PANDAOS_RELAY_ADMIN_SOCKET` | `<state-dir>/admin.sock` (mode `0600`) |
| `--public-host name[:port]` (repeatable) | `PANDAOS_RELAY_PUBLIC_HOSTS` (comma separated) | none; `localhost`, `127.0.0.1`, `[::1]` are always accepted |
| `--name name` | `PANDAOS_RELAY_NAME` | the hostname |
| `--tls-cert file --tls-key file` | `PANDAOS_RELAY_TLS_CERT`, `PANDAOS_RELAY_TLS_KEY` | plain HTTP |
| `--tunnel-socket path` | `PANDAOS_RELAY_TUNNEL_SOCKET` | none; Unix socket (mode `0660`) for SSH tunnels |
| `--tunnel-group group` | `PANDAOS_RELAY_TUNNEL_GROUP` | the relay user's group; name or gid, owns the tunnel socket, the id file and the secret file |
| `--proxy-socket path` | `PANDAOS_RELAY_PROXY_SOCKET` | none; Unix socket (mode `0660`) for a reverse proxy, the only listener that trusts `X-Forwarded-For` |
| `--proxy-group group` | `PANDAOS_RELAY_PROXY_GROUP` | the relay user's group; e.g. `caddy` |
| `--host-socket path` | `PANDAOS_RELAY_HOST_SOCKET` | none; Unix socket (mode `0660`) for the server's own PandaCode host. PandaOS: `/run/panda-relay/host.sock` |
| `--host-group group` | `PANDAOS_RELAY_HOST_GROUP` | the relay user's group; the PandaCode host's group, owns the host socket |
| `--id-file path` | `PANDAOS_RELAY_ID_FILE` | none; the relay id plus a newline, written at startup (mode `0640`, `--tunnel-group`) |
| `--secret-file path` | `PANDAOS_RELAY_SECRET_FILE` | none (needs `--tunnel-socket`); the connect secret (43 base64url characters, 256 bits) plus a newline, written at startup and rewritten by `rotate-connect-secret` (mode `0640`, `--tunnel-group`). Without it, tunnel approval needs a code too |

Push uses the same optional `APNS_*` / `FCM_*` variables as the Worker.

**Reaching it.** Three listeners share the routes below; each has its own trust rules.

| Listener | Who uses it | Client address | `X-Forwarded-Proto` | `Host` accepted | Approval |
|---|---|---|---|---|---|
| `--listen` (TCP) | the local headless host, `--tls-cert` HTTPS, old `ssh -L 8790:127.0.0.1:8790` | the TCP peer; `X-Forwarded-For` is ignored | ignored (`https` only with `--tls-cert`) | loopback names, `--public-host` | pairing code (bound, or unbound `pair` for compatibility) |
| `--tunnel-socket` | `ssh -L 54321:/run/panda-relay/tunnel.sock server`, then `http://127.0.0.1:54321` | one shared `ssh-tunnel` peer; nothing forwarded is trusted | ignored (always `http`) | `localhost`, `127.0.0.1`, `[::1]`, any port | **no code** for requests started here with the connect secret (whoever holds the secret, a person or a script, can approve); otherwise only a code bound to the request (`approve-code`) |
| `--proxy-socket` | Caddy: `relay.example.com { reverse_proxy unix//run/panda-relay/proxy.sock }` plus `--public-host relay.example.com` | rightmost `X-Forwarded-For` entry (else a shared `proxy` peer) | trusted | loopback names, `--public-host` | pairing code (bound, or unbound `pair` for compatibility) |
| `--host-socket` | the server's own PandaCode host (`PANDACODE_RELAY_SOCKET=/run/panda-relay/host.sock`) | n/a (no pairing) | n/a | loopback names | none: pairing routes answer 404 here; the only listener serving `POST /v1/relay/attest` |

**Host socket.** The server's own host talks to its relay only through `--host-socket`, never the TCP
port: if the relay is down, any local user could bind that port, pose as the relay, take the host's
token and list a device with a `hostGrant` offer. The socket lives in the relay's own runtime directory
(`/run/panda-relay`, not writable by other users), and before the host applies any offer it asks
`POST /v1/relay/attest` there (bearer: its device token, body `{"nonce": <32 random bytes, base64url>}`)
and checks the answer `{"proof"}` = the device-key proof below with binding `host-attest:<nonce>`,
computed by the relay with its private key, against the `proofKey` it recorded at enrollment
(`sign-in-host` prints it as `relay: {id, proofKey}`). Any other relay key, a missing proof or a TCP
connection: no offer counts (`selfhost/host-attest.ts`; PandaCode: `src-tauri/src/remote/attest.rs`).

The tunnel socket is the SSH path, but reaching it is not enough to skip the code: while the browser
approves, the client keeps a loopback TCP port open to it (PandaCode on macOS and Linux: `ssh` forwards
a private Unix socket, and PandaCode proxies a `127.0.0.1` port to it only while a pairing waits; on
Windows `ssh` forwards a TCP port itself), and any user of that machine can open that port. So a request is codeless only when it was **started on the tunnel socket with a proof of the connect
secret**, which only users in `--tunnel-group` can read over SSH from `--secret-file`. The secret itself
is never sent (`selfhost/connect-proof.ts`): the client gets a nonce from `POST /v1/pair/nonce`
(tunnel only, else 404; `{ nonce, expiresIn: 60 }`, `Cache-Control: no-store`) and sends
`POST /v1/pair/start` `secretProof: { nonce, mac }` with
`mac = base64url(HMAC-SHA256(key = secret, "pandaos-relay connect-secret v1|<nonce>|<challenge>"))`,
bound to that request's PKCE `challenge`. The relay recomputes it and compares in constant time. Nonces
are stateless (issue time, 16 random bytes and a tag under the session secret), so issuing them stores
nothing and is not rate limited; each works once, within 60 s (only spent nonces are remembered, at most
4096 at once). A request remembers that it was proven (`via`, `codeless`), and only the tunnel page
approves it without a code. A request started on TCP or the proxy, or on the tunnel without a proof,
needs a code on every page. On the tunnel a wrong proof gets 403 `the relay connect secret does not
match`, a stale nonce 403 `the connect nonce expired or was already used; ask for a new one`, and a
plain `secret` field 400 (clients from before challenge-response). The
secret is random and stored on its own in `state.json` (`connectSecret`, added on first start of an older
state file), so it is stable across restarts, never served, and independent of the session secret:
`rotate-connect-secret` replaces it (and rewrites `--secret-file`) without signing any device out. The tunnel page keeps every other browser check (CSRF token bound to the request *and* the
listener, `Origin`, `Sec-Fetch-Site`, `SameSite=Strict` cookie, `Host` allowlist), so a web page the
user visits cannot approve through their open tunnel. The page shows where a request came from
(`SSH tunnel` or the client address). The proxy socket is the only place
`X-Forwarded-For` counts, so give it to the proxy's group (`--proxy-group caddy`) and nobody else; a
proxy pointed at the TCP port is not supported for browser approval: `X-Forwarded-Proto` is ignored
there (any local user can reach that port), so an `https://` page fails the `Origin` check, and every
client would share the loopback peer's rate limits.
PandaOS uses `/run/panda-relay/` (`tunnel.sock`, `proxy.sock`, `relay-id`, `relay-secret`; the PandaCode client's
default) and runs the relay with `--tunnel-group panda-connect --proxy-group panda-relay-proxy`; with
`publicHost` set it adds Caddy's user to `panda-relay-proxy`, so Caddy can open `proxy.sock`.
The proxy must pass the original `Host`. Rate-limit and failure keys are namespaced by listener, so a
forwarded `127.0.0.1` is never the local host.

**State.** `state.json` (`0600`, rewritten atomically: temp file, fsync, rename) holds the relay id,
the session secret (generated at first start; deleting the file signs every device out), the connect
secret, devices and push tokens. Pairing requests and codes are kept only in memory, so a restart drops them.

**Device names.** A device name or platform (1-64 / 1-32 characters) may not hold C0 or C1 control
characters (U+0000-U+001F, U+007F-U+009F) or the bidi/format controls that reorder or hide text
(U+061C, U+200E, U+200F, U+202A-U+202E, U+2066-U+2069): `src/validate.ts` refuses them with 400, for
the Worker too. The admin commands' text output (`pending`, `approve-code`, `devices`, errors) also
prints any such character as a visible `\u{XXXX}`, so a name stored before this check cannot
disguise itself there; `--json` prints the stored values as JSON.

**Admin socket** (one JSON line in, one out; `pandaos-relay <command>` is the client):
`approve-code <request-id|device-id>` (`{"cmd":"approve-code","id":…}`) mints a pairing code **bound to
one waiting request** and answers with that request (`requestId`, device name, platform, id, key
`fingerprint`, where it came from), so the admin sees what the code will approve; it approves only that
request, on any listener (a device id with several waiting requests is refused: give the request id).
`pair` mints an **unbound** code, kept for compatibility: it approves whichever request it is typed
into, and only on the code page off the SSH tunnel (the TLS listener, or the TCP/proxy listener behind a
TLS proxy); the tunnel page refuses it without using it up or counting it as a wrong code. Prefer
`approve-code`. `enroll-host` mints a headless host code, `sign-in-host
<device-json>` (`{"cmd":"sign-in-host","device":{id,name,platform,publicKey}}`) signs the server's own
host in directly and prints `{ token, account, relay: { id, proofKey } }` (what `POST /v1/auth/code` returns, plus the relay's identity for the host to record; `{ ok: false,
status: 409 }` for an id known under another key). It records the id it signed in as the server's host
(state.json `hostId`) and signs a **registered** id in again only when it is that recorded host or the
device JSON carries `proof` (binding `sign-in-host`, see "Device-key proof"); any other registered id
gets `409 device is already registered and is not this server's host…`, so a task that can choose the
device JSON (one running as the agent user, say) cannot plant a paired laptop's public id and key and
take a token for it. Revoking the recorded host (or `delete-account`) clears the record. A relay state
from before this record has none: a host already registered there re-enrolls once after
`sudo panda-connect revoke <id>`. Then `devices`, `pending`
(each waiting request with its `requestId`, device, where it came from, whether it is codeless and
when it expires), `deny <request-id|device-id>` and `clear` (deny one or every waiting request; the
slot frees at once and polling gets `410`; `deny` also withdraws a matching request already approved,
codeless, with a code or by root with a host grant, whose token PandaCode has not collected yet:
`withdrawn` in the reply, "Withdrew 1 approved request waiting for collection" from the CLI),
`revoke <id>` (closes the device's socket with 4001, and withdraws an approved request for that id not
collected yet the same way, so a device approved by mistake never signs in; `revoked: false` when only
such a request matched),
`delete-account` (removes every device and push token, sockets close with 4001: the only way to delete
the account, since device tokens cannot),
`rotate-connect-secret` (a new random connect secret, `--secret-file` rewritten with the same mode and
group; the old secret is refused from then on, waiting requests it made codeless are denied, and
requests already approved but not yet signed in are dropped when codeless or carrying a host grant
(root's `approve --grant control`, with a code or not), so their poll gets `410`
"denied" instead of a token; the reply counts both (`deniedRequests`, `droppedApproved`) and the CLI
prints them; devices, tokens and other requests stay).

### Pairing contract

PandaCode polls; the server never redirects back to it.

1. `GET /v1/relay` → `{ kind: "pandaos-relay", name, version, id, fingerprint }`. `id` is the stable
   relay id (`relayId` in `state.json`, 32 lower-case hex characters; the account id is `local:<id>`;
   `--id-file` writes the same value as an informational label; it is public and authenticates
   nothing). `fingerprint` is SHA-256 of the ASCII `id`, first 16 bytes, upper-case hex in groups of
   4: a short **identifier label**, shown on the approval page as "Relay ID" to tell relays apart. The
   id is public, so the label authenticates nothing; only TLS (the https certificate) or the SSH host
   key proves which server answered. (The field keeps its name for compatibility.)
2. `POST /v1/pair/start` `{ device: { id, name, platform, publicKey }, challenge, secretProof? }`, where
   `challenge` is `base64url(SHA-256(verifier))`, `verifier` is 43-128 URL-safe characters kept by the
   app, and `secretProof` is the connect-secret proof (tunnel socket only, see above) →
   `{ requestId, expiresIn: 600, codeless, connectPath, confirmation? }`. A codeless request also gets
   `confirmation` (`ABC-DEF`, 30 bits of Crockford base32), returned to the starter only: PandaCode
   shows it in its dialog and the codeless page approves only with it typed in. Each listener has its own pool of at most 20
   live requests (tunnel requests started with a connect-secret proof have a separate pool of 20, so local
   users on the tunnel's TCP forward cannot fill it), and each client key (listener + address, IPv6
   grouped by /64) at most 3, and each network (an IPv6 /48 or an IPv4 /24) at most 6 (the tunnel, one
   shared peer, only the pool cap); 429 beyond. When a pool is full, a start from a network holding fewer
   requests than the one holding the most evicts that network's oldest pending request (never a codeless
   one; its polls then get `410 pairing request expired`), so a flood from a few addresses or /64s cannot
   lock a fresh client out for 10 minutes. Denied, failed and cancelled requests free their slot at once;
   expired ones are dropped. A new start for a device id the same client already has waiting in the same
   pool replaces that request (a secretless tunnel start never replaces a codeless one). A device id
   already registered with another key gets 409 `device key changed`; one registered with this key gets
   409 `device is already registered; to connect it again, revoke it first on the server: sudo
   panda-connect revoke <id>` unless the body carries a valid `proof` (see below). Approving and
   polling check again, for an id registered after the request started.
3. The app opens `GET /connect?request=<requestId>` in the browser. The page shows the device name,
   platform and key fingerprint (SHA-256 of the 32 raw key bytes, first 16 bytes, upper-case hex in
   groups of 4), where the request came from and the relay ID label, and asks for the code from
   `sudo panda-connect approve <requestId> --grant control`, the exact command with this request's id
   and the grant it applies spelled out (`--grant full` lets the device start tasks). A codeless
   request on the tunnel page needs no code but the confirmation. Its wrong answers count per page session
   (the CSRF cookie): five lock that session ("Too many wrong answers"; a reload opens a new one), never the
   request, so whoever learns the request id from the URL cannot end it for the person approving; guesses stay
   bounded by the page lane's budget (below). Its note says that whoever holds the connect secret can still start requests of
   their own. **No page binds a host grant**: any connect user (or a process running as one) can read the
   secret, start a codeless request and type its confirmation, so a grant on the server's own host takes
   root: the admin socket's `approve` (`{"cmd":"approve","id":…,"grant":"control"}`, `pandaos-relay approve
   <id> --grant control`, which PandaOS runs as `sudo panda-connect approve <id> --grant control`) approves the
   request outright and binds Control to it (step 4). With the host enrolled, the codeless page offers only
   Approve and Deny and prints that root command; an `action=approve-grant` from an older page approves
   only. Off the tunnel an unbound `pair` code also works,
   and the page says it is not tied to the request. Approve or Deny posts the form, and **Deny needs the
   same proof as Approve** (the confirmation on the codeless page, a code for the request elsewhere; a
   wrong one counts as a miss, an empty field just asks for it): the CSRF token alone, which anyone who
   can load the page gets, never ends a request. The admin `deny` command still denies without one. The
   page then names the one next step for the request's state: before PandaCode signed in, return to it (and,
   when nothing grants the device, the root `sudo panda-connect grant <id> control`); after, the grant still
   to run (Full, when root already bound Control).
   The tunnel page's budget counts per request id (every tunnel peer shares one address), so one local user
   reloading their own request's page cannot 429 another's; the codeless pool counts device keys (one
   waiting request per key, and a full pool evicts the oldest waiting request rather than refusing a fresh key).
4. Meanwhile the app polls `POST /v1/auth/pair` `{ requestId, verifier }` about every 2 s: `428`
   while waiting (`Retry-After: 2`), `410` once it can no longer sign in, with `error` saying why:
   `pairing request was denied`, `pairing request was cancelled`, `pairing request was stopped after
   too many wrong codes`, or `pairing request expired` (also unknown); `403` for a
   verifier that does not match, or `device limit reached (<n>)` once approved; `200 { token, account:
   { id: "local:<relayId>", login: <relay name>, avatarUrl: "" }, host?, hostGrant }` once approved.
   `host` (`{ id, name }`) is the server's own host when one is enrolled; `hostGrant` is `"control"`
   when root approved with `--grant control` (admin `approve`), else null. That approval also lists the device
   with `hostGrant: { id, scope: "control" }` in `GET /v1/devices` and presence for an hour (a fresh
   `id` per approval, kept in `state.json`): the server's host applies it once, and only if it was
   enrolled at this relay with `--relay-token-file` and has no decision for that device yet
   (PandaCode `src-tauri/src/remote/grants/offers.rs`). The token is the Worker's token format.
   The exchange is idempotent for the verifier's holder: the device signs in (and any grant is offered)
   once, and every later poll with the same verifier gets that same reply, same token, until the request
   expires plus a two-minute claim grace (`PAIR_CLAIM_GRACE_MS`; PandaCode polls that long past `expiresIn`
   too), so a `200` lost on the way back (the SSH tunnel restarting, a proxy timing out), even just before
   the expiry, is answered again instead of `410` with the device registered. A sign-in that threw after
   registering the device gives the claim back, and the retry of that same request signs it in again (not
   `409`). Another or missing verifier is still refused. `rotate-connect-secret` also withdraws every live
   `hostGrant` offer (`clearedOffers` in its reply).
5. If the user cancels in the app, it sends `POST /v1/pair/cancel` `{ requestId, verifier }` (`200`
   cancelled, `410` no longer pending, `403` wrong verifier). The request frees its slot and its page
   then says **Request cancelled**; an Approve posted from a page opened earlier shows the same.

Headless hosts skip the browser: `POST /v1/auth/code` `{ code, device }` with a code from
`enroll-host` → the same `200` shape (403 for a wrong, used or expired code; 429 with
`Retry-After: 600` once that client address typed 5 wrong codes in 10 minutes). On the shared local
keys (the tunnel, a loopback TCP peer) a blocked key still answers 429 to wrong codes but accepts a
valid code, so one local user cannot lock the admin's enrollment code out for the whole machine; the
auth rate limit still bounds guessing. A loopback TCP peer shares that auth budget with every local
user, so the server's own host enrolls over the root-only admin socket (`sign-in-host`), which has no
rate limit. Every JSON `POST` (`/v1/pair/start`, `/v1/auth/pair`,
`/v1/auth/code`, `/v1/push/devices`) needs `Content-Type: application/json` (415 otherwise).

Codes are 10 Crockford base32 characters (50 bits), shown as `ABCDE-FGHJK` (case, spaces and dashes
are ignored when typed). They last 10 minutes, work once, are stored only as an HMAC, and are compared
in constant time. A wrong code never burns a code: misses count against the pairing request they were
typed for (the 5th wrong code ends that request: the page and polling answer `410`; on a codeless
request they count per page session instead, as above) and, on
`POST /v1/auth/code`, against the client address (5 per 10 minutes, then `429`). So nobody can
invalidate a code they do not hold, including the host enrollment code minted at boot. A device's public key can never change: re-pairing the same id with another key gets 409 until the
device is revoked. A re-sign-in of a registered device (with a proof, or the admin's `sign-in-host` of the recorded host)
keeps its gen and its row as approved: the stored name and platform are never replaced.

#### Device-key proof

A registered device's id and public key are public (`GET /v1/devices`), so they cannot prove anything.
`POST /v1/pair/start` and `POST /v1/auth/code` accept an optional `proof` (43 base64url characters)
for an id the relay already has; without a valid one they answer 409 (`device is already
registered…`) and a code is not used up. The relay has a static X25519 key derived from its session
secret and publishes the public half as `GET /v1/relay` `proofKey` (standard base64, 32 bytes). The
device computes

    proof = base64url(HKDF-SHA256(ikm = X25519(device private key, proofKey), salt = none,
                                  info = "pandaos-relay device-proof v1|<relayId>|<deviceId>|<binding>", 32 bytes))

with `binding` = `pair:<challenge>` for `pair/start` (fresh per request), `code:<code as sent>` for
`auth/code`, or `sign-in-host` for the admin socket's `sign-in-host` (`proof` in the device JSON), and the relay checks it with its private key against the stored public key
(`selfhost/proof.ts`; PandaCode: `crypto::device_proof`). An all-zero shared secret is refused.

**Browser page hardening.** No JavaScript. Every request must carry an allowed `Host` (DNS-rebinding
guard; foreign hosts get 403). The approval POST must have `Origin` equal to the server's own origin
(and `Sec-Fetch-Site: same-origin` when sent; `Origin: null` counts only together with
`Sec-Fetch-Site: same-origin`), a per-request CSRF token bound to a `SameSite=Strict`, `HttpOnly`
cookie, and `application/x-www-form-urlencoded`. Responses carry
`Content-Security-Policy: default-src 'none'; style-src '<hash>'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'`,
`Cache-Control: no-store`, `Referrer-Policy: same-origin` and `X-Frame-Options: DENY`. The policy is
`same-origin`, not `no-referrer`: with `no-referrer` browsers send `Origin: null` on the page's own
form POST. tests/pandaos-relay-approval.spec.ts clicks Approve and Deny in Chromium and WebKit.

**Rate limits** (fixed one-minute windows, per client address as in the listener table with IPv6
grouped by /64, then global; an IPv6 /48 also shares 4 times the per-address budget across all its
/64s, so one site cannot fill a listener's bounded key table): `POST /v1/pair/start`, `POST /v1/auth/code` and the approval POST share
10 per address / 300 overall; polling `POST /v1/auth/pair` and `GET /connect` allow 90 per address /
900 overall. Each listener (tcp, tunnel, proxy) has its own global buckets and key tables, so a flood
on one cannot refuse clients on another. On the tunnel, traffic that proves the connect-secret holder (a
`pair/start` with a valid secret proof, polls and cancels of a codeless request with its verifier, an approval
POST carrying that request's confirmation) has budgets of its own (`tunnel-secret`), separate from secretless
tunnel traffic. Knowing a request id proves nothing: page loads of a codeless request and approval POSTs without
its confirmation spend a third set (`tunnel-page`; a page load there spends the 10-per-minute budget, since it
opens a fresh page session), so they can neither starve PandaCode's polls nor be starved by secretless traffic.
A wrong confirmation refused by that budget still counts against its session. Authenticated routes and
WebSocket upgrades allow 120 per minute for the account. Over the limit: 429.

**Audit log.** The relay writes one line per pairing and account event to stdout (the journal:
`journalctl -u panda-relay | grep '^audit '`), as `audit {"event":…}` JSON: `pair.started`, `pair.approved`,
`pair.approved-grant-control`, `pair.denied`, `pair.wrong-answer`, `pair.failed`, `pair.cancelled`,
`device.registered`, `device.re-registered`, `device.revoked`, `account.deleted`, `host.signed-in` and
`connect-secret.rotated`. Fields: `device` (id), `fingerprint` (key fingerprint as the page shows it),
`listener` (tcp, tunnel, proxy, admin), `codeless`, `grant` (`control` or `none`), `by`, `reason`, and
`request`, a 12-character SHA-256 label that ties a request's lines together. No line carries a token, the
session or connect secret, a code, a confirmation, a verifier, a CSRF token or a request id (`selfhost/audit.ts`).

| File | Job |
|---|---|
| `selfhost/audit.ts` | The audit log's events, fields and line format |
| `selfhost/main.ts`, `options.ts` | Entry point and flags/env; admin client commands |
| `selfhost/server.ts` | HTTP routes, token checks, WebSocket upgrades |
| `selfhost/hub.ts` | Node port of `src/account.ts`: devices, sockets, forwarding, presence, reaping |
| `selfhost/pair-routes.ts`, `pairing.ts`, `page.ts` | Pairing endpoints, codes and requests, the HTML page |
| `selfhost/proof.ts` | Device-key proof: the relay's X25519 `proofKey` and proof checks |
| `selfhost/connect-proof.ts` | Connect-secret challenge-response: stateless nonces, the HMAC check |
| `selfhost/host-attest.ts` | `POST /v1/relay/attest` on the host socket: the relay proves its `proofKey` to its own host |
| `selfhost/store.ts` | Atomic JSON state, permissions, the session secret |
| `selfhost/admin.ts` | Admin Unix socket (server and client) |
| `selfhost/unix-socket.ts`, `identity.ts` | Socket modes/groups, group lookup, the `--id-file` and `--secret-file` writers |
| `selfhost/http.ts`, `limiter.ts`, `config.ts` | Listener trust rules, Host allowlist, client address, bodies, rate limits, failure counts, constants |
| `selfhost/test/` | Black-box tests against a running server (and the built bundle) |

## Develop

```sh
npm run typecheck   # tsc for the Worker, the tests and selfhost/
npm test            # node --test (needs Node 22.18+ for TypeScript stripping)
npm run test:selfhost  # bundles selfhost/ and runs its black-box tests
npx wrangler dev    # local; put SESSION_SECRET=... in .dev.vars
```

| File | Job |
|---|---|
| `src/index.ts` | Routes, auth rate limits, GitHub sign-in, token check |
| `src/account.ts` | Durable Object: device rows, hibernating WebSockets, forwarding, presence |
| `src/token.ts`, `body.ts`, `config.ts`, `policy.ts`, `validate.ts`, `bucket.ts`, `frames.ts`, `github.ts`, `limits.ts` | Pure logic, unit tested |
