# Headless server (`pandacode serve`)

The same PandaCode binary runs as an always-on **host** on a server: started over SSH, no
desktop session, no one watching. Your devices — the mobile app and other computers'
PandaCode — see the server as one more computer in PandaCode Connect. What each device may do
on it (watch, steer and approve, start tasks, including cloud runs ([cloud agents](cloud-agents.md)))
is the grant that host gives it: being signed in to the same account or relay is not enough
(see [Device grants](#device-grants)). There is no window in front of anyone and the desktop
frontend never runs on a server: Tauri still creates the window from `tauri.conf.json`, but
`serve` closes it during setup (with `--port` it is kept hidden and blank instead, see below).

Nothing changes for the desktop app. `pandacode` with no arguments is the ordinary GUI;
`pandacode serve …` is the host. A host can serve Connect clients (when signed in), a local
web UI in any browser (`--port`, see [Local web UI](#local-web-ui---port)), or both.

## What the server runs

`serve` builds the real app — storage, provider credentials, the queue, bots, the
cloud-agent resume loop, Connect hosting (`setup_common` in `lib.rs`, shared with the
desktop startup) — then closes the window from `tauri.conf.json` (with `--port` it stays
hidden instead) and keeps the process alive. Everything user-facing happens on your
devices. The few jobs the desktop window
would normally do are done natively in `src-tauri/src/headless.rs`:

| Job | On the desktop | In serve mode |
|---|---|---|
| Queue drain | frontend `dispatchQueue` (main.ts) after each run | native, after each clean run end and at startup; failed, stopped, archived and still-limited tasks hold their queue, as on the desktop |
| Pull-request links | frontend after each run | native `github_detect_pull_request` after each run |
| Usage-limit resumes | frontend timer | native 60 s check (`Store::due_limit_resumes`) |
| App-action tools (`pandacode_run_project`, `pandacode_preview_file`, `open_*`) | open in the window | refused with "headless host" so agents fail fast |
| Updates | checked every 6 h, may relaunch | never (no updater; update by reinstalling) |

The local code explorer (`pandacode_explore`) is off by default. To enable it for
Claude Code, create an empty `explore-on` file in the service user's app data
directory (on Linux, `touch ~/.local/share/ai.pandacode.desktop/explore-on`). To
enable another supported harness, also create its `explore-on-<provider>` file,
such as `explore-on-codex`. Delete `explore-on` to turn it off for every harness.
Each run reads the markers at startup, so changes apply on the next run. While
off, PandaCode refuses calls to the explorer that a resumed conversation still
holds. See [Agent tools](agent-tools.md).

Warm Claude spares are off by default, as in Settings → Agents → **Warm Claude
spares** on desktop. To enable them for `pandacode serve`, create an empty
`warm-spares-on` file in the service user's app data directory (on Linux, for
example, `touch ~/.local/share/ai.pandacode.desktop/warm-spares-on`); delete it
to turn them off again. An absent or unreadable marker means off, so no new
spares start, make startup connections or run `SessionStart` hooks. On a running
host, creating the marker lets the next successful turn start a spare. Deleting
it stops future spawns, renewals and adoptions. An operation already past its
final marker check after `git status` can still finish once. Parked spares retire
on their task's next cold turn, after 10 idle minutes, or when you restart
`pandacode serve`. On desktop, turning the Settings switch off starts retirement
immediately. Parked spares get up to 2 s to exit and run `SessionEnd` hooks.
Once retired, no spare processes or hooks run. See
[worker tokens](worker-tokens.md#turn-speed-cached-instructions-and-warm-spares)
for cost estimates and caveats.

Background reaping of a finished turn's Claude CLI has a similar switch: an empty
`background-reap-off` file in the same app data directory makes every Claude-family
launch exit inline at turn end (as managed workers do) instead of being reaped in the
background. It is read at each launch, so it takes effect at once without a rebuild
or restart; an unreadable marker fails closed to inline exit. Delete it to restore
background reaping.

Team worker tool settings use two markers in the same app data directory, both read at
each launch:

- `worker-trim-on` (off by default, matching Settings → Agents → **Trim worker tools**):
  create an empty `worker-trim-on` file to trim team worker tools on Claude-family
  launches; delete it to turn the trim off again. An unreadable marker keeps the
  default (off).
- `worker-skills-off` (on by default, matching Settings → Agents → **Workers can use
  skills**): create an empty `worker-skills-off` file to remove `Skill` from Claude,
  GLM, MiMo and Alibaba Token Plan team workers; delete it to restore `Skill`. An
  unreadable marker keeps the default (on).

Agent-made tools follow the same `custom-tools-on` switch as the desktop.
Creating or deleting the marker takes effect on the next run. While off,
PandaCode refuses calls to agent-made tools that a resumed conversation still holds.
With no window, a `pandacode_tool_run` approval (any task not in Full access) goes to whatever
can answer it: subscribed PandaCode Connect devices, and the channel of a bot conversation. Nothing
answers it on its own: unanswered, the MCP host's 5-minute approval wait ends with "App
approval expired or was cancelled" (sooner if the harness ends the tool call first), the
run continues and the tool does not run. Run unattended tasks in Full access, or answer
from a device, if they rely on agent-made tools.

Turn checks are desktop-only (they are opt-in and off by default). Browser-dependent work
(Jev, the built-in browser) is unavailable on a headless host.

**Secrets are stored in a file, not the OS keychain.** On Linux and Windows, `serve`
sets `PANDACODE_SECRETS_FILE=1` unless you set it yourself, so provider keys, channel
tokens and every other app secret are written to `secrets.json` in the app data
directory instead of the OS keychain (Secret Service / Windows Credential Manager). On
Linux the file is created with mode 0600 (owner read/write only); on Windows it has no
mode bits and relies on the app data directory's permissions. Anyone who can read that
file as the service user, or as root/an administrator, can read the secrets, so run
`serve` as a dedicated user and keep the app data directory private. Set
`PANDACODE_SECRETS_FILE=0` to use the OS keychain instead (it must be unlocked and able
to answer noninteractive reads). macOS always uses the same 0600 file.

When adding something new that the frontend does after a run or on a timer with real
effects, give serve mode a native twin in `headless.rs` — see the checklist at the bottom.

## First run

```sh
pandacode serve --sign-in
```

Prints a GitHub device-flow code, waits for you to approve it in a browser (anywhere), then
serves. `--device-name "build-server"` names the server in your device list (default: the
hostname). The server becomes a host automatically. Other flags, each exiting after it
saves: `--sign-out`, `--full-access` / `--no-full-access` (let remote devices pick Full
access — no approval prompts; off by default), and `--devices` / `--grant` / `--revoke`, which
let your devices use the server at all ([Device grants](#device-grants)).

```sh
pandacode serve        # requires an existing sign-in; exits non-zero if none
```

`pandacode serve --version` (or `-V`) prints `pandacode <version>` and exits 0 without
starting the host or needing a display. So does plain `pandacode --version` on this build,
which is how you ask a server over SSH what it is running.

### First run on a PandaOS relay

A server that should host through a PandaOS server's own relay (`pandaos-relay`) signs in
with a one-time enrollment code instead of GitHub:

On the PandaOS server itself, nothing here is needed: `sudo panda-connect sign-in --self` signs
its own host in (no code; see the token lane below). PandaOS has no command that mints enrollment
codes for other servers (`pandaos-relay` is not on its `PATH`): the code comes from the relay's
admin `enroll-host` command (relay/README.md, "Admin socket"), on a relay you run yourself as
`pandaos-relay enroll-host`. It looks like `ABCDE-FGHJK`. Then, on this server:

```sh
echo 'ABCDE-FGHJK' > /etc/pandacode/pair-code && chmod 600 /etc/pandacode/pair-code
PANDACODE_RELAY_URL=https://relay.example.com PANDACODE_RELAY_AUTH=pairing \
  pandacode serve --sign-in --pair-code-file /etc/pandacode/pair-code
```

`PANDACODE_RELAY_URL` must be `https://` (plain `http://` only for `127.0.0.1` / `[::1]`, for
example through your own SSH tunnel). `PANDACODE_RELAY_AUTH=pairing` selects code sign-in, so
no GitHub client id is needed. The code is sent as `POST /v1/auth/code { code, device }`,
works once and expires. Delete the file afterwards. A 409 (the relay knows this device id
under another key) re-enrolls once as a new device, as GitHub sign-in does. Success prints the
same `Signed in as … — this server is now hosting for your devices.` line and serves. Keep both
variables in the service environment for later plain `pandacode serve` runs. A relay switched
to from the desktop app's **Connect to PandaOS** is saved in `remote.json` and used without
them. `--pair-code-file` without `--sign-in` is refused. So is a code file with a GitHub
relay, and `--sign-in` without a code file (or token file) on a pairing relay.

A relay that already lists this server's device id (a re-enrollment after a reinstall that kept
the key, say) accepts the code only with a proof of the device's private key: PandaCode reads the
relay's `proofKey` from `GET /v1/relay` and sends `proof` with the code (relay/README.md
"Device-key proof"). Without one the relay answers 409 `device is already registered…` and the
sign-in stops with "This computer is already registered at that relay…" and the
`sudo panda-connect revoke <id>` to run first. It never takes a new device id for that.

#### Enrolling the server's own host with a token (no code)

`serve --device-json` and `--relay-token-file` must be supported by the PandaCode on the server
(check `pandacode serve --help`); a build without them cannot enroll this way. A host enrolled with
`--relay-token-file` **through the relay's host socket** (`PANDACODE_RELAY_SOCKET`, below) records that
relay as its own (`remote.json` `ownRelay`: the relay URL, account, socket path and the relay's
`proofKey`, which must match the token file's `relay.proofKey` and answer a fresh attestation). While
still signed in there, and only on a connection through that socket whose relay proved that key again
(`POST /v1/relay/attest`, `src-tauri/src/remote/attest.rs`), it applies a one-time Control grant offer:
when root approves a device over SSH with `panda-connect approve <request id> --grant control`, the relay
binds that offer to the device (`hostGrant` on the relay's device list; `src-tauri/src/remote/grants/offers.rs`).
The host applies it once, and only to a device it has no decision for yet. Enrolled over
TCP (no `PANDACODE_RELAY_SOCKET`), the host works but never applies an offer: the TCP port is one any
local user could bind while the relay is down. An `ownRelay` saved before the socket and key were
recorded trusts nothing until the host signs in again.

On the PandaOS server itself, the relay's root-only admin socket signs the host in directly
(`sign-in-host`: no code, no rate limit), so boot-time enrollment cannot be starved by other local
users hitting `POST /v1/auth/code`. The contract:

```sh
# 1. This computer as sign-in-host takes it; creates and saves its key and device id on first use.
pandacode serve --device-json [--device-name <name>]
#    -> {"id":"<uuid>","name":"<name>","platform":"linux","publicKey":"<base64 32 bytes>"}
# 2. As root: sign it in over the admin socket (prints one JSON line).
pandaos-relay sign-in-host '<that JSON>' > /run/pandacode/relay-token.json   # mode 0600
#    -> {"token":"<relay token>","account":{"id":"local:<relay id>","login":"<relay name>","avatarUrl":""},"relay":{"id":"<relay id>","proofKey":"<base64 32 bytes>"}}
# 3. Sign in with it through the relay's host socket, then serve (same environment for `serve`).
PANDACODE_RELAY_URL=http://127.0.0.1:8790 PANDACODE_RELAY_AUTH=pairing \
  PANDACODE_RELAY_SOCKET=/run/panda-relay/host.sock \
  pandacode serve --sign-in --relay-token-file /run/pandacode/relay-token.json
```

`PANDACODE_RELAY_SOCKET` (PandaOS: `/run/panda-relay/host.sock`, the relay's `--host-socket`, mode
`0660`, `--host-group` = the PandaCode host's group) sends every relay call and the WebSocket through
that Unix socket instead of TCP; `PANDACODE_RELAY_URL` stays the relay's identity (it must match the one
used at enrollment). It needs `PANDACODE_RELAY_AUTH=pairing` and an absolute path of `[A-Za-z0-9._/-]`;
otherwise remote access counts as not configured (never a fall back to TCP).

`--relay-token-file` takes the `{"token","account"}` line that `sign-in-host` prints (its
`--json` reply, with `"ok": true`, works too; a refusal such as `{"ok":false,…}` is reported as
such). Before saving anything it checks that the token names this computer's device id and that
`GET /v1/devices` with it lists that id under this computer's public key; otherwise it stops
(another device's token, "The relay has another key for this device.", or the relay's own
refusal). It needs `PANDACODE_RELAY_AUTH=pairing`, only works with `--sign-in`, and does not take
`--pair-code-file` or `--device-name` (the name was set in step 1; a re-sign-in never renames a
device at the relay). Run step 1 as the same user and data directory as `serve`. Delete the token
file afterwards: PandaCode keeps its own copy in `secrets.json`.

The relay records the id `sign-in-host` signed in as the server's host and signs a **registered**
id in again only when it is that recorded host (or the device JSON carries a key proof, binding
`sign-in-host`, relay/README.md "Device-key proof"). Any other registered id gets
`409 device is already registered and is not this server's host…`: every device's id and public
key are public, so a task that can choose the JSON fed to step 2 (one running as the agent user)
must not get a token for a paired laptop. A fresh id always signs in and becomes the recorded host.
On a relay state from before this record, a host that is already registered there re-enrolls once
after `sudo panda-connect revoke <its id>`.

## Local web UI (`--port`)

```sh
pandacode serve --port 8787        # or -p 8787; 0 picks a free port
```

serves the live PandaCode workspace over HTTP + WebSocket on `127.0.0.1:<PORT>` by default
and prints its address to stdout:

```text
http://127.0.0.1:8787/#token=<token>
```

Open that URL in a browser to get the full PandaCode UI, driving the same tasks, queue and
providers as the host. It works on its own, with no PandaCode Connect sign-in. When you are
signed in, Connect hosting runs alongside it.

- `--host <ADDR>` picks the bind address (default `127.0.0.1`). The recommended way to
  reach a server's web UI from another machine is to keep the loopback default and tunnel
  over SSH:

  ```sh
  ssh -L 8787:127.0.0.1:8787 build-server   # then open the printed URL locally
  ```

  The local port does not have to match the remote one: with
  `ssh -L 9000:127.0.0.1:8787 build-server`, open the printed URL with `8787` changed to
  `9000`.

  On a private network such as Tailscale or WireGuard you can instead bind the machine's
  address on that interface (`--host 100.x.y.z`): WireGuard encrypts the traffic, and
  nothing is exposed as plain HTTP on your LAN. Avoid `--host 0.0.0.0` on untrusted
  networks: pages, API calls and the token all travel as **unencrypted HTTP**.
  `--host` (and `--allowed-host`) without `--port` is refused, by `serve` and the desktop
  app alike.
- **The bind address persists.** **Settings → Connections → Remote access → Web access**
  saves the chosen address next to the port in `web-server.json` (as `host`; absent means
  `127.0.0.1`). A saved server therefore restarts on the same address, and turning Web
  access off and on again keeps it instead of falling back to loopback. A command-line
  `--host` or `PANDACODE_WEB_HOST` applies to that run only; the command line itself never
  saves it, and Settings only writes an address it actually saves.
- **Trusted host names (`--allowed-host`).** A listener normally only answers a `Host` that
  is the bound address (or loopback); a DNS name is refused with `403`. Add the names it
  should accept with the repeatable `--allowed-host <NAME>` flag, or the comma-separated
  `PANDACODE_WEB_ALLOWED_HOSTS` environment variable (trimmed; empty entries ignored).
  `--allowed-host` needs `--port`, and the environment list pairs only with
  `PANDACODE_WEB_PORT`, exactly like `PANDACODE_WEB_HOST`. Names are bare DNS names or IP
  literals: no scheme, port, path or wildcard, stored lowercased, at most 32. The same list
  can be set in Settings, where it applies immediately without restarting the listener or
  rotating the token. A trusted name never weakens anything else: it is only an *additional*
  `Host`, the bearer token is still required on every API and WebSocket call, and a present
  `Origin` must still match `Host` exactly.
- **MagicDNS and Tailscale Serve.** Keep the loopback bind and put a TLS terminator in front
  of it, then trust the name it forwards:

  ```sh
  tailscale serve --bg 8787   # HTTPS for this machine's MagicDNS name -> 127.0.0.1:8787
  pandacode serve --port 8787 --allowed-host my-mac.tailXXXX.ts.net
  ```

  The printed link then starts with `https://my-mac.tailXXXX.ts.net` with no port: a
  trusted name over a loopback bind reaches PandaCode through a TLS terminator such as
  Tailscale Serve, whose public port is usually 443, not the local bind port. The same
  works for any reverse proxy that terminates TLS and forwards to the loopback bind:
  add the public name as a trusted host.
- **The URL is a credential.** Holding the token gives full control of this PandaCode
  session as the host user — starting coding agents, running terminal commands, and
  reading or editing workspace files. `serve --port` prints the full `#token=` URL to
  stdout, so it lands in journald or whatever log your service manager keeps. A
  `pandacode --port` handed off to a running desktop app prints it to that running
  instance's stdout too. Keep those service and launch logs private, and rotate the token
  (see below) if a log was ever shared.
- **Desktop app too.** The desktop session can be served the same way: `pandacode --port
  <PORT>` (or `--web-port <PORT>`), `PANDACODE_WEB_PORT=<PORT>`, or **Settings →
  Connections → Remote access → Web access**. On macOS the binary is inside the app bundle:

  ```sh
  /Applications/PandaCode.app/Contents/MacOS/pandacode --port 8787
  ```

  The `--port` / `--web-port` flags also reach a desktop app that is already running: the
  second `pandacode --port <PORT>` process hands the request to the running app and exits
  silently in that terminal, printing nothing. The running instance starts its web server
  (or moves it to the new port), and its desktop window shows the outcome: a notification
  with **Copy link** and **Open** on success, or an error toast if the port could not be
  used. It also updates **Settings → Connections → Remote access → Web access**.
  `PANDACODE_WEB_PORT`, `PANDACODE_WEB_HOST` and `PANDACODE_WEB_ALLOWED_HOSTS` only apply
  when they launch a new instance. `PANDACODE_WEB_HOST` and `PANDACODE_WEB_ALLOWED_HOSTS`
  apply only together with `PANDACODE_WEB_PORT`: a `--port` passed on the command line
  binds loopback and trusts nothing unless `--host` / `--allowed-host` are given too. The
  browser and the desktop window then show the same live session.

Security:

- Each session gets a fresh 256-bit access token: 64 hex characters from the OS random
  number generator (`OsRng`). It travels in the URL fragment
  (`#token=…`), which browsers never send to the server. The page strips it from the address
  bar on load (`replaceState`) and keeps it in `sessionStorage`, but the browser's history
  may still record the first `#token=` URL: rotate the token (or clear that history) if
  you ever share the browser profile.
- Every API call carries it as a `Bearer` token, compared in constant time. Failed
  attempts are counted per IPv4 address or IPv6 `/64` prefix and answered with `429` once
  there are too many, while a request with the valid token always passes. The primary
  defense against guessing is the 256-bit random token itself.
- Remote peers share a 256-slot connection pool, separate from the 128-slot loopback
  pool, so remote traffic cannot lock out local or SSH-tunnelled access. On an
  off-loopback bind, unauthenticated peers can still fill the remote pool.
- On loopback the `Host` header must name the loopback address, which blocks DNS
  rebinding. A non-loopback bind also restricts `Host` to the bound address (on `0.0.0.0`
  or `::`, to IP literals and `localhost`), so a public domain rebound to the machine is
  refused too. A configured trusted name is accepted in addition, on either kind of bind,
  but only that exact name and never without the token. When an API or WebSocket request
  carries an `Origin` header, it must name exactly the same host and port as `Host`.
  Requests without one, such as non-browser clients, still need the bearer token.
- No CORS wildcard, and pages are served with a strict Content Security Policy.
- Browser tabs can change the port, stop the server or rotate the token, but cannot change
  its listen address (`host`) or its trusted host names through the API. Those are the
  same class of exposure change and stay desktop-only. That block is defense in depth, not
  a privilege boundary: anyone holding the token already has full control of the session,
  terminals and coding agents included (see above). Commands that only make sense on the host
  machine (voice input from its microphone, the embedded browser, the native clipboard,
  revealing or opening files, tray window controls) are refused over the web API.
- The token can be rotated on demand (**New token** in Settings → Connections → Remote
  access → Web access), which ends every other browser session immediately. Rotating from
  a browser tab keeps that tab signed in and ends all the others. Rotation does **not**
  undo lasting changes a previous token holder may have made: bots, schedules, Connect
  device grants, saved Web access auto-start settings, or files and commands run through
  agents or the terminal. Review those if a token leaked.

## Linux server

1. Install the binary and Tauri's Linux runtime libraries (GTK, webkit2gtk). `serve` uses
   the normal app runtime, so a Tauri window and webview are always created, with or
   without `--port`: a plain `serve` closes that window right after setup, while
   `serve --port` keeps it hidden and on `about:blank` because the web API replays its
   calls through that webview. A display must exist to *start*: run under `xvfb-run` (a
   virtual X server; PandaCode shows nothing).
2. Install and log in each agent CLI (`claude`, `codex`, …) and `gh` (pull-request links
   and private clones use it), with the server's own logins.
3. Sign in (above), then enable the service:

```ini
# /etc/systemd/system/pandacode.service
[Unit]
Description=PandaCode headless host
After=network-online.target
Wants=network-online.target

[Service]
User=pandacode
ExecStart=/usr/bin/xvfb-run -a -s "-screen 0 1280x800x24" /usr/local/bin/pandacode serve
Restart=always
Environment=PANDACODE_SECRETS_FILE=1

[Install]
WantedBy=multi-user.target
```

- `ExecStart` is the whole launch, on every boot: repeat every flag the host must keep there,
  such as `--port 8787`, `--host` or `--device-name`. The crash guard is off under systemd,
  so its relaunch flags are not involved; edit the unit to change what a restart keeps.
- Set `RestartSec=` (for example `5s`) and a `StartLimitIntervalSec=`/`StartLimitBurst=`
  pair: `Restart=always` otherwise retries a host that keeps failing immediately, in a tight
  loop, where a short delay and a burst limit let systemd give up and leave the failure
  visible in `systemctl status`.
- Keep the `xvfb-run` wrapper: without a display Tauri aborts during GTK startup rather
  than reaching `serve`'s friendly "pandacode serve could not start: …" error, so journald
  shows the crash instead of the reason.
- `PANDACODE_SECRETS_FILE=1` keeps provider credentials in the same 0600 `secrets.json`
  file macOS uses, instead of the Secret Service a server doesn't have (and which cannot
  answer noninteractive reads). Set `PANDACODE_SECRETS_FILE=0` to use a keyring anyway.
  Log in each CLI/provider once; a keyring's old values are not migrated.
- **NTP required.** Connect refuses requests whose timestamp is more than a minute off.
- One instance per data dir. Don't run serve and the desktop app on the same data dir:
  serve skips the single-instance guard. This matters most across **versions**: a newer
  build repairs the shared database on open, and doing that underneath a running older
  build can leave it unable to write or even to read its teams. A build that knows the new
  schema heals such a process (it drops the dangling triggers and falls back to the
  snapshots), but a build from before it does not: it cannot recreate what the newer build
  removed, so restarting it may fail instead of help. Upgrading therefore means stopping and
  restarting every instance, `serve` included, not just the desktop, so no two versions ever
  share the folder. A sequential rollback of a single instance is safe: the older build
  recreates what it needs on open, and `user_version` stays 37, so both schemas' objects
  survive.
- Status lines go to stdout (journald): signed-in account, hosting, relay connection,
  online devices — printed only when they change.

## Mac mini (headless-ish)

A Mac without anyone logged in may refuse window creation over plain SSH (the spike that
mattered; the process itself needs no window). The supported recipe: enable automatic
login for the server's user and run a LaunchAgent with `RunAtLoad`:

```xml
<!-- ~/Library/LaunchAgents/ai.pandacode.serve.plist -->
<plist version="1.0"><dict>
  <key>Label</key><string>ai.pandacode.serve</string>
  <key>ProgramArguments</key><array>
    <string>/Applications/PandaCode.app/Contents/MacOS/pandacode</string>
    <string>serve</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
</dict></plist>
```

No xvfb, no `PANDACODE_SECRETS_FILE` (macOS already uses the 0600 file). Try plain
`ssh host pandacode serve` first — if it starts, skip the auto-login.

## Bots

Bots (channels, schedules, approval rules, their whole profile) are configured with one
JSON file applied inside the serve process — no UI, and channels come up live:

```sh
pandacode serve --import-bots bots.json
```

```json
{ "bots": [ {
    "name": "build-bot",
    "role": "Build assistant", "instructions": "…", "goals": "…", "soul": "optional persona",
    "provider": "claude", "model": "…", "mode": "auto", "heartbeatMinutes": 30,
    "skills": ["skill-id"], "mcp": ["server-name"],
    "channels": [
      { "kind": "telegram", "label": "main", "config": {},
        "secrets": { "token": "env:TELEGRAM_BOT_TOKEN" } },
      { "kind": "web" }
    ],
    "schedules": [ { "title": "Morning report", "prompt": "…", "kind": "daily", "timeOfDay": "09:00" } ],
    "rules": [ { "pattern": "npm test*", "decision": "allow" } ]
} ] }
```

- Fields and validation are the Settings UI's (`mode` is one of ask/auto/review/plan/full;
  schedule kinds are once/interval/daily/weekdays with `intervalMinutes`, `timeOfDay`
  HH:MM or a `runAt` ms timestamp for `once`; secret names per channel kind: telegram and
  discord need `token`, slack `token` + `app_token`, whatsapp `access_token` +
  `signing_secret` and a `config.phoneNumberId`; web needs nothing).
- Secret values are inline or `"env:NAME"`, read from the environment at import — put the
  tokens in the systemd unit's `Environment=`/`EnvironmentFile=`, not in the file.
- `--import-bots` is a startup, one-shot action: it runs once when this `serve` starts.
  A crash-guard restart deliberately drops the flag and its file rather than replaying
  them (re-applying converges, but every restart re-importing is not wanted). Re-run the
  command, or restart the unit that carries the flag, after editing the file.
- Importing is idempotent: bots match by name (existing profiles are updated), channels
  by kind+label, schedules by title, and rules by pattern (an edited decision replaces
  the old rule) — re-applying converges, so keep the file in version control and
  re-apply after edits. A bot that fails is reported and skipped; serve exits non-zero
  until the file is clean. Token shapes are checked at import (a truncated or swapped
  token fails the import instead of dying later).
- Web channels print their chat links at import
  (`http://127.0.0.1:<port>/chat/<id>#<token>`). The chat server binds loopback only:
  reach it through an SSH tunnel (`ssh -L 47321:127.0.0.1:47321 host`).
- `--export-bots bots.json` writes every bot's configuration without secrets (channels
  list `secretsNeeded` names; web tokens are excluded — a re-import mints a fresh link;
  already-fired once-schedules are omitted, since their run time is gone). Use it to
  snapshot or move a server's setup; put the tokens back before re-importing.

Schedules, rules, profiles and secrets are read fresh by a running serve; channels added
by hand (not through the import) need a restart to connect.

## Device grants

Signing a device in to the relay (GitHub, a pairing code or the approval page) does not let it do
anything on a host yet. Each host keeps its own grants (`src-tauri/src/remote/grants.rs`,
`connect-grants.json`): a device it sees for the first time, or one whose key changed, starts
**pending** and every request from it answers "Waiting for approval on <host>. Next: grant this
device (ID <id>) there: …" (naming Settings, the PandaOS desktop menu and
`sudo panda-connect grant <id> control`) until the host
gives it a scope: **View** (read only), **Control** (also send, steer, stop and answer approvals)
or **Full** (also start tasks, merge pull requests and act as a bot). On a desktop host that is
Settings → Remote access (the device list, or a pairing code made there with a scope that the
device enters). On a server it is `pandacode serve --grant` (below). On a PandaOS server
`pandacode` is not on `PATH`: grant there with the desktop menu **PandaCode Connect › Change device
access** or `sudo panda-connect devices`, `sudo panda-connect grant <device-id>
<view|control|full>`, `sudo panda-connect ungrant <device-id>`, or `sudo panda-connect approve
<request-id>` (the same command as `approve-code`; after approving it grants the device **Control**
once it opens the server, `--grant <level>` for another level, `--no-grant` to only approve),
which run this command as the host's user. `ungrant` (like `--revoke`) is not durable against
tasks running as the agent user, which owns the grants file; `sudo panda-connect revoke
<device-id>` is: it removes the device at the relay, and every host drops its grant once the
relay's presence list no longer has it (a blocked device stays blocked), so pairing the same id
and key again starts as pending. On a host upgraded from
before grants, the devices it already knew are adopted once as Full. Full access for remote tasks
is a separate switch (`--full-access`) on top of a Full grant.

### Granting from the command line

```sh
pandacode serve --devices [--json]
pandacode serve --grant <device-id> <view|control|full> [--json]
pandacode serve --revoke <device-id> [--json]
```

- **`--devices`** lists every device that has asked this host for access, those still
  **pending** first, with its grant (`pending`, `view`, `control`, `full` or `blocked`) and key.
- **`--grant <device-id> <level>`** gives a listed device `view`, `control` or `full` (any case):
  a pending device becomes usable at that level, a granted one changes level, a blocked one is
  unblocked. Granting the level it already has changes nothing (`"changed": false`).
- **`--revoke <device-id>`** takes the grant back: the device is pending again ("Waiting for
  approval …") until it is granted again. Revoking a pending device changes nothing.

A device shows up only after it has asked this host for something: the grant binds to the key it
asked with, so open the server from the device first (the first request it refuses records the
device as pending; the mobile app asks `host.hello` by itself), then grant it. A device whose key changes falls back to
pending and needs a new grant. The pairing page and the desktop show the key fingerprint as 32 hex
digits in 8 groups of four; `--devices` shows its first 16 digits (the first four groups), `--json`
the whole fingerprint.

**Validation.** A device id is 1–128 characters of ASCII letters, digits, `-`, `_`, `.` and `:`,
not starting with `-` (relay ids are UUIDs). The level is `view`, `control` or `full`; `pending`
is refused (use `--revoke`), and so is anything else. One of `--devices`, `--grant`, `--revoke` per
run; they take no flag but `--json`, and `--json` works only with them.

**Output.** Text by default:

```text
$ pandacode serve --devices
DEVICE ID                             ACCESS   KEY                  NAME
3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f  pending  ab12 cd34 ef56 7890  Pixel 9
$ pandacode serve --grant 3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f control
Granted Pixel 9 (3f2a9c1e-7b1d-4c55-9a0e-1f2b3c4d5e6f) control access (was pending). A running pandacode serve applies this on the device's next request.
```

With `--json`, exactly one JSON line on stdout (key order is not significant):

```json
{"ok":true,"devices":[{"deviceId":"3f2a9c1e-…","name":"Pixel 9","scope":"pending","fingerprint":"ab12cd34ef567890aabbccddeeff0011"}]}
{"ok":true,"deviceId":"3f2a9c1e-…","name":"Pixel 9","scope":"control","previous":"pending","changed":true,"fingerprint":"ab12cd34ef567890aabbccddeeff0011"}
{"ok":false,"error":"This host has no device `nobody`. Connect to this server from that device first: …"}
```

`--grant` and `--revoke` print the second form (`scope` is the grant now, `previous` the one
before). No device yet is `{"ok":true,"devices":[]}`.

**Exit status.** `0` done (also when nothing changed). `1` failed: unknown device, a device with
no key on record, the store could not be read (a corrupt file is reported, never replaced) or
written, or the data directory is missing or belongs to another user; with `--json` the error is
the `{"ok":false,"error"}` line on stdout, otherwise a sentence on stderr. `2` usage error (bad
flag, invalid device id, invalid level, missing value): a sentence on stderr, never JSON.

**Which user, which files.** Run it as the user that runs `pandacode serve`, with that user's
`HOME` (on Linux `XDG_DATA_HOME` too, if the service sets it): for example
`sudo -u <serve user> -H pandacode serve --devices`. It works on that user's app data directory
(`~/.local/share/ai.pandacode.desktop` on Linux, `~/Library/Application Support/ai.pandacode.desktop`
on macOS) and refuses one owned by another user, so root with the serve user's `HOME` is refused
too (a root-owned grants file would lock `serve` out of it). It touches only two files there:

- `connect-grants.json`: read; replaced atomically (0600 temp file, fsync, rename) when a grant
  changes. Never written when nothing changes or the command is refused.
- `connect-grants.lock`: the exclusive lock (0600; a `.dotlock` next to it where the file system
  refuses advisory locks) that `serve` takes for the same file, held for at most a few
  milliseconds; waiting for it gives up after 3 seconds with an error.

It does not build the app: no display (no `xvfb-run`), no relay connection, no database, no
secrets, and it is safe while `serve` runs.

**A running serve picks it up without a restart.** `serve` checks the grants file's identity
(a `stat`) before each grant decision and re-reads it when another process replaced it, keeping
its own unsaved changes (a device that just asked for access) and merging per device when it
saves, so neither side overwrites the other. The change applies to the device's next request; it
does not need to reconnect. As with a grant made in a desktop host's Settings, the host does not
push it: a device that cached its access (the mobile app's `host.hello` answer, kept per
connection) may show the old access until it asks again. A `serve` from before grants were re-read while running only
reads the file at startup: restart it after granting.

## Security

- The server dials the relay outbound (one WebSocket). No inbound ports (unless you pass
  `--port`), and the relay
  stores no task content: frames between your devices are end-to-end encrypted
  ([remote access](remote-access.md)).
- The server takes one of the account's 10 device slots; revoke it from any device's
  Remote access settings to cut it off instantly.
- It holds the worst a host can hold: provider CLI logins and project checkouts. Use a
  dedicated user, keep `secrets.json` (0600) and the app data dir private, and leave
  `--full-access` off unless you mean it.
- No new automatic requests beyond what Connect already makes on the desktop: the same
  relay socket, no update checks, no telemetry.
- `--port` opens a local listening socket (loopback by default) and makes no outbound
  requests; see [Local web UI](#local-web-ui---port) for its token and origin checks.

## Tasks after a crash

A task that was mid-run when the server restarted shows as interrupted; send it another
message (from any device) to resume. Queued messages survive and are delivered about ten
seconds after startup, unless their task is archived or still inside a usage limit (the
limit-resume send ends a run, which then delivers the queue). Cloud runs keep going on
their machines through server restarts.

Unless systemd runs it as a service, `serve` starts the crash guard (once the app is built,
before its run loop): after a crash it restarts `serve` with the serving modifiers from the
original launch — `--port`/`-p`, `--host`, `--device-name` and `--allowed-host` keep their
values and order, so a host started with `--port 8787` comes back with its web UI. One-shot
flags are dropped instead: `--sign-in`, `--sign-out`, `--full-access`, `--no-full-access`,
`--export-bots`, and `--import-bots <file>` (the file was applied at the original start; a
restart does not replay it). The restarted host appends all its output (including its
startup line about the crash, which ends with the absolute path of the `crash-reports`
folder and so names your home folder, the status line with your Connect GitHub login, and
error messages, which can name threads and contain project and file paths) to
`serve-restart.log` in the app data folder, and writes a
local report to `crash-reports/`. The log is owner-only on macOS and Linux (on Windows it gets
the permissions of the profile folder it is in) and moves to `serve-restart.log.1`
past 1 MB: the restarted host checks its size every 30 seconds on macOS and Linux, so it
can pass 1 MB by what it writes in 30 seconds, and opens it again if another process deleted
it (on Windows the size is checked only when a restart begins). The guard's own few lines go
to `crash-guard.log` beside it (moved to `crash-guard.log.1` past 1 MB when a guard starts).
Either log (and its `.1`), once last written more than 90 days ago (or dated more than a day
ahead), is deleted the next time `serve` (or the desktop app) starts, or within about a day
while one keeps running, but never by the process whose output it is: a restarted host's
own `serve-restart.log` is deleted by a later start. Crash reports older than 90 days go the
same way (also when the guard is off). Its crash history and notice live in `crash-guard-serve.json`, apart from the desktop
app's `crash-guard.json`, so the two never take each other's notice. On start after a crash it prints one line with the crash time in UTC, such as "PandaCode
crashed at 2026-11-12 14:32:05 UTC and restarted. Details: <path>" (never the cause).
`<path>` is that crash's report in the crash-reports folder when the notice names one, otherwise
the folder. Every line ends with ". Details: <path>". When it was not restarted it says "PandaCode
crashed at <time> and didn't restart: automatic restarts are off (turn them on in the desktop
app's Settings, or in crash-restart.json in the data folder)" (the switch was off), "…and didn't
restart: the restart failed" (starting the restart failed), or "…and didn't restart" for any
other reason, and "PandaCode kept crashing, last at <time>, and didn't restart; automatic
restarts resume by <time>" when restarts were paused (crash time plus 10 minutes; "automatic
restarts are on again" once that time is reached). A `serve` you start by hand during the guard's 1.5-second wait before its restart takes that
notice at startup and prints the "didn't restart" line, and the guard then starts no second host. A queued message
lost after a failed launch is logged by id, never its text. A `serve` started under
`xvfb-run` restarts as `xvfb-run -a … serve` on a fresh display; if there is no `xvfb-run` in
`/usr/bin` or `/bin` (`PATH` is not searched) the guard stays off and says why. A `serve` that cannot start prints
"pandacode serve could not start: <error>" and exits with status 1; it is not restarted.
A restarted host gets its own guard only once its app is built: one that dies before that
is not restarted again, and the next start prints the "didn't restart" line (when it
exits within 2 seconds the guard also logs it). The "restarted" line is printed only
by the host the guard relaunched, once it has taken the notice.
When systemd runs `serve` as a service there is no guard and the unit's `Restart=` setting
decides; `serve` logs "Crash guard is off: systemd runs this serve as a service, and
restarts are left to its Restart= setting." It counts as a service when `INVOCATION_ID` is
set and either `JOURNAL_STREAM` names its own stdout or stderr or its parent process is
`systemd` (the parent rule only for a `serve` started without `--crash-restart`). A host the
guard restarted runs without `INVOCATION_ID` and `JOURNAL_STREAM`, so it is never taken for
the service and keeps its guard. A `serve` typed into a terminal that itself runs under systemd inherits
`INVOCATION_ID` but still gets a guard; so does a service that runs `serve` through a
wrapper script with its output sent away from the journal. Running as process 1 (a container
without an init) there is no guard either, since nothing outlives it: use the container
runtime's restart policy. Set `PANDACODE_NO_CRASH_GUARD=1` to turn
it off.
See [crash recovery](crash-recovery.md).

## Maintenance checklist

Anything the frontend does after a run, on a timer, or on boot with real effects needs a
native twin in serve mode (`headless.rs`), or server behavior silently diverges:

- [ ] run-end side effects (the desktop's `done` handler in `main.ts`)
- [ ] timers with side effects (limit resumes live in `headless.rs`; turn checks are
      deliberately desktop-only)
- [ ] queue events (`queue-changed` emitters call `headless::queue_changed`)
