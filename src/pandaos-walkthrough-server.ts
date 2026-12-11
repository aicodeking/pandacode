/* PandaOS walkthrough, self-hosted boat server layer: DNS records, guest images, the owner key, the boat CLI install,
 * /healthz and the private boat CLI sign-in. Pure and DOM-free. Imports only pandaos-core.ts and
 * pandaos-walkthrough-download.ts; pandaos-walkthrough.ts imports it, never the other way round, so there is no cycle. */
import { PANDAOS_V0_2_0_SHA, PANDAOS_VERSION, boatApiBase, boatOrigin, psQuote, shellWord } from './pandaos-core';
import type { PandaOsCommandBlock, PandaOsHostOs, PandaOsTargetInput } from './pandaos-core';
import {
  ATTEST_FLAGS, BOAT_CLI_INSTALL, BOAT_CLI_INSTALL_PS, CURL, RELEASE_DOWNLOAD, SOURCE_REF, block, psScope,
} from './pandaos-walkthrough-download';

const V0_2_0_SHORT = PANDAOS_V0_2_0_SHA.slice(0, 7);

export const multiTenant = (target: PandaOsTargetInput) => target.profile === 'server' && target.trustMode === 'multi-tenant';
/** Remote installs (kexec and virtual ISO) always build so the box gets your key and domain on first boot; multi-tenant
 * servers must build too (DNS plugin, tenant domains, extra.nix). */
export const usesBuild = (target: PandaOsTargetInput) => target.mode === 'install-remote' || multiTenant(target);
const apiOrigin = (target: PandaOsTargetInput) => target.mode === 'boat-server'
  ? boatOrigin(target.boatApiUrl) || 'https://api.<domain>'
  : `https://api.${target.domain.trim() || '<domain>'}`;

/** Track B1: the DNS records, created before the install so TLS can be issued on first boot. */
export function dnsBlock(target: PandaOsTargetInput): PandaOsCommandBlock {
  const domain = target.domain.trim() || '<domain>';
  const base = { id: 'dns', title: 'Create the DNS records', audience: 'dns' as const, language: 'text' as const };
  if (multiTenant(target)) {
    return {
      ...base,
      detail: 'Multi-tenant hosts put the VM and desktop domains on a registrable domain separate from the API’s (for example '
        + 'ports.example.net and desktops.example.net for api.boat.example.com), replacing the default desktop entries. Point each name at '
        + 'the server’s public IPv4 (A) or working IPv6 (AAAA); keep ssh DNS-only. Confirm they resolve before you install.',
      command: [
        `api.${domain}            A/AAAA  → server  # HTTPS API and dashboard`,
        `ssh.${domain}            A/AAAA  → server  # SSH jump host, TCP 2222`,
        '<desktop-domain>          A/AAAA  → server  # desktop entry point (separate registrable domain)',
        '*.<desktop-domain>        A/AAAA  → server  # per-VM desktops',
        '*.<vm-domain>             A/AAAA  → server  # guest port routes (separate registrable domain)',
      ].join('\n'),
    };
  }
  return {
    ...base,
    detail: 'At your DNS provider, point each name at the server’s public IPv4 (A) or working IPv6 (AAAA). Keep ssh DNS-only. Confirm they '
      + 'resolve before you install.',
    command: [
      `api.${domain}        A/AAAA  → server  # HTTPS API and dashboard`,
      `desktop.${domain}    A/AAAA  → server  # desktop entry point`,
      `*.desktop.${domain}  A/AAAA  → server  # per-VM desktops`,
      `ssh.${domain}        A/AAAA  → server  # SSH jump host, TCP 2222`,
      `*.vm.${domain}       A/AAAA  → server  # guest port routes`,
    ].join('\n'),
  };
}

/** Guest images: a `set -eu` subshell in a fresh temp dir (its EXIT trap removes every download, so a failed run
 * leaves no unattested image behind and no `base`/`attest` leaks into the shell). Each file is checked against its own
 * boat_guest_SHA256SUMS line (never `--ignore-missing`, which passes when a line is missing), all three are attested,
 * and only then imported. */
const GUEST_FILES = ['boat-guest-vmlinux', 'boat-guest-rootfs-slim.ext4.zst'];
/** PandaOS mounts /tmp as tmpfs (`boot.tmp.useTmpfs`), about half the RAM: the ~5 GB full image would hit ENOSPC there
 * on an 8 GiB server. An explicit /var/tmp template is disk-backed and works with GNU and BSD mktemp alike. */
const GUEST_TMP = 'tmp="$(mktemp -d /var/tmp/pandaos-guest.XXXXXX)"';
const GUEST_TMP_NOTE = 'Downloads stage in /var/tmp (on disk, not the RAM-backed /tmp), so staging is limited by free disk space instead of available RAM.';
const GUEST_IMAGES = ['(', ...[
  'set -eu',
  `command -v gh >/dev/null || { echo 'Install gh first (e.g. nix shell nixpkgs#gh) and run gh auth login' >&2; false; }`,
  `base=${RELEASE_DOWNLOAD}`,
  GUEST_TMP,
  `trap 'rm -rf "$tmp"' EXIT`,
  'cd "$tmp"',
  ...[...GUEST_FILES, 'boat_guest_SHA256SUMS'].map(file => `${CURL} -fLO "$base/${file}"`),
  `for f in ${GUEST_FILES.join(' ')}; do`,
  '  grep -q " $f\\$" boat_guest_SHA256SUMS || { echo "$f is not listed in boat_guest_SHA256SUMS" >&2; false; }',
  '  grep " $f\\$" boat_guest_SHA256SUMS | sha256sum -c -',
  'done',
  `for f in boat_guest_SHA256SUMS ${GUEST_FILES.join(' ')}; do`,
  `  gh attestation verify "$f" ${ATTEST_FLAGS}`,
  'done',
  `sudo boat-admin images import ${GUEST_FILES.join(' ')}`,
  'sudo boat-admin images list',
].map(line => `  ${line}`), ')'].join('\n');
/** The full desktop guest image, the same fail-closed way: the kernel and both split parts are checked against their
 * own boat_guest_SHA256SUMS lines and attested (with the manifest), joined with cat, and the reassembled file must
 * match its own manifest line before anything is imported. */
