/* PandaOS walkthrough, download layer: release URLs, the attestation flags, the HTTPS-only POSIX and PowerShell fetch
 * helpers, and the checked downloads (ISO, boat CLI, kexec installer), their build-provenance check and the USB flash.
 * The kexec installer boot (network record, kexec, extra.nix upload, RAID release, boot entry) sits here too, beside
 * its checked download. Pure and DOM-free. The lowest walkthrough layer: imports only pandaos-core.ts; pandaos-walkthrough-server.ts and
 * pandaos-walkthrough.ts import it, never the other way round, so there is no import cycle. */
import {
  PANDAOS_REPO, PANDAOS_V0_2_0_SHA, PANDAOS_VERSION, bareHost, isValidIpv4, orPlaceholder, psQuote, scpDestination, scpHost, shellWord,
} from './pandaos-core';
import type { PandaOsAudience, PandaOsCommandBlock, PandaOsHostOs, PandaOsProfile, PandaOsTargetInput } from './pandaos-core';

/** The Sigstore certificate identity of the release workflow is lowercase. Verified live against the v0.2.0 assets
 * SHA256SUMS, boat_SHA256SUMS, boat_guest_SHA256SUMS and boat_darwin_arm64: the SAN matches
 * `aicodeking/pandaos/.github/workflows/release.yml`, while the mixed-case `AICodeKing/...` form exits 1. */
export const SIGNER_WORKFLOW = `${PANDAOS_REPO.toLowerCase()}/.github/workflows/release.yml`;
export const SOURCE_REF = `refs/tags/${PANDAOS_VERSION}`;
/** Keep -q first to ignore .curlrc. Every download stays on HTTPS, redirects included, on TLS 1.2 or later. */
export const CURL = "curl -q --proto '=https' --tlsv1.2 --proto-redir '=https'";
export const RELEASE_DOWNLOAD = `https://github.com/${PANDAOS_REPO}/releases/download/${PANDAOS_VERSION}`;
/** Bound to the workflow, the tag and the immutable commit the tag points at (a moved tag never verifies). */
export const ATTEST_FLAGS = `--repo ${PANDAOS_REPO} --signer-workflow '${SIGNER_WORKFLOW}' --source-ref '${SOURCE_REF}' --source-digest `
  + `${PANDAOS_V0_2_0_SHA}`;
export const isoName = (profile: PandaOsProfile) => `pandaos-${PANDAOS_VERSION}-${profile}-x86_64-linux.iso`;

/** One walkthrough step; `sh` unless `extra` says otherwise. */
export const block = (id: string, title: string, audience: PandaOsAudience, command: string, detail: string,
  extra: Partial<PandaOsCommandBlock> = {}): PandaOsCommandBlock => ({ id, title, detail, audience, command, language: 'sh', ...extra });

/** A PowerShell script block: `$ErrorActionPreference = 'Stop'` stays inside it, never in the user's session, and a
 * line-by-line paste waits for the closing brace instead of running half the checks. */
export const psScope = (lines: string[]) => [
  '& {', "  $ErrorActionPreference = 'Stop'", "  $ProgressPreference = 'SilentlyContinue'", ...lines.map(line => `  ${line}`), '}',
].join('\n');
/** The TLS floor for Windows PowerShell 5.1 (.NET Framework) and PowerShell 7+: TLS 1.2, plus 1.3 when the runtime knows it. */
export const PS_TLS_FLOOR = 'try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor '
  + '[Net.SecurityProtocolType]::Tls13 } catch { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 }';
/** PowerShell downloads: the TLS floor, and `$get`, an HTTPS-only fetch that follows at most 5 redirects itself
 * (`AllowAutoRedirect` off), resolves relative `Location`s against the current https:// URI, refuses any hop that is
 * not https:// before requesting it, and writes the file only from the final 200 response. */
