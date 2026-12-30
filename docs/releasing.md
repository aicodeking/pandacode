# Releasing PandaCode

PandaCode releases are GitHub Releases on
[aicodeking/pandacode](https://github.com/aicodeking/pandacode/releases). There
are no private servers: pushing a `vX.Y.Z` tag runs
[`.github/workflows/release.yml`](../.github/workflows/release.yml), which builds
the desktop installers on GitHub-hosted runners and attaches them to a
release whose notes come from `releases/X.Y.Z.md`.

Instructions for agents: a request to write or review release instructions does
not authorize a release. Ship only what the user asked for, and preserve their
uncommitted work.

## Release assets

| Target | Runner / Rust target | Asset |
| --- | --- | --- |
| `darwin-aarch64` | `macos-latest` / `aarch64-apple-darwin` | `PandaCode-macOS-arm64.dmg` |
| `darwin-x86_64` | `macos-15-intel` / `x86_64-apple-darwin` | `PandaCode-macOS-x64.dmg` |
| `windows-x86_64` | `windows-2022` / `x86_64-pc-windows-msvc` | `PandaCode-Windows-x64-setup.exe` |
| `windows-aarch64` | `windows-11-arm` / `aarch64-pc-windows-msvc` | `PandaCode-Windows-arm64-setup.exe` |
| `linux-x86_64` | `ubuntu-22.04` / `x86_64-unknown-linux-gnu` | `PandaCode-Linux-x86_64.AppImage` |
| `linux-aarch64` | `ubuntu-24.04-arm` / `aarch64-unknown-linux-gnu` | `PandaCode-Linux-aarch64.AppImage` |

Each asset has a `NAME.sha256` file beside it (`sha256sum` format). Asset names
do not contain the version, so
`https://github.com/aicodeking/pandacode/releases/latest/download/<asset>`
always serves the newest build. The Intel Mac build runs natively on
`macos-15-intel` because `build.mjs` refuses to cross-build.

## Automatic updates

Installed copies update themselves from GitHub Releases with Tauri's updater
(`src/app-updates.ts`, `plugins.updater` in `src-tauri/tauri.conf.json`). Each release
also carries:

- `PandaCode-macOS-arm64.app.tar.gz`, `PandaCode-macOS-x64.app.tar.gz` and a `.sig` for each platform's update file
  (Windows and Linux update from their installer and AppImage), signed with the
  update key;
- `latest.json`, written by `scripts/release/updater-manifest.mjs`, naming the version,
  notes and each platform's file and signature.

The check and the download verify TLS with the operating system's certificate store,
so a root installed there is trusted.

Settings → About → Updates is Automatic (install when idle and no agent works), Notify
me (check, then ask with Install and restart / Later in the header) or Off; the old
`on`/`off` preference maps to Automatic/Off. On Linux only a run from its own
AppImage (mounted, or `--appimage-extract-and-run`) is installed over, not an unpacked
AppImage, a package or an `APPIMAGE` inherited from another app; on macOS only a run
from an app bundle. Otherwise `app_update_install_supported` returns false and the app
only reports new versions. An install is also refused while a speech or profiler helper
cannot be stopped.

The app reads `releases/latest/download/latest.json`, so publishing a release is what
ships the update. Signing needs two repository secrets, `TAURI_SIGNING_PRIVATE_KEY`
and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Forks without these secrets can still
publish installers without automatic updates. The matching public key is in
`tauri.conf.json`.

The update state is shared between the desktop window's updater (`src/app-updates.ts`) and
PandaConnect (`src-tauri/src/app_updates.rs`, docs/remote-access.md "Updates"). The window still owns
the automatic check: it publishes what it found through the `app_update_publish` command, so a paired
phone's `host.updateStatus` shows it without a second request to GitHub. A phone's `host.checkUpdate`
and `host.updateAndRestart` write the same state, so whichever side checked last wins — deliberately.
Both phone calls need Full access for remote tasks, and the restart they ask for drops every phone's
connection (clients re-subscribe when presence returns).

If the window has been in view for two minutes without drawing its first usable frame, the app itself
(`src-tauri/src/app_updates/page_fallback.rs`) checks `latest.json` once and, when there is a newer
version, offers to install the signed update in a native dialog. It makes no check when this copy cannot
install updates or the update setting the window last saved is Off; with nothing saved yet, it checks.
On macOS the launch text box is compared with the text the user was warned about and locked in one step
on the main thread right before the install; it unlocks if the install does not lead to a restart.

**Keep the private key safe.** Installed apps accept only updates signed by it. If it
is lost, existing installs can no longer update and people must reinstall a build with
a new key; if it leaks, rotate it the same way. The maintainer's copy lives outside the
repository (never commit it). Update downloads need the release to be publicly
readable, so automatic updates start working once the repository is public.

## SBOMs and scan coverage

The `sbom` job in `release.yml` runs after the builds and attaches these to the
release (it never blocks publishing; a failed job just means they are missing):

- `<asset>.cdx.json`: a CycloneDX SBOM that syft generates from each installer
  (`.dmg`, `-setup.exe`, `.AppImage`) and macOS updater archive;
- `pandacode-npm.cdx.json` and `pandacode-rust.cdx.json`: inventories of
  `package-lock.json` and `Cargo.lock` at the release commit. The mobile app
  (`mobile/`), website, relay and npx package are excluded from the npm inventory;
  none of them is shipped in the desktop app;
- `SBOM-COVERAGE.json` and `SBOM-COVERAGE.md`: scanner names and versions, the
  vulnerability database build time, the commit, the version, each artifact's SHA-256
  and platform, the component count, grype's finding counts by severity, and the limits.
  `SBOM-COVERAGE.json` also lists each subject's `advisories` (Critical and High
  advisories by ID, severity, package and version), and `SBOM-COVERAGE.md` adds a
  `Critical and High advisories` section when any are found. If grype's database build
  time cannot be read, it is reported as `unknown` and the job logs a warning.