const FULL = 'boat-guest-rootfs-full.ext4.zst';
const FULL_PARTS = ['boat-guest-vmlinux', `${FULL}.part00`, `${FULL}.part01`];
const listedCheck = (file: string) => [
  `  grep -q " ${file}\\$" boat_guest_SHA256SUMS || { echo "${file} is not listed in boat_guest_SHA256SUMS" >&2; false; }`,
  `  grep " ${file}\\$" boat_guest_SHA256SUMS | sha256sum -c -`,
];
const GUEST_IMAGES_FULL = ['(', ...[
  'set -eu',
  `command -v gh >/dev/null || { echo 'Install gh first (e.g. nix shell nixpkgs#gh) and run gh auth login' >&2; false; }`,
  `base=${RELEASE_DOWNLOAD}`,
  GUEST_TMP,
  `trap 'rm -rf "$tmp"' EXIT`,
  'cd "$tmp"',
  ...[...FULL_PARTS, 'boat_guest_SHA256SUMS'].map(file => `${CURL} -fLO "$base/${file}"`),
  `for f in ${FULL_PARTS.join(' ')}; do`,
  ...listedCheck('$f'),
  'done',
  `for f in boat_guest_SHA256SUMS ${FULL_PARTS.join(' ')}; do`,
  `  gh attestation verify "$f" ${ATTEST_FLAGS}`,
  'done',
  `cat ${FULL}.part00 ${FULL}.part01 > ${FULL}`,
  `rm -f ${FULL}.part00 ${FULL}.part01`,
  ...listedCheck(FULL).map(line => line.trimStart()),
  `sudo boat-admin images import boat-guest-vmlinux ${FULL}`,
  'sudo boat-admin images list',
].map(line => `  ${line}`), ')'].join('\n');
export const GUEST_IMAGE_CHOICE = 'Choose one default ubuntu-24.04 image: slim for headless VMs or full for browser-desktop VMs (about 5 GB). '
  + 'Importing full into the default ID replaces slim. To keep both, import slim as the default and add --id ubuntu-24.04-full before '
  + 'the file arguments to the full import command. Declare services.boat.localImages = [ "ubuntu-24.04" "ubuntu-24.04-full" ]; in /etc/pandaos/extra.nix '
  + 'and rebuild to expose the additional image. Keep slim first to make it the default, and preserve other existing entries.';
const GUEST_IMAGES_FULL_DETAIL = GUEST_IMAGE_CHOICE + ' The full image ships in two parts because of GitHub’s release asset limit. '
  + `Downloads are staged in a temp folder removed on exit. ${GUEST_TMP_NOTE} The kernel and both parts must match their own `
  + 'boat_guest_SHA256SUMS lines and pass GitHub attestation along with the manifest. The joined image must also match its manifest line '
  + 'before import. Run gh auth logout on the server after importing unless you still need it.';
const GUEST_IMAGES_DETAIL = GUEST_IMAGE_CHOICE + ' Install gh and sign in first. '
  + `Downloads are staged in a temp folder removed on exit. ${GUEST_TMP_NOTE} The kernel and slim image must match their own `
  + `boat_guest_SHA256SUMS lines. GitHub attestations for both files and the manifest must verify against the ${PANDAOS_VERSION} tag before import. `
  + 'Run gh auth logout on the server after importing unless you still need it.';

// Process arguments are already tokenized by the kernel.
const GATEWAY_DOMAIN_AWK = String.raw`
  /boat[.]localhost/ { placeholder = 1 }
  NR == 1 { next }
  pending { domain = $0; pending = 0; count++; next }
  $0 == "--" { stop = 1 }
  stop { next }
  /^--?domain$/ { pending = 1; next }
  /^--?domain=/ { domain = substr($0, index($0, "=") + 1); count++ }
  END { exit !(count == 1 && !pending && !placeholder && domain == ENVIRON["BOAT_DOMAIN"]) }
`;

export function serverVerifyBlock(target: PandaOsTargetInput): PandaOsCommandBlock {
  const domain = target.domain.trim() || '<domain>';
  return block('server-verify', 'Verify the running server before guest import', 'box', [
    '(',
    '  set -eu',
    '  for u in boatd boat-api boat-gateway caddy; do',
    '    state=$(systemctl show -p ActiveState,NeedDaemonReload --value "$u.service") || exit 1',
    "    printf '%s\\n' \"$state\" | awk '$0 == \"active\" { active++ } $0 == \"no\" { clean++ } END { exit !(NR == 2 && active == 1 && clean == 1) }' || {",
    '      echo "$u is inactive or needs daemon reload." >&2; exit 1;',
    '    }',
    '  done',
    '  pid=$(systemctl show -p MainPID --value boat-gateway.service)',
    '  case "$pid" in ""|0|*[!0-9]*) echo "boat-gateway has no running MainPID." >&2; exit 1 ;; esac',
    '  cmdline="/proc/$pid/cmdline"',
    '  [ -r "$cmdline" ] || { echo "Cannot read the live gateway command line." >&2; exit 1; }',
    '  [ "$(wc -l < "$cmdline")" -eq 0 ] || { echo "Unexpected newline in live gateway arguments." >&2; exit 1; }',
    `  args=$(tr '\\0' '\\n' < "$cmdline") || exit 1`,
    `  printf '%s\\n' "$args" | BOAT_DOMAIN=${shellWord(domain)} awk ${shellWord(GATEWAY_DOMAIN_AWK)} || {`,
    '    echo "The live boat-gateway -domain does not match." >&2; exit 1;',
    '  }',
    '  [ "$(systemctl show -p MainPID --value boat-gateway.service)" = "$pid" ]',
    '  cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params',
    ')',
  ].join('\n'), 'Require all four services to be active with no pending daemon reload and the live gateway domain to match exactly. '
    + 'If the domain check fails, rebuild with your domain. If the kernel parameter comparison exits nonzero, reboot and rerun this check.');
}