const PS_HTTPS_GET = [
  PS_TLS_FLOOR,
  'Add-Type -AssemblyName System.Net.Http',
  '$get = { param($u, $o)',
  '  $o = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($o)',
  '  $h = New-Object Net.Http.HttpClientHandler',
  '  $h.AllowAutoRedirect = $false',
  "  if ($h | Get-Member -Name SslProtocols) { try { $h.SslProtocols = [Security.Authentication.SslProtocols]'Tls12, Tls13' } "
    + "catch { $h.SslProtocols = [Security.Authentication.SslProtocols]'Tls12' } }",
  '  $c = New-Object Net.Http.HttpClient($h)',
  '  try {',
  '    $uri = [Uri]$u',
  '    for ($hop = 0; $hop -le 5; $hop++) {',
  "      if ($uri.Scheme -ne 'https') { throw \"Refusing non-HTTPS URL: $uri\" }",
  '      $r = $c.GetAsync($uri, [Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()',
  '      try {',
  '        $code = [int]$r.StatusCode',
  '        if ($code -ge 300 -and $code -lt 400) {',
  '          if (-not $r.Headers.Location) { throw "Redirect without Location from $uri" }',
  '          $uri = New-Object Uri($uri, $r.Headers.Location)',
  '          continue',
  '        }',
  '        if ($code -ne 200) { throw "HTTP $code from $uri" }',
  '        $f = [IO.File]::Create($o)',
  '        try { $null = $r.Content.CopyToAsync($f).GetAwaiter().GetResult() } finally { $f.Dispose() }',
  '        return',
  '      } finally { $r.Dispose() }',
  '    }',
  '    throw "Too many redirects from $u"',
  '  } finally { $c.Dispose() }',
  '}',
];
/** A PowerShell script block that downloads with `$get` (see PS_HTTPS_GET). */
const psDownloadScope = (lines: string[]) => psScope([...PS_HTTPS_GET, ...lines]);
/** A POSIX `set -eu` subshell: any failed line stops the step without closing the user's shell. */
const shScope = (lines: string[]) => ['(', ...['set -eu', ...lines].map(line => `  ${line}`), ')'].join('\n');

/* ---------- boat CLI ---------- */

const GH_MISSING = 'Install GitHub CLI (gh) first to verify boat.';
/** AGENT_SETUP.md Track B4 without install.sh: the pinned release binary is downloaded into a fresh temp dir, checked
 * against its boat_SHA256SUMS line and attested there, and only then made executable and moved into place. boat is
 * never run during the install, an existing ~/.local/bin/boat is untouched if any check fails, no `BOAT_*` variable is
 * read, and the subshell's EXIT trap removes the temp dir without leaking into the user's shell. */
export const BOAT_CLI_INSTALL = ['(', ...[
  'set -eu',
  `command -v gh >/dev/null || { echo "${GH_MISSING}" >&2; false; }`,
  'case "$(uname -s)" in Darwin) os=darwin ;; Linux) os=linux ;; *) echo "Unsupported OS: $(uname -s)" >&2; false ;; esac',
  'case "$(uname -m)" in x86_64|amd64) arch=amd64 ;; arm64|aarch64) arch=arm64 ;; '
    + '*) echo "Unsupported CPU: $(uname -m)" >&2; false ;; esac',
  'asset="boat_${os}_${arch}"',
  'tmp="$(mktemp -d)"',
  `trap 'rm -rf "$tmp"' EXIT`,
  `${CURL} -fsSL -o "$tmp/$asset" "${RELEASE_DOWNLOAD}/$asset"`,
  `${CURL} -fsSL -o "$tmp/boat_SHA256SUMS" "${RELEASE_DOWNLOAD}/boat_SHA256SUMS"`,
  'grep -q " $asset\\$" "$tmp/boat_SHA256SUMS" || { echo "$asset is not listed in boat_SHA256SUMS" >&2; false; }',
  '(cd "$tmp" && grep " $asset\\$" boat_SHA256SUMS | if command -v sha256sum >/dev/null; then sha256sum -c -; else shasum -a 256 -c; fi)',
  `gh attestation verify "$tmp/$asset" ${ATTEST_FLAGS}`,
  // One command per line: under `set -e` a failure inside an `&&` list would not stop the script before the echo.
  'mkdir -p "$HOME/.local/bin"',
  'chmod 0755 "$tmp/$asset"',
  'mv -f "$tmp/$asset" "$HOME/.local/bin/boat"',
  'echo "boat installed to $HOME/.local/bin/boat"',
].map(line => `  ${line}`), ')'].join('\n');
/** The same direct, checked install from PowerShell (AGENT_SETUP.md "Windows (untested)"), stopping on the first error;
 * the temp dir is always removed and `$env:BOAT_*` is never read. */
