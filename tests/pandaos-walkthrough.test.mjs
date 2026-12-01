import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile, execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { register } from 'node:module';

const posixTest = process.platform === 'win32' ? () => {} : test;
// pandaos-core.ts imports './approval-modes' without an extension, as Vite resolves it: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));
// The PandaOS walkthrough (pandaos-walkthrough.ts): copy-ready commands per setup, phases, the checklist, the
// pinning sweep over every command. More sh/pwsh runs live in pandaos-shell.test.mjs; the ground-truth drift guard
// against a real PandaOS checkout in pandaos-drift.test.mjs.
const {
  PANDAOS_PHASES, PROFILES, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, PANDAOS_VERSION, T3_RETURN_TO_RELEASE, T3_UPDATE_COMMAND,
  T3_UPDATE_COMMANDS, agentsNixCommands, buildChecklist, buildSetupCommands, checklistProgress, defaultTarget, liveAnnouncements, phaseSections,
  validateTarget,
} = await import('../src/pandaos-model.ts');
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const usbServer = (over = {}) => target('install-usb', { profile: 'server', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const block = (blocks, id) => blocks.find(item => item.id === id);
const ids = blocks => blocks.map(item => item.id);
const OSES = ['macos', 'linux', 'windows'];
const NO_LIVE = { remoteSignedIn: false, matchedDeviceOnline: false, boatConnected: false };
const SIGNER = 'aicodeking/pandaos/.github/workflows/release.yml';
const REBUILD = 'sudo nixos-rebuild switch --flake /etc/pandaos#pandaos';
const REBOOT_CHECK = '{ cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot; }';
const matches = (text, res, label) => { for (const re of res) assert.match(text, re, label); };
const misses = (text, res, label) => { for (const re of res) assert.doesNotMatch(text, re, label); };
/** docs/install.md (pinned v0.2.0) "Hosted server over ssh (kexec)" step 1, the minimal extra.nix matched by MAC. */
const EXTRA_NIX_DOC = ['{ ... }:', 'let mac = "aa:bb:cc:dd:ee:ff"; dns = [ "DNS1" "DNS2" ]; in', '{',
  '  networking.networkmanager.unmanaged = [ "mac:${mac}" ];', '  networking.nameservers = dns;', '  systemd.network.enable = true;',
  '  systemd.network.wait-online.anyInterface = true;', '  systemd.network.networks."10-uplink" = {', '    matchConfig.MACAddress = mac;',
  '    address = [ "203.0.113.10/32" "2001:db8:1:2::2/64" ];', '    routes = [', '      { Gateway = "203.0.113.1"; GatewayOnLink = true; }',
  '      { Gateway = "fe80::1"; }', '    ];', '    inherit dns;', '    networkConfig.IPv6AcceptRA = false;', '  };',
  '  # Optional: v0.2.0 pre-configures the published release-signing key (SECURITY.md), so',
  '  # automatic signed updates work. Use "manual" to apply updates by hand instead.', '  # pandaos.updates.mode = "manual";', '}'];
const STEP_LANGUAGES = ['sh', 'powershell', 'text', 'nix'];
const CONNECT_TAIL = ['local-connect', 'panda-connect', 'panda-connect-verify', 'agent-clis', 'agent-sign-in', 'agent-doctor'];

test('remote kexec preflight: Secure Boot, KVM, RAM and authorized_keys before anything else', () => {
  const preflight = block(buildSetupCommands(remote()), 'preflight');
  assert.equal(preflight.command, ("ssh -p 22 -- root@203.0.113.10 'uname -m; test -d /sys/firmware/efi/efivars && echo UEFI; od -An -j4 -N1 -tu1 "
    + "/sys/firmware/efi/efivars/SecureBoot-*; test -c /dev/kvm && echo KVM; free -h; test -s /root/.ssh/authorized_keys && ssh-keygen "
    + "-lf /root/.ssh/authorized_keys; lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT'"));
  assert.equal(preflight.audience, 'local');
  matches(preflight.detail, [/SecureBoot byte of 0, with KVM/, /at least 8 GiB, 16 GiB or more for this profile/,
    /root’s authorized_keys fingerprints must print: confirm it lists your own key \(not a provider stub\), or you can’t reconnect after kexec\./]);
  const headless = block(buildSetupCommands(remote({ profile: 'headless', sshPort: 2222, sshUser: 'panda' })), 'preflight');
  matches(`${headless.command}\n${headless.detail}`, [/^ssh -p 2222 -- panda@203\.0\.113\.10 /,
    /free -h; sudo test -s \/root\/\.ssh\/authorized_keys && sudo ssh-keygen -lf \/root\/\.ssh\/authorized_keys; lsblk/,
    /16 GiB or more for server or desktop/]);
  assert.doesNotMatch(headless.command, /\/dev\/kvm/);
  for (const setup of [remote({ sshUser: ' root ' }), remote({ profile: 'headless' })]) assert.doesNotMatch(block(
    buildSetupCommands(setup), 'preflight').command, /\bsudo\b/);
  assert.match(block(buildSetupCommands(remote({ sshUser: 'ubuntu' })), 'preflight').command,
    /; sudo od -An .*; sudo test -s \/root\/\.ssh\/authorized_keys && sudo ssh-keygen -lf \/root\/\.ssh\/authorized_keys; /);
  const iso = buildSetupCommands(remote({ profile: 'headless', installMethod: 'iso', sshHost: '', sshUser: '' }));
  assert.deepEqual(ids(iso).slice(0, 4), ['download', 'attest', 'iso-boot', 'launch-agent']);
  assert.equal(block(iso, 'preflight'), undefined);
  const boot = block(iso, 'iso-boot');
  assert.match(boot.detail, /^Mount the verified ISO from the provider’s virtual media or rescue console.*check the live IP/);
  assert.match(boot.command, /^# ssh -p 22 -- 'panda@<live-iso-ip>'$/m);
});

test('remote kexec: pinned kexec image, extra.nix uploaded after reconnect, RAID disks freed by hand', () => {
  const blocks = buildSetupCommands(remote({ sshPort: 2222 }));
  const kexec = block(blocks, 'kexec').command;
  assert.ok(kexec.startsWith('(\n  set -eu\n') && kexec.endsWith('\n)'), 'a ( set -eu; … ) subshell never closes the root session');
  assert.ok(kexec.includes(`tmp="$(mktemp -d)" && trap 'rm -rf "$tmp"' EXIT && cd "$tmp" || exit 1`));
  matches(kexec, [/^ {2}set -eu$/m, /KEXEC_SHA256=8c08e3459f28ad2d7cf931ea6075415ef92f5b59ba5d15a10ac60b093f4c1c52/, /^ {2}\/root\/kexec\/run$/m]);
  assert.ok(kexec.indexOf('sha256sum -c') < kexec.indexOf('tar -xzf'), 'the archive is verified before it is unpacked');
  assert.deepEqual([block(blocks, 'record-network').command, /match the uplink by MAC/.test(block(blocks, 'record-network').detail)],
    ['ip -brief addr\nip route\nip -brief link\ncat /etc/resolv.conf', true]);
  const upload = block(blocks, 'upload-extra');
  assert.equal(upload.audience, 'local');
  assert.equal(upload.command, ("scp -P 22 -- extra.nix root@203.0.113.10:/root/extra.nix &&\nssh -p 22 -- root@203.0.113.10 'test -s /root/extra.nix && echo extra-ok && ls "
    + "/sys/firmware/efi/efivars >/dev/null && echo UEFI'"));
  matches(upload.detail, [/--extra-config fails if \/root\/extra\.nix is missing/]);
  assert.match(upload.detail, /The live installer and fresh PandaOS listen on port 22, not the old OS’s custom SSH port 2222\./);
  const held = block(blocks, 'held-disks').command;
  // mdadm is only ever shown commented out: the user runs it after confirming the exact array.
  matches(held, [/^cat \/proc\/mdstat$/m, /^# mdadm --stop \/dev\/mdX$/m, /^# mdadm --zero-superblock \/dev\/<member-partition>$/m]);
  assert.doesNotMatch(held, /^mdadm/m);
  assert.ok(ids(blocks).indexOf('upload-extra') > ids(blocks).indexOf('kexec'), 'extra.nix is uploaded after kexec');
  // extra.nix is written on this computer from the recorded network, between kexec and the upload.
  const extra = block(blocks, 'extra-template');
  assert.deepEqual([extra.audience, extra.language, extra.phase, ids(blocks).indexOf('extra-template') - ids(blocks).indexOf('kexec'),
    ids(blocks).indexOf('upload-extra') - ids(blocks).indexOf('extra-template')], ['local', 'nix', 'Prepare', 1, 1]);
  matches(extra.detail, [/^Save this as extra\.nix on this computer/, /only the provider’s rescue system gets it back\.$/]);
  // The docs/install.md "Hosted server over ssh (kexec)" template, line for line (our trailing comments aside).
  const strip = line => line.replace(/ {2}# (?:uplink MAC|IPv4 from|replace with|your IPv4 gateway).*$/, '');
  const body = extra.command.split('\n').slice(1).map(strip);
  assert.deepEqual(body, EXTRA_NIX_DOC);
  matches(extra.command, [/^# extra\.nix: replace every example value/, /^ {4}matchConfig\.MACAddress = mac;$/m]);
  assert.match(block(buildSetupCommands(remote({ sshHost: 'box.example.com' })), 'extra-template').command,
    /address = \[ "203\.0\.113\.10\/32" "2001:db8:1:2::2\/64" \];  # replace with your static IPv4/);
  assert.match(block(buildSetupCommands(remote({ sshHost: '198.51.100.7' })), 'extra-template').command, /address = \[ "198\.51\.100\.7\/32" /);
  for (const setup of [remote({ installMethod: 'iso' }), usbServer(), target('connect'), boat()]) {
    assert.equal(block(buildSetupCommands(setup), 'extra-template'), undefined, setup.mode);
  }
});

test('remote kexec install: panda-install built from the pinned flake with --build, key access and extra.nix, never --yes', () => {
  const blocks = buildSetupCommands(remote({ deviceName: 'srv' }));
  const install = block(blocks, 'install').command;
  assert.match(install, new RegExp(`builtins\\.getFlake "github:AICodeKing/pandaos\\?rev=${PANDAOS_V0_2_0_SHA}"`));
  matches(install, [/^rm -f pi &&\nnix .* build --impure --out-link pi /, / &&\n\.\/pi\/bin\/panda-install --profile server --build --user panda --hostname srv \\$/m,
    /--domain boat\.example\.com --acme-email ops@example\.com/,
    /--untrusted-tenants false/, /^ {2}--sudo-nopasswd --ssh-key '<your-public-key>' \\$/m, /--extra-config \/root\/extra\.nix$/]);
  misses(install, [/--vm-domain|--dns-provider/, /sudo panda-install/]);
  for (const item of blocks) assert.doesNotMatch(item.command, /--yes/, item.id);
  matches(block(blocks, 'install').detail, [/^Builds panda-install from the flake at pinned tag v0\.2\.0 \(commit 3756311…\)\. /,
    /SSH is key-only and root can’t log in afterwards/]);
  const boot = block(blocks, 'boot-entry');
  assert.equal(boot.command, [
    '# replace nvme0n1 with the disk you installed to, and 0001,0002 with the PXE,PandaOS numbers from efibootmgr -v',
    'mount -o subvol=@ /dev/nvme0n1p2 /mnt   # also mount @nix on /mnt/nix to inspect the built etc',
    "efibootmgr -c -d /dev/nvme0n1 -p 1 -L PandaOS -l '\\EFI\\systemd\\systemd-bootx64.efi'",
    'efibootmgr -o 0001,0002                 # keep the provider’s PXE entry first',
  ].join('\n'));
  assert.deepEqual([/verify the new SSH host key/.test(boot.detail), block(buildSetupCommands(remote({ installMethod: 'iso' })), 'boot-entry')], [true,
    undefined]);
  const empty = buildSetupCommands(target('install-remote')), text = id => block(empty, id).command;
  matches(`${text('preflight')}\n${text('install')}\n${text('upload-extra')}`, [/^ssh -p 22 -- root@'<host>' /m, /--domain '<domain>' \\$/m,
    /'root@<host>:\/root\/extra\.nix'/]);
  misses(text('install'), [/--acme-email/]);
  assert.match(block(buildSetupCommands(remote({ acmeEmail: '' })), 'install').command, /--domain boat\.example\.com \\\n {2}--untrusted-tenants false/);
  assert.match(block(buildSetupCommands(usbServer({ acmeEmail: '  ' })), 'install').command, /^ {2}--domain boat\.example\.com \\$/m);
});

posixTest('sh: failed kexec nix build removes the stale out-link and never invokes panda-install', t => {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-kexec-install-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(join(dir, 'old-build', 'bin'), { recursive: true });
  writeFileSync(join(dir, 'old-build', 'bin', 'panda-install'), '#!/bin/sh\ntouch installer-ran\n', { mode: 0o755 });
  symlinkSync('old-build', join(dir, 'pi'));
  writeFileSync(join(dir, 'nix'), '#!/bin/sh\necho BUILD-FAILED >&2\nexit 1\n', { mode: 0o755 });
  const install = block(buildSetupCommands(remote()), 'install').command;
  const result = spawnSync('sh', ['-c', install], { cwd: dir, env: { PATH: `${dir}:/usr/bin:/bin` }, encoding: 'utf8' });
  assert.equal(result.status, 1);
  assert.equal(result.stderr, 'BUILD-FAILED\n');
  assert.equal(existsSync(join(dir, 'pi')), false);
  assert.equal(existsSync(join(dir, 'installer-ran')), false);
});

test('IPv6 SSH hosts: bare in ssh, bracketed and single-quoted in scp', () => {
  const blocks = buildSetupCommands(remote({ sshHost: '[::1]' }));
  assert.match(block(blocks, 'preflight').command, /^ssh -p 22 -- root@::1 '/);
  // scp reads the address's colons as the path separator unless it is bracketed; the quotes stop zsh globbing [...].
  matches(block(blocks, 'upload-extra').command, [/^scp -P 22 -- extra\.nix 'root@\[::1\]:\/root\/extra\.nix' &&$/m, /^ssh -p 22 -- root@::1 '/m]);
  const v6 = buildSetupCommands(remote({ sshHost: '2001:db8::1', sshPort: 2222 }));
  // The post-kexec installer always listens on port 22, so a custom provider port never reaches scp or ssh here.
  assert.equal(block(v6, 'upload-extra').command.split('\n')[0], "scp -P 22 -- extra.nix 'root@[2001:db8::1]:/root/extra.nix' &&");
  matches(`${block(v6, 'upload-extra').command}\n${block(v6, 'preflight').command}`, [/^ssh -p 22 -- root@2001:db8::1 'test -s/m,
    /^ssh -p 2222 -- root@2001:db8::1 '/m]);
  // ssh never sees a bracketed host; only the quoted scp destination carries brackets.
  for (const item of [...blocks, ...v6]) {
    for (const line of item.command.split('\n').filter(text => /^(?:# )?ssh /.test(text))) assert.doesNotMatch(line, /@\[/, `${item.id}: ${line}`);
  }
  assert.match(block(buildSetupCommands(remote()), 'upload-extra').command, /^scp -P 22 -- extra\.nix root@203\.0\.113\.10:\/root\/extra\.nix &&$/m);
  assert.match(block(buildSetupCommands(remote({ sshHost: '[2001:db8::1]', installMethod: 'iso' })), 'iso-boot').command, /panda@2001:db8::1$/m);
  assert.equal(block(buildSetupCommands(target('connect', { pandaConnect: false, t3Direct: true, sshHost: '[2001:db8::1]' })), 't3-tunnel').command,
    'ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@2001:db8::1');
  assert.equal(block(buildSetupCommands(target('connect', { pandaConnect: false, t3Direct: true, sshHost: '2001:db8::1', sshUser: 'root' })), 't3-tunnel')
    .command, 'ssh -p 22 -N -L 3773:127.0.0.1:3773 -- root@2001:db8::1');
});
test('USB + Direct T3 with no SSH host yet: the setup is valid and the tunnel carries a quoted <host> placeholder', () => {
  // A USB box does not exist yet, so its address is optional: the tunnel names it with an inert, single-quoted placeholder.
  const usb = target('install-usb', { t3Direct: true, sshHost: '' });
  assert.deepEqual(validateTarget(usb), { valid: true, errors: {} });
  const blocks = buildSetupCommands(usb), tunnel = block(blocks, 't3-tunnel');
  assert.deepEqual([tunnel.command, tunnel.audience, tunnel.language, tunnel.phase],
    ["ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@'<host>'", 'local', 'sh', 'Connect']);
  assert.equal(block(buildSetupCommands({ ...usb, sshUser: 'alice', sshPort: 2222 }), 't3-tunnel').command,
    "ssh -p 2222 -N -L 3773:127.0.0.1:3773 -- alice@'<host>'");
  for (const item of blocks) assert.doesNotMatch(item.command, /(?:^|[^'])<host>(?!')|@'?'?$|@ /m, item.id);
  assert.equal(block(buildSetupCommands({ ...usb, sshHost: 'box.example.com' }), 't3-tunnel').command,
    'ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@box.example.com');
});

test('USB install: each host OS downloads, verifies, attests and flashes with its own tools', () => {
  const usb = target('install-usb', { profile: 'desktop' });
  const iso = `pandaos-${PANDAOS_VERSION}-desktop-x86_64-linux.iso`;
  const mac = buildSetupCommands(usb, 'macos');
  assert.deepEqual(ids(mac).slice(0, 6), ['download', 'attest', 'flash', 'boot', 'install', 'iso-reboot']);
  for (const [os, hash, promote] of [
    ['macos', /shasum -a 256 "\$tmp\/\$iso"/, /mv -f "\$tmp\/\$iso" "\.\/\$iso"/],
    ['linux', /sha256sum "\$tmp\/\$iso"/, /mv -f "\$tmp\/\$iso" "\.\/\$iso"/],
    ['windows', /Get-FileHash -Algorithm SHA256 -LiteralPath \$file/, /Move-Item -Force -LiteralPath \(Join-Path \$tmp \$iso\) -Destination \$iso/],
  ]) {
    const download = block(buildSetupCommands(usb, os), 'download');
    assert.equal(download.language, os === 'windows' ? 'powershell' : 'sh');
    const staging = os === 'windows' ? /\.pandaos-dl-.*\[guid\]::NewGuid\(\)/ : /mktemp -d \.\/\.pandaos-dl\.XXXXXX/;
    matches(download.command, [staging, hash, promote], os);
    assert.ok(download.detail.startsWith('The download uses a temporary folder in the destination directory and replaces the ISO only after its SHA-256 matches.'), os);
  }
  const linux = buildSetupCommands(usb, 'linux'), windows = buildSetupCommands(usb, 'windows');
  assert.equal(block(windows, 'attest').language, 'powershell');
  assert.equal(block(mac, 'flash').command.split('\n')[0], `iso='${iso}'`);
  assert.doesNotMatch(block(windows, 'download').detail, /Compare the two|case-insensitive/);
  assert.doesNotMatch(block(mac, 'download').detail, /stops with an error/);
  matches(`${block(windows, 'flash').detail}\n${block(windows, 'flash').command}`, [/Rufus/, /Etcher/, /rufus\.ie/]);
  for (const [os, blocks] of [['macos', mac], ['linux', linux], ['windows', windows]]) {
    const attest = block(blocks, 'attest').command;
    const prefix = os === 'windows' ? "& {\n  $ErrorActionPreference = 'Stop'\n  $iso = '" : "(\n  set -eu\n  iso='";
    assert.ok(attest.startsWith(prefix + iso + "'\n  gh attestation verify "), os);
    const sourceRef = new RegExp("--source-ref 'refs/tags/" + PANDAOS_VERSION + "'");
    matches(attest, [/--source-digest 3756311ed30253e1b6a461bbedcc6e580317610a\n/, /--repo AICodeKing\/pandaos/, sourceRef], os);
    assert.match(attest, os === 'windows' ? /`\n/ : /\\\n/, os);
    assert.ok(block(blocks, 'flash').detail.startsWith(`Continue only after the previous step prints VERIFIED ${iso}. `), os);
    // Every sh download is HTTPS-only (redirects too) on TLS 1.2+; the sh download is a set -eu subshell.
    if (os !== 'windows') {
      const download = block(blocks, 'download').command;
      assert.ok(download.startsWith('(\n  set -eu\n') && download.endsWith('\n)'), os);
      assert.equal(download.match(/curl -q --proto '=https' --tlsv1\.2 --proto-redir '=https' -fsSL -o /g)?.length, 2, os);
      assert.equal(download.match(/\bcurl\b/g).length, 2, os);
    }
  }
  assert.deepEqual(buildSetupCommands(usb), mac);
  assert.deepEqual(ids(buildSetupCommands(target('install-usb'))), ['download', 'attest', 'flash', 'boot', 'install', 'iso-reboot', ...CONNECT_TAIL]);
  assert.equal(block(buildSetupCommands(target('install-usb')), 'install').command, 'sudo panda-install --profile headless --user panda --hostname pandaos');
  assert.deepEqual([/lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT/.test(block(mac, 'boot').command), /\/dev\/kvm/.test(block(mac, 'boot').command)],
    [true, false]);
  assert.match(block(buildSetupCommands(target('install-usb', { profile: 'server' })), 'boot').command, /test -c \/dev\/kvm/);
});

test('ISO reboot hands off from the installer to the next setup phase', () => {
  const cases = [
    [usbServer(), 'first-boot-rebuild', /unplug the USB stick/i],
    [target('install-usb'), 'local-connect', /unplug the USB stick/i],
    [remote({ installMethod: 'iso' }), 'server-verify', /unmount the virtual ISO/i],
    [remote({ installMethod: 'iso', profile: 'headless' }), 'local-connect', /unmount the virtual ISO/i],
  ];
  for (const [setup, next, media] of cases) {
    const blocks = buildSetupCommands(setup), index = ids(blocks).indexOf('install');
    assert.deepEqual(ids(blocks).slice(index, index + 3), ['install', 'iso-reboot', next]);
    const reboot = blocks[index + 1];
    assert.deepEqual([reboot.phase, reboot.audience, reboot.language, reboot.command], ['Install PandaOS', 'box', 'text', '']);
    assert.match(reboot.detail, media);
    assert.match(reboot.detail, /reboot into the installed PandaOS system/);
    if (setup.mode === 'install-remote') assert.match(reboot.detail, /Keep the provider console available until SSH to the installed system succeeds/);
  }
});

const runSh = (script, options = {}) => new Promise(resolve => {
  execFile('sh', ['-c', script], { timeout: 20_000, ...options }, (error, stdout, stderr) => {
    resolve({ code: error ? error.code : 0, stdout, stderr });
  });
});
async function withHttpServer(handler, body) {
  const server = createServer(handler);
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  try {
    await body(`http://127.0.0.1:${server.address().port}`);
  } finally {
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
}

posixTest('sh: /healthz requires HTTP 200 even with location set in CURL_HOME/.curlrc', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-healthz-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, '.curlrc'), 'location\n');
  const hits = [];
  let status = 200;
  await withHttpServer((req, res) => {
    hits.push(req.url);
    res.writeHead(req.url === '/healthz' ? status : 200, { Location: '/elsewhere' }).end('ok');
  }, async origin => {
    const script = block(buildSetupCommands(boat({ boatApiUrl: origin + '/api/v1' }), 'linux'), 'healthz').command;
    const env = { ...process.env, CURL_HOME: dir, NO_PROXY: '127.0.0.1', no_proxy: '127.0.0.1' };
    for (const expected of [200, 204, 301, 302, 404, 500]) {
      [status, hits.length] = [expected, 0];
      const { code, stdout } = await runSh(script, { env });
      assert.deepEqual([code, stdout, hits], [expected === 200 ? 0 : 1, expected === 200 ? 'OK\n' : '', ['/healthz']], `HTTP ${expected}`);
    }
    [status, hits.length] = [302, 0];
    const withCurlConfig = await runSh(script.replace('curl -q ', 'curl ').replace(' --max-redirs 0', ''), { env });
    assert.deepEqual([withCurlConfig.code, withCurlConfig.stdout, hits], [0, 'OK\n', ['/healthz', '/elsewhere']],
      'curl follows the redirect when .curlrc is enabled');
    const remoteCheck = block(buildSetupCommands(boat(), 'linux'), 'healthz').command;
    hits.length = 0;
    const refused = await runSh(remoteCheck.replace('https://api.boat.example.com', origin), { env });
    assert.deepEqual([refused.code, refused.stdout, hits], [1, '', []], 'remote healthz refuses HTTP before making a request');
  });
});

posixTest('sh: concurrent ISO downloads stage independently and clean up on success and failure', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-iso-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const iso = `pandaos-${PANDAOS_VERSION}-headless-x86_64-linux.iso`;
  const checksum = bytes => `${createHash('sha256').update(bytes).digest('hex')}  ${iso}\n`;
  writeFileSync(join(dir, iso), 'old ISO');
  writeFileSync(join(dir, iso + '.part'), 'unrelated partial');
  const staging = () => readdirSync(dir).filter(name => name.startsWith('.pandaos-dl.'));
  const stagedBytes = () => staging().map(name => join(dir, name, iso))
    .map(file => existsSync(file) ? readFileSync(file, 'utf8') : null).sort();
  const manifests = new Map();
  let overlapping = [];
  await withHttpServer((req, res) => {
    const [, run, file] = req.url.split('/');
    if (file === iso) return res.end(`${run} ISO bytes`);
    if (file !== 'SHA256SUMS') return res.writeHead(404).end();
    manifests.set(run, res);
    if (manifests.size === 2) {
      overlapping = stagedBytes();
      manifests.get('bad').end(checksum('wrong bytes'));
    }
  }, async origin => {
    const os = process.platform === 'darwin' ? 'macos' : 'linux';
    const script = block(buildSetupCommands(target('install-usb'), os), 'download').command;
    const env = { ...process.env, NO_PROXY: '127.0.0.1', no_proxy: '127.0.0.1' };
    // Serve fixture bytes over loopback. The unmodified command's TLS flags are checked above.
    const run = name => runSh(script.replace(/base=https:\S+/, `base=${origin}/${name}`)
      .replaceAll("--proto '=https' --tlsv1.2 --proto-redir '=https'", "--proto '=http'"), { cwd: dir, env });
    const good = run('good'), bad = run('bad');
    try {
      const result = await bad;
      assert.deepEqual(overlapping, ['bad ISO bytes', 'good ISO bytes']);
      assert.deepEqual([result.code, result.stdout], [1, '']);
      assert.match(result.stderr, /SHA-256 mismatch/);
      assert.equal(readFileSync(join(dir, iso), 'utf8'), 'old ISO');
      assert.deepEqual(stagedBytes(), ['good ISO bytes']);
    } finally {
      manifests.get('good')?.end(checksum('good ISO bytes'));
      await good;
    }
    assert.deepEqual(await good, { code: 0, stdout: `OK ${iso}\n`, stderr: '' });
  });
  assert.deepEqual(staging(), []);
  assert.equal(readFileSync(join(dir, iso), 'utf8'), 'good ISO bytes');
  assert.equal(readFileSync(join(dir, iso + '.part'), 'utf8'), 'unrelated partial');
});

test('connect: PandaCode Connect, T3 Code Connect, direct T3 Code and agent CLIs', () => {
  const panda = buildSetupCommands(target('connect', { deviceName: 'workbench' }));
  assert.deepEqual(ids(panda), CONNECT_TAIL);
  assert.deepEqual([block(panda, 'panda-connect').command, block(panda, 'panda-connect').audience, block(panda, 'panda-connect-verify').command, block(panda,
    'local-connect').command],
    ['sudo panda-connect sign-in --device-name workbench', 'private', 'panda-connect status --json', '']);
  const t3 = buildSetupCommands(target('connect', { pandaConnect: false, t3Connect: true, agentClis: [] }));
  assert.deepEqual([block(t3, 't3-connect').command, block(t3, 't3-approve').command], ['sudo t3-connect sign-in',
    "sudo t3-connect devices\nsudo t3-connect approve '<CODE>'"]);
  const direct = buildSetupCommands(target('connect', { pandaConnect: false, t3Direct: true, agentClis: [], sshHost: 'box.example.com', sshUser: 'panda',
    sshPort: 2201 }));
  assert.equal(block(direct, 't3-direct').command, 'sudo t3-connect start\nsudo t3-connect pair');
  assert.equal(block(direct, 't3-tunnel').command, 'ssh -p 2201 -N -L 3773:127.0.0.1:3773 -- panda@box.example.com');
  const clis = buildSetupCommands(target('connect', { agentClis: ['claude-code', 'codex', 'gemini-cli', 'opencode'] }));
  assert.equal(block(clis, 'agent-clis').command, 'sudo panda-agents-install claude-code codex gemini-cli opencode');
  assert.equal(block(clis, 'agent-sign-in').command, 'sudo -iu agent claude\nsudo -iu agent codex\nsudo -iu agent gemini\nsudo -iu agent opencode');
  assert.deepEqual([block(clis, 'agent-doctor').command, block(clis, 'agent-doctor').audience],
    ['sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent', 'box']);
  assert.ok(ids(clis).indexOf('agent-doctor') === ids(clis).indexOf('agent-sign-in') + 1, 'agent-doctor follows agent-sign-in');
  assert.equal(block(buildSetupCommands(target('connect', { agentClis: [] })), 'agent-doctor'), undefined);
  assert.deepEqual(["a b'c", ''].map(deviceName => block(buildSetupCommands(target('connect', { deviceName })), 'panda-connect').command),
    [`sudo panda-connect sign-in --device-name 'a b'\\''c'`, "sudo panda-connect sign-in --device-name '<device-name>'"]);
});

test('virtual ISO reboot documents offline static-IP recovery from the first-boot console', () => {
  const { detail } = block(buildSetupCommands(remote({ installMethod: 'iso' })), 'iso-reboot');
  assert.match(detail, /offline without --build.*console.*first boot.*nmcli device status.*sudo nmcli con up live-static/);
  assert.match(detail, /\/etc\/pandaos\/extra\.nix.*nixos-rebuild switch --flake \/etc\/pandaos#pandaos.*ip addr and ip route/);
});

test('flash commands describe their unmount, zero-mount and attestation gates', () => {
  for (const os of ['macos', 'linux']) {
    const { command, detail } = block(buildSetupCommands(target('install-usb'), os), 'flash');
    assert.match(detail, /attests a private staged ISO copy.*verifies a root-owned copy.*file descriptors.*checks the original disk identity again.*zero mounted volumes/, os);
    const unmount = os === 'macos' ? /diskutil unmountDisk "\$disk"/ : /umount --all-targets -- "\$device"/;
    const [stage, privileged] = command.split('sudo sh -eu -c ');
    assert.match(stage, /identity=\$\(disk_identity\)[\s\S]*umask 077[\s\S]*chmod 700 "\$stage"[\s\S]*cp -- "\$iso" "\$stage\/verified\.iso"[\s\S]*chmod 400 "\$stage\/verified\.iso"[\s\S]*gh attestation verify "\$stage\/verified\.iso"/);
    assert.match(privileged, unmount, os);
    assert.match(privileged, /chmod 700 "\$root_stage"[\s\S]*\[ "\$actual" = "\$expected" \][\s\S]*exec 3< "\$root_stage\/verified\.iso"[\s\S]*remaining=\$\([^\n]+\)[\s\S]*exec 4> "\$(?:raw|disk)"[\s\S]*dd [^\n]+ <&3 >&4/);
    if (os === 'linux') assert.match(command, /lsblk -dnro TRAN "\$disk"\) && \[ "\$transport" = usb \]/);
  }
});

test('panda-install: --user panda and a --hostname slug derived from the device name on every install', () => {
  const host = (over, setup = remote) => block(buildSetupCommands(setup(over)), 'install').command.match(/--user panda --hostname (\S+)/)?.[1];
  assert.deepEqual(['srv', '  My Box_01!  ', ''].map(deviceName => host({ deviceName })), ['srv', 'my-box-01', 'pandaos']);
  assert.equal(host({ deviceName: 'Lab PC', profile: 'desktop' }, over => target('install-usb', over)), 'lab-pc');
  for (const setup of everySetup().filter(item => item.mode === 'install-remote' || item.mode === 'install-usb')) {
    assert.match(block(buildSetupCommands(setup), 'install').command, /panda-install --profile \w+(?: --build)? --user panda --hostname [a-z0-9-]+ ?/,
      `${setup.mode}/${setup.profile}`);
  }
});

test('desktop greeter: --sudo-nopasswd installs (no --password-hash) of the desktop profile say how to set the local password', () => {
  const note = ('Desktop greeter: --sudo-nopasswd (without --password-hash) leaves the local password unset on remote installs, so set one over '
    + 'SSH (sudo passwd panda) or set pandaos.desktop.autologinUser in extra.nix before signing in at the console.');
  for (const installMethod of ['kexec', 'iso']) {
    assert.ok(block(buildSetupCommands(remote({ installMethod, profile: 'desktop' })), 'install').detail.endsWith(` ${note}`), installMethod);
    for (const profile of ['headless', 'server']) assert.doesNotMatch(block(buildSetupCommands(remote({ installMethod, profile })), 'install').detail,
      /greeter/, `${installMethod}/${profile}`);
  }
});

test('Headless profile: the description never implies v0.2.0 ships T3 Code out of the box', () => {
  assert.deepEqual([PROFILES[0].id, PROFILES[0].description], ['headless',
    'Console-only NixOS box with PandaCode Connect, /mem and checkpoints (add T3 Code via update).']);
});

test('checklist: live state ticks the steps PandaCode can prove, and manual ticks count too', () => {
  const box = target('connect', { deviceName: 'workbench' });
  const none = buildChecklist(box, NO_LIVE);
  assert.deepEqual(checklistProgress(none), { done: 0, total: 6 });
  assert.ok(none.every(item => !item.done && !item.detected));
  const detected = live => buildChecklist(box, { ...NO_LIVE, ...live }).filter(item => item.detected).map(item => item.id);
  assert.deepEqual(detected({ remoteSignedIn: true }), ['local-connect']);
  assert.deepEqual(detected({ remoteSignedIn: true, matchedDeviceOnline: true }), ['local-connect', 'panda-connect', 'panda-connect-verify']);
  assert.deepEqual(checklistProgress(buildChecklist(box, { ...NO_LIVE, remoteSignedIn: true, matchedDeviceOnline: true })), { done: 3, total: 6 });
  const manual = buildChecklist({ ...box, checkedSteps: ['agent-clis', 'not-a-step'] }, { ...NO_LIVE, matchedDeviceOnline: true });
  const agent = manual.find(item => item.id === 'agent-clis');
  assert.deepEqual([agent.done, agent.detected, checklistProgress(manual)], [true, false, { done: 3, total: 6 }]);
  assert.deepEqual(none[1], { id: 'panda-connect', title: 'Sign the box in to PandaCode Connect', audience: 'private', done: false, detected: false });
});

test('T3 on kexec builds the T3 commit; T3 on ISO/USB notes the v0.2.0 ISOs predate t3-connect', () => {
  const t3 = block(buildSetupCommands(remote({ t3Connect: true })), 'install');
  assert.match(t3.command, new RegExp(`builtins\\.getFlake "github:AICodeKing/pandaos\\?rev=${PANDAOS_T3_SHA}"`));
  assert.doesNotMatch(t3.command, new RegExp(PANDAOS_V0_2_0_SHA));
  assert.match(t3.detail, /^Builds panda-install from the flake at pinned commit 50bf8e0…, which includes t3-connect\. /);
  assert.doesNotMatch(t3.detail, /signed, verified|a signed PandaOS commit/);
  const note = /T3 Code: the v0\.2\.0 ISO predates t3-connect; the first-boot update step below switches the installed box to commit 50bf8e0\./;
  for (const os of ['macos', 'linux', 'windows']) {
    for (const setup of [remote({ installMethod: 'iso', t3Connect: true }), target('install-usb', { t3Direct: true, sshHost: 'box.example.com' }),
      target('install-usb', { t3Connect: true })]) {
      assert.match(block(buildSetupCommands(setup, os), 'download').detail, note, `${setup.mode}/${os}`);
    }
    for (const setup of [target('install-usb'), remote({ installMethod: 'iso' })]) assert.doesNotMatch(block(buildSetupCommands(setup, os), 'download').detail,
      /t3-connect/, os);
  }
});

test('custom SSH port (2222): only the provider-OS check uses it; the live installer and fresh PandaOS use port 22', () => {
  const note = /The live installer and fresh PandaOS listen on port 22, not the old OS’s custom SSH port 2222\./;
  for (const installMethod of ['iso', 'kexec']) {
    const blocks = buildSetupCommands(remote({ installMethod, sshPort: 2222, t3Direct: true, pandaConnect: false }));
    if (installMethod === 'kexec') assert.match(block(blocks, 'preflight').command, /^ssh -p 2222 -- root@203\.0\.113\.10 '/);
    else assert.equal(block(blocks, 'preflight'), undefined);
    for (const item of blocks.filter(item => item.id !== 'preflight')) assert.doesNotMatch(item.command, /-p 2222|-P 2222/, `${installMethod}/${item.id}`);
    assert.equal(block(blocks, 't3-tunnel').command, 'ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@203.0.113.10');
    assert.match(block(blocks, 't3-tunnel').detail, /Installed PandaOS disables root SSH and listens on port 22, so the tunnel signs in as panda/);
    const step = block(blocks, installMethod === 'iso' ? 'iso-boot' : 'upload-extra');
    assert.match(step.detail, note, installMethod);
    assert.match(step.command, installMethod === 'iso' ? /^# ssh -p 22 -- panda@203\.0\.113\.10$/m : /^ssh -p 22 -- root@203\.0\.113\.10 'test -s \/root\/extra\.nix/m);
    assert.doesNotMatch(block(buildSetupCommands(remote({ installMethod })), step.id).detail, /custom SSH port/);
  }
  assert.deepEqual(['record-network', 'kexec'].map(id => block(buildSetupCommands(remote()), id).audience), ['box', 'box']);
  assert.equal(block(buildSetupCommands(target('connect', { t3Direct: true, sshHost: 'box.example.com', sshPort: 2222 })), 't3-tunnel').command,
    'ssh -p 2222 -N -L 3773:127.0.0.1:3773 -- panda@box.example.com');
});
test('USB Direct T3 documents the fresh SSH login before using the custom tunnel destination', () => {
  const blocks = buildSetupCommands(target('install-usb', { t3Direct: true, sshHost: 'box.example.com', sshUser: 'ops', sshPort: 2222 }));
  assert.match(block(blocks, 't3-tunnel').command, /^ssh -p 2222 -N .* -- ops@box\.example\.com$/);
  for (const id of ['install', 'iso-reboot', 't3-tunnel']) {
    matches(block(blocks, id).detail, [/panda@box\.example\.com on port 22 for first boot/, /ops@box\.example\.com on port 2222/], id);
  }
});

const HAS_T3 = 'command -v t3-connect >/dev/null 2>&1', T3_SKIP = "echo 't3-connect is already installed; skipping T3 pin.'";
const pinSteps = T3_UPDATE_COMMAND.slice(T3_UPDATE_COMMAND.indexOf('else ') + 5, -4).split(/ && (?=sudo nix flake update|sudo nixos-rebuild|\{ command -v t3-connect)/);
const t3Display = (skip = []) => `if ${HAS_T3}; then\n  ${[T3_SKIP, ...skip].join(' &&\n  ')}\nelse\n  ${pinSteps.join(' &&\n  ')}\nfi`;
const PINNED_NOTE = (`Pinning /etc/pandaos/flake.nix to commit 50bf8e0 keeps the box on 50bf8e0: auto-updates report no new release and won’t resume on `
  + `their own. Once a PandaOS release includes 50bf8e0, return to the release channel with: ${T3_RETURN_TO_RELEASE}`);

test('T3 update: one idempotent, session-safe && chain (release or already-pinned accepted, never a bare exit)', () => {
  assert.deepEqual(T3_UPDATE_COMMANDS, [T3_UPDATE_COMMAND]);
  assert.ok(T3_UPDATE_COMMAND.startsWith(`if ${HAS_T3}; then ${T3_SKIP}; else `));
  assert.deepEqual(pinSteps.slice(-3), ['sudo nix flake update pandaos --flake /etc/pandaos', REBUILD, '{ command -v t3-connect || false; }']);
  assert.match(pinSteps[0], /awk -v pre=github:AICodeKing\/pandaos\/ -v ok='release v0\.2\.0 [a-f0-9]{40}'/);
  assert.match(pinSteps[0], /matched != 1\) exit 1/);
  assert.match(pinSteps[0], /sudo install -m 0644 .* && sudo mv -f \/etc\/pandaos\/flake\.nix\.new \/etc\/pandaos\/flake\.nix \)$/);
  assert.match(T3_RETURN_TO_RELEASE, /awk .* -v to=release .* && sudo panda-update run$/);
});

test('T3 on a v0.2.0 ISO install or existing box: one update-for-t3 step pins the T3 commit and rebuilds once', () => {
  // agent-clis on a T3 box rebuilds once more for agents.nix; the T3 update itself must stay a single rebuild.
  const rebuilds = blocks => blocks.filter(item => item.id !== 'agent-clis').reduce((sum, item) => sum + (item.command.match(/nixos-rebuild switch/g) ?? [
    ]).length, 0);
  const iso = [target('install-usb', { t3Connect: true }), target('install-usb', { t3Direct: true, sshHost: 'box.example.com' }), remote({ installMethod: 'iso', profile: 'headless',
    t3Connect: true }), remote({ installMethod: 'iso', profile: 'headless', t3Direct: true })];
  const connect = [target('connect', { t3Connect: true }), target('connect', { pandaConnect: false, t3Direct: true, sshHost: 'box.example.com' })];
  for (const setup of [...iso, ...connect]) {
    const blocks = buildSetupCommands(setup);
    const update = block(blocks, 'update-for-t3');
    const name = `${setup.mode}/${setup.installMethod}`;
    assert.equal(update.command, t3Display(), name);
    assert.deepEqual([update.audience, update.phase, update.title], ['box', 'Connect', 'Update PandaOS for T3 Code'], name);
    const lead = setup.mode === 'connect' ? 'Required on v0.2.0 boxes; when `command -v t3-connect` already succeeds it prints a skip note and changes nothing.'
      : 'The v0.2.0 ISO predates t3-connect (a box that already has it skips the pin).';
    assert.ok(update.detail.startsWith((
      `${lead} This pins inputs.pandaos.url in /etc/pandaos/flake.nix to pinned commit 50bf8e0…, which includes t3-connect, so every `
      + `later rebuild stays on it, then updates the lock and rebuilds once.`)), name);
    assert.match(update.detail, /is safe to rerun \(an already-pinned flake\.nix is accepted\), and stops early if flake\.nix tracks anything else\./, name);
    assert.ok(update.detail.includes(PINNED_NOTE), name);
    // The return command is explained, never run; no refusal wording on commit-pinned boxes.
    assert.equal(update.command.includes('panda-update'), false, name);
    for (const item of blocks) assert.doesNotMatch(item.detail, /panda-update-verify/, `${name}/${item.id}`);
    const next = setup.t3Connect ? 't3-connect' : 't3-direct';
    assert.deepEqual([ids(blocks).indexOf(next) - ids(blocks).indexOf('update-for-t3') > 0, block(blocks, 'first-boot-rebuild'), rebuilds(blocks)], [true, undefined,
      1], name);
  }
  const server = buildSetupCommands(usbServer({ t3Connect: true }));
  assert.deepEqual(ids(server).slice(0, 11), ['dns', 'download', 'attest', 'flash', 'boot', 'install', 'iso-reboot', 'update-for-t3', 'server-verify', 'healthz', 'guest-images']);
  const multi = ids(buildSetupCommands(usbServer({ t3Connect: true, trustMode: 'multi-tenant' })));
  assert.deepEqual(multi.slice(multi.indexOf('update-for-t3'), multi.indexOf('healthz')), ['update-for-t3', 'dns-credentials', 'server-verify']);
  const merged = block(server, 'update-for-t3');
  assert.deepEqual([merged.title, merged.phase], ['Update for T3 Code and rebuild (mandatory)', 'Configure server']);
  assert.equal(merged.command, `${t3Display([REBUILD])} &&\n  ${REBOOT_CHECK}`);
  assert.match(merged.detail, /replaces the mandatory first-boot rebuild/);
  assert.deepEqual([block(server, 'first-boot-rebuild'), rebuilds(server)], [undefined, 2]);
  for (const setup of [remote({ t3Connect: true }), target('install-usb'), remote({ installMethod: 'iso' }), target('connect'), boat({ t3Connect: true })]) {
    assert.equal(block(buildSetupCommands(setup), 'update-for-t3'), undefined, `${setup.mode}/${setup.installMethod}`);
  }
});

test('t3-verify: `t3-connect status --json` follows the T3 sign-in or pairing whenever a T3 option is on', () => {
  const flows = [
    [target('connect', { t3Connect: true, agentClis: [] }), ['update-for-t3', 't3-connect', 't3-approve', 't3-verify']],
    [target('connect', { pandaConnect: false, t3Direct: true, sshHost: 'box.example.com', agentClis: [] }), ['update-for-t3', 't3-direct', 't3-verify',
      't3-tunnel']],
    [remote({ profile: 'headless', pandaConnect: false, t3Connect: true, agentClis: [] }), ['t3-connect', 't3-approve', 't3-verify']],
    [target('install-usb', { pandaConnect: false, t3Direct: true, sshHost: 'box.example.com', agentClis: [] }), ['update-for-t3', 't3-direct', 't3-verify',
      't3-tunnel']],
  ];
  for (const [setup, tail] of flows) {
    const blocks = buildSetupCommands(setup);
    assert.deepEqual(ids(blocks).slice(-tail.length), tail, setup.mode);
    const verify = block(blocks, 't3-verify');
    assert.deepEqual([verify.command, verify.audience, verify.phase, verify.language], ['t3-connect status --json', 'box', 'Connect', 'sh'], setup.mode);
    assert.match(verify.detail, setup.t3Connect ? /^Look for "signedIn":true and "service":"active"\./ : /^Look for "service":"active"\./, setup.mode);
    assert.match(verify.detail, new RegExp(
      String.raw` If not, read sudo journalctl -u t3code-sign-in -o cat -b \(sign-in\) or t3-connect logs -b, in your own private `
        + String.raw`terminal: sign-in logs can show device codes\.$`,
    ), setup.mode);
  }
  for (const setup of [target('connect'), remote(), target('install-usb'), boat({ t3Connect: true, t3Direct: true })]) {
    assert.equal(block(buildSetupCommands(setup), 't3-verify'), undefined, setup.mode);
  }
});

test('first-boot tty8 picker: USB installs mention it for the PandaCode sign-in and non-T3 agent CLIs only', () => {
  const usb = buildSetupCommands(target('install-usb'));
  matches(block(usb, 'panda-connect').detail, [
    /tty8 “Connect this box to PandaCode now\? \[y\/N\]”/,
    /panda-connect status --json first.*Skip explicit sign-in only if it reports "signedIn":true, "service":"active", and the intended deviceName/,
    /If any check fails, run sudo panda-connect sign-in --device-name/,
  ]);
  assert.match(block(usb, 'agent-clis').detail, /The first-boot picker on tty8 can do this too\.$/);
  for (const setup of [target('connect'), remote(), remote({ installMethod: 'iso' })]) {
    for (const item of buildSetupCommands(setup)) assert.doesNotMatch(item.detail, /tty8/, `${setup.mode}/${item.id}`);
  }
  assert.doesNotMatch(block(buildSetupCommands(target('install-usb', { t3Connect: true })), 'agent-clis').detail, /tty8/);
});

test('agents.nix: T3 flows write the CLI list and rebuild in one && chain; non-T3 flows keep panda-agents-install', () => {
  const chain = [
    `printf '%s\\n' '{ ... }: { pandaos.agents.clis = [ "claude-code" "codex" ]; }' |`,
    '  sudo tee /etc/pandaos/agents.nix >/dev/null &&',
    `  ${REBUILD} &&`,
    '  sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent',
  ];
  assert.deepEqual(agentsNixCommands(['claude-code', 'codex']), chain);
  const replaces = ('Writing /etc/pandaos/agents.nix replaces the declarative CLI list rather than merging: keep every CLI you want installed selected '
    + '(especially on an existing box), or the rebuild removes the unselected ones.');
  for (const t3 of [{ t3Connect: true }, { t3Direct: true, sshHost: 'box.example.com' }]) {
    for (const setup of [target('connect', t3), target('install-usb', t3), usbServer(t3), remote(t3), remote({ ...t3, installMethod: 'iso' })]) {
      const blocks = buildSetupCommands({ ...setup, agentClis: ['claude-code', 'codex'] }, 'windows');
      for (const item of blocks) assert.doesNotMatch(item.command, /panda-agents-install/, `${setup.mode}/${item.id}`);
      const clis = block(blocks, 'agent-clis');
      assert.equal(clis.command, chain.join('\n'), setup.mode);
      assert.match(clis.detail,
        /Writes \/etc\/pandaos\/agents\.nix and rebuilds from the box’s locked flake, so it works on both commit-pinned and kexec T3 boxes/);
      assert.ok(clis.detail.endsWith(replaces), setup.mode);
    }
  }
  for (const setup of [target('connect'), target('install-usb'), remote(), remote({ installMethod: 'iso' })]) {
    const clis = block(buildSetupCommands(setup), 'agent-clis');
    assert.deepEqual([clis.command, clis.detail.includes('agents.nix')], ['sudo panda-agents-install claude-code', false], setup.mode);
  }
  assert.equal(block(buildSetupCommands(target('connect', { t3Connect: true, agentClis: [] })), 'agent-clis'), undefined);
});

test('wording: USB attest/flash work from the download folder, kexec’s rolling tag fails closed, and nothing claims “signed, verified”', () => {
  for (const os of OSES) {
    const usb = buildSetupCommands(target('install-usb'), os);
    assert.match(block(usb, 'attest').detail, /Works from your download folder even in a fresh terminal/);
  }
  const kexec = block(buildSetupCommands(remote()), 'kexec');
  assert.match(kexec.detail, /nixos-25\.05 is a rolling tag: if upstream rebuilds the asset, the SHA-256 check fails closed and nothing boots\.$/);
  matches(kexec.command, [/^ {2}KEXEC_TAG=nixos-25\.05$/m, /^ {2}KEXEC_SHA256=[0-9a-f]{64}$/m]);
  for (const setup of everySetup()) for (const item of buildSetupCommands(setup)) assert.doesNotMatch(`${item.title} ${item.detail}`, /signed, verified/,
    `${setup.mode}/${item.id}`);
});

/** Every setup the wizard can produce. */
function everySetup() {
  const out = [];
  for (const t3 of [{}, { t3Connect: true }, { t3Direct: true, sshHost: 'box.example.com' }]) {
    out.push(target('connect', t3), target('connect', { ...t3, agentClis: [] }));
    for (const profile of ['headless', 'desktop', 'server']) {
      for (const installMethod of ['kexec', 'iso']) for (const trustMode of ['trusted', 'multi-tenant']) out.push(remote({ ...t3, profile, installMethod,
        trustMode }));
      for (const trustMode of ['trusted', 'multi-tenant']) out.push(usbServer({ ...t3, profile, trustMode }));
    }
  }
  return [...out, boat(), boat({ boatApiUrl: '' }), target('install-remote'), target('install-usb')];
}
test('phases: Prepare → Install PandaOS → Configure server → Connect, numbered on across sections', () => {
  assert.deepEqual(PANDAOS_PHASES, ['Prepare', 'Install PandaOS', 'Configure server', 'Connect']);
  const shape = blocks => phaseSections(blocks, item => item.id).map(({ phase, start, items }) => [phase, start, items.length]);
  assert.deepEqual(shape(buildSetupCommands(remote())), [['Prepare', 1, 7], ['Install PandaOS', 8, 3], ['Configure server', 11, 10], ['Connect', 21, 6]]);
  assert.deepEqual(shape(buildSetupCommands(remote({ profile: 'headless' }))), [['Prepare', 1, 6], ['Install PandaOS', 7, 3], ['Connect', 10, 6]]);
  assert.deepEqual([shape(buildSetupCommands(target('connect', { t3Connect: true }))), shape(buildSetupCommands(boat())), phaseSections([], item => item)],
    [[['Connect', 1, 10]], [['Connect', 1, 5]], []]);
  assert.deepEqual(phaseSections([{ id: 'x' }], (item, index) => `${index}:${item.id}`), [{ phase: '', start: 1, items: ['0:x'] }]);
  for (const setup of everySetup()) for (const item of buildSetupCommands(setup)) assert.ok(PANDAOS_PHASES.includes(item.phase), `${setup.mode}/${item.id}`);
  // Every step names a language the wizard can label; Windows presents extra.nix as text.
  for (const os of OSES) for (const setup of everySetup()) for (const item of buildSetupCommands(setup, os)) {
    assert.ok(STEP_LANGUAGES.includes(item.language), `${os}/${setup.mode}/${item.id}: ${item.language}`);
    assert.equal(item.language === 'nix', item.id === 'extra-template' && os !== 'windows', `${os}/${setup.mode}/${item.id}`);
  }
  assert.deepEqual(['extra-template', 'guest-images-full'].map(id => block(buildSetupCommands(remote()), id).phase), ['Prepare', 'Configure server']);
});

test('liveAnnouncements: a matched box coming online, then each step PandaCode just ticked', () => {
  const box = target('connect', { deviceName: 'workbench' }), now = { remoteSignedIn: true, matchedDeviceOnline: true, boatConnected: false };
  assert.deepEqual(liveAnnouncements(box, NO_LIVE, now), ['workbench is online', 'Step done: Sign in to PandaCode Connect here',
    'Step done: Sign the box in to PandaCode Connect', 'Step done: Check the box is connected']);
  assert.deepEqual(liveAnnouncements(box, now, now), []);
  assert.deepEqual(liveAnnouncements({ ...box, deviceName: ' ' }, NO_LIVE, { ...NO_LIVE, matchedDeviceOnline: true })[0], 'Your PandaOS box is online');
  assert.deepEqual(liveAnnouncements(boat(), NO_LIVE, { ...NO_LIVE, boatConnected: true }), ['Step done: Connect boat in PandaCode']);
});

test('no test in this file is skipped or parked as todo', () => {
  const self = readFileSync(new URL(import.meta.url), 'utf8');
  for (const marker of ['test' + '.todo(', 'test' + '.skip(', '{ ' + 'skip:', '{ ' + 'todo:']) assert.equal(self.includes(marker), false, marker);
});

const FILLED = { deviceName: 'srv', sshHost: '203.0.113.10', sshUser: 'root', domain: 'boat.example.com', acmeEmail: 'ops@example.com',
  boatApiUrl: 'https://api.boat.example.com/api/v1' };
const EMPTY = { deviceName: '', sshHost: '', sshUser: '', domain: '', acmeEmail: '', boatApiUrl: '' };
function* combinations(values) {
  const dimensions = [
    ['connect', 'install-remote', 'install-usb', 'boat-server'].map(mode => ({ mode })),
    ['headless', 'desktop', 'server'].map(profile => ({ profile })), ['kexec', 'iso'].map(installMethod => ({ installMethod })),
    ['trusted', 'multi-tenant'].map(trustMode => ({ trustMode })), [{}, { t3Connect: true }, { t3Direct: true }],
    [true, false].map(pandaConnect => ({ pandaConnect })), [['claude-code', 'codex'], []].map(agentClis => ({ agentClis })),
  ];
  const setups = dimensions.reduce((rows, choices) => rows.flatMap(row => choices.map(choice => ({ ...row, ...choice }))), [values]);
  for (const {mode, ...setup} of setups) for (const os of OSES) yield { setup: target(mode, setup), os };
}

function unquoted(script) {
  let out = '', i = 0;
  while (i < script.length) {
    const c = script[i];
    if (c === '\\') i += 2;
    else if (c === "'") i = script.indexOf("'", i + 1) + 1 || script.length;
    else if (c === '"') {
      i++;
      while (i < script.length && script[i] !== '"') i += script[i] === '\\' ? 2 : 1;
      i++;
    } else if (c === '#' && (i === 0 || /[\s;&|(]/.test(script[i - 1]))) i = script.indexOf('\n',
      i) === -1 ? script.length : script.indexOf('\n', i);
    else { out += c; i++; }
  }
  return out;
}
const BARE_PLACEHOLDER = /<[A-Za-z][A-Za-z0-9_.-]*>/;
const SH_SHELLS = ['sh', ...(existsSync('/bin/dash') ? ['/bin/dash'] : [])];

test('unquoted(): finds bare placeholders sh would read as redirections, and ignores quoted ones and comments', () => {
  for (const bad of ['ssh root@<host>', 'boat-admin init -user <user>', 'x\\ <y>', "echo 'a' <b>"]) assert.match(unquoted(bad),
    BARE_PLACEHOLDER, bad);
  for (const good of ["ssh root@'<host>'", 'echo "<host>"', '# ssh panda@<address>', 'echo "a \\" <b>"', 'cat x 2>/dev/null >&2',
    'echo a # then <x>', "nix shell 'nixpkgs#gh' '<x>'"]) {
    assert.doesNotMatch(unquoted(good), BARE_PLACEHOLDER, good);
  }
});

test('shell sweep: all 1,728 setup combinations have no bare placeholders and parse on POSIX hosts', () => {
  const scripts = new Map();
  let count = 0, powershell = 0;
  for (const values of [FILLED, EMPTY]) {
    let combos = 0;
    for (const { setup, os } of combinations(values)) {
      combos++;
      for (const item of buildSetupCommands(setup, os)) {
        assert.ok(['sh', 'powershell', 'text', 'nix'].includes(item.language), item.id);
        if (item.language === 'powershell') powershell++;
        if (item.language !== 'sh' || !item.command) continue;
        count++;
        if (!scripts.has(item.command)) scripts.set(item.command, `${setup.mode}/${setup.profile}/${setup.installMethod}/${os}/${item.id}`);
      }
    }
    assert.equal(combos, 1728);
  }
  assert.ok(count > 10000 && scripts.size > 50 && powershell > 0, `${count} sh blocks, ${scripts.size} distinct`);
  let placeholders = 0;
  for (const [script, label] of scripts) {
    assert.doesNotMatch(unquoted(script), BARE_PLACEHOLDER, `${label}: an unquoted <placeholder> would be read as a redirection`);
    placeholders += (script.match(/'<[a-z][a-z-]*>'/gi) ?? []).length;
  }
  assert.ok(placeholders > 0, 'the sweep saw quoted placeholders');
  if (process.platform === 'win32') return;
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-sh-n-'));
  try {
    const labels = [...scripts.values()];
    [...scripts.keys()].forEach((script, index) => writeFileSync(join(dir, `${index}.sh`), `${script}\n`));
    // PANDACODE_REQUIRE_DASH=1 (CI) makes a missing /bin/dash a loud failure instead of an sh-only sweep.
    if (process.env.PANDACODE_REQUIRE_DASH === '1') assert.ok(existsSync('/bin/dash'),
      'PANDACODE_REQUIRE_DASH=1 requires /bin/dash for the dash -n sweep');
    for (const shell of SH_SHELLS) {
      const out = execFileSync('sh', ['-c', `for f in "$1"/*.sh; do "$2" -n "$f" 2>&1 || echo "FAIL $f"; done`, 'sweep', dir, shell],
        { encoding: 'utf8' });
      const failed = [...out.matchAll(/FAIL .*\/(\d+)\.sh/g)].map(([, index]) => labels[Number(index)]);
      assert.deepEqual(failed, [], `${shell} -n:\n${out}`);
      assert.equal(out, '', `${shell} -n printed no warnings`);
    }
    writeFileSync(join(dir, 'broken.sh'), 'if true; then echo x\n');
    assert.throws(() => execFileSync('sh', ['-n', join(dir, 'broken.sh')], { stdio: 'pipe' }));
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

const ISO_NAME = 'pandaos-v0.2.0-headless-x86_64-linux.iso';
const WIN_DOWNLOAD = block(buildSetupCommands(target('install-usb'), 'windows'), 'download').command;
const WIN_LINES = WIN_DOWNLOAD.split('\n');
const GET_PREAMBLE = WIN_LINES.slice(3, WIN_LINES.indexOf('  }') + 1).map(line => line.slice(2)).join('\n');

test('PowerShell structure: Stop-scoped blocks are self-contained and use their own success markers', () => {
  const health = new Set();
  let scoped = 0;
  for (const { setup, os } of [...combinations(FILLED), ...combinations(EMPTY)]) {
    if (os !== 'windows') continue;
    for (const item of buildSetupCommands(setup, os).filter(entry => entry.language === 'powershell')) {
      if (!item.command.includes('$ErrorActionPreference')) {
        assert.doesNotMatch(item.command, /[{}]|\bOK\b/, `${item.id}: unscoped blocks are plain commands`);
        continue;
      }
      scoped++;
      const lines = item.command.split('\n');
      assert.deepEqual([lines[0], lines[1], lines.at(-1)], ['& {', "  $ErrorActionPreference = 'Stop'", '}'], item.id);
      for (const line of lines.slice(1, -1)) assert.match(line, /^ {2}/, `${item.id}: ${line}`);
      assert.equal(lines.filter(line => line === '}' || line === '& {').length, 2, item.id);
      assert.equal(item.command.match(/\$ErrorActionPreference/g).length, 1, item.id);
      if (item.id === 'healthz') {
        assert.ok(item.command.includes('[System.Security.Authentication.SslProtocols]::Tls12'));
        assert.match(item.command, /ConnectAsync\(\$ip, \$uri\.Port\)[\s\S]*\[System\.Net\.Security\.SslStream\]::new\(\$stream\)/);
        assert.doesNotMatch(item.command, /HttpWebRequest|AllowAutoRedirect/);
        assert.deepEqual(lines.slice(-3, -1), ['  if ($code -ne 200) { throw "HTTP $code" }', "  'OK'"]);
        health.add(item.command);
      }
      if (item.id === 'download' || item.id === 'boat-cli') {
        assert.ok(item.command.includes(`\n  ${GET_PREAMBLE.replaceAll('\n', '\n  ')}\n`), `${item.id}: the shared $get preamble`);
        assert.equal(lines.filter(line => line.includes('& $get ')).length, 2, item.id);
        assert.doesNotMatch(item.command, /Invoke-WebRequest/, item.id);
      }
      if (item.id === 'download') {
        assert.deepEqual(lines.filter(line => /\bOK\b/.test(line)), ['    "OK $iso"']);
        assert.match(lines.at(-4), /Move-Item -Force -LiteralPath \(Join-Path \$tmp \$iso\) -Destination \$iso/);
        assert.match(lines.at(-2), /finally \{ Remove-Item -Recurse .* -LiteralPath \$tmp \}/);
      }
      if (item.id === 'boat-cli') {
        assert.equal(lines[2], "  $ProgressPreference = 'SilentlyContinue'");
        assert.equal(lines[lines.indexOf('  }') + 1],
          "  if (-not (Get-Command gh -ErrorAction SilentlyContinue)) { throw 'Install GitHub CLI (gh) first to verify boat.' }");
        assert.equal(lines.at(-2), '  } finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp }');
        assert.ok(lines.includes((`    gh attestation verify $file --repo AICodeKing/pandaos --signer-workflow '${SIGNER}' --source-ref `
          + `'refs/tags/v0.2.0' --source-digest ${PANDAOS_V0_2_0_SHA}; if ($LASTEXITCODE -ne 0) { throw 'boat attestation `
          + `failed' }`)));
      }
    }
  }
  assert.ok(health.size >= 2, 'healthz covers configured and placeholder origins');
  assert.ok(scoped > 100, `${scoped} scoped PowerShell blocks`);
  assert.equal(WIN_DOWNLOAD.split('\n').find(line => line.startsWith('  $iso = ')), `  $iso = '${ISO_NAME}'`);
  assert.match(GET_PREAMBLE, /::SecurityProtocol = \[Net\.SecurityProtocolType\]::Tls12 -bor .*::Tls13 \} catch \{ .*::Tls12 \}\n/);
  assert.match(GET_PREAMBLE, /\n\$get = \{ param\(\$u, \$o\)\n[\s\S]*\$h\.AllowAutoRedirect = \$false[\s\S]*\n\}$/);
});