function dnsCredentialsBlock(): PandaOsCommandBlock {
  return block('dns-credentials', 'Set DNS provider credentials on first boot', 'private', [
    'sudo install -d -m 0700 /etc/pandaos /var/lib/secrets &&',
    "  sudo sh -eu -c 'umask 077; touch /var/lib/secrets/caddy-dns.env; chmod 600 /var/lib/secrets/caddy-dns.env' &&",
    '  sudoedit /var/lib/secrets/caddy-dns.env &&',
    '  sudo systemctl restart caddy',
  ].join('\n'), 'Run on the installed server in a private terminal after first boot or any required reboot. In the editor, enter '
    + 'the environment variable required by your DNS provider (for example CF_API_TOKEN for Cloudflare) and save before Caddy restarts. '
    + 'Keep the credential out of chat and shell history.');
}

/** Track B3/B4 after the install: verify the running server, import guests, and set up Boat. */
export function serverSetupBlocks(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock[] {
  return [...(multiTenant(target) ? [dnsCredentialsBlock()] : []), serverVerifyBlock(target), healthzBlock(target, os), {
    id: 'guest-images', title: 'Choose slim for headless VMs', detail: GUEST_IMAGES_DETAIL, audience: 'box',
    command: GUEST_IMAGES, language: 'sh',
  }, {
    id: 'guest-images-full', title: 'Choose full for browser-desktop VMs', detail: GUEST_IMAGES_FULL_DETAIL,
    audience: 'box', command: GUEST_IMAGES_FULL, language: 'sh',
  }, {
    id: 'owner-key', title: 'Create the first boat owner key', audience: 'private', language: 'sh',
    detail: 'Run this in a private terminal on the box. Read /root/boat-owner-token (mode 0600) privately on the box and save the key '
      + 'in your password manager.',
    command: 'sudo boat-admin init >/dev/null',
  }, {
    id: 'boat-token-cleanup', title: 'Delete the one-time owner token file', audience: 'box', language: 'sh',
    detail: 'Run this only after you confirm the owner key is saved in your password manager.',
    command: 'sudo rm -f /root/boat-owner-token',
  }, boatCliBlock(os)];
}

/** boat_SHA256SUMS ships with the binaries, so it only proves the transfer; the attestation proves who built them. */
const BOAT_CLI_ATTEST = 'boat_SHA256SUMS only checks transfer integrity; gh attestation verify on the downloaded binary (with '
  + `--signer-workflow, --source-ref ${SOURCE_REF} and --source-digest ${V0_2_0_SHORT}…) checks its GitHub build provenance `
  + '(needs the GitHub CLI signed in). It stops before downloading anything when gh is missing, never runs boat during the install, and '
  + 'leaves an existing boat untouched if any check fails.';
/** AGENT_SETUP.md Track B4: the pinned boat CLI for this computer's OS, gated on checksum and build provenance. */
function boatCliBlock(os: PandaOsHostOs): PandaOsCommandBlock {
  const base = { id: 'boat-cli', title: 'Install the boat CLI', audience: 'local' as const };
  if (os === 'windows') {
    return {
      ...base, command: BOAT_CLI_INSTALL_PS, language: 'powershell',
      detail: `On this computer, in PowerShell: downloads the ${PANDAOS_VERSION} boat_windows binary into a temp folder, checks `
        + 'its SHA-256 against boat_SHA256SUMS, runs gh attestation verify on it, and only then installs it to '
        + '%LOCALAPPDATA%\\boat\\bin\\boat.exe. The Windows binaries are cross-compiled in CI and have not been tested on Windows '
        + `yet (untested). ${BOAT_CLI_ATTEST}`,
    };
  }
  return {
    ...base, command: BOAT_CLI_INSTALL, language: 'sh',
    detail: `On this computer: downloads the ${PANDAOS_VERSION} boat binary for your OS and CPU into a temp folder, checks its `
      + 'SHA-256 against boat_SHA256SUMS, runs gh attestation verify on it, and only then installs it to ~/.local/bin/boat. '
      + `${BOAT_CLI_ATTEST}`,
  };
}

const WINDOWS_BOAT_HTTP = String.raw`
function Read-BoatLine([IO.Stream]$stream) {
  $line = [Text.StringBuilder]::new()
  while (($byte = $stream.ReadByte()) -ne 13) {
    if ($byte -lt 0 -or $byte -eq 10 -or $line.Length -ge 8192) { throw 'Invalid Boat HTTP line.' }
    $null = $line.Append([char]$byte)
  }
  if ($stream.ReadByte() -ne 10) { throw 'Invalid Boat HTTP line ending.' }
  $line.ToString()
}
function Copy-BoatBody([IO.Stream]$source, [IO.Stream]$dest, [long]$length) {
  if ($length -gt (1048576 - $dest.Length)) { throw 'Boat HTTP body is too large.' }
  $buffer = New-Object byte[] 8192
  while ($length -ne 0) {
    $size = if ($length -lt 0) { $buffer.Length } else { [int][Math]::Min($length, $buffer.Length) }
    $count = $source.Read($buffer, 0, $size)
    if ($count -eq 0) {
      if ($length -gt 0) { throw 'Truncated Boat HTTP body.' }
      break
    }
    if ($count -gt (1048576 - $dest.Length)) { throw 'Boat HTTP body is too large.' }
    $dest.Write($buffer, 0, $count)
    if ($length -gt 0) { $length -= $count }
  }
}
function Get-BoatHttp([Uri]$uri, [string]$key, [bool]$readBody) {
  $hostName = $uri.IdnHost.Trim('[', ']')
  # Windows PowerShell 5.1's Uri may expand an IPv6 host (0:0:0:0:0:0:0:1), so an IP literal is compared as an address.
  $literal = $null
  $loopback = $hostName -eq 'localhost' -or ([Net.IPAddress]::TryParse($hostName, [ref]$literal) -and
    ($literal.Equals([Net.IPAddress]::Loopback) -or $literal.Equals([Net.IPAddress]::IPv6Loopback)))
  if ($uri.UserInfo -or ($uri.Scheme -ne 'https' -and ($uri.Scheme -ne 'http' -or -not $loopback -or $key))) {
    throw 'Use HTTPS for remote or authenticated Boat requests.'
  }
  $addresses = [System.Net.Dns]::GetHostAddresses($hostName)
  if (-not $addresses.Length) { throw 'Boat destination did not resolve.' }
  foreach ($address in $addresses) {
    if ($address.IsIPv4MappedToIPv6) { $address = $address.MapToIPv4() }
    $bytes = $address.GetAddressBytes()
    $isLoopback = [Net.IPAddress]::IsLoopback($address)
    $unsafe = if ($bytes.Length -eq 4) {
      ($bytes[0] -eq 169 -and $bytes[1] -eq 254) -or ($bytes[0] -ge 224 -and $bytes[0] -le 239) -or
        $address.Equals([Net.IPAddress]::Any) -or $address.Equals([Net.IPAddress]::Broadcast)
    } else {
      $address.IsIPv6LinkLocal -or $address.IsIPv6Multicast -or $address.Equals([Net.IPAddress]::IPv6Any) -or
        $address.Equals([Net.IPAddress]::Parse('fd00:ec2::254'))
    }
    if ($unsafe -or ($isLoopback -ne $loopback)) { throw 'Unsafe Boat destination address.' }
  }
  $client = $null
  $deadline = [Diagnostics.Stopwatch]::StartNew()
  foreach ($ip in $addresses) {
    $remaining = 15000 - [int]$deadline.ElapsedMilliseconds
    if ($remaining -le 0) { break }
    $candidate = [System.Net.Sockets.TcpClient]::new($ip.AddressFamily)
    try {
      if ($candidate.ConnectAsync($ip, $uri.Port).Wait($remaining)) {
        $client = $candidate
        break
      }
    } catch {
      # Try the next already-validated address after a connection failure.
    } finally {
      if (-not $client) { $candidate.Close() }
    }
  }
  if (-not $client) { throw 'Could not connect to a validated Boat address.' }
  $stream = $null
  try {
    $client.ReceiveTimeout = 15000
    $client.SendTimeout = 15000
    $stream = $client.GetStream()
    if ($uri.Scheme -eq 'https') {
      $stream = [System.Net.Security.SslStream]::new($stream)
      $stream.AuthenticateAsClient($hostName, $null, [System.Security.Authentication.SslProtocols]::Tls12, $false)
    }
    $hostHeader = $hostName
    if ($hostName.Contains(':')) { $hostHeader = '[' + $hostName + ']' }
    if (-not $uri.IsDefaultPort) { $hostHeader += ':' + $uri.Port }
    $crlf = [string][char]13 + [char]10
    $request = "GET $($uri.PathAndQuery) HTTP/1.1" + $crlf + "Host: $hostHeader" + $crlf + 'Connection: close' + $crlf
    if ($key) { $request += "Authorization: Bearer $key" + $crlf }
    $wire = [Text.Encoding]::ASCII.GetBytes($request + $crlf)
    $stream.Write($wire, 0, $wire.Length)
    $stream = [IO.BufferedStream]::new($stream)
    $status = Read-BoatLine $stream
    if ($status -notmatch '^HTTP/1\.[01] ([0-9]{3})( |$)') { throw 'Invalid Boat HTTP status line.' }
    $result = @{ Code = [int]$Matches[1]; Body = '' }
    if ($result.Code -ne 200) { return $result }

    $headers = @{}
    for ($i = 0; ; $i++) {
      $line = Read-BoatLine $stream
      if (-not $line) { break }
      if ($i -ge 100 -or $line -notmatch '^([A-Za-z0-9-]+):[ \t]*(.*)$') { throw 'Invalid Boat HTTP headers.' }
      $name = $Matches[1]
      if ($name -in @('Content-Length', 'Transfer-Encoding') -and $headers.ContainsKey($name)) {
        throw 'Duplicate Boat HTTP framing header.'
      }
      $headers[$name] = $Matches[2].Trim()
    }
    if (-not $readBody) { return $result }

    $body = [IO.MemoryStream]::new()
    try {
      if ($headers.ContainsKey('Transfer-Encoding')) {
        if ($headers['Transfer-Encoding'] -ine 'chunked' -or $headers.ContainsKey('Content-Length')) { throw 'Invalid Boat HTTP transfer encoding.' }
        while ($true) {
          $chunk = Read-BoatLine $stream
          if ($chunk -notmatch '^([0-9a-fA-F]{1,8})(?:;.*)?$') { throw 'Invalid Boat HTTP chunk size.' }
          $size = [Convert]::ToInt64($Matches[1], 16)
          if ($size -eq 0) {
            for ($i = 0; ; $i++) {
              $trailer = Read-BoatLine $stream
              if (-not $trailer) { break }
              if ($i -ge 100 -or $trailer -notmatch '^[A-Za-z0-9-]+:') { throw 'Invalid Boat HTTP trailers.' }
            }
            break
          }
          Copy-BoatBody $stream $body $size
          if ((Read-BoatLine $stream) -ne '') { throw 'Invalid Boat HTTP chunk ending.' }
        }
      } elseif ($headers.ContainsKey('Content-Length')) {
        if ($headers['Content-Length'] -notmatch '^[0-9]{1,10}$') { throw 'Invalid Boat HTTP content length.' }
        Copy-BoatBody $stream $body ([long]$headers['Content-Length'])
      } else {
        Copy-BoatBody $stream $body -1
      }
      $result.Body = [Text.UTF8Encoding]::new($false, $true).GetString($body.ToArray())
    } finally { $body.Dispose() }
    return $result
  } finally {
    try { if ($stream) { $stream.Dispose() } } finally { $client.Close() }
  }
}
`;

function windowsStatus(url: string, authenticated = false): string[] {
  return [
    ...WINDOWS_BOAT_HTTP.trim().split('\n'),
    `$result = Get-BoatHttp ([Uri]${psQuote(url)}) ${authenticated ? '$key $true' : "'' $false"}`,
    '$code = $result.Code',
    ...(authenticated ? ['$body = $result.Body'] : []),
  ];
}

/** Print OK only for a direct HTTP 200. Remote origins require HTTPS and TLS 1.2+ on both shells. */
const LOOPBACK_HTTP = /^http:\/\/(?:127\.0\.0\.1|localhost|\[::1\])(?::\d+)?$/i;
const HTTPS_ONLY = "--proto '=https' --tlsv1.2";
// Check every DNS answer, then give curl only the checked addresses. Normalise IPv6 before
// checking mapped IPv4, IMDS and loopback, since resolvers use different textual forms.
const BOAT_ADDRESSES_AWK = String.raw`
  function ipv4(ip, octets, i) {
    if (split(ip, octets, ".") != 4) return 0
    for (i = 1; i <= 4; i++)
      if (octets[i] !~ /^(0|[1-9][0-9]*)$/ || octets[i] > 255) return 0
    return 1
  }
  function safe4(a, b, c, d) {
    return a != 127 && !(a == 169 && b == 254) && !(a >= 224 && a <= 239) &&
      !(a == 255 && b == 255 && c == 255 && d == 255) && (a || b || c || d)
  }
  function hex(s, i, n) {
    for (i = 1; i <= length(s); i++) n = n * 16 + index("0123456789abcdef", substr(s, i, 1)) - 1
    return n
  }
  function ipv6(ip, halves, left, right, n, m, i, gap, last, octets, out) {
    if (ip ~ /[.]/) {
      last = ip; sub(/^.*:/, "", last)
      if (!ipv4(last, octets)) return ""
      ip = substr(ip, 1, length(ip) - length(last)) sprintf("%x:%x", octets[1]*256+octets[2], octets[3]*256+octets[4])
    }
    if (split(tolower(ip), halves, "::") > 2) return ""
    n = halves[1] == "" ? 0 : split(halves[1], left, ":")
    m = halves[2] == "" ? 0 : split(halves[2], right, ":")
    gap = 8 - n - m
    if (ip ~ /::/ ? gap < 1 : gap != 0) return ""
    for (i = 1; i <= n; i++) {
      if (left[i] !~ /^[0-9a-f]+$/ || length(left[i]) > 4) return ""
      out = out substr("0000" left[i], length(left[i]) + 1)
    }
    for (i = 1; i <= gap; i++) out = out "0000"
    for (i = 1; i <= m; i++) {
      if (right[i] !~ /^[0-9a-f]+$/ || length(right[i]) > 4) return ""
      out = out substr("0000" right[i], length(right[i]) + 1)
    }
    return out
  }
  NF {
    ip = $0
    if (ip ~ /:/) {
      expanded = ipv6(ip)
      if (expanded == "" || expanded ~ /^(fe[89ab]|ff)/ ||
          expanded ~ /^0000000000000000000000000000000[01]$/ ||
          expanded == "fd000ec2000000000000000000000254") { refused = 1; exit }
      if (expanded ~ /^00000000000000000000ffff/ &&
          !safe4(hex(substr(expanded, 25, 2)), hex(substr(expanded, 27, 2)),
                 hex(substr(expanded, 29, 2)), hex(substr(expanded, 31, 2)))) { refused = 1; exit }
      ip = "[" ip "]"
    } else if (!ipv4(ip, bytes) || !safe4(bytes[1], bytes[2], bytes[3], bytes[4])) { refused = 1; exit }
    if (!seen[ip]++) addresses = addresses (addresses == "" ? "" : ",") ip
  }
  END { if (refused || addresses == "") exit 1; print addresses }
`;

const RESOLVE_BOAT_PY = 'import socket, sys; print("\\n".join(addr[4][0] for addr in socket.getaddrinfo(sys.argv[1], None, type=socket.SOCK_STREAM)))';

function posixDestinationGuard(url: string): string[] {
  return [
    `  url=${shellWord(url)}`,
    '  authority=${url#*://}; authority=${authority%%/*}',
    '  case "$authority" in',
    '    \\[*\\]*) host=${authority#\\[}; host=${host%%\\]*}; port=${authority#*\\]} ;;',
    '    *) host=${authority%%:*}; port=${authority#"$host"} ;;',
    '  esac',
    '  case "$url" in https://*) default_port=443 ;; http://*) default_port=80 ;; *) exit 1 ;; esac',
    '  port=${port#:}; port=${port:-$default_port}',
    '  set --',
    '  case "$host" in',
    '    localhost) set -- --resolve "localhost:$port:127.0.0.1,[::1]" ;;',
    '    127.0.0.1|::1) ;;',
    '    *)',
    '      case "$host" in',
    '        *:*) addresses=$host ;;',
    '        *[!0-9.]*)',
    '          addresses=$(getent ahosts "$host" 2>/dev/null | awk \'{print $1}\')',
    '          if [ -z "$addresses" ]; then',
    '            addresses=$(dscacheutil -q host -a name "$host" 2>/dev/null | awk \'/^i(p|pv6)_address:/ {for (i = 2; i <= NF; i++) print $i}\')',
    '          fi',
    '          if [ -z "$addresses" ]; then',
    `            addresses=$(python3 -c ${shellWord(RESOLVE_BOAT_PY)} "$host" 2>/dev/null) || addresses=`,
    '          fi ;;',
    '        *) addresses=$host ;;',
    '      esac',
    `      ips=$(printf '%s\\n' "$addresses" | LC_ALL=C awk ${shellWord(BOAT_ADDRESSES_AWK)}) || {`,
    '        echo "Unsafe or unresolved Boat destination." >&2; exit 1;',
    '      }',
    '      case "$host" in *:*) ;; *[!0-9.]*) set -- --resolve "$host:$port:$ips" ;; esac',
    '      ;;',
    '  esac',
  ];
}

function posixStatus(url: string, proto: string): string {
  return [
    '(',
    ...posixDestinationGuard(url),
    `  code=$(curl -q -sS --noproxy '*' ${proto} --max-redirs 0 --globoff "$@" -o /dev/null -w '%{http_code}' "$url" </dev/null) &&`,
    '  [ "$code" = 200 ] && echo OK',
    ')',
  ].join('\n');
}
export function healthCheckCommand(target: PandaOsTargetInput, os: PandaOsHostOs): string {
  const origin = apiOrigin(target), loopback = LOOPBACK_HTTP.test(origin), url = `${origin}/healthz`;
  if (os !== 'windows') {
    if (!loopback && !origin.startsWith('https://')) return "echo 'Use HTTPS for remote /healthz checks.' >&2; false";
    return posixStatus(url, loopback ? "--proto '=http,https'" : HTTPS_ONLY);
  }
  if (!loopback && !origin.startsWith('https://')) return "throw 'Use HTTPS for remote /healthz checks.'";
  return psScope([
    ...windowsStatus(url),
    'if ($code -ne 200) { throw "HTTP $code" }',
    "'OK'",
  ]);
}

function boatLoginBase(target: PandaOsTargetInput): string {
  const url = target.mode === 'boat-server' ? boatApiBase(target.boatApiUrl) || apiOrigin(target) : apiOrigin(target);
  return url.startsWith('https://') ? url.replace(/\/(?:api\/)?v1$/, '').replace(/\/+$/, '') : 'https://<boat-api-host>';
}

function endpointSlug(base: string): string {
  // FNV-1a over the exact endpoint, including its port and proxy prefix.
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(base)) hash = Math.imul(hash ^ byte, 0x01000193);
  const prefix = base.slice('https://'.length).toLowerCase().replace(/[^a-z0-9.-]+/g, '-').slice(0, 64);
  return `${prefix}-${(hash >>> 0).toString(16).padStart(8, '0')}`;
}