export const BOAT_CLI_INSTALL_PS = psDownloadScope([
  `if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { throw '${GH_MISSING}' }`,
  "$tmp = Join-Path ([IO.Path]::GetTempPath()) ('boat-' + [guid]::NewGuid().ToString('N'))",
  'New-Item -ItemType Directory -Path $tmp | Out-Null',
  'try {',
  "  $arch = if ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') { 'arm64' } else { 'amd64' }",
  '  $asset = "boat_windows_$arch.exe"',
  '  $file = Join-Path $tmp $asset',
  "  $sums = Join-Path $tmp 'boat_SHA256SUMS'",
  `  & $get "${RELEASE_DOWNLOAD}/$asset" $file`,
  `  & $get '${RELEASE_DOWNLOAD}/boat_SHA256SUMS' $sums`,
  "  $line = Select-String -Path $sums -Pattern (' ' + [regex]::Escape($asset) + '$') | Select-Object -First 1",
  '  if (-not $line) { throw "$asset is not listed in boat_SHA256SUMS" }',
  "  $expected = ($line.Line -split '\\s+')[0]",
  '  $actual = (Get-FileHash -Algorithm SHA256 -Path $file).Hash',
  '  if ($actual -ne $expected) { throw "SHA-256 mismatch for $asset (expected $expected, got $actual)" }',
  `  gh attestation verify $file ${ATTEST_FLAGS}; if ($LASTEXITCODE -ne 0) { throw 'boat attestation failed' }`,
  "  $dir = Join-Path $env:LOCALAPPDATA 'boat\\bin'",
  '  New-Item -ItemType Directory -Force -Path $dir | Out-Null',
  "  Move-Item -Force $file (Join-Path $dir 'boat.exe')",
  `  "boat installed to $(Join-Path $dir 'boat.exe')"`,
  '} finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp }',
]);

/* ---------- ISO download, provenance and flash ---------- */

/** Stage each run beside the destination and remove its files on exit. A failed check leaves the destination intact. */
function windowsDownload(iso: string): string {
  return psDownloadScope([
    `$iso = '${iso}'`,
    "$tmp = Join-Path (Get-Location) ('.pandaos-dl-' + [guid]::NewGuid().ToString('N'))",
    '$null = New-Item -ItemType Directory -Path $tmp',
    'try {',
    '  $file = Join-Path $tmp $iso',
    "  $sums = Join-Path $tmp 'SHA256SUMS'",
    `  & $get "${RELEASE_DOWNLOAD}/$iso" $file`,
    `  & $get '${RELEASE_DOWNLOAD}/SHA256SUMS' $sums`,
    "  $line = Select-String -LiteralPath $sums -Pattern (' ' + [regex]::Escape($iso) + '$') | Select-Object -First 1",
    '  if (-not $line) { throw "$iso is not listed in SHA256SUMS" }',
    "  $expected = ($line.Line -split '\\s+')[0]",
    '  $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash',
    '  if ($actual -ne $expected) { throw "SHA-256 mismatch for $iso (expected $expected, got $actual)" }',
    '  Move-Item -Force -LiteralPath (Join-Path $tmp $iso) -Destination $iso',
    '  "OK $iso"',
    '} finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue -LiteralPath $tmp }',
  ]);
}

/** POSIX: stage on the destination filesystem so the verified ISO can be renamed into place atomically. */
function posixDownload(iso: string, os: PandaOsHostOs): string {
  const sum = os === 'macos' ? 'shasum -a 256' : 'sha256sum';
  return shScope([
    `iso='${iso}'`, `base=${RELEASE_DOWNLOAD}`,
    'tmp="$(mktemp -d ./.pandaos-dl.XXXXXX)"',
    `trap 'rm -rf "$tmp"' EXIT`,
    `${CURL} -fsSL -o "$tmp/$iso" "$base/$iso"`,
    `${CURL} -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS"`,
    `expected="$(awk -v f="$iso" '$2 == f || $2 == "*" f { print $1; exit }' "$tmp/SHA256SUMS")"`,
    `printf '%s\\n' "$expected" | grep -Eqx '[0-9a-f]{64}' || { echo "$iso is not listed in SHA256SUMS" >&2; false; }`,
    `actual="$(${sum} "$tmp/$iso" | cut -d ' ' -f 1)"`,
    '[ "$actual" = "$expected" ] || { echo "SHA-256 mismatch for $iso (expected $expected, got $actual)" >&2; false; }',
    'mv -f "$tmp/$iso" "./$iso"',
    'echo "OK $iso"',
  ]);
}

