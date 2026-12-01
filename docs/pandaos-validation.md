# PandaOS storage, validation and tests

Reference for **Settings → Connections → PandaOS**: how setups are stored, locked and validated,
the supply-chain pins and shell checks behind every walkthrough, the IPC commands and probes
behind the page, and how the PandaOS suites run locally and in CI. The hub, wizard, walkthroughs
and setup agent are in [PandaOS](pandaos.md); the native contract is in [IPC →
PandaOS](ipc.md#pandaos).

- [Storage and privacy](#storage-and-privacy)
- [Locking](#locking)
- [Validation parity](#validation-parity)
- [Supply-chain pins](#supply-chain-pins)
- [IPC commands](#ipc-commands)
- [Probes](#probes)
- [Running the tests](#running-the-tests)
- [CI](#ci)
- [UI & Accessibility Internals](#ui--accessibility-internals)

## Storage and privacy

- Targets are non-secret configuration in `pandaos.json` in the PandaCode data folder. Every save
  writes the whole list to a fresh `pandaos.<uuid>.tmp` beside it (`create_new(true)`,
  `O_CREAT|O_EXCL`: never follows a planted symlink or collides with another writer; `0o600` on
  Unix), `sync_all()`s it and atomically `rename()`s it over `pandaos.json`, then `sync_all()`s the
  folder on Unix (a failed folder sync is logged, not a failed save). A failed write removes the
  temp file. Just before the `rename()`, `replace_unchanged` re-reads `pandaos.json` and compares it
  with the bytes last read or written; if it changed, the save or delete rejects with "PandaOS
  targets were changed outside PandaCode; retry your change." without overwriting. Before each save
  `sweep_stale_temps` removes `pandaos.*.tmp` files older than 1 hour (`STALE_TEMP_AGE`; regular
  files only, never its own). Windows has no `0o600` mode or folder sync, acceptable as
  `pandaos.json` holds no secrets.
- **File format**: `{ "schemaVersion": 1, "targets": [ … ] }`; every save writes `schemaVersion: 1`
  (`SCHEMA_VERSION`). A file without it loads as version 1; `0` or above 1 is refused ("… uses
  schema version N which this version of PandaCode does not support.") and never rewritten. Optional
  `Target` fields default when missing (`sshPort` 22, `installMethod` `kexec`, empty strings,
  `false`, empty lists), while `deny_unknown_fields` (file and targets) refuses unknown keys, so a
  stray secret field never loads. `createdAt` and `updatedAt` are nonnegative integers through
  2^53 − 1 (`MAX_SAFE_JS_INT`). Rust decodes them as `u64`, `upsert` clamps the values it
  writes and `validated_in_range` refuses values above the JavaScript safe-integer limit
  ("Timestamp is out of range.").
- `pandaos.json` is read only if it is a regular file: `symlink_metadata` refuses a symlink,
  directory or FIFO before opening; Unix opens it with `O_NOFOLLOW | O_NONBLOCK` (a swapped-in
  symlink is not followed, a FIFO never blocks the store mutex) and the handle is checked again.
  Windows, with stdlib APIs only (no extra native crates), opens `pandaos.json`, its temp file and
  `pandaos.lock` with `FILE_FLAG_OPEN_REPARSE_POINT` (a symlink or junction is opened itself, not
  followed) and refuses a handle whose attributes carry `FILE_ATTRIBUTE_REPARSE_POINT`
  (`is_plain_file`, `ensure_plain_file`), closing the same TOCTOU race. Otherwise "The PandaOS
  targets file is not a regular file (a link, folder or pipe); replace pandaos.json with a plain
  file." shows as a load error with **Retry**.
- Caps: 50 targets and 512 KiB. Loading re-validates every target with the save's field and
  cross-field checks, plus repeated ids, so a hand-edited bad value never loads. A JSON (serde)
  error is cut to 300 characters (`MAX_PARSE_ERROR_CHARS`, never splitting a character, `…` when
  cut) in "Could not load PandaOS targets: pandaos.json is not valid (…).". A larger or invalid file
  is never loaded or overwritten; the page shows the error with **Retry**; startup never blocks.
- Outside edits (a hand edit, a second instance) are noticed: every load, save and delete re-reads
  the file first; a valid change is reloaded and the save or delete applies on top, an invalid one
  is refused with the load error and never overwritten.
- `pandaos.json` accepts only non-secret configuration. The Boat API URL excludes user names,
  passwords, queries and fragments. `Boat::login()` requires direct authenticated HTTP 200
  from both `GET <apiBase>/me` with a nonblank `user.login` and read-only
  `GET <apiBase>/sandboxes?limit=1` with a `sandboxes` array, exercising `vms:read`.
  Native PandaOS `/v1/me` omits `user.login` and its API lacks `/sandboxes`. The native
  account response triggers a hint to use the `/api/v1` compatibility base.
- The authoritative v1 `boat_key` JSON record holds the key, canonical `apiUrl`, sanitized
  `detail` and verified `account`. The identity uses `user.id` when present and `user.login`.
  `Boat::login()` uses the compatibility response's team ID when present. Otherwise, for
  bases ending in `/api/v1`, it probes authenticated `{origin}/v1/me`, preserving any proxy
  prefix. The verified team ID adds `team:<id>` to `BoatRecord.account`. Hosted Boat's HTTP
  404 or 405 binds the account to the verified user identity and a domain-separated SHA-256
  key fingerprint. Same-user team or key switches and legacy user-only bindings fail closed
  against the scoped connection.
  `State.boatAccount` in `sessions.cloud` and `Spec.boatAccount` in the bridge bind to that
  identity alongside `apiUrl`. Account switches, rebuilt instances with changed identity at
  the same URL, endpoint changes and unbound legacy tasks fail closed.
- `boat.lock` serializes connection changes and reads. Cleanup migrates a usable legacy
  plaintext connection to v1 before removing `apiUrl` and `detail` from `settings.json`.
  It preserves `inheritEnvironment` and the existing connection if a later write fails. Both
  `boat.rs` migration and `cloud/commands.rs` writers use the atomic cross-process
  `cloud::update_settings` transaction.
  A legacy raw key loads only with an explicit, readable, valid HTTPS endpoint in the settings.
  Missing, blank, unreadable or invalid endpoints and malformed records fail closed.
  Authenticated errors and account detail are screened for reflected keys. Boat command
  stdout and stderr that reflect the key are replaced with `[redacted]`. Connecting clears
  the API key field. On macOS,
  `secret_store::try_remove` deletes the legacy Keychain entry before touching `secrets.json`
  and propagates Keychain lookup or deletion errors other than `errSecItemNotFound`.
  See the [native contract](ipc.md#pandaos).
- OS-install chat creation commits the `sessions` row and its `pandaos_install_locked`,
  `pandaos_install_host` and `pandaos_install_op` values in one SQLite transaction.
  Schema migration backfills readable legacy `pandaos-install-locks.json` entries. These
  database-backed locks survive a missing sidecar. Admission still treats sidecar read or
  parse failures as locked when it consults the legacy fallback.
- Install-lock trade-off (schema v37): the lock columns are additive and `user_version` stays 37,
  so an older release still opens the database after a rollback but ignores the lock (it knows
  neither the columns nor a sidecar entry this build no longer writes): a locked OS-install chat
  can leave Ask first there. Back on this build every lock applies again (locks only turn on).
  A version bump would have locked older releases out of the whole database instead.

## Locking

Every save and delete holds a cross-process lock across read → change → write → rename.
Normally `lock_for_write` takes an exclusive advisory lock on the sibling `pandaos.lock`
(mode `0o600` and `O_NOFOLLOW | O_NONBLOCK` on Unix). Loads take a shared advisory lock.
The advisory file is kept on disk and the handle releases the lock when dropped.

| Call | Advisory file cannot be opened | Advisory locking unsupported | Lock held past 3 s |
| --- | --- | --- | --- |
| `load_in` (`pandaos_load`) | reads unlocked | reads unlocked | `LOCK_TIMEOUT_ERROR` |
| `save_in` / `delete_in` | "Could not lock PandaOS targets: …" | takes an exclusive dot-lock | `LOCK_TIMEOUT_ERROR` |

- **Unsupported advisory locking** covers `ErrorKind::Unsupported` and Unix `ENOLCK`, `ENOSYS`,
  `ENOTSUP` or `EOPNOTSUPP` (some network and FUSE mounts). When `flock` is unsupported,
  `lock_for_write` writes `pid=`, `ts=` (Unix time in ms), `token=`, `host=` and, when
  available, `start=` (process start identity) to a sibling temp file (private mode `0o600` on Unix), then publishes `pandaos.json.dotlock` atomically with
  `hard_link` or, when hard links are unsupported, atomic exclusive rename.
  `DotLock` cleanup on drop unlinks only when the regular file's identity and the original
  `token=` line still match. Windows retries transient sharing errors for up to one second.
  The sibling `.reclaim` lock serializes recovery of dead owners. A verifiably local owner
  can be recovered immediately when its PID exited or its process start identity differs,
  indicating PID reuse. Recovery requires `owner_is_gone == Some(true)` and a regular file.
  Live, foreign-host and unverifiable locks are retained regardless of age. Under `.reclaim`,
  recovery rechecks the file's identity before unlinking (device and inode on Unix, plus size
  and modification time). The store mutex, `replace_unchanged` and atomic rename still apply.
- Both locks poll every 15 ms and give up after 3 s if held. The call fails closed with
  `LOCK_TIMEOUT_ERROR` ("Timed out waiting for the PandaOS settings lock; another PandaCode
  window may be saving."). Other lock errors fail with "Could not lock PandaOS targets: …".
  Unlocked reads still see a complete file because writes replace it with an atomic rename.

`secret_store::update` uses the same bounded advisory-lock and dot-lock implementation across
read, update and atomic replacement. It waits up to 3 s for the cross-process lock, alongside
its process mutex. Orphan recovery uses the same `.reclaim` serialization. On macOS,
`legacy::TRIED` is a `HashSet<String>` of attempted Keychain key names. It caches no raw
secret values, so after migration `secrets.json` remains authoritative across processes.
File-backed reads in `secret_store.rs` reject symlinks, FIFOs and other non-regular files.
Unix opens with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and checks the opened file with
`fstat`. Windows opens with `FILE_FLAG_OPEN_REPARSE_POINT` and rejects reparse points.
Reads are bounded to 4 MiB.

## Validation parity

Rust (`src-tauri/src/pandaos_validate.rs`, on save **and** load), the wizard (`pandaos-core.ts`) and
the browser preview (`src/preview-pandaos.ts`, whose `pandaos_save_target` mirrors `validated` field
by field) enforce the same field rules. Preview saves also check strict wire types before
field validation, matching Rust's deserialization. For example, `sshPort` must be a number,
`checkedSteps` must be an array of strings, and `name` must be a string. Supplied timestamps
in preview seeds follow Rust's nonnegative safe-integer bounds. Saves clamp timestamps in both
implementations. Preview `cloud_connect` for Boat also matches Rust by rejecting non-string
`options.apiUrl` values other than null.

- Unknown fields, values outside the fixed vocabularies, control characters, and T3 Code Connect
  together with Direct T3 Code. Device names, hosts, SSH users, domains, ACME emails and the `boat`
  API host follow the strict rules in [IPC](ipc.md#pandaos); none may start with `-` or carry shell
  metacharacters. Domains and hosts are capped at 253 characters, ACME emails at 254, and the
  `boat` API URL at 2,048 before and after canonicalization.
- Optional `remoteDeviceId` binds a `PandaOsTarget` to a Connect device. After trimming, it
  accepts up to 128 printable non-space ASCII characters (0x21–0x7E). Saved targets omit
  the field when empty.
- **Raw list caps, before dedup**: `checkedSteps <= 32` (`MAX_STEPS`, "Track up to 32 checklist
  steps.") and `agentClis <= 16` (`MAX_CLIS_RAW`, "Choose up to 16 agent CLIs."), so a huge array of
  repeats is refused before any per-item work.
- **Cross-field rules** (Rust `cross_check`, preview `crossCheck`, wizard `validateTarget` /
  `toWire`), after every field passed on its own: `host` (wizard `sshHost`) and `sshUser` on kexec remote installs and on `connect` with
  `t3Direct`. For `install-remote` with `iso`, the host is optional and the user is optional when
  no host is given. The live ISO boots from the provider console before SSH. A blank host skips
  pre-ISO SSH checks against the existing OS. On `install-usb` with `t3Direct` the host stays optional until first
  boot (the box does not exist yet) and is validated only when given; the wizard and preview then
  also ask for `sshUser`. `boatApiUrl` on `boat-server`; `domain` on `server`-profile
  installs only (`install-remote`, `install-usb`; **not** `connect` with `server`); and at least one
  access method (PandaCode Connect, T3 Code Connect or Direct T3 Code) on box setups, with two
  exceptions. A `connect` + `server` setup can choose at least one agent CLI instead. A
  `server` install (`install-remote`, `install-usb`) can omit both.
- Trimming: control characters are refused before trimming, and only ASCII spaces are trimmed (Rust
  `trim_matches(' ')`, wizard and preview `trimSpaces`), so an edge NBSP, U+3000 or U+2028 is never
  silently stripped (as JS `trim()` would) but refused by the field's rule. `one_of` (`mode`,
  `profile`, `installMethod`) refuses `"connect\n"` or a NBSP-padded value, and
  `validate_agent_clis` keeps a value with a control character untrimmed, so `"claude-code\r"` is
  refused as unknown (the error shows at most 40 characters, control characters dropped).
- **Canonical `boatApiUrl`**: Rust `validate_boat_url` (saves and loads) and
  `validate_https_boat_url` (`cloud_connect`) return `canonical_boat_url` (lowercase scheme and
  host, default port dropped, dot segments resolved, no lone `/` added), and the wizard's `toWire`
  and the preview store `canonicalBoatUrl` (`https://API.Example.com/api/v1` →
  `https://api.example.com/api/v1`), so a saved setup compares unchanged after a round trip. The
  second length check catches expansion such as `https://1.2.3/…` becoming `https://1.2.0.3/…`.
- Labels and ids: a `boat-server` label also refuses invisible, format and spacing characters that
  can disguise a name (Rust `is_unsafe_label_char`, wizard and preview `BIDI_RE`), checked on the
  **raw** value before the trim, so an edge `Cf` or `Zs` character is refused, not trimmed. All
  three refuse the whole U+2060–U+206F block (including unassigned U+2065), control characters,
  every format character (`Cf`: bidi controls and isolates, zero-width spaces and joiners, the soft
  hyphen, BOM, Unicode tags, and Arabic, Syriac, Kaithi, Egyptian, shorthand and musical format
  marks), every non-ASCII space (`Zs`: U+00A0, U+1680, U+2000–U+200A, U+202F, U+205F, U+3000), line
  and paragraph separators, invisible fillers (combining grapheme joiner, Hangul fillers, Khmer
  vowel inherents, Mongolian and variation selectors, the Braille blank, specials), quotes, `<` and
  `>`. The 60-character limit counts code points (Rust `chars().count()`, TS `[...value].length`)
  and `toWire` cuts a name to 60 code points, never splitting a surrogate pair. Target ids match
  `^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$`.
- Hosts: an all-numeric dotted host must be a real IPv4 address (`999.999.999.999` and `1.2.3` are
  refused by Rust `is_strict_host` and wizard `isValidHost`).
- The `boat` API URL is checked whole by `parse_boat_url`: it must start with the literal `https://`
  or `http://` (refusing `https:host` and `https:/host`, which parsers read as `https://host`). The
  raw text after `://` (`boatAuthorityError` in the wizard and preview) may not start with `/`
  (refusing `https:///evil.com` and `https:///@evil.com`), and the raw authority (up to the first
  `/`) may contain neither `@` (refusing `https://@evil.com` and `https://:@evil.com`, whose empty
  user info parsers drop) nor `%` (parsers decode `%6d` in hosts); `%` stays allowed in the path.
  Then: ASCII only (no punycode look-alikes), no whitespace, `?` or `#`, and none of `'`, `"`, `` `
  ``, `$`, `\`, `;`, `|`, `&`, `<`, `>`, `(`, `)`, `{`, `}`, `*`, `!` or `^`. The same function
  serves `pandaos_save_target`, `pandaos_probe_boat` and `cloud_connect` (through
  `validate_https_boat_url`, which only adds https-only, as `boatConnectError` does in the wizard
  and `src/preview-vm.ts` in the preview). `Boat::connected()` revalidates the endpoint before use.
  The connection list revalidates the endpoint from the same authoritative record and reports
  a bad record as disconnected with no `apiUrl` and an error in `detail`.

The shared fixture `tests/fixtures/pandaos-validation.json` has **150 cases** (136 field cases,
8 `crossField` cases and 6 `malformedWireCases`). Rust tests each group in
`src-tauri/src/pandaos_tests.rs`. `tests/pandaos-model.test.mjs` compares the 144 field and
cross-field cases through the wizard and browser preview and separately verifies that the preview
rejects all six malformed inputs on save and when seeding stored targets.

| Category | Accept | Reject | Total |
| --- | ---: | ---: | ---: |
| `deviceName` | 3 | 11 | 14 |
| `boatLabel` | 3 | 28 | 31 |
| `host` | 7 | 14 | 21 |
| `sshUser` | 4 | 6 | 10 |
| `domain` | 2 | 8 | 10 |
| `acmeEmail` | 3 | 11 | 14 |
| `boatApiUrl` | 7 | 29 | 36 |
| `crossField` | 5 | 3 | 8 |
| `malformedWireCases` | 0 | 6 | 6 |
| **Total** | **34** | **116** | **150** |

The fifth `crossField` accept is `install-usb` + Direct T3 Code with an empty `host`. The empty
`boatLabel` is accepted through `toWire`, which fills in the server address or
`boat server`. The native test maps the empty fixture to accepted directly because
`validate_name` requires the stored name to be nonempty.

## Supply-chain pins

`ATTEST_FLAGS` (`src/pandaos-walkthrough-download.ts`) binds every attestation to the workflow, the tag and
the immutable commit the tag points at, so a moved tag never verifies:

```sh
--repo AICodeKing/pandaos --signer-workflow 'aicodeking/pandaos/.github/workflows/release.yml' --source-ref 'refs/tags/v0.2.0' --source-digest 3756311ed30253e1b6a461bbedcc6e580317610a
```

`--signer-workflow` is lowercase (`SIGNER_WORKFLOW`, `PANDAOS_REPO.toLowerCase()`); `--repo` keeps
`AICodeKing/pandaos`. Recorded live evidence: against the `v0.2.0` `SHA256SUMS`, `boat_SHA256SUMS`,
`boat_guest_SHA256SUMS` and `boat_darwin_arm64`, lowercase
`aicodeking/pandaos/.github/workflows/release.yml` matches the Sigstore certificate SAN (exit 0)
while the mixed-case form upstream docs show exits 1, so the provenance gate overrides it. The
guest-image loop, both `boat` CLI blocks, the ISO `attest` and `flash` steps and the prompt's
provenance gates use the same `--signer-workflow`, `--source-ref` and `--source-digest`.

Copyable shell: every `<…>` placeholder inside an `sh` block is quoted (`'<your-public-key>'`,
`'<CODE>'`, `'<vm-domain>'`…), so no block reads as a redirection. Every
`sh` block across all 1,728 setup combinations (4 modes × 3 profiles × 3 host OSes × 2 install
methods × 2 trust models × 3 T3 choices × PandaCode Connect on/off × agent CLIs on/off), for both
filled and empty inputs, parses with `sh -n` and with `dash -n` where installed. PowerShell blocks run inside `& { $ErrorActionPreference =
'Stop'; … }` (`psScope`, with `$ProgressPreference = 'SilentlyContinue'`), so the setting never
leaks into your session and a line-by-line paste waits for the closing brace ([strict test
flags](#running-the-tests)).

## Walkthrough downloads and health checks

- Slim and full guest images stage in `/var/tmp/pandaos-guest.XXXXXX` and an EXIT trap removes
  the staging directory. PandaOS sets `boot.tmp.useTmpfs = true`, so disk staging lets the ~5 GB
  peak full image fit on an 8 GiB server with enough disk space. Each download needs its own
  checksum line and attestation. The manifest is attested and the joined full rootfs is checked.
- Windows, macOS and Linux put the ISO and checksum manifest in a unique staging directory beside
  the destination for each run. Concurrent runs keep separate staging files on the destination
  filesystem. Cleanup runs on exit, and only a SHA-256 match allows the final move.
- The macOS and Linux flash blocks capture the selected whole USB disk's identity before
  staging. They attest a `0400` ISO copy in the caller's private `0700` directory. Under
  `sudo`, each block copies the ISO to a root-owned `0700` directory, makes it `0400`,
  re-verifies its SHA-256 against the digest recorded before attestation and opens it on
  FD 3. The disk is rechecked before unmounting its volumes and checking for zero mounts.
  macOS includes synthesized APFS volumes, checks for a whole external disk with
  `Protocol: USB` and opens the raw character device. Linux requires a whole removable
  disk under `/dev/disk/by-id/usb-…` and checks the opened device's major and minor numbers.
  Both open the output on FD 4, recheck the disk identity and run `dd <&3 >&4`.
- Every generated `curl` command passes `-q` first to disable `.curlrc`. POSIX downloads require
  HTTPS including redirects and TLS 1.2 or later. Windows uses the same TLS floor with a scoped
  `HttpClient` helper capped at five HTTPS redirects. Runnable SSH and SCP blocks put `--` before
  the destination. Every generated SSH command uses explicit `-p <port>`, including preflight
  and Direct T3 tunnels with default port 22.
- `/healthz` and the authenticated `/v1/me` blocks validate every DNS answer before connecting.
  POSIX uses `curl --resolve` and `--noproxy '*'`. PowerShell connects `TcpClient` directly
  to a checked IP and uses `SslStream` with TLS 1.2 and hostname certificate validation
  for HTTPS. Each request uses its original hostname and follows zero redirects.
  `/healthz` prints `OK` only on HTTP 200. Failures report status without reflecting bodies.

### Install handoff and credentials

- Kexec cleans its boot-download staging directory on exit. The install step runs
  `rm -f pi && nix build … && ./pi/bin/panda-install …`, so a failed build cannot run a stale
  installer. POSIX `upload-extra` uses `&&`. The Windows block uses `language: 'powershell'`
  and a PowerShell 5.1-compatible script block that checks `$LASTEXITCODE` before the remote
  nonempty-file and UEFI checks.
- Virtual ISO starts from the provider console with a blank SSH host. The launch summary
  shows **Provider console (live ISO)** and the button reads **Launch ISO install agent**.
  **Test SSH reachability** with no host shows a field error and focuses and scrolls the
  host input without making a probe.
- The T3 `FLAKE_AWK` guard rejects nested `inputs = { pandaos.url = …; };`, quoted PandaOS
  attribute assignments and `inputs.pandaos` attrset forms in both pin and rollback.
- USB and virtual ISO installs put `iso-reboot` after `install` and before first-boot commands.
  Remove the USB stick or unmount the virtual ISO, reboot into the installed PandaOS and sign in
  again. For virtual ISO, verify the new SSH host key before reconnecting as `panda` and keep the
  provider console open until SSH works after reboot. An offline static-IP install without
  `--build` restores temporary networking from the first-boot console with `nmcli`, persists
  it in `/etc/pandaos/extra.nix`. Every offline server install without `--build` requires
  `sudo nixos-rebuild switch --flake /etc/pandaos#pandaos` once networking works. After a
  successful rebuild, agree on the reboot and run
  `cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot`.
  Check addresses and routes, run `sudo nix eval` for the tenant setting, run
  `server-verify` for individual service, domain and kernel checks, and review the
  `panda-boot-check.service` journal before guest image import and Boat bring-up.
  The walkthrough and prompt both include these checks.
- Multi-tenant installs run `dns-credentials` privately after first boot or any required
  reboot. It creates `/var/lib/secrets` (`0700`) and `/var/lib/secrets/caddy-dns.env`
  (`0600`), opens the file with `sudoedit` and restarts Caddy before `server-verify`.
  `server-verify` requires `ActiveState=active` and `NeedDaemonReload=no` for `boatd`,
  `boat-api`, `boat-gateway` and `caddy`. It checks the live gateway's `MainPID` and
  `/proc/$pid/cmdline` for the exact `-domain`, rejects `boat.localhost` and compares
  booted and current kernel parameters. All server installs run public HTTPS `/healthz`
  immediately afterward and before guest import. To expose both guest images, set
  `services.boat.localImages = [ "ubuntu-24.04" "ubuntu-24.04-full" ];` in `/etc/pandaos/extra.nix`.
  Slim remains the default. Remote virtual ISO server installs with T3 complete offline
  network recovery and the combined T3 pin and rebuild first.
- Follow-up Boat CLI examples clear `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, their lowercase
  forms and `BOAT_API_KEY`, `BOAT_API_URL` and `BOAT_URL`. They select the verified
  endpoint's `BOAT_CONFIG`. Rerun `boat-whoami` before every follow-up and require HTTP 200.
  The upstream CLI can follow 3xx redirects even after a successful precheck. Use it only
  with a trusted direct HTTPS endpoint. PandaCode's native Boat requests use checked IPs
  and follow zero redirects. Preview Boat Connect shares the probe's unsafe IP literal check.
- Both generated Boat account commands bypass proxies and require HTTPS with TLS 1.2+ and
  zero redirects. Login writes the per-endpoint config only after HTTP 200 and a JSON response
  with nonempty string `user.id` and `team.id`. The account check verifies the stored URL
  before using the key.
- For USB Direct T3 Code, the tunnel uses the configured SSH user and explicit `-p <port>`. A fresh install
  starts at `panda@<host>:22` unless the custom user or port was provisioned during the build.
- `owner-key` runs only `sudo boat-admin init >/dev/null`. Save the key privately from
  `/root/boat-owner-token` before the separate `boat-token-cleanup` step removes that file.
  The [guarded CLI sign-in](pandaos.md#private-boat-cli-sign-in) preserves a reverse-proxy
  prefix and requires a direct, authenticated HTTPS 200 from `<loginBase>/v1/me` with zero
  redirects. The generated login command uses an HTTPS placeholder if the health-check origin
  uses loopback HTTP. The generated account check reads the matching per-endpoint config.

## IPC commands

`pandaos_load`, `pandaos_create_install_chat`, `pandaos_save_target`, `pandaos_delete_target`,
`pandaos_probe_ssh` and `pandaos_probe_boat`, plus `cloud_connect`, `cloud_disconnect` and
`cloud_connections` for `boat`.
Argument and return shapes, every error string and the full field rules are in
[IPC → PandaOS](ipc.md#pandaos).

| Command | Does |
| --- | --- |
| `pandaos_load()` | `{ targets, sshInstalled }`, re-validating every stored target (see [Storage and privacy](#storage-and-privacy)) |
| `pandaos_create_install_chat({ provider, model, title?, host, operation })` | An Ask first session with a persistent SQLite install lock. See [IPC → PandaOS](ipc.md#pandaos). |
| `pandaos_save_target({ target })` | `{ snapshot, saved }`; creates (no `id`) or updates a target under the exclusive lock |
| `pandaos_delete_target({ id })` | the new snapshot, under the exclusive lock |
| `pandaos_probe_ssh({ host, port })` | a TCP connect and SSH greeting read (see [Probes](#probes)) |
| `pandaos_probe_boat({ apiUrl })` | one `GET /healthz` (see [Probes](#probes)) |
| `cloud_connect` / `cloud_disconnect` / `cloud_connections` | the single `boat` connection. The page matches it to a setup by normalized API base, including the path. |

## Probes

Both run on this computer and change nothing on the target. They share one 4-permit semaphore
(`MAX_CONCURRENT_PROBES`); each `OwnedSemaphorePermit` is held for the whole probe and inside every
blocking DNS lookup thread (`spawn_lookup`, and `pandaos_probe_boat`'s custom `reqwest` resolver)
until it completes. A probe without a permit within 2 s (`PROBE_WAIT`) fails with "Too many PandaOS
connection probes are running; try again.".

- `pandaos_probe_ssh`: a plain TCP connect (3 s for lookup and connect), then up to 2 s reading the
  greeting, stopping at a complete `SSH-` line or 1024 bytes. Other lines may come first (RFC 4253);
  `banner` is only the first `SSH-` line, printable ASCII up to 120 characters, else `null` with
  `error` saying the port answered without an SSH greeting. It never runs `ssh` or a shell or passes
  a user value to a command, and reports whether an `ssh` client is on `PATH` or in common install
  folders.
- `pandaos_probe_boat` requests only `<scheme>://<host>[:port]/healthz` (saved path dropped),
  with a 5 s connect and total timeout and zero redirects. Only HTTP 200 counts as reachable.
  Plain `http://` requires a URL host of `localhost`, `127.0.0.1` or `[::1]` after
  normalization and requires every resolved IP to be loopback.
- For SSH and Boat HTTPS, IP literals and resolved destination addresses are checked before
  connecting. Browser preview mirrors the IP-literal refusals for both probes. The policy blocks
  link-local ranges (`169.254.0.0/16` and `fe80::/10`), the AWS EC2 IPv6 IMDS address
  (`fd00:ec2::254`), unspecified
  addresses (`0.0.0.0` and `::`), IPv4 broadcast (`255.255.255.255`) and multicast,
  including IPv4-mapped equivalents. Private LAN and VPN HTTPS hosts are allowed, including
  RFC1918, general LAN ULA and Tailscale CGNAT, as are explicit loopback destinations.
  The probe and authenticated `Boat` requests (`cloud/boat.rs`) share the client guard in
  `cloud/http.rs`. Both check IP literals and every DNS result, disable redirects, and use
  `.no_proxy()` to connect directly to the checked addresses.

## Running the tests

From the repository root, after `npm run build` (Rust embeds the built `dist/`). The Node suites are
`tests/pandaos-{model,walkthrough,walkthrough-server,prompt,shell,shell-boat,drift}.test.mjs`.
`pandaos-walkthrough.test.mjs` covers the box walkthroughs and `pandaos-walkthrough-server.test.mjs`
covers server setup and the `boat` client. The native PandaOS suite has three
files: validator-only unit tests in `src-tauri/src/pandaos_validate.rs` (`mod tests`), save, load and
shared-fixture tests in `src-tauri/src/pandaos_tests.rs`, and persistence, lock and probe tests in
`src-tauri/src/pandaos_probe_tests.rs`.

```sh
node --test tests/pandaos-*.test.mjs
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib pandaos
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib cloud::boat
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib cloud::commands
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
PW_WORKERS=1 npx playwright test tests/pandaos-settings.spec.ts tests/pandaos-wizard.spec.ts tests/pandaos-a11y.spec.ts --trace=off
PW_WORKERS=1 npx playwright test -c playwright.webkit.config.ts tests/pandaos-settings.spec.ts tests/pandaos-wizard.spec.ts tests/pandaos-a11y.spec.ts --trace=off
```

Playwright starts (or reuses) the Vite dev server, not the built `dist/`; `PW_PROD=1` serves a fresh
production build instead. PowerShell execution cases call `t.skip(...)` when `pwsh` is missing
locally, while structural checks still run. With `PANDACODE_REQUIRE_PWSH=1`, missing `pwsh`
fails the suite. POSIX blocks parse with `sh` and additionally with `dash` when installed.

| Variable | Effect |
| --- | --- |
| `PANDACODE_TEST_CHROME=<path>` | optional browser override; unset, macOS uses the installed Google Chrome and Linux and Windows use Playwright's bundled Chromium |
| `PW_PORT=<port>` | serve and test on another port; pick a free one when another checkout already serves 1420 (an existing server on the port is reused) |
| `PANDACODE_REQUIRE_PWSH=1` | fail when `pwsh` is missing instead of skipping execution cases |
| `PANDACODE_WINDOWS_POWERSHELL=1` | run the PowerShell HTTP, destination guard and follow-up CLI smoke cases in `powershell.exe`. The helper still requires `pwsh` in CI. |
| `PANDACODE_REQUIRE_DASH=1` | fail when `dash` is missing instead of parsing with `sh` only |
| `PANDACODE_REQUIRE_DRIFT=1` | fail when `PANDAOS_CHECKOUT` is unset or not a PandaOS checkout instead of skipping the drift guard |
| `PANDAOS_CHECKOUT=<path>` | a PandaOS checkout: enables the upstream drift guard against its docs, installer and `v0.2.0` first boot |

## CI

`.github/workflows/ci.yml`:

- **`web`** builds a PandaOS checkout in `$RUNNER_TEMP/pandaos` (step **Fetch pinned PandaOS
  checkout (drift guard)**): `git fetch --depth=50 origin` of both pinned commits, the PandaOS
  commit `adfb2ee…` that `.github/pandaos-relay-ref` also pins (checked out; it descends from the
  T3 commit `50bf8e0…` and adds the own-relay switch) and the `v0.2.0` release commit `3756311…`
  (its files, such as `firstboot.nix`, `release.yml`, `panda-install.sh` and the boat CLI, are
  read with `git show`), then runs `npm test` with `PANDACODE_REQUIRE_PWSH=1`,
  `PANDACODE_REQUIRE_DASH=1`, `PANDACODE_REQUIRE_DRIFT=1` and `PANDAOS_CHECKOUT` set, then
  `npm run test:release`. The checkout is 9 commits after `v0.2.0`, and the drift guard asserts
  `git merge-base --is-ancestor` for `3756311… 50bf8e0…` (and not the reverse) and for
  `50bf8e0… HEAD`, so the fetch needs the history between them: a `--depth=1` fetch would hold
  only the two tips and fail, and `--depth=50` keeps a wide margin.
  The drift guard covers kexec pins, installer flags, T3 commands and update ordering, and
  `v0.2.0` first boot, release assets and CLI behavior. The expanded R15 guard also checks
  the `panda-connect status --json` and `t3-connect status --json` keys and the
  `boot.tmp.useTmpfs` setting. Locally the checkout-dependent cases call
  `t.skip(...)` without a checkout. Strict mode fails when it is unset or invalid.
- **`pandaos-e2e`** runs the three PandaOS Playwright specs on Chromium **and** WebKit
  (`PW_WORKERS=1`).
- **`rust`** runs `cargo test --lib` and `cargo clippy … -- -D warnings` on Linux.
- **`rust-platforms`** runs the same clippy on macOS, Windows and Linux arm64.
  **PandaOS Node and shell tests (macOS)** runs `node --test tests/pandaos-*.test.mjs` on
  both `darwin-aarch64` and `darwin-x86_64`. Optional-tool and checkout-dependent tests
  follow the local skip rules. The `windows-x86_64` row runs:
  - **PandaOS Node unit and generator tests (Windows)** runs
    `tests/pandaos-{model,walkthrough,walkthrough-server,prompt}.test.mjs` with Node.
  - **PandaOS PowerShell walkthrough tests (Windows)**: `node --test --test-reporter=tap
    --test-name-pattern "PowerShell|Windows" tests/pandaos-shell.test.mjs tests/pandaos-shell-boat.test.mjs`
    on real Windows `pwsh` 7
    (`PANDACODE_REQUIRE_PWSH=1`, `shell: bash`). A name filter that matches nothing passes too, so
    the step tees the TAP output and fails unless `^# pass ([6-9]|[1-9][0-9]+)$` (a floor: at least
    the 6 PowerShell tests ran), `^# fail 0$`, `^# skipped 0$` and `^# todo 0$` all match.
  - **PandaOS Windows blocks for PowerShell 5.1 (extract)** (`shell: bash`): Node writes every
    distinct Windows `powershell` block from `buildSetupCommands` (all modes, profiles, install
    methods, trust modes, T3 options, Panda Connect and agent CLI choices, across filled, empty
    and loopback-input cases) to `$RUNNER_TEMP/pandaos-ps-blocks.json`.
  - **PandaOS parser, HTTP and Boat config smoke in Windows PowerShell 5.1**
    (`shell: powershell`) checks version 5.1 and parses every runnable local Windows
    command with `[System.Management.Automation.Language.Parser]::ParseInput`, which
    rejects pwsh 7 syntax such as `&&` and `??`. It requires at least five distinct
    blocks, four download blocks including three ISO downloads, three health checks
    and one `upload-extra` block. Downloads must set `[Net.SecurityProtocolType]::Tls12`.
    The ISO downloads must stage under a unique `.pandaos-dl-` directory with a GUID,
    use `Join-Path $tmp $iso` and clean up in `finally`. The `healthz` blocks must use
    `TcpClient.ConnectAsync($ip, $uri.Port)` and `SslStream` with `SslProtocols.Tls12`,
    guard on `$code -ne 200` and print `'OK'` on success.
  - With `PANDACODE_REQUIRE_PWSH=1` and `PANDACODE_WINDOWS_POWERSHELL=1`, the same 5.1
    step runs the following command and requires exit status 0, `# pass 4` and `# skipped 0`.

    ```powershell
    node --test --test-reporter=tap --test-name-pattern '^PowerShell: (/healthz|boat login|Boat destination guards|the follow-up Boat CLI example)' tests/pandaos-shell.test.mjs tests/pandaos-shell-boat.test.mjs
    ```

    The cases check direct `/healthz` status and redirect refusal, guarded login and
    account checks, unsafe destinations and follow-up CLI environment cleanup. The login
    runtime test uses loopback HTTP to exercise bearer authentication, redirect refusal
    and suppression of reflected keys and response bodies without a local CA. It also
    checks per-endpoint configs, saved URL matching, sanitized output, atomic `MoveFileEx`
    replacement, the protected owner-only ACL and temporary file cleanup.

## UI & Accessibility Internals

| Module | Responsibility |
| --- | --- |
| `src/pandaos-core.ts`, `src/pandaos-selectors.ts` | Shared types, defaults, validation, wire conversion and DOM-free view selectors |
| `src/pandaos-markup.ts`, `src/pandaos-wizard-markup.ts` | Shared HTML builders, status hero, step rail, sign-in and fleet in the first module. Choose, Configure, Walkthrough and Launch in the second, which imports the shared builders. |
| `src/pandaos-walkthrough.ts`, `src/pandaos-walkthrough-download.ts`, `src/pandaos-walkthrough-server.ts` | Checklist, phases, T3 pins and box flow composition. Download helpers handle verification, ISO flashing and kexec boot. Server helpers build DNS, server bring-up and `boat` client steps. |
| `src/pandaos-prompt.ts` | Prompt choices, walkthrough ticks, post-install SSH instructions and mode-specific safety gates |
| `src/pandaos-actions.ts`, `src/pandaos-settings.ts` | State and async actions, page mount, rendering, events and focus |
| `src/pandaos-model.ts` | Pure barrel for core, selectors, walkthrough and prompt |
| `src/pandaos-settings.css`, `src/settings.css` | PandaOS layout and the shared Settings shell |

### Harness and approval behavior

- **Agent harness**: installed harnesses only; with none, a link opens Settings → Agents →
  Harnesses. With more than 8, the list shows 8 (always including the chosen and default harness)
  and a **Show all N harnesses** / **Show fewer** toggle, so Approvals and Launch stay in view.
- **Approvals** (`launchMode`): **Ask first** (`ask`, default), **Auto** or **Full access**, limited
  to the harness's modes, reset to **Ask first** when the wizard opens or the setup type changes.
  The note is the harness's own description from `src/approval-modes.ts` (no harness:
  "Recommended. The harness's Standard rules apply; PandaCode shows every approval request it
  raises."). **Fail-closed allowlist**: every harness is classified as prompting or unprompted (a
  unit test keeps the classification 1-to-1 with `src/approval-modes.ts`). Only these 12 (`claude`, `glm`, `mimo`, `alibaba`, `grok`,
  `pi`, `omp`, `cline`, `kilo`, `hermes`, `antigravity`, `github-copilot`) get the calm path: Ask
  first prefixes "Recommended." and the chip reads "Uses <Harness>’s
  Standard approval rules · Prompt keeps secrets out of chat" (Auto: "Riskier actions still ask ·
  Prompt keeps secrets out of chat"). Every other or unknown harness (`codex`, `cursor`, `devin`,
  `deepseek`, `muse`, `zcode`, `kimi`, `opencode`, `commandcode`, any future one) gets a warning
  note ending in "For disk-erasing installs, use Review in chat or a harness that prompts before
  every command." and the chip "<Harness> Standard mode may
  run some actions unprompted · Prompt still pauses before disk writes" (Auto: "<Harness> Auto mode
  runs commands with minimal prompting · Prompt still pauses before disk writes"). **Full access**
  reads "Full access: no approval prompts · Prompt safety gates only" where available.
  `install-remote` and `install-usb` disable **Auto** and **Full access**. For harnesses outside
  `PROMPTING_STANDARD_HARNESSES`, both **Launch agent** and **Review in chat** are disabled.
  **Copy prompt** remains enabled. The native update and configure commands enforce the
  mode and provider restrictions, respectively. Run and harness console admission enforce
  both. Architect refuses team setup, start, resume and worker dispatch for locked chats.
- Non-install setup modes confirm before auto-sending on **Auto** and **Full access** where available, and on **Ask first**
  with an unprompted harness. This includes `boat-server`, whose walkthrough installs the local
  `boat` CLI.

### Wizard controls

- USB with Direct T3 Code labels the field **Host or IP (optional)** and links its first-boot hint
  through `aria-describedby` on the input.
- Each step has one primary action. The hero button becomes secondary past Choose. The sticky
  Continue stays secondary, with the primary Continue in the Walkthrough footer.
- **Confirmations.** The shared overlay puts the normal row and confirmation in the same grid
  cell. Inactive layers are hidden and inert, with IDs, roles, ARIA references and actions stripped.
  The fleet card preserves its header and renders the confirmation in flow in the details cell,
  with the visible question labeling the group. Remove puts the question before its reassurance,
  which describes the group. Opening the confirmation focuses its safe action and announces it.
  Escape cancels it and restores focus. The pointer guard ignores a follow-on click inside
  500 ms for **Remove setup** and **Start anyway**; during that window the button shows the arming
  cue (`aria-disabled="true"` and `.is-arming`, `syncArming`, re-applied after every paint). Keyboard
  activation still works. Replace, Disconnect, Remove, Discard and Launch share the semibold
  question style via `.pandaos-confirm-q` and its related selectors
  (`font-weight: var(--weight-semibold, var(--weight-strong))`).
- **Layout.** Settings and the PandaOS wizard reflow at 320 CSS px (WCAG 1.4.10).
  Long commands scroll within their code blocks. Configure and Launch wizard errors
  are dismissible and remain in flow below the footer, with 0 px footer shift and 0 px
  overlap. Long errors wrap and can be scrolled by keyboard. Confirmation changes have
  0 px layout shift at desktop widths and with normal names. At 540 px and 160% text size,
  an extreme confirmation with two 60-character names can wrap in flow with 0 px overlap
  onto the next card. Boat endpoint labels include non-default paths. Replace shows both
  paths when the hosts match and wraps the full question. Disconnect asks “Disconnect boat for all tasks?”
- **Focus and scrolling.** `scrollInPane` scrolls the Settings pane. The step rail uses
  `aria-current="step"` and supports arrows, Home and End alongside normal Tab navigation.
  Locked steps stay focusable with `aria-disabled`. Desktop phase pills scroll and focus the
  heading. At narrow widths the phase select scrolls while retaining focus. Only overflowing
  code blocks become tab stops. Editing the boat API URL refreshes the connection state in place
  and preserves focus in the URL field. A successful Connect returns keyboard focus to
  **Disconnect**. A successful Disconnect returns it to **API key**. Focus stays where the user
  moved it if they left the step or focused another control during the operation. When
  box confirmation removes the focused chooser control, focus returns to a walkthrough
  control and the Settings pane scrolls it into view.
  A probe with an invalid SSH port focuses `#pandaos-ssh-port`.
- **Progress and errors.** Checklist writes serialize per setup. Changes queue during slow saves, and reopening a setup
  reconciles its checklist with pending changes. Errors stay scoped to that setup. **Continue** stays keyboard-focusable with `aria-busy` and `aria-disabled` during
  autosave. Edits made mid-save keep the wizard on Configure. **Back** or other navigation
  during the save takes precedence over automatic advancement. If focus moved outside the wizard
  during a delayed **Continue**, the wizard advances and announces the new step while preserving
  external focus. A failed autosave shows the full error below the Configure footer,
  or a banner with **Retry save** beside the Walkthrough heading after advancing.
  A delayed **Retry** or removal completion preserves focus if the user moved to
  another control. Removal failures are shown inline on the affected saved setup card.
  SSH and Boat probes reserve status height so asynchronous errors cause 0 px layout shift
  at narrow widths.
  Preview `probeBoat` throws on non-loopback `http://`, matching the native `parse_boat_url` IPC error. Fleet and action accessible names
  include the visible label (WCAG 2.5.3 Label in Name).
  The walkthrough meter uses `role="progressbar"` with current and
  maximum values. Counters use tabular figures and reserve width. Field error slots and the banner
  slot reserve space. The sticky `.pandaos-guide-bar::after` draws an 8 px band below the bar's
  1 px bottom hairline, preserving the border and rounded corners.
- **Contrast.** Input borders use a 52% text mix for 3:1 control contrast in the standard light and
  dark themes. Off switches and progress tracks have visible edges, and Increase Contrast uses
  full text-colour borders and dashed locked steps.
- **Forced Colors.** `src/settings.css` highlights the selected Settings navigation item with
  `Highlight` and `HighlightText`, and uses a `CanvasText` focus outline there. In the PandaOS
  styles, `.pandaos-prompt > summary` uses `CanvasText` at rest and on hover. Cards and inputs use
  system borders. `.pandaos-phase-select` keeps a visible border. Invalid fields use dashed `LinkText` outlines, and locked steps use dashed
  `GrayText` borders. Switches and selected controls use system state colours. Provider image
  marks keep a light backplate. Scrollable command blocks keep their focus outlines inset.