const posixConfigDir = '$HOME/.config/boat/servers';
const windowsConfigDir = String.raw`.config\boat\servers`;

export function boatEndpointConfigHint(target: PandaOsTargetInput, os: PandaOsHostOs): string {
  const file = `${endpointSlug(boatLoginBase(target))}.json`;
  return os === 'windows' ? `%USERPROFILE%\\${windowsConfigDir}\\${file}` : `${posixConfigDir}/${file}`;
}

const BAD_KEY = 'Pipe exactly one boat API key (no whitespace, control characters, quotes or backslashes).';
const BAD_CONFIG = 'Missing or invalid Boat config for this endpoint. Run the private sign-in step.';
const NOT_200 = 'Expected HTTP 200 from the authenticated /v1/me with zero redirects; got';
const AMBIENT_BOAT = 'BOAT_API_KEY BOAT_API_URL BOAT_URL';
const PROXY_ENV = 'HTTP_PROXY HTTPS_PROXY ALL_PROXY';
const CLI_ENV = [PROXY_ENV, PROXY_ENV.toLowerCase(), AMBIENT_BOAT].join(' ').split(' ');
export const BOAT_CLI_ENDPOINT_NOTE = 'Before each follow-up Boat CLI command, rerun the generated boat-whoami check for the same direct HTTPS endpoint '
  + 'and proceed only after it verifies HTTP 200. The built-in PandaCode Connect enforces strict no-redirect IP pinning on every call. '
  + 'The pinned upstream Boat CLI follows HTTP redirects on 3xx responses. Never run it against an untrusted redirecting endpoint.';