/** The checked ISO download for `profile`; `note` is appended to the detail (the T3 first-boot note, for example). */
export function downloadBlock(profile: PandaOsProfile, os: PandaOsHostOs, note = ''): PandaOsCommandBlock {
  const iso = isoName(profile);
  const command = os === 'windows' ? windowsDownload(iso) : posixDownload(iso, os);
  return {
    id: 'download', title: `Download and verify the ${profile} ISO`, audience: 'local', command,
    detail: `The download uses a temporary folder in the destination directory and replaces the ISO only after its SHA-256 matches. `
      + `Continue only after this run prints OK. SHA256SUMS comes from the same release, so it only proves the transfer was intact; `
      + `the next step proves provenance.${note}`,
    language: os === 'windows' ? 'powershell' : 'sh',
  };
}

/** Self-contained (`iso` is set again, so it works from the download folder in a fresh terminal) and fail-closed:
 * `VERIFIED <iso>` prints only after the attestation passed, inside a subshell or script block. */
export function attestBlock(os: PandaOsHostOs, isoFile: string): PandaOsCommandBlock {
  const windows = os === 'windows';
  const verify = (iso: string, next: string) => [`gh attestation verify ${iso} --repo ${PANDAOS_REPO} ${next}`,
    `  --signer-workflow ${SIGNER_WORKFLOW} ${next}`, `  --source-ref '${SOURCE_REF}' ${next}`, `  --source-digest ${PANDAOS_V0_2_0_SHA}`];
  const command = windows
    ? ['& {', ...["$ErrorActionPreference = 'Stop'", `$iso = ${psQuote(isoFile)}`, ...verify('$iso', '`'),
      'if ($LASTEXITCODE -ne 0) { throw "ISO attestation failed for $iso" }', '"VERIFIED $iso"'].map(line => `  ${line}`), '}'].join('\n')
    : shScope([`iso='${isoFile}'`, ...verify('"$iso"', '\\'), 'echo "VERIFIED $iso"']);
  return {
    id: 'attest', title: 'Verify the build provenance', audience: 'local', command,
    detail: 'Required: the checksum only proves the download is intact, while gh attestation verify proves GitHub Actions built the ISO '
      + 'from the release tag. Works from your download folder even in a fresh terminal, and prints VERIFIED only when the attestation '
      + 'passed. Install the GitHub CLI if needed, and stop immediately if attestation fails.',
    language: windows ? 'powershell' : 'sh',
  };
}

