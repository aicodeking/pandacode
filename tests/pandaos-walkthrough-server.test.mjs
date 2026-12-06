import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';

// pandaos-core.ts imports './approval-modes' without an extension, as Vite resolves it: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));

// Server install and client walkthroughs, including platform-specific boat and health-check commands.
const {
  AUDIENCE_LABELS, PANDAOS_VERSION, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, T3_KEXEC_NOTE, T3_RETURN_TO_RELEASE, T3_UPDATE_COMMAND,
  buildInstallAgentPrompt, buildChecklist, buildSetupCommands, checklistProgress, defaultTarget,
} = await import('../src/pandaos-model.ts');
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const usbServer = (over = {}) => target('install-usb', { profile: 'server', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const block = (blocks, id) => blocks.find(item => item.id === id);
const ids = blocks => blocks.map(item => item.id);
const OSES = ['macos', 'linux', 'windows'];
const NO_LIVE = { remoteSignedIn: false, matchedDeviceOnline: false, boatConnected: false };
/** The Sigstore identity is lowercase (R8): `AICodeKing/...` fails on real artifacts. */
const SIGNER = 'aicodeking/pandaos/.github/workflows/release.yml';
const REBUILD = 'sudo nixos-rebuild switch --flake /etc/pandaos#pandaos';
const REBOOT_CHECK = '{ cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot; }';
/** The fail-closed POSIX /healthz: no redirect following, OK only on a 200; plain http only on a loopback origin. */
const HEALTH_PROTO = "--proto '=https' --tlsv1.2", LOOPBACK_PROTO = "--proto '=http,https'";
function assertHealth(command, url, proto = HEALTH_PROTO) {
  assert.ok(command.split('\n').includes(`  url=${url}`), url);
  assert.ok(command.includes(`curl -q -sS --noproxy '*' ${proto} --max-redirs 0 --globoff "$@" -o /dev/null -w '%{http_code}' "$url" </dev/null`));
  assert.match(command, /\[ "\$code" = 200 \] && echo OK/);
}
const loginSh = (base, me = base + '/v1/me') => ({ base, me });
function assertAccount(command, me, os) {
  assert.ok(command.includes(me), command);
  assert.doesNotMatch(command, /--api-url|--key-stdin|gh attestation verify/);
  assert.match(command, os === 'windows' ? /ConnectAsync\(\$ip, \$uri\.Port\)[\s\S]*AuthenticateAsClient\(\$hostName,[^\n]*Tls12[\s\S]*Bearer \$key/
    : /Authorization: Bearer %s.*curl -q -s --noproxy '\*' --proto '=https' --tlsv1\.2 --max-redirs 0.*-K -/);
}
const assertWhoami = (command, base, os) => assertAccount(command, base + '/v1/me', os);
function assertLogin(command, { me }, os) {
  assertAccount(command, me.replaceAll("'", ''), os);
  assert.match(command, /BOAT_CONFIG=/);
}
const matches = (text, res, label) => { for (const re of res) assert.match(text, re, label); };
const misses = (text, res, label) => { for (const re of res) assert.doesNotMatch(text, re, label); };
const SERVER_TAIL = ['server-verify', 'healthz', 'guest-images', 'guest-images-full', 'owner-key', 'boat-token-cleanup', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect'];
const CONNECT_TAIL = ['local-connect', 'panda-connect', 'panda-connect-verify', 'agent-clis', 'agent-sign-in', 'agent-doctor'];

test('remote kexec install: the complete walkthrough in order, DNS before the install', () => {
  const blocks = buildSetupCommands(remote({ deviceName: 'srv' }));
  assert.deepEqual(ids(blocks), ['preflight', 'dns', 'record-network', 'kexec', 'extra-template', 'upload-extra', 'held-disks', 'launch-agent',
    'install', 'boot-entry',
    ...SERVER_TAIL, ...CONNECT_TAIL]);
  assert.deepEqual([block(blocks, 'first-boot-rebuild'), ids(blocks).indexOf('dns') < ids(blocks).indexOf('install')], [undefined, true]);
  const headless = buildSetupCommands(remote({ profile: 'headless' }));
  assert.deepEqual(ids(headless), ['preflight', 'record-network', 'kexec', 'extra-template', 'upload-extra', 'held-disks', 'launch-agent',
    'install', 'boot-entry',
    ...CONNECT_TAIL]);
});
test('remote virtual ISO: verify the download, boot from the provider console, then connect to the live ISO', () => {
  const setup = remote({ installMethod: 'iso', sshHost: '', sshUser: '' });
  for (const os of OSES) {
    const blocks = buildSetupCommands(setup, os);
    assert.deepEqual(ids(blocks), ['dns', 'download', 'attest', 'iso-boot', 'launch-agent', 'install', 'iso-reboot',
      ...SERVER_TAIL, ...CONNECT_TAIL], os);
    const boot = block(blocks, 'iso-boot');
    assert.match(boot.detail, /^Mount the verified ISO from the provider’s virtual media or rescue console.*check the live IP/);
    assert.match(boot.detail, /scp -P 22 -- extra\.nix .+panda@<live-iso-ip>.+\/home\/panda\/extra\.nix/);
    assert.match(boot.command, /^# ssh -p 22 -- 'panda@<live-iso-ip>'$/m);
    for (const id of ['kexec', 'record-network', 'upload-extra', 'held-disks', 'first-boot-rebuild']) assert.equal(block(blocks, id), undefined, `${os}/${id}`);
    assert.match(block(blocks, 'download').command, new RegExp(`pandaos-${PANDAOS_VERSION}-server-x86_64-linux\\.iso`));
    const define = os === 'windows' ? "  $iso = 'pandaos-v0.2.0-server-x86_64-linux.iso'" : "  iso='pandaos-v0.2.0-server-x86_64-linux.iso'";
    assert.equal(block(blocks, 'attest').command.split('\n')[2], define, os);
    assert.match(block(blocks, 'attest').command, new RegExp(
      `\\n {2}gh attestation verify .*--signer-workflow ${SIGNER}.*--source-digest ${PANDAOS_V0_2_0_SHA}\\n`, 's'));
    // VERIFIED prints only as the scope's last statement, after the attestation passed.
    const attested = os === 'windows'
      ? /\n {2}if \(\$LASTEXITCODE -ne 0\) \{ throw "ISO attestation failed for \$iso" \}\n {2}"VERIFIED \$iso"\n\}$/
      : /\n {2}echo "VERIFIED \$iso"\n\)$/;
    assert.match(block(blocks, 'attest').command, attested, os);
  }
  const mac = buildSetupCommands(setup, 'macos');
  const boot = block(buildSetupCommands(remote({ installMethod: 'iso', sshPort: 2222 })), 'iso-boot');
  matches(`${boot.detail}\n${boot.command}`, [/panda@203\.0\.113\.10/, /Secure Boot off/, />> ~\/\.ssh\/authorized_keys/]);
  assert.match(boot.detail, /SSH hardware check before booting the ISO is optional.*entered its host/);
  matches(boot.detail, [/DHCP/, /nmcli device status/, /address, prefix, gateway and DNS/, /Keep the provider console available until SSH/]);
  const install = block(mac, 'install');
  matches(install.detail, [/persistent network settings to extra\.nix on the live ISO/, /uplink by MAC/,
    /--extra-config \/home\/panda\/extra\.nix to sudo panda-install --build/]);
  assert.equal(install.command, ("sudo panda-install --profile server --build --user panda --hostname pandaos \\\n  --domain boat.example.com --acme-email "
    + "ops@example.com \\\n  --untrusted-tenants false \\\n  --sudo-nopasswd --ssh-key '<your-public-key>'"));
  assert.doesNotMatch(install.command, /--extra-config|\.\/pi\/bin|--yes/);
  assert.match(install.detail, new RegExp(
    String.raw`If you install offline without --build, run sudo panda-install --ssh-key '<your-public-key>' … yourself at the `
      + String.raw`virtual console; never type a password into the agent chat`,
  ));
});
test('server walkthrough: DNS before install, first-boot rebuild on trusted ISO/USB installs, then images, key, CLI and boat', () => {
  const usb = buildSetupCommands(target('install-usb', { profile: 'server', domain: 'boat.example.com', acmeEmail: 'ops@example.com' }));
  assert.deepEqual(ids(usb), ['dns', 'download', 'attest', 'flash', 'boot', 'install', 'iso-reboot', 'first-boot-rebuild', ...SERVER_TAIL, ...CONNECT_TAIL]);
  assert.equal(block(usb, 'install').command,
    ('sudo panda-install --profile server --user panda --hostname pandaos \\\n  --domain boat.example.com --acme-email ops@example.com '
    + '\\\n  --untrusted-tenants false'));
  const rebuild = block(usb, 'first-boot-rebuild');
  assert.deepEqual([rebuild.command, /mandatory/.test(rebuild.title)], [`${REBUILD} &&\n  ${REBOOT_CHECK}`, true]);
  const dns = block(usb, 'dns');
  assert.deepEqual([dns.audience, AUDIENCE_LABELS.dns, dns.language], ['dns', 'DNS provider', 'text']);
  matches(dns.command, [/^api\.boat\.example\.com +A\/AAAA/m, /^\*\.vm\.boat\.example\.com +A\/AAAA/m, /^ssh\.boat\.example\.com +A\/AAAA .*TCP 2222/m]);
  const owner = block(usb, 'owner-key');
  assert.deepEqual([owner.audience, block(usb, 'boat-cli').audience], ['private', 'local']);
  assertHealth(block(usb, 'healthz').command, 'https://api.boat.example.com/healthz');
  const cleanup = block(usb, 'boat-token-cleanup');
  assert.equal(owner.command, 'sudo boat-admin init >/dev/null');
  assert.deepEqual([cleanup.audience, cleanup.command], ['box', 'sudo rm -f /root/boat-owner-token']);
  assert.equal(ids(usb).indexOf(cleanup.id), ids(usb).indexOf(owner.id) + 1);
  assert.match(cleanup.detail, /only after you confirm the owner key is saved/);
  assertLogin(block(usb, 'boat-login').command, loginSh('https://api.boat.example.com'));
  assertWhoami(block(usb, 'boat-whoami').command, 'https://api.boat.example.com');
  assert.equal(block(usb, 'boat-connect').detects, 'boat-connected');
  const desktop = buildSetupCommands(target('install-usb', { profile: 'desktop' }));
  for (const id of ['dns', 'first-boot-rebuild', ...SERVER_TAIL]) assert.equal(block(desktop, id), undefined, id);
});
test('multi-tenant servers build with tenant domains, a DNS provider and extra.nix, remote and USB alike', () => {
  const cases = [
    ['remote kexec', remote({ trustMode: 'multi-tenant' }), './pi/bin/panda-install', '/root/extra.nix'],
    ['remote iso', remote({ trustMode: 'multi-tenant', installMethod: 'iso' }), 'sudo panda-install', '/home/panda/extra.nix'],
    ['usb', target('install-usb', { profile: 'server', trustMode: 'multi-tenant', domain: 'boat.example.com', acmeEmail: 'ops@example.com' }),
      'sudo panda-install', '/path/to/extra.nix'],
  ];
  for (const [name, setup, runner, extra] of cases) {
    const blocks = buildSetupCommands(setup);
    const install = block(blocks, 'install');
    assert.match(install.command, new RegExp(`^${runner.replace(/[./]/g, '\\$&')} --profile server --build --user panda --hostname pandaos \\\\$`, 'm'), name);
    matches(install.command, [/--untrusted-tenants true/,
      /^ {2}--vm-domain '<vm-domain>' --desktop-domain '<desktop-domain>' --dns-provider '<provider>' \\$/m], name);
    assert.match(install.command, new RegExp(`--extra-config ${extra.replace(/[./]/g, '\\$&')}$`), name);
    assert.doesNotMatch(install.command, /--yes/, name);
    assert.match(install.detail, /^Multi-tenant: .*Caddy DNS plugin’s SRI hash/, name);
    assert.equal(block(blocks, 'first-boot-rebuild'), undefined, name);
    // Separate registrable tenant domains in DNS, created before the install.
    const dns = block(blocks, 'dns');
    matches(`${dns.detail}\n${dns.command}`, [/separate from the API’s/, /^\*\.<vm-domain> +A\/AAAA .*separate registrable domain/m,
      /^<desktop-domain> +A\/AAAA/m], name);
    assert.doesNotMatch(dns.command, /desktop\.boat\.example\.com/, name);
    assert.ok(ids(blocks).indexOf('dns') < ids(blocks).indexOf('install'), name);
    for (const os of OSES) {
      const tailored = buildSetupCommands(setup, os), steps = ids(tailored);
      const credentials = block(tailored, 'dns-credentials');
      assert.equal(credentials.audience, 'private', name);
      assert.equal(credentials.language, 'sh', name);
      assert.equal(steps.indexOf('dns-credentials') + 1, steps.indexOf('server-verify'), name);
      assert.ok(steps.indexOf('install') < steps.indexOf('dns-credentials'), name);
      matches(credentials.command, [/install -d -m 0700 .*\/var\/lib\/secrets/, /chmod 0?600 \/var\/lib\/secrets\/caddy-dns\.env/,
        /sudoedit \/var\/lib\/secrets\/caddy-dns\.env &&\n  sudo systemctl restart caddy$/], name);
      assert.match(credentials.detail, /private terminal after first boot/, name);
    }
  }
  assert.match(block(buildSetupCommands(remote()), 'dns').command, /^\*\.desktop\.boat\.example\.com/m);
  assert.equal(block(buildSetupCommands(remote()), 'dns-credentials'), undefined);
});

test('boat server: health check, private CLI sign-in and the PandaCode connection', () => {
  const blocks = buildSetupCommands(boat());
  assert.deepEqual(ids(blocks), ['healthz', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect']);
  assert.match(block(blocks, 'boat-cli').command, /\/releases\/download\/v0\.2\.0\/\$asset"$/m);
  assert.deepEqual([block(blocks, 'boat-cli').audience, block(blocks, 'boat-login').audience, block(blocks, 'boat-connect').detects],
    ['local', 'private', 'boat-connected']);
  assertHealth(block(blocks, 'healthz').command, 'https://api.boat.example.com/healthz');
  assertWhoami(block(blocks, 'boat-whoami').command, 'https://api.boat.example.com');
  assert.equal(block(blocks, 'boat-whoami').audience, 'local');
  assertLogin(block(blocks, 'boat-login').command, loginSh('https://api.boat.example.com'));
  assert.doesNotMatch(block(blocks, 'boat-login').command, /--api-url|--key-stdin/);
  assertHealth(block(buildSetupCommands(boat({ boatApiUrl: 'http://localhost:8080/api/v1' })), 'healthz').command,
    'http://localhost:8080/healthz', LOOPBACK_PROTO);
  // Brackets are shell glob characters, so the IPv6 loopback origin is single-quoted.
  for (const [origin, word] of [['http://127.0.0.1:8080', 'http://127.0.0.1:8080/healthz'], ['http://[::1]:8080',
    "'http://[::1]:8080/healthz'"]]) {
    const setup = boat({ boatApiUrl: `${origin}/api/v1` });
    assertHealth(block(buildSetupCommands(setup), 'healthz').command, word, LOOPBACK_PROTO);
    for (const os of OSES) {
      const login = block(buildSetupCommands(setup, os), 'boat-login');
      assertLogin(login.command, os === 'windows' ? windowsLogin('https://<boat-api-host>')
        : loginSh("'https://<boat-api-host>'", "'https://<boat-api-host>/v1/me'"), os);
      assert.match(login.detail, /Use a direct https:\/\/ URL/, os);
    }
  }
  // Every non-loopback origin is HTTPS-only on TLS 1.2+, and the check never follows a redirect or uses -f/-L.
  for (const setup of [boat(), remote(), usbServer()]) {
    const command = block(buildSetupCommands(setup), 'healthz').command;
    const curl = command.split('\n').find(line => line.includes('code=$(curl '));
    assert.ok(curl.includes(HEALTH_PROTO) && !/http,https|\s-[fL]\s/.test(curl), curl);
  }
  // A placeholder origin is shell-quoted so `<` and `>` never become redirections.
  assertHealth(block(buildSetupCommands(boat({ boatApiUrl: '' })), 'healthz').command, "'https://api.<domain>/healthz'");
  assertLogin(block(buildSetupCommands(boat({ boatApiUrl: '' })), 'boat-login').command, loginSh("'https://api.<domain>'", "'https://api.<domain>/v1/me'"));
  assertHealth(block(buildSetupCommands(target('install-remote', { domain: '' })), 'healthz').command, "'https://api.<domain>/healthz'");
});
test('boat server on Windows: PowerShell health check and sign-in, origin quoted as a PowerShell literal', () => {
  const blocks = buildSetupCommands(boat(), 'windows');
  assert.deepEqual(ids(blocks), ['healthz', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect']);
  const health = block(blocks, 'healthz');
  assert.equal(health.language, 'powershell');
  assertWindowsHealth(health.command, 'https://api.boat.example.com/healthz');
  assertLogin(block(blocks, 'boat-login').command, windowsLogin('https://api.boat.example.com'), 'windows');
  assert.equal(block(blocks, 'boat-login').language, 'powershell');
  assertWhoami(block(blocks, 'boat-whoami').command, 'https://api.boat.example.com', 'windows');
  assert.equal(block(blocks, 'boat-whoami').language, 'powershell');
  assert.equal(block(blocks, 'boat-connect').language, 'text');
  for (const item of blocks) assert.doesNotMatch(item.command, /curl/, item.id);
  assert.deepEqual(buildSetupCommands(boat(), 'linux'), buildSetupCommands(boat(), 'macos'));
});
test('boat proxy prefixes survive login and the authenticated 200 preflight while healthz stays at the origin', () => {
  for (const prefix of ['/team-a', '/team-a/v1']) for (const os of OSES) {
    const origin = 'https://proxy.example', base = origin + prefix, entered = `${base}/api/v1/`;
    const blocks = buildSetupCommands(boat({ boatApiUrl: entered }), os), win = os === 'windows';
    const loginUrl = base;
    if (win) assertWindowsHealth(block(blocks, 'healthz').command, `${origin}/healthz`);
    else assertHealth(block(blocks, 'healthz').command, `${origin}/healthz`);
    assertLogin(block(blocks, 'boat-login').command, win ? windowsLogin(loginUrl) : loginSh(loginUrl), os);
    assertWhoami(block(blocks, 'boat-whoami').command, base, os);
    assert.match(block(blocks, 'boat-login').detail, /HTTPS with TLS 1\.2\+ and zero redirects.*direct HTTP 200/);
  }
});
test('boat CLI (PowerShell): direct temp-folder download, SHA-256, gh attestation verify, then Move-Item', () => {
  const DL = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0';
  for (const setup of [remote(), usbServer(), boat()]) {
    const blocks = buildSetupCommands(setup, 'windows'), cli = block(blocks, 'boat-cli'), ps = cli.command, at = text => ps.indexOf(text);
    assert.ok(cli.language === 'powershell' && ps.startsWith("& {\n  $ErrorActionPreference = 'Stop'\n  $ProgressPreference = 'SilentlyContinue'\n")
      && ps.endsWith('\n}'), setup.mode);
    matches(ps, [
      /^ {2}if \(-not \(Get-Command gh -ErrorAction SilentlyContinue\)\) \{ throw 'Install GitHub CLI \(gh\) first to verify boat\.' \}$/m,
      /^ {2}\$tmp = Join-Path \(\[IO\.Path\]::GetTempPath\(\)\) \('boat-' \+ \[guid\]::NewGuid\(\)\.ToString\('N'\)\)$/m,
      /^ {4}\$asset = "boat_windows_\$arch\.exe"$/m,
      new RegExp(`^ {4}& \\$get "${DL}/\\$asset" \\$file$`, 'm'), new RegExp(`^ {4}& \\$get '${DL}/boat_SHA256SUMS' \\$sums$`, 'm'),
      /^ {4}if \(-not \$line\) \{ throw "\$asset is not listed in boat_SHA256SUMS" \}$/m,
        /^ {4}if \(\$actual -ne \$expected\) \{ throw "SHA-256 mismatch for \$asset/m,
      new RegExp((`^ {4}gh attestation verify \\$file --repo AICodeKing/pandaos --signer-workflow '${SIGNER}' --source-ref 'refs/tags/v0\\.2\\.0' `
        + `--source-digest ${PANDAOS_V0_2_0_SHA}; if \\(\\$LASTEXITCODE -ne 0\\) \\{ throw 'boat attestation failed' \\}$`), 'm'),
      /^ {4}\$dir = Join-Path \$env:LOCALAPPDATA 'boat\\bin'$/m,
      /^ {4}Move-Item -Force \$file \(Join-Path \$dir 'boat\.exe'\)$/m,
      /^ {2}\} finally \{ Remove-Item -Recurse -Force -ErrorAction SilentlyContinue \$tmp \}$/m,
    ], setup.mode);
    const order = ['Get-Command gh', '& $get "', "boat_SHA256SUMS' $sums", 'Get-FileHash', 'gh attestation verify', 'Move-Item', '} finally { Remove-Item'];
    order.slice(1).forEach((text, k) => assert.ok(at(order[k]) >= 0 && at(order[k]) < at(text), `${setup.mode}: ${order[k]} before ${text}`));
    misses(ps, [/install\.ps1/, /install\.sh/, /\$env:BOAT_/, /BOAT_[A-Z_]+/, /Get-Command boat/, /ExecutionPolicy/, /raw\.githubusercontent/,
      /Invoke-WebRequest/], setup.mode);
    matches(cli.detail, [/have not been tested on Windows yet \(untested\)/,
      /checks its SHA-256 against boat_SHA256SUMS, runs gh attestation verify on it, and only then installs it to %LOCALAPPDATA%\\boat\\bin\\boat\.exe/,
      /never runs boat during the install, and leaves an existing boat untouched if any check fails\./], setup.mode);
    assertWindowsHealth(block(blocks, 'healthz').command, 'https://api.boat.example.com/healthz');
    assert.doesNotMatch(block(buildSetupCommands(setup, 'linux'), 'boat-cli').detail, /tested on Windows/);
  }
});

/** The shared PowerShell download preamble (PS_HTTPS_GET): a TLS 1.2 floor, then `$get`, an HTTPS-only fetch with its own
 * redirect loop. Its behavior (refused downgrades, the 5-redirect cap, 404s) runs in pwsh in pandaos-shell.test.mjs. */
const TLS_FLOOR = '  try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13 } '
  + 'catch { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 }';
function assertWindowsHealth(command, url) {
  assert.ok(command.includes(`Get-BoatHttp ([Uri]'${url}') '' $false`));
  assert.match(command, /GetHostAddresses\(\$hostName\)[\s\S]*TcpClient\]::new\(\$ip\.AddressFamily\)[\s\S]*ConnectAsync\(\$ip, \$uri\.Port\)/);
  matches(command, [/SslStream\]::new\(\$stream\)[\s\S]*AuthenticateAsClient\(\$hostName,[^\n]*SslProtocols\]::Tls12/,
    /if \(\$result\.Code -ne 200\) \{ return \$result \}/, /if \(\$code -ne 200\) \{ throw "HTTP \$code" \}\n  'OK'/]);
  assert.doesNotMatch(command, /Invoke-WebRequest|HttpWebRequest|AllowAutoRedirect|\$req\.Proxy/);
}
const windowsLogin = (base, url = base) => loginSh("'" + url + "'", "'" + base + "/v1/me'");
const GET_LINES = ['  Add-Type -AssemblyName System.Net.Http', '  $get = { param($u, $o)', '    $h.AllowAutoRedirect = $false',
  ("    if ($h | Get-Member -Name SslProtocols) { try { $h.SslProtocols = [Security.Authentication.SslProtocols]'Tls12, Tls13' } "
    + "catch { $h.SslProtocols = [Security.Authentication.SslProtocols]'Tls12' } }"),
  '      for ($hop = 0; $hop -le 5; $hop++) {', "        if ($uri.Scheme -ne 'https') { throw \"Refusing non-HTTPS URL: $uri\" }",
  '            $uri = New-Object Uri($uri, $r.Headers.Location)', '          if ($code -ne 200) { throw "HTTP $code from $uri" }',
    '          $f = [IO.File]::Create($o)',
  '      throw "Too many redirects from $u"'];

test('Windows downloads: TLS 1.2+ floor and the HTTPS-only $get helper on the ISO download and the boat CLI; never Invoke-WebRequest', () => {
  const preambles = [];
  for (const [setup, id] of [[target('install-usb'), 'download'], [remote({ installMethod: 'iso' }), 'download'], [boat(), 'boat-cli'], [usbServer(),
    'boat-cli']]) {
    const lines = block(buildSetupCommands(setup, 'windows'), id).command.split('\n'), at = text => lines.indexOf(text);
    assert.deepEqual(lines.slice(0, 4), ['& {', "  $ErrorActionPreference = 'Stop'", "  $ProgressPreference = 'SilentlyContinue'", TLS_FLOOR],
      `${setup.mode}/${id}`);
    GET_LINES.forEach((line, k) => assert.ok(at(line) > (k ? at(GET_LINES[k - 1]) : 3), `${id}: ${line.trim()}`));
    const end = at('  }'), uses = lines.filter(line => line.includes('& $get '));
    assert.ok(end > at(GET_LINES.at(-1)) && uses.length === 2 && uses.every(line => lines.indexOf(line) > end), `${id}: two & $get calls after the helper`);
    assert.doesNotMatch(lines.join('\n'), /Invoke-WebRequest|Invoke-RestMethod|AllowAutoRedirect = \$true|SecurityProtocolType\]::(?:Ssl3|Tls11?)\b/, id);
    preambles.push(lines.slice(3, end + 1).join('\n'));
  }
  assert.equal(new Set(preambles).size, 1, 'the ISO download and the boat CLI share one helper');
});

test('checklist: a boat connection ticks boat steps only', () => {
  const server = buildChecklist(boat(), { remoteSignedIn: true, matchedDeviceOnline: true, boatConnected: true });
  const install = buildChecklist(remote(), { ...NO_LIVE, boatConnected: true });
  assert.deepEqual([server.filter(item => item.done).map(item => item.id), checklistProgress(server), install.filter(item => item.detected).map(item =>
    item.id)],
    [['boat-connect'], { done: 1, total: 5 }, ['boat-connect']]);
  assert.deepEqual(server.map(item => item.id), ['healthz', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect']);
  assert.deepEqual(checklistProgress([]), { done: 0, total: 0 });
});

test('attestation: checksums only check transfer integrity; gh attestation verify is required for provenance', () => {
  for (const os of ['macos', 'linux', 'windows']) {
    for (const setup of [target('install-usb'), remote({ installMethod: 'iso' })]) {
      const blocks = buildSetupCommands(setup, os);
      assert.match(block(blocks, 'download').detail,
        /SHA256SUMS comes from the same release, so it only proves the transfer was intact; the next step proves provenance\./, os);
      const attest = block(blocks, 'attest');
      assert.match(attest.detail, new RegExp(
        String.raw`^Required: the checksum only proves the download is intact, while gh attestation verify proves GitHub Actions built `
          + String.raw`the ISO from the release tag\.`,
      ), os);
      assert.match(attest.detail, /stop immediately if attestation fails\.$/, os);
      assert.ok(ids(blocks).indexOf('attest') === ids(blocks).indexOf('download') + 1, os);
    }
  }
  const offline = block(buildSetupCommands(remote({ installMethod: 'iso' })), 'iso-reboot').detail;
  assert.ok(offline.includes(REBOOT_CHECK.slice(2, -3)));
  matches(offline, [/mandatory to activate the configured domain/, /live server verification step before importing guest images/]);
});

test('guest images: a set -eu subshell in a temp dir, both files listed and checked, all three attested, then import; two-part full image note', () => {
  const DL = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0', CURL = "curl -q --proto '=https' --tlsv1.2 --proto-redir '=https'";
  const EXPECTED = [
    '(',
    '  set -eu',
    "  command -v gh >/dev/null || { echo 'Install gh first (e.g. nix shell nixpkgs#gh) and run gh auth login' >&2; false; }",
    `  base=${DL}`,
    '  tmp="$(mktemp -d /var/tmp/pandaos-guest.XXXXXX)"',
    `  trap 'rm -rf "$tmp"' EXIT`,
    '  cd "$tmp"',
    ...['boat-guest-vmlinux', 'boat-guest-rootfs-slim.ext4.zst', 'boat_guest_SHA256SUMS'].map(file => `  ${CURL} -fLO "$base/${file}"`),
    '  for f in boat-guest-vmlinux boat-guest-rootfs-slim.ext4.zst; do',
    '    grep -q " $f\\$" boat_guest_SHA256SUMS || { echo "$f is not listed in boat_guest_SHA256SUMS" >&2; false; }',
    '    grep " $f\\$" boat_guest_SHA256SUMS | sha256sum -c -',
    '  done',
    '  for f in boat_guest_SHA256SUMS boat-guest-vmlinux boat-guest-rootfs-slim.ext4.zst; do',
    (`    gh attestation verify "$f" --repo AICodeKing/pandaos --signer-workflow '${SIGNER}' --source-ref 'refs/tags/v0.2.0' `
      + `--source-digest ${PANDAOS_V0_2_0_SHA}`),
    '  done',
    '  sudo boat-admin images import boat-guest-vmlinux boat-guest-rootfs-slim.ext4.zst',
    '  sudo boat-admin images list',
    ')',
  ];
  const blocks = buildSetupCommands(remote());
  const images = block(blocks, 'guest-images'), full = block(blocks, 'guest-images-full');
  assert.equal(images.title, 'Choose slim for headless VMs');
  assert.equal(full.title, 'Choose full for browser-desktop VMs');
  for (const image of [images, full]) {
    assert.match(image.detail, /^Choose one default ubuntu-24\.04 image: slim for headless VMs or full for browser-desktop VMs/);
    assert.match(image.detail, /Importing full into the default ID replaces slim/);
    assert.match(image.detail, /add --id ubuntu-24\.04-full before the file arguments.*services\.boat\.localImages = \[ "ubuntu-24\.04" "ubuntu-24\.04-full" \];.*rebuild.*Keep slim first to make it the default/);
    assert.match(image.detail, /temp folder removed on exit.*boat_guest_SHA256SUMS lines/);
    assert.match(image.detail, /Run gh auth logout on the server after importing/);
  }
  assert.match(images.detail, /Install gh and sign in first.*must verify against the v0\.2\.0 tag before import/);
  assert.match(full.detail, /ships in two parts.*joined image must also match its manifest line before import/);
  assert.match(full.command, /^  sudo boat-admin images import boat-guest-vmlinux boat-guest-rootfs-full\.ext4\.zst$/m);
  for (const setup of [remote(), remote({ installMethod: 'iso' }), usbServer(), usbServer({ trustMode: 'multi-tenant' })]) {
    for (const os of OSES) {
      const { command } = block(buildSetupCommands(setup, os), 'guest-images');
      assert.deepEqual(command.split('\n'), EXPECTED, `${setup.mode}/${os}`);
      misses(command, [/--ignore-missing/, /rm -f /], `${setup.mode}/${os}`);
    }
  }
});
test('boat CLI (sh): direct temp-dir download → SHA-256 → gh attestation verify → mv, with zero install.sh or BOAT_* reads', () => {
  const DL = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0', CURL = "curl -q --proto '=https' --tlsv1.2 --proto-redir '=https'";
  for (const setup of [boat(), remote(), usbServer()]) {
    for (const os of ['macos', 'linux']) {
      const cli = block(buildSetupCommands(setup, os), 'boat-cli'), sh = cli.command, at = text => sh.indexOf(text);
      assert.deepEqual(sh.split('\n'), [
        '(',
        '  set -eu',
        '  command -v gh >/dev/null || { echo "Install GitHub CLI (gh) first to verify boat." >&2; false; }',
        '  case "$(uname -s)" in Darwin) os=darwin ;; Linux) os=linux ;; *) echo "Unsupported OS: $(uname -s)" >&2; false ;; esac',
        '  case "$(uname -m)" in x86_64|amd64) arch=amd64 ;; arm64|aarch64) arch=arm64 ;; *) echo "Unsupported CPU: $(uname -m)" >&2; false ;; esac',
        '  asset="boat_${os}_${arch}"',
        '  tmp="$(mktemp -d)"',
        `  trap 'rm -rf "$tmp"' EXIT`,
        `  ${CURL} -fsSL -o "$tmp/$asset" "${DL}/$asset"`,
        `  ${CURL} -fsSL -o "$tmp/boat_SHA256SUMS" "${DL}/boat_SHA256SUMS"`,
        '  grep -q " $asset\\$" "$tmp/boat_SHA256SUMS" || { echo "$asset is not listed in boat_SHA256SUMS" >&2; false; }',
        '  (cd "$tmp" && grep " $asset\\$" boat_SHA256SUMS | if command -v sha256sum >/dev/null; then sha256sum -c -; else shasum -a 256 -c; fi)',
        (`  gh attestation verify "$tmp/$asset" --repo AICodeKing/pandaos --signer-workflow '${SIGNER}' --source-ref 'refs/tags/v0.2.0' `
          + `--source-digest ${PANDAOS_V0_2_0_SHA}`),
        // One command per line: under set -e a failure inside an && list would not stop the script before the echo.
        '  mkdir -p "$HOME/.local/bin"',
        '  chmod 0755 "$tmp/$asset"',
        '  mv -f "$tmp/$asset" "$HOME/.local/bin/boat"',
        '  echo "boat installed to $HOME/.local/bin/boat"',
        ')',
      ], `${setup.mode}/${os}`);
      const order = ['command -v gh', 'mktemp -d', 'curl', 'sha256sum -c', 'gh attestation verify', 'chmod 0755', 'mv -f'];
      order.slice(1).forEach((text, k) => assert.ok(at(order[k]) < at(text), `${setup.mode}/${os}: ${order[k]} before ${text}`));
      misses(sh, [/install\.sh/, /install\.ps1/, /BOAT_[A-Z_]+/, /command -v boat/, /raw\.githubusercontent/, /\|\s*sh\b/, /\bsh "\$tmp/],
        `${setup.mode}/${os}`);
      assert.equal(cli.detail, ('On this computer: downloads the v0.2.0 boat binary for your OS and CPU into a temp folder, checks its SHA-256 against '
        + 'boat_SHA256SUMS, runs gh attestation verify on it, and only then installs it to ~/.local/bin/boat. boat_SHA256SUMS only checks '
        + 'transfer integrity; gh attestation verify on the downloaded binary (with --signer-workflow, --source-ref refs/tags/v0.2.0 and '
        + '--source-digest 3756311…) checks its GitHub build provenance (needs the GitHub CLI signed in). It stops before downloading '
        + 'anything when gh is missing, never runs boat during the install, and leaves an existing boat untouched if any check fails.'));
    }
  }
});
/* ---------- Pinning sweep: every command and detail of every setup on every OS ---------- */

function everySetup() {
  const out = [];
  for (const t3 of [{}, { t3Connect: true }, { t3Direct: true, sshHost: 'box.example.com' }, { pandaConnect: false, t3Connect: true }]) {
    for (const agentClis of [[], ['claude-code'], ['claude-code', 'codex', 'gemini-cli', 'opencode']]) {
      out.push(target('connect', { ...t3, agentClis }));
      for (const profile of ['headless', 'desktop', 'server']) {
        for (const installMethod of ['kexec', 'iso']) for (const trustMode of ['trusted', 'multi-tenant']) out.push(remote({ ...t3, agentClis, profile,
          installMethod, trustMode }));
        for (const trustMode of ['trusted', 'multi-tenant']) out.push(usbServer({ ...t3, agentClis, profile, trustMode }));
      }
    }
  }
  return [...out, boat(), boat({ boatApiUrl: '' }), boat({ label: 'Home boat', t3Connect: true }), target('install-remote'), target('install-usb')];
}
const MUTABLE = [/\/main\//, /\/master\//, /github:AICodeKing\/pandaos(?!(?:\?rev=|\/)[0-9a-f]{40}\b)/i, /refs\/heads\//, /pandaos\/v0\.2\.0\//,
  /AICodeKing\/pandaos\/(?:release|main|master|HEAD)\b/i];
// Exempt only the exact local flake rewrites, including the one embedded in the first-boot step.
const pin = T3_UPDATE_COMMAND.slice(T3_UPDATE_COMMAND.indexOf('else ') + 5, T3_UPDATE_COMMAND.indexOf(' && sudo nix flake update'));
const rollback = T3_RETURN_TO_RELEASE.slice(0, T3_RETURN_TO_RELEASE.lastIndexOf(' && sudo panda-update run'));
const allowed = text => text.replaceAll(pin, '<local pin>').replaceAll(rollback, '<local rollback>');
const isMutable = text => MUTABLE.some(re => re.test(allowed(text)));
test('pinning sweep: no mutable branch or unpinned flake reference in any walkthrough command or detail', () => {
  let checked = 0, pins = 0;
  for (const setup of everySetup()) {
    for (const os of OSES) {
      for (const item of buildSetupCommands(setup, os)) {
        const label = `${setup.mode}/${setup.profile}/${os}/${item.id}`;
        if (item.command.includes(pin)) {
          assert.equal(item.id, 'update-for-t3', label);
          pins++;
        }
        assert.ok(!item.command.includes(T3_RETURN_TO_RELEASE), `${label}: the return command stays out of the steps`);
        for (const re of MUTABLE) for (const text of [item.command, item.detail]) assert.doesNotMatch(allowed(text), re, label);
        for (const [url] of `${item.command}\n${item.detail}`.matchAll(/https:\/\/raw\.githubusercontent\.com\/\S+/g)) assert.match(url,
          /\/AICodeKing\/pandaos\/[0-9a-f]{40}\//, url);
        checked++;
      }
    }
  }
  assert.ok(checked > 500, `checked ${checked} blocks`);
  assert.ok(pins > 0, 'the sweep saw the T3 awk pin');
});
test('pinning rule: 40-hex commits pass in both flake-ref forms; branches, HEAD, short shas and loose allowances fail', () => {
  const sha = PANDAOS_T3_SHA;
  for (const pinned of [`github:AICodeKing/pandaos?rev=${sha}`, `github:AICodeKing/pandaos/${sha}`, `"github:AICodeKing/pandaos?rev=${sha}"`, T3_UPDATE_COMMAND,
    T3_RETURN_TO_RELEASE, T3_KEXEC_NOTE]) {
    assert.equal(isMutable(pinned), false, pinned);
  }
  for (const loose of ['github:AICodeKing/pandaos', 'github:AICodeKing/pandaos/main', 'github:AICodeKing/pandaos/master', 'github:AICodeKing/pandaos/HEAD',
    'github:AICodeKing/pandaos?ref=main', 'github:AICodeKing/pandaos?rev=50bf8e0', `github:AICodeKing/pandaos/${sha.slice(0, 39)}`, 'refs/heads/main',
    'github:aicodeking/pandaos/v0.2.0', 'github:AICodeKing/pandaos/release', 'https://raw.githubusercontent.com/AICodeKing/pandaos/release/AGENT_SETUP.md',
    'https://raw.githubusercontent.com/AICodeKing/pandaos/HEAD/AGENT_SETUP.md', 'flake.nix still tracks github:AICodeKing/pandaos/release',
    "grep -q 'github:AICodeKing/pandaos/release' /etc/pandaos/flake.nix || { echo 'Unexpected /etc/pandaos/flake.nix URL'; exit 1; }",
    "grep -qF 'github:AICodeKing/pandaos/release' /etc/pandaos/flake.nix",
    `sudo sed -i 's|github:AICodeKing/pandaos/${sha}|github:AICodeKing/pandaos/release|' /etc/pandaos/flake.nix`,
    `sudo sed -i 's|github:AICodeKing/pandaos/release|github:AICodeKing/pandaos/${sha}|' /tmp/flake.nix`,
    "sudo sed -i 's|github:AICodeKing/pandaos/release|github:AICodeKing/pandaos/50bf8e0|' /etc/pandaos/flake.nix",
    `${T3_UPDATE_COMMAND} && nix build github:AICodeKing/pandaos/release`, T3_UPDATE_COMMAND.replace(sha, 'main'),
    T3_UPDATE_COMMAND.replace('sudo nix flake update', 'nix build github:AICodeKing/pandaos/release && sudo nix flake update'),
  ]) assert.equal(isMutable(loose), true, loose);
});
test('pinning sweep: prompts use commit-pinned URLs and flake references', () => {
  let updates = 0;
  const setups = everySetup();
  for (const setup of setups) {
    const { prompt } = buildInstallAgentPrompt(setup);
    for (const re of MUTABLE) assert.doesNotMatch(allowed(prompt), re, `${setup.mode}/${setup.profile}/${setup.installMethod}`);
    for (const [url] of prompt.matchAll(/https:\/\/raw\.githubusercontent\.com\/\S+/g)) assert.match(url, /\/AICodeKing\/pandaos\/[0-9a-f]{40}\//, url);
    updates += prompt.split(pin).length - 1;
  }
  assert.ok(setups.length > 200, setups.length);
  assert.ok(updates > 0, 'the sweep saw the T3 update chain');
});

test('no test in this file is skipped or parked as todo', () => {
  const self = readFileSync(new URL(import.meta.url), 'utf8');
  for (const marker of ['test' + '.todo(', 'test' + '.skip(', '{ ' + 'skip:', '{ ' + 'todo:']) assert.equal(self.includes(marker), false, marker);
});

test('preview boat cloud_connect accepts a nullish API URL and rejects other non-string values', async () => {
  const { createPreviewCloud } = await import('../src/preview-vm.ts');
  for (const apiUrl of [123, true, {}, []]) {
    assert.throws(() => createPreviewCloud().connect('boat', 'fixture-key', { apiUrl }), /URL string/);
  }
  for (const apiUrl of [undefined, null]) {
    const connection = createPreviewCloud().connect('boat', 'fixture-key', { apiUrl }).find(item => item.provider === 'boat');
    assert.deepEqual([connection.connected, connection.apiUrl], [true, 'https://boat.dev/api/v1']);
  }
});

test('all server installs verify the live domain and kernel, then public HTTPS, before importing images', () => {
  const usb = usbServer(), builtUsb = usbServer({ trustMode: 'multi-tenant' });
  const iso = remote({ installMethod: 'iso' });
  const setups = [remote(), usb, builtUsb, iso, ...[usb, builtUsb, iso].map(setup => ({ ...setup, t3Connect: true }))];
  for (const setup of setups) {
    const blocks = buildSetupCommands(setup), steps = ids(blocks);
    const verify = block(blocks, 'server-verify').command;
    assert.match(verify, /for u in boatd boat-api boat-gateway caddy; do\n {4}state=\$\(systemctl show -p ActiveState,NeedDaemonReload --value "\$u\.service"\)/);
    assert.match(verify, /systemctl show -p MainPID --value boat-gateway\.service[\s\S]*\/proc\/\$pid\/cmdline[\s\S]*BOAT_DOMAIN=boat\.example\.com awk/);
    assert.match(verify, /cmp -s \/run\/booted-system\/kernel-params \/run\/current-system\/kernel-params/);
    for (const os of OSES) {
      const tailored = buildSetupCommands(setup, os), sequence = ids(tailored), start = sequence.indexOf('server-verify');
      const label = setup.mode + '/' + os, probes = tailored.filter(item => item.id === 'healthz');
      assert.deepEqual(sequence.slice(start, start + 3), ['server-verify', 'healthz', 'guest-images'], label);
      assert.equal(probes.length, 1, label);
      if (os === 'windows') assertWindowsHealth(probes[0].command, 'https://api.boat.example.com/healthz');
      else assertHealth(probes[0].command, 'https://api.boat.example.com/healthz');
      assert.equal(ids(buildSetupCommands(boat(), os))[0], 'healthz');
    }
    const { prompt } = buildInstallAgentPrompt(setup);
    assert.ok(prompt.includes(verify));
    if (setup.t3Connect) {
      assert.deepEqual(steps.slice(steps.indexOf('update-for-t3') + 1, steps.indexOf('server-verify')),
        setup.trustMode === 'multi-tenant' ? ['dns-credentials'] : []);
      assert.match(prompt, /run this T3 update before live server verification and guest image import/);
      assert.ok(prompt.includes(block(blocks, 'update-for-t3').command));
    }
  }
});