export function boatCliInvocation(os: PandaOsHostOs, config: string): string[] {
  return os === 'windows' ? [
    `Remove-Item ${CLI_ENV.map(name => 'Env:' + name).join(',')} -ErrorAction SilentlyContinue`,
    `$env:BOAT_CONFIG = Join-Path $env:USERPROFILE ${psQuote(config)}`,
    String.raw`& "$env:LOCALAPPDATA\boat\bin\boat.exe" ...`,
  ] : [
    `env ${CLI_ENV.map(name => '-u ' + name).join(' ')} BOAT_CONFIG="${config}" "$HOME/.local/bin/boat" ...`,
  ];
}
// Boat tokens are printable ASCII; also refuse characters that can break the JSON or curl config.
const POSIX_KEY_PATTERN = String.raw`([^!-~]|["\\])`;
const PS_KEY_PATTERN = String.raw`([^!-~]|["\\])`;

// Validate the two account IDs with stock awk and extract the optional account summary.
const ACCOUNT_JSON_AWK = String.raw`
  function nextToken() {
    sub(/^[ \t\r\n]+/, "", input)
    if (match(input, /^"(\\(["\\\/bfnrt]|u[0-9a-fA-F][0-9a-fA-F][0-9a-fA-F][0-9a-fA-F])|[^"\\[:cntrl:]])*"/) ||
        match(input, /^-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?/) ||
        match(input, /^(true|false|null|[][{}:,])/)) {
      token = substr(input, 1, RLENGTH)
      input = substr(input, RLENGTH + 1)
    } else token = ""
  }
  function value(path, depth,    key, child, closeToken, seenUser, seenTeam, seenId, high, low) {
    if (depth > 64 || !length(token)) exit 1
    if (path == "user.id" || path == "team.id") {
      if (token !~ /^"/ || length(token) <= 2) exit 1
      ids++
    }
    if ((path == "user.name" || path == "team.name" || path == "role") && token ~ /^"/) summary[path] = token
    if ((path == "root" || path == "user" || path == "team") && token != "{") exit 1
    if (token == "{" || token == "[") {
      closeToken = token == "{" ? "}" : "]"
      nextToken()
      if (token != closeToken) {
        while (1) {
          child = ""
          if (closeToken == "}") {
            if (token !~ /^"/) exit 1
            key = token
            # Normalize escaped ASCII in keys so duplicate identity fields cannot shadow a match.
            while (match(key, /\\u00[2-7][0-9a-fA-F]/)) {
              child = tolower(substr(key, RSTART + 4, 2))
              high = index("0123456789abcdef", substr(child, 1, 1)) - 1
              low = index("0123456789abcdef", substr(child, 2, 1)) - 1
              key = substr(key, 1, RSTART - 1) sprintf("%c", 16 * high + low) substr(key, RSTART + RLENGTH)
            }
            child = ""
            if (path == "root" && key == "\"user\"") { if (seenUser++) exit 1; child = "user" }
            if (path == "root" && key == "\"team\"") { if (seenTeam++) exit 1; child = "team" }
            if ((path == "user" || path == "team") && key == "\"id\"") { if (seenId++) exit 1; child = path ".id" }
            if (path == "root" && key == "\"role\"") child = "role"
            if ((path == "user" || path == "team") && key == "\"name\"") child = path ".name"
            nextToken()
            if (token != ":") exit 1
            nextToken()
          }
          value(child, depth + 1)
          if (token == closeToken) break
          if (token != ",") exit 1
          nextToken()
        }
      }
    } else if (token !~ /^("|-?[0-9]|true$|false$|null$)/) exit 1
    nextToken()
  }
  { input = input $0 "\n" }
  END {
    nextToken()
    value("root", 0)
    if (input != "" || token != "" || ids != 2) exit 1
    printf "{\"user\":%s,\"team\":%s,\"role\":%s}\n",
      ("user.name" in summary ? summary["user.name"] : "null"),
      ("team.name" in summary ? summary["team.name"] : "null"),
      ("role" in summary ? summary["role"] : "null")
  }
`;