// Stage and attest as the caller. The privileged script never reads the download pathname.
const MACOS_SHA256 = 'shasum -a 256';
const LINUX_SHA256 = 'sha256sum';
const flashStage = (hash: string) => [
  '  umask 077',
  '  stage=$(mktemp -d "${TMPDIR:-/tmp}/pandaos-flash.XXXXXX")',
  `  trap 'rm -rf "$stage"' EXIT`,
  '  chmod 700 "$stage"',
  '  [ ! -L "$iso" ] && [ -f "$iso" ] || { echo "Select a regular ISO file." >&2; exit 1; }',
  '  cp -- "$iso" "$stage/verified.iso"',
  '  chmod 400 "$stage/verified.iso"',
  `  digest=$(${hash} < "$stage/verified.iso")`,
  "  expected=$(printf '%s\\n' \"$digest\" | awk '{print $1}')",
  '  [ "${#expected}" -eq 64 ]',
  `  gh attestation verify "$stage/verified.iso" ${ATTEST_FLAGS}`,
  `  [ "$digest" = "$(${hash} < "$stage/verified.iso")" ]`,
];
const pinFlashIso = (hash: string) => [
  'umask 077',
  'root_stage=$(mktemp -d /tmp/pandaos-iso-root.XXXXXX)',
  `trap 'rm -rf "$root_stage"' EXIT`,
  'chmod 700 "$root_stage"',
  '[ ! -L "$iso" ] && [ -f "$iso" ] || { echo "The staged ISO was replaced." >&2; exit 1; }',
  'cp -- "$iso" "$root_stage/verified.iso"',
  'chmod 400 "$root_stage/verified.iso"',
  `digest=$(${hash} < "$root_stage/verified.iso")`,
  "actual=$(printf '%s\\n' \"$digest\" | awk '{print $1}')",
  '[ "$actual" = "$expected" ] || { echo "The staged ISO changed after attestation." >&2; exit 1; }',
  'exec 3< "$root_stage/verified.iso"',
];
const MACOS_DISK_IDENTITY = [
  "case \"$disk\" in",
  "  /dev/disk[0-9]*) case \"${disk#/dev/disk}\" in *[!0-9]*) exit 1 ;; esac ;;",
  "  *) exit 1 ;;",
  "esac",
  "base=${disk#/dev/}",
  "raw=/dev/r$base",
  "export LC_ALL=C",
  "disk_identity() {",
  "  info=$(diskutil info \"$disk\") || return 1",
  "  printf '%s\\n' \"$info\" | awk -F':[[:space:]]*' -v base=\"$base\" '",
  "    /^[[:space:]]*Whole:/ { whole = ($2 == \"Yes\") }",
  "    /^[[:space:]]*Part of Whole:/ { part = ($2 == base) }",
  "    /^[[:space:]]*Device Location:/ { external = ($2 == \"External\") }",
  "    /^[[:space:]]*(Device Identifier|Device \\/ Media Name|Media Name|Disk \\/ Partition UUID|Media UUID|Disk Size|Total Size|Protocol|Device Tree Path):/ { identity = identity $0 \"\\n\" }",
  "    /^[[:space:]]*Protocol:/ { usb = ($2 == \"USB\") }",
  "    /^[[:space:]]*(Device \\/ Media Name|Media Name):/ { name = length($2) }",
  "    /^[[:space:]]*(Disk Size|Total Size):/ { size = length($2) }",
  "    END { if (!whole || !part || !external || !usb || !name || !size) exit 1; print identity }'",
  "}",
  'check_disk() {',
  '  current=$(disk_identity) && [ "$identity" = "$current" ] || { echo "The selected external USB disk changed." >&2; exit 1; }',
  '}',
];
const MACOS_FLASH = [
  'disk=$1',
  'iso=$2',
  'expected=$3',
  'identity=$4',
  ...MACOS_DISK_IDENTITY,
  ...pinFlashIso(MACOS_SHA256),
  'check_disk',
  "physical_store_on_target() {",
  "  printf '%s\\n' \"$1\" | awk -v base=\"$base\" '",
  "    /^[[:space:]]*APFS Physical Stores?:/ {",
  "      for (i = 1; i <= NF; i++) {",
  "        device = $i; sub(/^\\/dev\\//, \"\", device); sub(/,$/, \"\", device)",
  "        if (device ~ (\"^\" base \"(s[0-9]+)*$\")) found = 1",
  "      }",
  "    }",
  "    END { exit !found }'",
  "}",
  "mounted_target_disks() {",
  "  mounts=$(mount) || return 1",
  "  devices=$(printf '%s\\n' \"$mounts\" | awk '$1 ~ /^\\/dev\\/disk/ { print $1 }') || return 1",
  "  for dev in $devices; do",
  "    info=$(diskutil info \"$dev\") || return 1",
  "    whole=$(printf '%s\\n' \"$info\" | awk '/^[[:space:]]*Part of Whole:/ { print $NF }') || return 1",
  "    case \"$whole\" in disk[0-9]*) case \"${whole#disk}\" in *[!0-9]*) return 1 ;; esac ;; *) return 1 ;; esac",
  "    if [ \"$whole\" = \"$base\" ] || physical_store_on_target \"$info\" ||",
  "      printf '%s\\n' \"$dev\" | grep -Eq \"^/dev/$base(s[0-9]+)*$\"; then",
  "      printf '%s\\n' \"$whole\"",
  "      continue",
  "    fi",
  "    # The physical store may be listed on the synthesized container only.",
  "    container=$(diskutil info \"/dev/$whole\") || return 1",
  "    if physical_store_on_target \"$container\"; then printf '%s\\n' \"$whole\"; fi",
  "  done",
  "}",
  "mounted=$(mounted_target_disks) || { echo 'Could not inspect mounted disks.' >&2; exit 1; }",
  "for whole in $(printf '%s\\n' \"$mounted\" | sort -u); do",
  "  check_disk",
  "  if [ \"$whole\" != \"$base\" ]; then diskutil unmountDisk \"/dev/$whole\"; fi",
  "done",
  "check_disk",
  "diskutil unmountDisk \"$disk\"",
  "check_disk",
  "remaining=$(mounted_target_disks) || { echo 'Could not recheck mounted disks.' >&2; exit 1; }",
  "[ -z \"$remaining\" ] || { echo 'The selected disk still has mounted volumes.' >&2; exit 1; }",
  'test -c "$raw"',
  'exec 4> "$raw"',
  'check_disk',
  'dd bs=4m <&3 >&4',
].join('\n');