An inventory that errors or finds no components is listed as **incomplete** and its scan
as `not-scanned`; it is never reported as clean. Compressed installers often end up
incomplete, which is why the lockfile SBOMs are published beside them.

On macOS and Windows, the host supplies the WebView (`WKWebView` or `WebView2`) and
other operating-system libraries. These libraries are not bundled or scanned.
Linux AppImages bundle `WebKitGTK`, `JavaScriptCoreGTK`, `GTK`, and supporting shared
libraries under `usr/lib`. The host supplies `glibc`, Wayland/EGL, and GPU drivers.
Syft finds no identifiable package inventory inside the compressed AppImages, so
both Linux AppImages remain `incomplete` / `not-scanned` and their bundled shared
libraries are not scanned.

The same summary appears on the workflow run page. Findings are reported, not gating;
record any reviewed exception (scope, reason, owner, expiry) in the release notes.
If the report is missing or empty, the job summary explicitly says coverage is
unavailable and the step fails; publishing remains non-blocking. A missing report
is never evidence of a clean scan.

syft and grype are pinned by version and SHA-256 in the job's `env`. To upgrade, take the
new Linux amd64 tarball's checksum from the tool's `*_checksums.txt` release asset and
change the version and checksum together. Downloads retry transient failures up to
three times, with a 15-second connection timeout, a 120-second limit per attempt and
a 300-second retry window. An attempt already started can finish beyond that window;
exhausted downloads and checksum mismatches still fail before extraction.
Actions in the workflow are pinned by full
commit SHA; keep it that way. Run the helper's tests with `npm run test:release`.

## `npx pandacode`

`packages/npx` is the `pandacode` npm package: it downloads the latest release asset
(the updater file and its `.sig`), verifies the signature against the public key in
`tauri.conf.json` and installs it; on macOS it then runs the app with `--local-sign`.
The `npm` job in `release.yml` publishes it on tag runs that publish, with the release version, using
the repository secret `NPM_TOKEN` (an npm automation token); without it the job warns
and skips. If the update key is ever rotated, update `PUBKEY` in
`packages/npx/installer.mjs` (a test compares it with `tauri.conf.json`).