function posixAccountCommand(base: string, slug: string, login: boolean): string {
  const prefix = `{"url":${JSON.stringify(base)},"key":"`;
  const keyCheck = `length(key) && key !~ /${POSIX_KEY_PATTERN}/ && index(key, sprintf("%c", 39)) == 0`;
  const readKey = login
    ? `key=$(LC_ALL=C awk 'NR == 1 { key = $0 } END { if (NR != 1 || !(${keyCheck})) exit 1; print key }')`
    : `key=$(BOAT_JSON_PREFIX=${shellWord(prefix)} LC_ALL=C awk '
    NR == 1 {
      prefix = ENVIRON["BOAT_JSON_PREFIX"]; n = length(prefix)
      if (substr($0, 1, n) != prefix || substr($0, length($0) - 1) != sprintf("%c}", 34)) exit 1
      key = substr($0, n + 1, length($0) - n - 2)
    }
    END { if (NR != 1 || !(${keyCheck})) exit 1; print key }
  ' "$config" 2>/dev/null)`;
  return [
    '(',
    '  set +x',
    '  set +a',
    `  unset key ${AMBIENT_BOAT}`,
    '  umask 077',
    `  dir="${posixConfigDir}"`,
    `  config="$dir/${slug}.json"`,
    ...posixDestinationGuard(`${base}/v1/me`),
    `  ${readKey} || { echo '${login ? BAD_KEY : BAD_CONFIG}' >&2; exit 1; }`,
    '  body=$(mktemp) || exit 1',
    '  tmp=',
    `  trap 'rm -f "$body"; if [ -n "$tmp" ]; then rm -f "$tmp"; fi' 0`,
    '  chmod 600 "$body" || exit 1',
    `  code=$(printf 'header = "Authorization: Bearer %s"\\n' "$key" | curl -q -s --noproxy '*' ${HTTPS_ONLY} --max-redirs 0 --globoff "$@" `
      + `--connect-timeout 15 --max-time 30 -o "$body" -w '%{http_code}' -K - "$url") || code=000`,
    `  [ "$code" = 200 ] || { echo "${NOT_200} $code." >&2; exit 1; }`,
    `  summary=$(LC_ALL=C awk ${shellWord(ACCOUNT_JSON_AWK)} "$body" 2>/dev/null) || { echo "Invalid Boat account response." >&2; exit 1; }`,
    ...(login ? [
      '  mkdir -p "$dir" && chmod 700 "$dir" || exit 1',
      '  tmp=$(mktemp "$dir/.login.XXXXXX") || exit 1',
      `  chmod 600 "$tmp" && printf '%s%s"}\\n' ${shellWord(prefix)} "$key" >"$tmp" && [ ! -d "$config" ] && mv -f "$tmp" "$config" || exit 1`,
      `  printf 'Verified Boat account. BOAT_CONFIG=%s\\n' "$config"`,
      `  printf '%s\\n' ${shellWord(BOAT_CLI_ENDPOINT_NOTE)}`,
      ...boatCliInvocation('linux', `${posixConfigDir}/${slug}.json`).map(line => `  printf '%s\\n' ${shellWord(line)}`),
    ] : [
      `  printf 'Verified Boat account at %s (HTTP 200).\\n' ${shellWord(base)}`,
      `  case "$summary" in ''|*"$key"*|*'\\'*) ;; *) printf '%s\\n' "$summary" ;; esac`,
    ]),
    ')',
  ].join('\n');
}