const LINUX_DISK_IDENTITY = [
  'disk_identity() {',
  '  case "$disk" in /dev/disk/by-id/usb-?*) ;; *) return 1 ;; esac',
  '  [ -b "$disk" ] &&',
  '    type=$(lsblk -dnro TYPE "$disk") && [ "$type" = disk ] &&',
  '    transport=$(lsblk -dnro TRAN "$disk") && [ "$transport" = usb ] &&',
  '    removable=$(lsblk -dnro RM "$disk") && [ "$removable" = 1 ] &&',
  '    lsblk -bdnro NAME,MAJ:MIN,TYPE,TRAN,RM,SIZE,MODEL,SERIAL,WWN "$disk" &&',
  "    stat -L -c '%t:%T' \"$disk\"",
  '}',
];
const LINUX_FLASH = [
  'disk=$1',
  'iso=$2',
  'expected=$3',
  'identity=$4',
  ...LINUX_DISK_IDENTITY,
  ...pinFlashIso(LINUX_SHA256),
  'check_disk() {',
  '  current=$(disk_identity) && [ "$identity" = "$current" ] || { echo "The selected USB disk changed." >&2; exit 1; }',
  '}',
  'check_disk',
  'devices=$(lsblk -nrpo PATH,MOUNTPOINT "$disk")',
  "printf '%s\\n' \"$devices\" | while read -r device mountpoint; do",
  '  check_disk',
  '  if [ -n "$mountpoint" ]; then umount --all-targets -- "$device" || exit 1; fi',
  'done',
  'remaining=$(lsblk -nrpo MOUNTPOINT "$disk")',
  '[ -z "$remaining" ] || { echo "The selected USB disk still has mounted volumes." >&2; exit 1; }',
  'check_disk',
  'exec 4> "$disk"',
  'check_disk',
  'expected_device=$(printf "%s\\n" "$identity" | tail -n 1)',
  "actual_device=$(stat -L -c '%t:%T' /proc/self/fd/4)",
  '[ -b /proc/self/fd/4 ] && [ "$actual_device" = "$expected_device" ] || { echo "The opened USB device does not match." >&2; exit 1; }',
  'dd bs=4M conv=fsync status=progress <&3 >&4',
].join('\n');

export function flashBlock(os: PandaOsHostOs, iso: string): PandaOsCommandBlock {
  const gate = `Continue only after the previous step prints VERIFIED ${iso}. `;
  const regate = ' The command attests a private staged ISO copy, then verifies a root-owned copy and uses open file descriptors for the ISO and USB disk. It checks the original disk identity again and requires zero mounted volumes before writing.';
  const flash = (command: string, detail: string, language: PandaOsCommandBlock['language'] = 'sh') =>
    block('flash', 'Flash the USB stick', 'local', language === 'sh' ? `iso='${iso}'\n${command}` : command, gate + detail, { language });
  if (os === 'windows') {
    return flash('https://rufus.ie/\nhttps://etcher.balena.io/', 'Open Rufus (DD image mode) or balenaEtcher, pick the ISO, and '
      + 'double-check the selected USB device before writing.', 'text');
  }
  if (os === 'macos') {
    return flash([
      '(',
      '  set -eu',
      '  disk=/dev/diskN',
      ...MACOS_DISK_IDENTITY,
      '  identity=$(disk_identity) || { echo "Select a whole external USB disk from diskutil list." >&2; exit 1; }',
      ...flashStage(MACOS_SHA256),
      `  sudo sh -eu -c ${shellWord(MACOS_FLASH)} _ "$disk" "$stage/verified.iso" "$expected" "$identity"`,
      ')',
    ].join('\n'), `Find the whole external USB disk in diskutil list and replace diskN with it. Writing erases that disk.${regate}`);
  }
  return flash([
    '(',
    '  set -eu',
    '  disk=/dev/disk/by-id/usb-REPLACE_ME',
    ...LINUX_DISK_IDENTITY,
    '  identity=$(disk_identity) || { echo "Select a whole removable USB disk by its USB disk ID." >&2; exit 1; }',
    ...flashStage(LINUX_SHA256),
    `  sudo sh -eu -c ${shellWord(LINUX_FLASH)} _ "$disk" "$stage/verified.iso" "$expected" "$identity"`,
    ')',
  ].join('\n'), `Use lsblk and ls -l /dev/disk/by-id/usb-* to find the whole removable USB disk, then substitute its exact by-id path. Writing erases that disk.${regate}`);
}