## Homebrew

The tap [aicodeking/homebrew-pandacode](https://github.com/aicodeking/homebrew-pandacode)
updates itself: every 3 hours it reads the latest release and its `.sha256` files and
commits the new version, so a release needs no step here and no secret in this
repository. To pick up a release sooner, run its `update` workflow by hand. Asset names
are part of the cask and formula, so renaming a macOS or Linux asset breaks the tap. See
[homebrew.md](homebrew.md).

## Nix flake

`flake.nix` builds PandaCode from source (`nix build`, `nix run`) for Linux; it needs no release
step, and uses the checkout's own version. npm dependencies come from `package-lock.json`
itself (`importNpmLock`), so there is no hash to update. One thing to keep in step by hand:

- `relayUrl` and `githubClientId`: the same public values as the `PANDACODE_RELAY_URL` and
  `PANDACODE_GITHUB_CLIENT_ID` repository variables that `release.yml` bakes into the official
  builds. If those change, change the flake defaults too, or Nix builds can't pair with the phone
  app. A fork points the flake at its own with `.override { relayUrl = "…"; githubClientId = "…"; }`.

Known limitation: on aarch64 the `ort` crate downloads its ONNX runtime while building, which
the Nix sandbox forbids.

## 1. Prepare the version

Work on `main` (or land your branch there first) with a clean, reviewed tree.

```sh
release_version=X.Y.Z
npm run release:version -- "$release_version"
```

This updates `package.json`, `package-lock.json`, `src-tauri/tauri.conf.json`,
`src-tauri/Cargo.toml`, the `pandacode` entry in `src-tauri/Cargo.lock`, and
records today's date in `website/src/data/release-dates.json` (the website's
`/changelog` uses it). Versions are plain numeric SemVer; prerelease suffixes
are rejected.

Write `releases/X.Y.Z.md` with the user-facing changes and known limitations.
The release workflow appends an "Installing" section based on whether macOS signing
is configured, so do not repeat those instructions.

## 2. Check

Run what CI runs, plus the browser suites for any UI change:

```sh
npm run build          # typecheck + frontend bundle (tests read dist/)
npm test
npm run test:release
npm ci --prefix website && npm run site:build   # the website build CI runs
npm run engines:build  # put native debug helpers beside the app before testing
cargo test --manifest-path src-tauri/Cargo.toml --locked -p pandacode-engine-protocol -p pandacode-capture -p pandacode-speech -p pandacode-profiler
cargo test --manifest-path src-tauri/Cargo.toml --locked --lib
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo check --locked --release --manifest-path src-tauri/Cargo.toml --lib --features tauri/custom-protocol   # release-only code; needs dist/
npx playwright test    # or a focused subset; see AGENTS.md
```

Local checks are not enough. Push the release commit to `main` first and wait
for CI to pass on it before tagging (step 3): every row, including the per-platform
clippy rows. CI, Release, Release smoke and the Prices workflow all pin Rust `1.100.1` through
the same `dtolnay/rust-toolchain` commit, so a new stable Rust cannot change a run
between CI passing and the tag building. To move to a newer Rust, change the
`toolchain:` of every pinned step in `.github/workflows/` together (and the action
commit, if it moves) in one commit, then let CI pass on it;
`scripts/release/toolchain-pin.test.mjs` (in `npm run test:release`) fails if any
step floats on `stable` or differs from the others. The Release
workflow refuses a tag whose commit has not passed CI, the release smoke below and a
complete dry run (step 3).

The real-audio smoke (`src-tauri/engines/capture/examples/real_audio.rs`) exists because
cpal 0.16 let CoreAudio write through a pointer to an immutable local, so optimised builds
could segfault while listing microphones although every debug test passed; 0.3.108 shipped with
it. All the app's microphone code, and every generic cpal function it instantiates, is in the small
`pandacode-capture` crate, which the app links. The smoke builds that crate with the
app's own `[profile.release]` (opt level, one codegen unit, thin LTO, `panic = "abort"`), lists
the inputs, and records from the default one. `ci.yml` runs it on Linux x64 and arm64, both Macs
and Windows x64 without building the app.