function windowsAccountCommand(base: string, slug: string, login: boolean): string {
  const relativeConfig = `${windowsConfigDir}\\${slug}.json`;
  return psScope([
    ...AMBIENT_BOAT.split(' ').map(name => `Remove-Item Env:${name} -ErrorAction SilentlyContinue`),
    `$config = Join-Path $env:USERPROFILE ${psQuote(relativeConfig)}`,
    `$base = ${psQuote(base)}`,
    ...(login ? [
      '$key = (@($input) | ForEach-Object { [string]$_ }) -join [char]10',
      String.raw`if (-not $key -and [Console]::IsInputRedirected) { $key = [Console]::In.ReadToEnd() -replace '\r?\n\z', '' }`,
    ] : [
      'try {',
      '  $json = [IO.File]::ReadAllText($config)',
      String.raw`  if ($json -notmatch '^\s*\{') { throw 'Expected a config object.' }`,
      '  $saved = ConvertFrom-Json -InputObject $json',
      `} catch { throw '${BAD_CONFIG}' }`,
      `if ($saved.url -isnot [string] -or -not ($saved.url -ceq $base)) { throw '${BAD_CONFIG}' }`,
      '$key = $saved.key',
    ]),
    `if ($key -isnot [string] -or -not $key -or $key -match ${psQuote(PS_KEY_PATTERN + "|'")}) { throw '${login ? BAD_KEY : BAD_CONFIG}' }`,
    ...windowsStatus(`${base}/v1/me`, true),
    `if ($code -ne 200) { throw "${NOT_200} $code." }`,
    'try {',
    String.raw`  if ($body -notmatch '^\s*\{') { throw 'Expected an account object.' }`,
    '  $account = ConvertFrom-Json -InputObject $body -ErrorAction Stop',
    "} catch { throw 'Invalid Boat account response.' }",
    "if (-not ($account.user.id -is [string] -and $account.user.id -and $account.team.id -is [string] -and $account.team.id)) { throw 'Invalid Boat account response.' }",
    ...(login ? [
      '$dir = Split-Path -Parent $config',
      '$null = [IO.Directory]::CreateDirectory($dir)',
      "$tmp = Join-Path $dir ('.login-' + [guid]::NewGuid().ToString('N'))",
      '$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User',
      '$acl = New-Object Security.AccessControl.FileSecurity',
      '$acl.SetOwner($sid)',
      '$acl.SetAccessRuleProtection($true, $false)',
      "$acl.SetAccessRule([Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', 'Allow'))",
      'try {',
      '  $file = [IO.File]::Open($tmp, [IO.FileMode]::CreateNew)',
      '  $file.Dispose()',
      '  Set-Acl -LiteralPath $tmp -AclObject $acl',
      '  $json = [ordered]@{ url = $base; key = $key } | ConvertTo-Json -Compress',
      '  [IO.File]::WriteAllText($tmp, $json + [char]10)',
      '  # Rename on the same volume without inheriting the previous config ACL.',
      '  if (-not ("PandaOsBoatConfig" -as [type])) {',
      "    Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public static class PandaOsBoatConfig { [DllImport(\"kernel32.dll\", CharSet = CharSet.Unicode)] public static extern bool MoveFileEx(string source, string destination, int flags); }'",
      '  }',
      "  if (-not [PandaOsBoatConfig]::MoveFileEx($tmp, $config, 1)) { throw 'Could not save the Boat config.' }",
      '} finally { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }',
      '"Verified Boat account. BOAT_CONFIG=$config"',
      psQuote(BOAT_CLI_ENDPOINT_NOTE),
      ...boatCliInvocation('windows', relativeConfig).map(psQuote),
    ] : [
      '"Verified Boat account at $base (HTTP 200)."',
      '$summary = [ordered]@{ user = $account.user.name; team = $account.team.name; role = $account.role } | ConvertTo-Json -Compress',
      'if (-not $summary.Contains($key)) { $summary }',
    ]),
  ]);
}