/** The kexec installer download: a subshell where `set -eu` stops the script on a failed download or checksum without
 * closing the root SSH session. The EXIT trap removes the temp dir, and a failed setup exits before downloading. */
export const KEXEC_SCRIPT = ['(', ...[
  'set -eu',
  'KEXEC_TAG=nixos-25.05',
  'KEXEC_ARCHIVE=nixos-kexec-installer-noninteractive-x86_64-linux.tar.gz',
  'KEXEC_SHA256=8c08e3459f28ad2d7cf931ea6075415ef92f5b59ba5d15a10ac60b093f4c1c52',
  `tmp="$(mktemp -d)" && trap 'rm -rf "$tmp"' EXIT && cd "$tmp" || exit 1`,
  `${CURL} -fL -o "$KEXEC_ARCHIVE" "https://github.com/nix-community/nixos-images/releases/download/$KEXEC_TAG/$KEXEC_ARCHIVE"`,
  `printf '%s  %s\\n' "$KEXEC_SHA256" "$KEXEC_ARCHIVE" | sha256sum -c -`,
  'tar -xzf "$KEXEC_ARCHIVE" -C /root',
  '/root/kexec/run',
].map(line => `  ${line}`), ')'].join('\n');

/** The live ISO, the kexec installer and freshly installed PandaOS listen on port 22, whatever the old OS used. */
export const port22Note = (target: PandaOsTargetInput) => target.sshPort && target.sshPort !== 22
  ? ` The live installer and fresh PandaOS listen on port 22, not the old OS’s custom SSH port ${target.sshPort}.` : '';

/** docs/install.md "Hosted server over ssh (kexec)" step 1: the minimal extra.nix network config, matched by MAC.
 * An IPv4 SSH host fills the /32 address; every other value stays a documentation placeholder to replace. */
export function extraNixTemplate(target: PandaOsTargetInput): string {
  const host = bareHost(target.sshHost), ipv4 = isValidIpv4(host) ? host : '';
  return [
    '# extra.nix: replace every example value with the details recorded in the previous step.',
    '{ ... }:',
    'let mac = "aa:bb:cc:dd:ee:ff"; dns = [ "DNS1" "DNS2" ]; in  # uplink MAC and DNS servers',
    '{',
    '  networking.networkmanager.unmanaged = [ "mac:${mac}" ];',
    '  networking.nameservers = dns;',
    '  systemd.network.enable = true;',
    '  systemd.network.wait-online.anyInterface = true;',
    '  systemd.network.networks."10-uplink" = {',
    '    matchConfig.MACAddress = mac;',
    ipv4 ? `    address = [ "${ipv4}/32" "2001:db8:1:2::2/64" ];  # IPv4 from your SSH host; replace or drop the IPv6 example`
      : '    address = [ "203.0.113.10/32" "2001:db8:1:2::2/64" ];  # replace with your static IPv4 /32 and IPv6 /64',
    '    routes = [',
    '      { Gateway = "203.0.113.1"; GatewayOnLink = true; }  # your IPv4 gateway from ip route',
    '      { Gateway = "fe80::1"; }',
    '    ];',
    '    inherit dns;',
    '    networkConfig.IPv6AcceptRA = false;',
    '  };',
    '  # Optional: v0.2.0 pre-configures the published release-signing key (SECURITY.md), so',
    '  # automatic signed updates work. Use "manual" to apply updates by hand instead.',
    '  # pandaos.updates.mode = "manual";',
    '}',
  ].join('\n');
}