**What the small build proves.** The microphone code that ships lists, opens and records under
today's release profile on each of those platforms without crashing (a Windows runner without an
input only lists). A crash that comes from how
cpal or the capture crate is optimised shows up without the app around it: a program of a few
lines that lists inputs through cpal 0.16.0 segfaulted on Apple silicon when built with the
profile 0.3.108 shipped (`opt-level = "s"`), with all five Rust versions tried (1.92.0 to 1.100.1).

**What it does not prove.** The same program ran cleanly at today's `opt-level = 3` and in a debug
build. A passing smoke therefore says nothing about other profiles, and does not show that cpal has
no such bug, only that this compiler and profile do not turn one into a crash. Changing the
profile or the Rust version needs a new run. The small build also cannot see
effects of the app around the code: thin LTO across the app's crates, and extra features the app
turns on in shared crates such as `objc2` (cpal's own features are the same).

For that rest, the weekly run of `release-smoke.yml` also builds the whole app in the release profile
on macOS arm64 and runs the same smoke inside it. It is a test build, so Cargo makes panics unwind
there. It can take over four hours and does not gate a release: a dispatched run skips it. If it
fails, treat it as a bug in the released app.

`release-smoke.yml` runs the small smoke on macOS arm64 both weekly and on demand, with nothing
restored from a cache. Also run it on the exact release commit before tagging. `main` can move while you
wait, and `workflow_dispatch` takes a branch, not a SHA, so dispatch from a scratch branch:

```sh
(
  SHA='<full 40-character commit to tag>'
  BRANCH="release-smoke-${SHA}"
  git push origin "${SHA}:refs/heads/${BRANCH}" || exit 1
  gh workflow run release-smoke.yml --ref "${BRANCH}" || exit 1
  for attempt in {1..24}; do
    RUN=$(gh run list --workflow release-smoke.yml --branch "${BRANCH}" --event workflow_dispatch \
      --json databaseId,headSha --jq "map(select(.headSha == \"${SHA}\"))[0].databaseId // empty") || exit 1
    [ -n "${RUN}" ] && break
    sleep 5
  done
  if [ -z "${RUN}" ]; then
    echo "no release-smoke run for ${SHA} yet; check the Actions tab" >&2
    exit 1
  fi
  result=0
  gh run watch "${RUN}" --exit-status || result=$?
  git push origin --delete "${BRANCH}" || exit 1
  exit "${result}"
)
```

Only a run whose `headSha` equals the commit to tag and whose conclusion is `success`
counts: the loop selects by `headSha`, and `--exit-status` fails on any other conclusion.
`scripts/release/release-smoke.test.mjs` (in `npm run test:release`) fails if
its command drifts from `ci.yml`'s smoke, the release profile or its overrides change, or the app
stops recording through that crate. No push or pull request run compiles the whole app in the release
profile; the weekly job and the Release workflow do, including on a manual run without publishing.

### The database-evidence pin gate

A release whose notes cite the InstaBox storage measurements in
[db-benchmarks.md](db-benchmarks.md) is held to its evidence. `tests/release-notes-pins.test.mjs`
names one release (`PINNED_VERSION`) and checks that `db-benchmarks.md` and
`releases/X.Y.Z.md` quote the measured src-tauri subtree, commit and host.

On every push to `main`, CI runs that test with `PANDACODE_CHECK_PINS=1`. That mode
also replays the documented comparison with `--check-src-tauri`, which requires the
pushed tree's `src-tauri` subtree to be the one InstaBox measured, including the
files Rust embeds. The step runs only while `package.json`'s version equals
`PINNED_VERSION` and tag `vX.Y.Z` does not exist yet; otherwise it is skipped, so a
later release never fails on the previous release's pin.

A release with storage evidence must therefore set `PINNED_VERSION` to its own version
when it re-measures, and re-measure (re-pin) after **any** `src-tauri` change,
including a version bump in `Cargo.toml`, `Cargo.lock` or `tauri.conf.json`, before it
is pushed to `main` and tagged. Run the strict check locally first:

```sh
PANDACODE_CHECK_PINS=1 node --test tests/release-notes-pins.test.mjs
```

## 3. Commit, wait for CI, smoke and dry run, then tag

```sh
git add -A package.json package-lock.json src-tauri/tauri.conf.json src-tauri/Cargo.toml \
  src-tauri/Cargo.lock website/src/data/release-dates.json "releases/$release_version.md"
git commit -m "chore: release $release_version"
git push origin main
release_commit=$(git rev-parse HEAD)
# Wait for CI on this exact commit (polls up to ~2 min for GitHub to create the
# run); exits non-zero if it fails or never appears.
run_id=; for i in $(seq 24); do
  run_id=$(gh run list --workflow ci.yml --commit "$release_commit" --event push \
    --branch main --limit 1 --json databaseId --jq '.[0].databaseId // empty')
  [ -n "$run_id" ] && break; sleep 5
done
[ -n "$run_id" ] && gh run watch --exit-status "$run_id"
```

Then run the release smoke (step 2) and a dry run (below) on that same commit and
wait for both to pass.

Tag only the commit all three passed on. Recheck remote `main` immediately before
tagging it (the tag workflow builds and publishes):

```sh
test "$(git ls-remote origin refs/heads/main | cut -f1)" = "$release_commit" &&
  git tag "v$release_version" "$release_commit" &&
  git push origin "v$release_version"
```

The workflow refuses a tag that does not match the version in
`tauri.conf.json`, a missing or empty `releases/X.Y.Z.md`, and a commit whose
newest `ci.yml` run from a push to `main` is missing, still running or not
successful (its `prepare` job checks with `gh run list --commit --event push
--branch main`, using only `actions: read`; pull request and other branch runs
of the same commit do not count, so the commit must be on `main` and pushed).
If CI was still running, re-run the Release workflow once it passes; if CI was
cancelled (the `ci.yml` concurrency group is per ref and only a pull request
run is cancelled in progress, so a push or manual `workflow_dispatch` run on
`main` that holds the slot is never cancelled, even one still `queued` for a
runner; a `pending` run waiting for the slot is replaced when a newer push or
manual run on `main` arrives, and a manual cancel also does this. A manual run
on `main` holds the slot like a push run and replaces a pending push run, so do
not dispatch CI on `main` while waiting for a release gate run), the gate names the run: re-run it with `gh run rerun <id>`, push
nothing newer to `main` until it finishes, then re-run the Release workflow. If
CI failed, the gate reads the run's latest conclusion and names the run: if the
failure was flaky or infrastructure (for example a job cancelled because the
runner never picked it up), re-run that run's failed jobs with `gh run rerun <id> --failed` and re-run
the Release workflow once it is green; otherwise fix it in a new commit and
release a higher version. Because CI never cancels a `main` push run holding the
concurrency slot, a job stuck waiting for a runner (GitHub keeps a queued job up
to 24 hours, and `timeout-minutes` does not apply while it is queued) blocks
every later `main` CI run: cancel that run with `gh run cancel <id>` to unblock
`main`, and if it is a release commit re-run it with `gh run rerun <id>` once
runners are available. Never move a published tag; fix problems in a higher
version.

The same check also requires, for the exact commit:

- a successful `release-smoke.yml` run (step 2);
- a successful manual run of `release.yml` with **publish** unchecked, whose
  `verify_preflight` job passed. That job needs all six builds. A publishing run skips it,
  so it never counts as a dry run, and the run being checked never counts itself.

Both may come from any branch at that commit, including a scratch branch deleted since, and
one success is enough even if another run of the same commit failed. When the check refuses,
its error names what is missing and the newest run it found:

- missing: run it on the release commit;
- still running: wait for it;
- failed for a flaky or infrastructure reason: re-run its failed jobs with
  `gh run rerun <id> --failed`;
- failed for a real reason: fix it in a new commit and release a higher version;
- "lookup failed": GitHub's API did not answer properly.

Then re-run the refused Release run with `gh run rerun <id> --failed`. The tag stays where it is.

To try the build without publishing, run the workflow manually (Actions →
Release → Run workflow), on a branch or a tag, and leave **publish** unchecked: the installers are kept
as workflow artifacts for 14 days, and the checks above are skipped. Its
`verify_preflight` job downloads all six platform artifacts and the SBOM artifact
and checks the installer checksums and, when an updater signing key is set, the
updater signatures and `latest.json`. This dry run on the release
commit is required before pushing the tag; if `main` has moved, dispatch it from a scratch
branch as in step 2 (`gh workflow run release.yml --ref "${BRANCH}" -f publish=false`) and
delete that branch only when the run has finished. No other run before the tag builds the whole app
in its release form on macOS and Windows, so without it a packaging failure shows
up only after the tag exists, and fixing it takes a new version number. Checking
**publish** on a manual run requires the same green CI, smoke and dry run for that commit. The workflow then
creates the release and the
`vX.Y.Z` tag at the selected commit.

## 4. Watch and verify

```sh
gh run list --workflow release.yml --limit 5
gh run watch RUN_ID
gh release view "v$release_version"
```

After publishing, validate the release's versioned download URLs and the
`releases/latest/download/<asset>` URLs for all six installers, checksums, updater
files and signatures, plus `latest.json`. Require the expected version, complete
six-platform manifest, matching checksums and valid updater signatures again.

All six jobs start each packaged helper and check its protocol greeting without
loading a model (`scripts/release/ci-startup-smoke.mjs`). macOS uses the signed
`PandaCode.app` that the build compared with the DMG and updater archive, Windows
checks the NSIS install directory and Linux extracts the executables from the final
AppImage. Each job then starts the desktop app and fails if it exits within 30
seconds (15 on Linux). On macOS and Windows it also sets `PANDACODE_BOOT_TRACE=1` and requires the
page's `js:first-frame` mark on the app's stderr within two minutes, so an app waiting in a setup
error alert fails. Launch times are printed and never judged. On Linux staying alive is not proof of
rendering. Model inference and everything after the first frame remain untested, and macOS starts the
executable directly, not through Finder or Gatekeeper. Before calling
a release stable, try each installer on a real machine and note which platforms
were not tested (see [platform support](platform-support.md)).

If a build fails after the tag was pushed, fix it on `main`, bump to the next
patch version, and tag again. If only the publish job failed, re-run it from the
Actions page; the build artifacts are reused.

If a build job failed for an external infrastructure reason (for example Apple's
codesign timestamp service, or a runner that never started) before anything was
published (no GitHub Release, no npm package, no `latest.json`), and the commit
already passed CI, re-run only the failed jobs with
`gh run rerun RUN_ID --failed` instead of bumping the version. A real code or
config failure still needs a fix and a higher version.

## Local builds

On each native OS, after `npm ci`:

```sh
npm run release:build            # builds the host's target
# or: node scripts/release/build.mjs darwin-aarch64|darwin-x86_64|windows-x86_64|windows-aarch64|linux-x86_64|linux-aarch64
```

The script checks that all version files agree and builds `pandacode-speech` for
every target plus `pandacode-profiler` on arm64. It stages the helpers under
`src-tauri/target/sidecars/release/` with the Rust target triple and a final
`.exe` on Windows. It passes the unsuffixed paths relative to `src-tauri/` as
[`bundle.externalBin`](https://v2.tauri.app/develop/sidecar/) in `tauri build --config`.
This keeps clean Cargo builds independent of staged files. The helpers ship
beside the app executable inside the installers and updates.

On macOS Tauri signs the helpers before signing the app. The script checks each
helper's architecture, signature and bytes against the signed app in both the
disk image and any updater archive. The helpers are built for
`bundle.macOS.minimumSystemVersion`; the script fails if one needs a newer macOS
or binds a known newer symbol strongly. It copies the installer to
`release/X.Y.Z/<asset>` with its `.sha256`. It uploads nothing. On macOS, set
`CI=true` to skip the DMG Finder styling step, which needs Automation access.
For local development, `npm run desktop` and `npm run tauri dev` build the debug
helpers first. `npm run tauri build`, `npm run package` and `npm run package:fast`
also stage the matching helpers. Invoking the upstream `tauri` binary directly
skips this step. Use `npm run release:build` for the release checks and output names.

On Linux it also needs `mksquashfs` (`squashfs-tools`). The script rebuilds the
finished AppImage without the Wayland libraries linuxdeploy copied from the
Ubuntu 22.04 build host: those older copies stop newer Mesa EGL stacks from
loading and leave WebKit's web process with a blank window (Tauri issue #15665).
It also rewrites `export GDK_BACKEND=x11` in `apprun-hooks/linuxdeploy-plugin-gtk.sh`
to `export GDK_BACKEND="${GDK_BACKEND:-x11}"`, so users can choose Wayland, and fails
the build if that hook or line is missing.
The script checks the helpers in `usr/bin/` and restores executable permissions
when needed. The image keeps its runtime and is signed again after the rebuild when update
signing is configured, so publish the asset `build.mjs` produces rather than the
raw `tauri build` output.

## Optional signing

Official macOS builds require a Developer ID Application certificate and Apple
notarization credentials. Both official macOS runners check for
`APPLE_CERTIFICATE` and `APPLE_SIGNING_IDENTITY` before compiling.
Local and fork builds without Apple credentials use ad-hoc signing. The official
[v0.3.103 macOS release builds](https://github.com/aicodeking/pandacode/actions/runs/42462913784)
passed Apple notarization and Gatekeeper assessment as `Notarized Developer ID` on
both Apple silicon and Intel. Notarization does not suppress macOS's normal
confirmation when opening an app downloaded from the internet. Windows and Linux
builds are not code-signed.

An ad-hoc macOS build is not notarized, and Gatekeeper refuses to open it.
**Open Anyway** in System Settings → Privacy & Security does not always clear
that warning, so the release notes name the step that does:
`xattr -dr com.apple.quarantine /Applications/PandaCode.app`. `npx pandacode`
signs the app locally and needs no such step. The notes come from
`scripts/release/install-notes.mjs`, which takes `--signed` when a Developer ID
signature was used and then asks for no workaround.

To ship Developer ID signed and notarized macOS builds, add these repository
secrets (Settings → Secrets and variables → Actions):

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | Base64 of the Developer ID Application `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | Its export password |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: Name (TEAMID)` |
| `APPLE_API_KEY` | App Store Connect API key ID |
| `APPLE_API_ISSUER` | Its issuer ID |
| `APPLE_API_PRIVATE_KEY` | Contents of the `AuthKey_*.p8` file |

When `APPLE_CERTIFICATE` is set, `scripts/release/ci-apple.mjs` imports it into
a temporary keychain and removes it after the build, and `build.mjs` requires
notarization credentials and checks the result with `stapler` and `spctl`.
Locally, export `APPLE_SIGNING_IDENTITY` plus either `APPLE_API_KEY`,
`APPLE_API_ISSUER` and `APPLE_API_KEY_PATH`, or `APPLE_ID`, `APPLE_PASSWORD` and
`APPLE_TEAM_ID`.

Windows Authenticode signing is not wired up yet. Contributions are welcome.

## Sources

When this guide and the implementation disagree, trust the code:
[release workflow](../.github/workflows/release.yml),
[CI workflow](../.github/workflows/ci.yml),
[version setter](../scripts/release/set-version.mjs),
[build script](../scripts/release/build.mjs),
[shared targets](../scripts/release/common.mjs).
