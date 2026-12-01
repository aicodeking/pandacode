# The PandaOS server's own relay

Reference for [Connect to PandaOS](pandaos.md#connect-to-pandaos-your-servers-own-relay): what runs
on the server when its relay is on, how to give the server a PandaCode new enough for it, and the
security model. Everything here is self-contained; it does not depend on PandaOS documentation
that may not be published yet. The relay's own options, admin commands and HTTP contract are in
[relay/README.md](../relay/README.md) (the `selfhost/` part).

## The relay on the server

Turning the relay on (`sudo panda-connect own-relay on`, or `services.pandacode-host.relay =
"self";` in `/etc/pandaos/extra.nix`, see [Turning on the server's own
relay](pandaos.md#turning-on-the-servers-own-relay)) runs `panda-relay.service`, the self-hosted
relay (`pandaos-relay`, built from `relay/selfhost` in this repository), next to the server's own
PandaCode host (`pandacode serve`). The relay keeps its state in `state.json` (mode `0600`) and
listens on Unix sockets in `/run/panda-relay/`, a directory other users cannot write:

| Path | Who opens it | What for |
|---|---|---|
| `tunnel.sock` | group `panda-connect`: the SSH users in `services.panda-relay.connectUsers` (default `panda`) | The SSH path. PandaCode forwards it with `ssh -L` and calls the relay through it. |
| `relay-secret` | the same group (mode `0640`) | The connect secret. PandaCode reads it over SSH and proves it holds it (it never sends it), which makes its pairing request codeless. |
| `relay-id` | read over SSH by PandaCode | The relay id, a public label (it authenticates nothing). |
| `host.sock` | the server's own PandaCode host | The only way that host talks to its relay; never the TCP port. |
| `proxy.sock` | Caddy (group `panda-relay-proxy`), only with `publicHost` set | HTTPS: Caddy terminates TLS for `services.panda-relay.publicHost` and forwards here. |

Settings in `/etc/pandaos/extra.nix`, followed by `sudo nixos-rebuild switch --flake
/etc/pandaos#pandaos`:

- `services.pandacode-host.relay = "self";` turns the relay on.
- `services.panda-relay.connectUsers = [ "panda" "alice" ];` lists the SSH users that may use the
  tunnel socket and read the connect secret.
- `services.panda-relay.publicHost = "relay.example.com";` also serves the relay over HTTPS at
  that name. Every new device that connects over HTTPS is approved on the server with a code.
- `services.pandacode-host.package` picks the server's PandaCode build (see [Running a newer
  PandaCode on the server](#running-a-newer-pandacode-on-the-server)).

At boot the server's own host enrolls without any code: `pandacode serve --device-json` prints the
host's device, the relay's root-only admin socket signs it in (`sign-in-host`), and `pandacode serve
--sign-in --relay-token-file` saves that token. Enrolled this way through `host.sock`, the host
records the relay as its own, together with the relay's `proofKey`
([Headless → Enrolling the server's own host with a token](headless.md#enrolling-the-servers-own-host-with-a-token-no-code)).

Commands on the server (`panda-connect` wraps the relay's admin socket and the host's
`pandacode serve` for you). PandaCode's **Set up this server** runs `panda-connect own-relay check`,
`sudo panda-connect own-relay on --user <login>` and, from the Done step's **Grant Control**,
`sudo panda-connect grant <device-id> control` over SSH for you, with the password typed once in
the dialog on `sudo`'s standard input
([Set up this server](pandaos.md#set-up-this-server)):

| Command | What it does |
|---|---|
| `panda-connect info` | What to enter in PandaCode, and the SSH host key fingerprint to compare. |
| `panda-connect own-relay check` | Says whether `own-relay on` can work here (exit 0) or the server's PandaCode needs a newer build (exit 1). No root. |
| `sudo panda-connect own-relay on [--user <login>]` | Turns the relay on in three checked steps ([details](pandaos.md#turning-on-the-servers-own-relay)) and adds the login behind sudo (or `--user`, which PandaCode's **Set up this server** passes, since its detached run has no `SUDO_USER`) to the relay's connect users. |
| `sudo panda-connect sign-in --self` | Enrolls the server's own PandaCode host with its relay over the root-only admin socket (no code, no GitHub). Needed again after `delete-account`. |
| `sudo panda-connect approve <request id> --grant control` | Approves one waiting request (alias `approve-code`): prints the device and key fingerprint and a code that approves only that request, then grants that device the chosen level on the server's host once it reaches it, while it keeps waiting (about 15 minutes). `--grant view` or `--grant full` picks another level, `--no-grant` none. The HTTPS approval page prints the command with `--grant control` spelled out. |
| `sudo panda-connect deny <request id>` | Denies a waiting request, or withdraws one already approved whose device has not signed in yet ("withdrew approved request waiting for collection"). |
| `sudo panda-connect pair` | An unbound code, kept for compatibility: it approves whichever request it is typed into, only on the HTTPS page, and grants nothing. Prefer `approve`. |
| `sudo panda-connect devices` | The relay's devices, with their access on the server's host. |
| `sudo panda-connect grant <device-id> <view\|control\|full>` | Grants a device on the server's host. |
| `sudo panda-connect ungrant <device-id>` | Makes it pending again (not durable, see below). |
| `sudo panda-connect revoke <device-id>` | Removes the device at the relay: its token stops working. An approval for that id that has not signed in yet is withdrawn too. |
| `sudo panda-connect pending` | Lists the pairing requests waiting for approval, with their request ids. |
| `sudo panda-connect clear` | Denies every waiting request. |
| `sudo panda-connect rotate-secret` | Replaces the connect secret (a new `relay-secret` file) without signing anyone out. SSH pairings still waiting are denied and live Control grant offers withdrawn; PandaCode reads the new secret next time. |
| `sudo panda-connect delete-account --yes` | Removes every device from the relay, the server's own host included (it drops its sign-in): the only way to delete the relay's account. Enroll the host again with `sudo panda-connect sign-in --self`. |

The desktop menu has the same under **PandaCode Connect** (**Change device access**, and **Own relay:
connect a device › Approve a request** / **Revoke device**). To replace the connect secret without
signing anyone out, run `sudo panda-connect rotate-secret` (it calls the relay admin's
`rotate-connect-secret`; [relay/README.md](../relay/README.md)).

What the access levels allow on the server's host: **View** reads tasks; **Control** also follows
and steers the existing tasks and answers their approvals; only **Full** starts new tasks (and
merges, or acts as a bot). So after a Control grant, give the device Full (the desktop menu's
**Change device access**, or `sudo panda-connect grant <device-id> full`) before choosing the server
under **Run on** to start a task there; approving with `sudo panda-connect approve <request id>
--grant full` gives Full from the start.

## Running a newer PandaCode on the server

The server's own host must be a PandaCode whose `pandacode serve` supports `--device-json` and
`--relay-token-file`; the relay signs the host in with them. Until the PandaCode that PandaOS pins
has them, give the server a newer build:

1. Build PandaCode from source at a revision that has them ([Build from
   source](../README.md#build-from-source); `pandacode serve --help` lists the flags). On Linux that
   gives `PandaCode-Linux-x86_64.AppImage` (a CI artifact of the branch works too). Copy it to the
   server, add it to the Nix store and take its hash:

   ```sh
   sudo nix-store --add-fixed sha256 PandaCode-Linux-x86_64.AppImage  # prints /nix/store/...-PandaCode-Linux-x86_64.AppImage
   nix hash file PandaCode-Linux-x86_64.AppImage                      # prints sha256-...
   ```

2. In `/etc/pandaos/extra.nix` (the same module that turns the relay on), point
   `services.pandacode-host.package` at that file:

   ```nix
   { options, pkgs, ... }:
   {
     services.pandacode-host.relay = "self";
     services.pandacode-host.package = options.services.pandacode-host.package.default.override {
       pandacodeVersion = "local";  # only a label; `panda-connect status` shows it
       pandacodeAppImage = pkgs.requireFile {
         name = "PandaCode-Linux-x86_64.AppImage";  # the file name given to --add-fixed
         hash = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";  # what `nix hash file` printed
         message = "Add it first: nix-store --add-fixed sha256 PandaCode-Linux-x86_64.AppImage";
       };
       # pandacodeSlim = false;  # appimageTools' full FHS library set if the slim one misses a library
     };
   }
   ```

   `requireFile` never downloads: the name and hash must match the file you added exactly, or the
   rebuild stops with that `message`. A new build is a new file: add it again and update the hash.
   PandaOS documents the same override in its own `docs/agents.md` ("Running a newer PandaCode",
   also on the server as `/etc/pandaos-docs/agents.md`).
3. Rebuild: `sudo nixos-rebuild switch --flake /etc/pandaos#pandaos`.

With a package that lacks the flags, the relay units refuse to start and say why
(`pandacode-relay-check`; `systemctl status panda-relay` and `journalctl -u panda-relay` show it),
and `sudo panda-connect own-relay on` stops at its first step with nothing changed (in PandaCode,
**Set up this server** says "The server's PandaCode needs a newer build" and links here). To go back,
remove the `package` line and rebuild.

## Security of the self-hosted relay

- **What proves the server.** Over SSH, the server's SSH host key: PandaCode never accepts an
  unknown or changed key on its own, Set up this server included ([Trusting the server's SSH host
  key](pandaos.md#trusting-the-servers-ssh-host-key)). Over HTTPS, the server's TLS certificate. The
  relay ID on the approval page is a public label and proves nothing.
- **Who may pair over SSH without a code.** Only a request started on the tunnel socket with a
  proof of the connect secret, which only `connectUsers` can read over SSH. Its page also needs the
  confirmation that only PandaCode's dialog shows, so someone who learns the request id (it is in
  the page URL) cannot approve it. Anyone who can read the secret, including a script running as
  that SSH user, can start requests of their own: approve only one you just started, whose
  confirmation, device name and key fingerprint match PandaCode.
- **Everything else needs a code from the server.** A request started over HTTPS, or over SSH
  without the secret, is approved only with a code from `sudo panda-connect approve <request id>`
  (bound to that request) or, on the HTTPS page, an unbound `pair` code. Codes are 50 bits, last 10
  minutes, work once and are stored only as an HMAC.
- **Wrong answers.** On a request that needs a code, the 5th wrong code ends that request (its
  page and PandaCode's poll then say so). A codeless request is never ended by wrong answers,
  wherever its page is opened (the SSH page, or a code page reached off the tunnel): its misses
  count per browser session (the page's CSRF cookie), and 5 lock that session only ("Too many
  wrong answers"; reloading opens a new session). Every attempt also spends the listener's rate
  limits, so guessing stays bounded either way. Host enrollment codes (`POST /v1/auth/code`) count
  wrong codes per client address instead: 5 in 10 minutes, then 429.
- **Browser checks.** The approval form must come from the page the relay served: a CSRF token
  bound to the request and the listener, a `SameSite=Strict` cookie, `Origin` and `Sec-Fetch-Site`,
  and a `Host` allowlist, so a web page you visit cannot approve through your open tunnel. Deny
  needs the same proof as Approve.
- **The sign-in reply.** Once approved, PandaCode trades its PKCE verifier for the device token.
  The relay keeps that reply in memory until the request expires, plus a two-minute grace, and gives the
  same reply (the same token) to a retry with the same verifier, so a reply lost on the way back (the tunnel restarting,
  a proxy timing out) is not mistaken for an expired request while the device is registered. Any
  other or missing verifier is still refused.
- **Grants the approval binds.** Only root binds one: `sudo panda-connect approve <request id>
  --grant control` (the relay admin socket's `approve`) lists the device with a Control offer for an
  hour. No approval page grants anything: any connect user, or a process running as one, can read the
  connect secret, start a codeless request and confirm it. Rotating the connect secret withdraws every
  live offer. The server's own host applies it only if it was enrolled through the
  relay's admin socket over `host.sock`, connects through that same socket (never the TCP port,
  which any local user could bind while the relay is down), and the relay there first proves it
  holds the `proofKey` recorded at enrollment (a fresh challenge per connection). The offer applies
  once, never overrides a decision already made for that device, and only ever gives Control.
- **Set up this server.** The password typed in the dialog signs in once to add PandaCode's own
  SSH key (only when the server takes passwords; PandaOS takes keys only by default) and is given to
  `sudo -S` for `own-relay on` and `grant`. It is never saved, never on a command line or in the
  environment, and never logged; PandaCode's key lives in its app data (`0600`) and is used only for
  PandaOS servers.
- **Taking access back.** `ungrant` is not durable against the server's own tasks (they run as the
  agent user, which can write the host's grants back). The durable control is `sudo panda-connect
  revoke <device-id>`; pairing that computer again starts as pending.
- **State and logs.** `state.json` (`0600`) holds the relay id, the session secret (deleting the
  file signs every device out), the connect secret and the devices. Pairing requests and codes live
  only in memory, so a restart drops them. The relay writes one `audit {…}` line to the journal per
  pairing, approval, grant, sign-in, revoke and secret rotation, never a secret, code or request id.