const LSBLK = 'lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT';
/** docs/install.md "Hosted server over ssh (kexec)": record the network, kexec into the RAM installer, upload extra.nix
 * and free RAID-held disks, each confirmed with the user before anything changes. */
export function kexecBlocks(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock[] {
  const host = bareHost(target.sshHost) || '<host>', windows = os === 'windows';
  const verifyExtra = 'test -s /root/extra.nix && echo extra-ok && ls /sys/firmware/efi/efivars >/dev/null && echo UEFI';
  // Explicit port 22: the kexec installer listens there even when ~/.ssh/config sets the old OS's custom Port.
  const upload = windows ? psScope([
    `scp -P 22 -- extra.nix ${psQuote(`root@${scpHost(host)}:/root/extra.nix`)}`,
    'if ($LASTEXITCODE -ne 0) { throw "scp exited with code $LASTEXITCODE." }',
    `ssh -p 22 -- ${psQuote(`root@${host}`)} ${psQuote(verifyExtra)}`,
    'if ($LASTEXITCODE -ne 0) { throw "ssh exited with code $LASTEXITCODE." }',
  ]) : `scp -P 22 -- extra.nix ${scpDestination(target.sshHost, '/root/extra.nix')} &&\n`
    + `ssh -p 22 -- root@${orPlaceholder(host, '<host>')} '${verifyExtra}'`;
  const held = `cat /proc/mdstat\n${LSBLK}\n# only after you confirm the exact array and member paths:\n`
    + '# mdadm --stop /dev/mdX\n# mdadm --zero-superblock /dev/<member-partition>';
  return [
    block('record-network', 'Record the server’s network', 'box', 'ip -brief addr\nip route\nip -brief link\ncat /etc/resolv.conf',
      'A wrong network config makes the box unreachable; only the provider’s rescue system gets it back. Keep these details (and the '
        + 'uplink MAC) on this computer for extra.nix: match the uplink by MAC, not by name.'),
    block('kexec', 'Boot the NixOS installer with kexec', 'box', KEXEC_SCRIPT, 'As root on the provider OS. Disks are untouched; SSH comes '
      + 'back in about a minute with the same host keys and root’s authorized_keys. The installer runs from RAM, so nothing on the old '
      + 'disk carries over. nixos-25.05 is a rolling tag: if upstream rebuilds the asset, the SHA-256 check fails closed and nothing '
      + 'boots.'),
    block('extra-template', 'Write extra.nix on this computer', 'local', extraNixTemplate(target), 'Save this as extra.nix on '
      + 'this computer and replace the MAC, addresses, gateway and DNS with the details you recorded. A wrong value makes the box '
      + 'unreachable after the install; only the provider’s rescue system gets it back.', { language: windows ? 'text' : 'nix' }),
    block('upload-extra', 'Upload extra.nix to the live installer', 'local', upload, 'Reconnect, then copy the network config you wrote '
      + `from the recorded details. --extra-config fails if /root/extra.nix is missing.${port22Note(target)}`, { language: windows ? 'powershell' : 'sh' }),
    block('held-disks', 'Free disks held by software RAID', 'box', held, 'panda-install refuses held disks. Stop an array and clear its '
      + 'metadata only after you confirm the exact array and member partitions from lsblk.'),
  ];
}

/** docs/install.md "Hosted server over ssh (kexec)", line 307: the disk and entry numbers are examples. */
export const BOOT_ENTRY = [
  '# replace nvme0n1 with the disk you installed to, and 0001,0002 with the PXE,PandaOS numbers from efibootmgr -v',
  'mount -o subvol=@ /dev/nvme0n1p2 /mnt   # also mount @nix on /mnt/nix to inspect the built etc',
  "efibootmgr -c -d /dev/nvme0n1 -p 1 -L PandaOS -l '\\EFI\\systemd\\systemd-bootx64.efi'",
  'efibootmgr -o 0001,0002                 # keep the provider’s PXE entry first',
].join('\n');