function boatAccountCommand(target: PandaOsTargetInput, os: PandaOsHostOs, login: boolean): string {
  const base = boatLoginBase(target), slug = endpointSlug(base);
  return os === 'windows' ? windowsAccountCommand(base, slug, login) : posixAccountCommand(base, slug, login);
}

export const boatLoginCommand = (target: PandaOsTargetInput, os: PandaOsHostOs) => boatAccountCommand(target, os, true);
export const boatWhoamiCommand = (target: PandaOsTargetInput, os: PandaOsHostOs) => boatAccountCommand(target, os, false);

export const BOAT_LOGIN_GUARD = 'This step reads the key once from stdin, verifies the account via HTTPS with TLS 1.2+ and zero redirects, '
  + 'and saves a private per-endpoint BOAT_CONFIG only after a direct HTTP 200 with valid user and team IDs. The pinned Boat CLI is installed and attested separately.';

function healthzBlock(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock {
  return block('healthz', 'Check the boat API is up', 'local', healthCheckCommand(target, os),
    'Prints OK only for a 200 answer (a redirect or error fails), once DNS points at the server and TLS is issued.',
    { language: os === 'windows' ? 'powershell' : 'sh' });
}

/** Reaching a running boat server: /healthz, a private CLI sign-in, and the key in PandaCode. The origin is always
 * quoted (validation already refuses shell symbols; quoting keeps a placeholder or odd host inert too). */
export function boatClientBlocks(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock[] {
  const windows = os === 'windows', language = windows ? 'powershell' : 'sh', whoami = boatWhoamiCommand(target, os);
  return [
    ...(target.mode === 'boat-server' ? [healthzBlock(target, os), boatCliBlock(os)] : []),
    // Two blocks, never one paste: without bracketed paste a following `boat whoami` line would be read as the key.
    block('boat-login', 'Sign the boat CLI in', 'private', boatLoginCommand(target, os),
      `Use a direct https:// URL. ${BOAT_LOGIN_GUARD} Pipe the key from your password manager into the whole command`
      + ` in a private terminal${windows ? '.' : ' (it is one ( … ) subshell, so the pipe feeds all of it).'}`, { language }),
    block('boat-whoami', 'Check the boat CLI sign-in', 'local', whoami,
      'Checks the saved per-endpoint config and verifies the account over HTTPS with TLS 1.2+ and zero redirects.', { language }),
    block('boat-connect', 'Connect boat in PandaCode', 'local', '', 'Paste the API URL and key here. The key goes to PandaCode’s secret '
      + 'store, never to pandaos.json.', { language: 'text', detects: 'boat-connected' }),
  ];
}
