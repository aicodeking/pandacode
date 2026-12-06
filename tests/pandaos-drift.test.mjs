import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { register } from 'node:module';

// pandaos-core.ts imports './approval-modes' without an extension, as Vite resolves it: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));

// Ground-truth drift guard: the walkthrough (pandaos-walkthrough.ts) and setup prompt against a real, read-only PandaOS
// checkout at the pinned T3 commit. Locally: PANDAOS_CHECKOUT=/path/to/pandaos. CI clones it to $RUNNER_TEMP/pandaos and
// sets PANDACODE_REQUIRE_DRIFT=1, so a missing or wrong checkout fails loudly; unconfigured local runs skip each check visibly.
const {
  AGENT_CLIS, OWN_RELAY_COMMAND, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, T3_KEXEC_NOTE, T3_PINNED_NOTE, buildInstallAgentPrompt, buildSetupCommands, defaultTarget,
  PROMPTING_STANDARD_HARNESSES, liveContext, matchedDevice, toWire, validateTarget,
} = await import('../src/pandaos-model.ts');
const { REMOTE_DEVICE_ID_CMD } = await import('../src/pandaos-core.ts');

const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const usb = (over = {}) => target('install-usb', { domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
const block = (blocks, id) => blocks.find(item => item.id === id);
const OSES = ['macos', 'linux', 'windows'];
/** The files every check reads: a checkout missing any of them is not a PandaOS checkout. */
const REQUIRED = ['docs/install.md', 'nixos/installer/panda-install.sh', 'flake.nix', 'AGENT_SETUP.md', 'components/t3code-host/t3-connect.sh',
  'nixos/modules/update-verify.sh', 'nixos/modules/updates.nix', 'components/agent-clis/module.nix', '.github/workflows/release.yml',
  'components/boat/module.nix', 'components/boat/cli/loginverbs.go', 'components/boat/cli/commands.go', 'components/boat/api/main.go', 'components/boat/boatd/boat-admin.sh',
  'components/pandacode-host/panda-connect.sh', 'components/agent-env/main.go',
  'components/desktop/default.nix', 'nixos/installer/package.nix'];

/** Every setup the wizard can produce, on every access choice. */
function everySetup() {
  const out = [boat(), target('install-remote'), target('install-usb')];
  for (const t3 of [{}, { t3Connect: true }, { t3Direct: true, sshHost: 'box.example.com' }]) {
    out.push(target('connect', t3), target('connect', { ...t3, agentClis: [] }));
    for (const profile of ['headless', 'desktop', 'server']) {
      for (const trustMode of ['trusted', 'multi-tenant']) {
        for (const installMethod of ['kexec', 'iso']) out.push(remote({ ...t3, profile, installMethod, trustMode }));
        out.push(usb({ ...t3, profile, trustMode }));
      }
    }
  }
  return out;
}
/** Every command the walkthrough shows, over every setup and host OS. */
const ALL_COMMANDS = everySetup().flatMap(setup => OSES.flatMap(os => buildSetupCommands(setup, os).map(item => ({ ...item, setup }))));
/** Every walkthrough text (command and detail) plus every setup prompt: what a user or agent is told to run. */
const ALL_TEXTS = [...ALL_COMMANDS.flatMap(item => [item.command, item.detail]), ...everySetup().map(setup => buildInstallAgentPrompt(setup).prompt)];
const escape = text => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Why a local run without a checkout skips each drift check (visibly, never a silent pass). */
const SKIP_REASON = 'PANDAOS_CHECKOUT not set (enforced in CI with PANDACODE_REQUIRE_DRIFT=1)';
/** The checkout to compare against. Unset and not required (local runs): `t` is skipped and null comes back. */
function checkout(t) {
  const root = process.env.PANDAOS_CHECKOUT, required = process.env.PANDACODE_REQUIRE_DRIFT === '1';
  const missing = root ? REQUIRED.filter(rel => !existsSync(join(root, rel))) : REQUIRED;
  if (required) {
    assert.ok(root, 'PANDACODE_REQUIRE_DRIFT=1 needs PANDAOS_CHECKOUT to point at a PandaOS checkout (it is unset)');
    assert.deepEqual(missing, [], `PANDACODE_REQUIRE_DRIFT=1: PANDAOS_CHECKOUT=${JSON.stringify(root)} is not a PandaOS checkout`);
  }
  // Unset and not required (local runs): nothing to compare against, so the check reports itself skipped.
  if (!root) { t.skip(SKIP_REASON); return null; }
  assert.deepEqual(missing, [], `PANDAOS_CHECKOUT=${JSON.stringify(root)} is set but is not a PandaOS checkout`);
  const git = (...args) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8' });
  // `atRelease` reads a file at the v0.2.0 release commit: what the ISOs, the release assets and the pinned kexec build ship.
  return { root, read: rel => readFileSync(join(root, rel), 'utf8'), git, atRelease: rel => git('show', `${PANDAOS_V0_2_0_SHA}:${rel}`) };
}

test('drift: PANDACODE_REQUIRE_DRIFT=1 refuses an unset or invalid PANDAOS_CHECKOUT, and the checkout descends from PANDAOS_T3_SHA', t => {
  const box = checkout(t);
  if (!box) return;
  assert.equal(PANDAOS_T3_SHA, '50bf8e0fdf8743b1e1c099e40506b86b0c71ba2f');
  // CI checks out the PandaOS commit .github/pandaos-relay-ref pins: newer than the T3 commit (the own-relay checks below
  // need it) and built on it, so the T3 files the walkthrough quotes are checked as they stand at or after the T3 pin.
  const head = box.git('rev-parse', 'HEAD').trim();
  assert.doesNotThrow(() => box.git('merge-base', '--is-ancestor', PANDAOS_T3_SHA, head),
    `check out the pinned T3 commit or a descendant (CI: .github/pandaos-relay-ref), got ${head}`);
  // The T3 commit is built on the v0.2.0 release, so the v0.2.0 facts the walkthrough quotes still hold there.
  assert.doesNotThrow(() => box.git('merge-base', '--is-ancestor', PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA), 'v0.2.0 is an ancestor of the T3 commit');
});

test('drift: kexec pins and the efibootmgr boot entry match docs/install.md', t => {
  const box = checkout(t);
  if (!box) return;
  const blocks = buildSetupCommands(remote()), kexec = block(blocks, 'kexec').command;
  for (const install of [box.atRelease('docs/install.md'), box.read('docs/install.md')]) {
    for (const key of ['KEXEC_TAG', 'KEXEC_ARCHIVE', 'KEXEC_SHA256']) {
      const line = kexec.match(new RegExp(`^ {2}(${key}=\\S+)$`, 'm'))?.[1];
      assert.ok(line, key);
      assert.match(install, new RegExp(`^\\s*${line.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}$`, 'm'), `docs/install.md documents ${line}`);
    }
    // The boot-entry step's efibootmgr lines are the ones docs/install.md gives (disk and entry numbers are examples).
    const efi = block(blocks, 'boot-entry').command.split('\n').filter(line => line.startsWith('efibootmgr')).map(line => line.replace(/\s+#.*$/, ''));
    assert.equal(efi.length, 2);
    for (const line of efi) assert.ok(install.includes(line), `docs/install.md documents: ${line}`);
  }
});

test('drift: panda-install accepts every flag the walkthrough emits, and --sudo-nopasswd needs --build and --ssh-key', t => {
  const box = checkout(t);
  if (!box) return;
  const installer = box.read('nixos/installer/panda-install.sh'), flags = new Set();
  for (const item of ALL_COMMANDS.filter(entry => entry.id === 'install')) {
    for (const [flag] of item.command.slice(item.command.indexOf('panda-install --')).matchAll(/(?<=\s)--[a-z-]+/g)) flags.add(flag);
  }
  for (const flag of ['--profile', '--build', '--user', '--hostname', '--domain', '--acme-email', '--untrusted-tenants', '--vm-domain', '--desktop-domain',
    '--dns-provider', '--sudo-nopasswd', '--ssh-key', '--extra-config']) assert.ok(flags.has(flag), `the walkthrough emits ${flag}`);
  for (const flag of flags) assert.match(installer, new RegExp(`^\\s+${flag}\\)`, 'm'), `panda-install.sh accepts ${flag}`);
  // panda-install refuses --sudo-nopasswd without --build, and a key-only box without --ssh-key: every walkthrough
  // install that passes --sudo-nopasswd passes both.
  assert.match(installer, /sudo_nopasswd && !build\)\).*\n\s*die "--sudo-nopasswd requires --build/);
  assert.match(installer, /die "--sudo-nopasswd without --password-hash needs --ssh-key/);
  const nopasswd = ALL_COMMANDS.filter(item => item.id === 'install' && item.command.includes('--sudo-nopasswd'));
  assert.ok(nopasswd.length > 0);
  for (const item of nopasswd) assert.ok(/ --build\b/.test(item.command) && / --ssh-key /.test(item.command), `${item.setup.mode}/${item.setup.profile}`);
  assert.equal(ALL_COMMANDS.some(item => / --yes\b/.test(item.command)), false, 'never --yes: the disk confirmation always asks');
});

test('drift: flake.nix tracks the release channel the T3 pin rewrites, and v0.2.0 first boot asks [y/N] on tty8', t => {
  const box = checkout(t);
  if (!box) return;
  const update = block(buildSetupCommands(target('connect', { t3Connect: true })), 'update-for-t3').command;
  const [, pre, refs, to, program] = update.match(/awk -v pre=(\S+) -v ok='([^']+)' -v to=(\S+) '([^']+)'/);
  for (const read of [box.atRelease, box.read]) {
    const ref = read('flake.nix').match(/flakeUrl = "(github:AICodeKing\/pandaos\/release)";/)[1];
    const assignment = read('nixos/installer/panda-install.sh').match(/^ +inputs\.pandaos\.url = "\$PANDA_FLAKE_URL";$/m)[0];
    const result = spawnSync('awk', ['-v', 'pre=' + pre, '-v', 'ok=' + refs, '-v', 'to=' + to, program],
      { input: assignment.replace('$PANDA_FLAKE_URL', ref) + '\n', encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, assignment.replace('$PANDA_FLAKE_URL', pre + PANDAOS_T3_SHA) + '\n');
  }
  const firstboot = box.git('show', `${PANDAOS_V0_2_0_SHA}:nixos/modules/firstboot.nix`);
  assert.ok(firstboot.includes('Connect this box to PandaCode now? [y/N]'));
  assert.match(block(buildSetupCommands(target('install-usb')), 'panda-connect').detail, /“Connect this box to PandaCode now\? \[y\/N\]”/);
});

test('drift: t3-connect supports every subcommand the walkthrough and prompt use', t => {
  const box = checkout(t);
  if (!box) return;
  const script = box.read('components/t3code-host/t3-connect.sh');
  const dispatch = new Set([...script.matchAll(/^ {2}([a-z-]+(?: \| [a-z-]+)*)\)/gm)].flatMap(([, names]) => names.split(' | ')));
  const used = new Set();
  for (const text of ALL_TEXTS) for (const [, sub] of text.matchAll(/\bt3-connect ([a-z][a-z-]+)/g)) used.add(sub);
  for (const sub of ['sign-in', 'devices', 'approve', 'start', 'pair', 'unlink', 'status', 'logs']) assert.ok(used.has(sub), `the walkthrough uses t3-connect ${sub}`);
  for (const sub of used) {
    if (['is', 'on'].includes(sub)) continue; // prose ("t3-connect is already installed"), not a subcommand
    assert.ok(dispatch.has(sub), `t3-connect.sh dispatches ${sub} (has: ${[...dispatch].join(' ')})`);
  }
  // `status --json` and the sign-in journal unit the t3-verify step quotes exist.
  assert.match(script, /--json\) json=yes ;;/);
  assert.match(script, /\bsignedIn: \$signedIn,[\s\S]*?\bservice: \$service\b/);
  assert.match(box.read('nixos/modules/base.nix'), /^\s*boot\.tmp\.useTmpfs = true;$/m);
  assert.match(box.read('components/t3code-host/module.nix'), /t3code-sign-in\.service/);
});

test('drift: AGENT_SETUP.md documents the agents.nix fallback, boat-admin init and images import, and Track B4 for the boat CLI', t => {
  const box = checkout(t);
  if (!box) return;
  const doc = box.read('AGENT_SETUP.md');
  // The locked-version fallback the T3 agent-clis step runs, verbatim.
  assert.match(doc, /\*\*Locked-version fallback\.\*\*/);
  const nix = block(buildSetupCommands(target('connect', { t3Connect: true, agentClis: ['claude-code', 'codex'] })), 'agent-clis').command.split('\n');
  assert.ok(doc.includes(`${nix[0]}\n${nix[1].replace(/ &&$/, '')}`), 'the printf | tee agents.nix lines match AGENT_SETUP.md');
  assert.match(doc, /pandaos\.agents\.clis = \[ "claude-code" "codex" \]/);
  assert.match(doc, /^sudo nixos-rebuild switch --flake \/etc\/pandaos#pandaos$/m);
  // Track B3/B4: the owner key and the guest-image import the server steps run.
  assert.match(doc, /^### B4\. Create the first owner key and test one VM$/m);
  assert.match(doc, /sudo boat-admin init -user \S+ -team \S+ >\/dev\/null/);
  assert.match(doc, /sudo boat-admin images import boat-guest-vmlinux boat-guest-rootfs-slim\.ext4\.zst/);
  const b4 = doc.slice(doc.indexOf('### B4.'), doc.indexOf('## Track C'));
  for (const fact of ['boat_SHA256SUMS', 'gh attestation verify', '--source-ref refs/tags/v0.2.0', 'boat_windows_', '**Windows (untested).**']) {
    assert.ok(b4.includes(fact), `Track B4 documents ${fact}`);
  }
  const server = buildSetupCommands(remote());
  assert.equal(block(server, 'owner-key').command, 'sudo boat-admin init >/dev/null');
  const init = box.read('components/boat/api/main.go');
  assert.match(init, /fs\.String\("user", "owner",/);
  assert.match(init, /fs\.String\("team", "default",/);
  const admin = box.read('components/boat/boatd/boat-admin.sh');
  assert.match(admin, /^  token_file=\/root\/boat-owner-token$/m);
  assert.match(admin, /"\$BOAT_API" admin init -data "\$DATA_DIR\/api" "\$\{args\[@\]\}"/);
  assert.match(block(server, 'guest-images').command, /sudo boat-admin images import boat-guest-vmlinux boat-guest-rootfs-slim\.ext4\.zst/);
});

test('drift: update-verify.sh and updates.nix refuse non-descending releases, as T3_PINNED_NOTE and T3_KEXEC_NOTE say', t => {
  const box = checkout(t);
  if (!box) return;
  const verify = box.read('nixos/modules/update-verify.sh'), updates = box.read('nixos/modules/updates.nix');
  // A commit-pinned box: the lock names the commit, so the release check finds no new release and stays put.
  assert.match(verify, /new=\$\(field locked\.rev\)/);
  assert.match(verify, /echo "panda-update: no new release \(still \$new\)"/);
  assert.match(T3_PINNED_NOTE, /auto-updates report no new release and won’t resume on their own/);
  // A kexec T3 box: its lock is at the T3 commit while a release at the v0.2.0 base would be an ancestor.
  // panda-update-verify refuses it until the release includes the running commit.
  assert.match(verify, /merge-base --is-ancestor "\$old" "\$new"/);
  assert.match(verify, /refuse "it does not descend from the running release \$old \(downgrade or rewritten history\)"/);
  assert.match(updates, /inputs\.pandaos\.url = "github:AICodeKing\/pandaos\/release";/);
  assert.match(updates, /panda-update-verify \(update-verify\.sh\) requires the new release commit/);
  assert.doesNotThrow(() => box.git('merge-base', '--is-ancestor', PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA));
  assert.throws(() => box.git('merge-base', '--is-ancestor', PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA), 'v0.2.0 does not descend from the T3 commit');
  // panda-agents-install applies through panda-update when updates are on, so the kexec note refuses it too.
  assert.match(box.read('components/agent-clis/module.nix'), /PANDA_AGENTS_UPDATE =\s*\n\s*if config\.pandaos\.updates\.enable or false then\s*\n\s*"\/run\/current-system\/sw\/bin\/panda-update run"/);
  assert.match(T3_KEXEC_NOTE, /panda-agents-install and panda-update are refused by panda-update-verify until the release branch includes 50bf8e0/);
});


test('remoteDeviceId accepts trimmed printable IDs up to 128 characters', () => {
  for (const [value, expected] of [['', ''], ['device:01@connect/~', 'device:01@connect/~'],
    ['  \tdevice:01@connect/~\u00a0', 'device:01@connect/~'], ['x'.repeat(128), 'x'.repeat(128)]]) {
    const setup = target('connect', { remoteDeviceId: value });
    assert.deepEqual(validateTarget(setup), { valid: true, errors: {} });
    assert.equal(toWire(setup).remoteDeviceId, expected);
  }
  for (const value of ['x'.repeat(129), 'node id', 'node\tid', 'node\nid', 'node\u0000id', 'node\u007fid']) {
    const { valid, errors } = validateTarget(target('connect', { remoteDeviceId: value }));
    assert.equal(valid, false, JSON.stringify(value));
    assert.match(errors.remoteDeviceId, /128 printable ASCII characters or fewer, with no spaces/);
  }
});

test('a saved Connect ID identifies one box even when another online Linux box has the same name', () => {
  const a = { id: 'A', name: 'pandaos', platform: 'linux', current: false, online: true, host: true };
  const b = { ...a, id: 'B' };
  const state = devices => ({ devices, remote: { signedIn: true } });
  const check = (mode, devices, remoteDeviceId, selected) => {
    const setup = target(mode, { remoteDeviceId }), view = state(devices);
    assert.equal(matchedDevice(view, setup), selected, mode);
    assert.deepEqual(liveContext(view, setup),
      { remoteSignedIn: true, matchedDeviceOnline: Boolean(selected?.online), boatConnected: false }, mode);
  };
  for (const mode of ['install-remote', 'install-usb']) {
    check(mode, [a], '', undefined);
    check(mode, [a], a.id, a);
  }
  check('connect', [a], '', a);
  check('connect', [b, a], '', undefined);
  check('connect', [b, a], a.id, a);
  check('connect', [b], a.id, undefined);
  const { host, ...withoutHost } = a;
  for (const nonHost of [{ ...withoutHost, host: false }, withoutHost]) {
    check('connect', [nonHost], '', undefined);
    check('connect', [nonHost, b], '', b);
    for (const mode of ['connect', 'install-remote', 'install-usb']) check(mode, [nonHost, b], a.id, undefined);
  }
});

test('parity: the Rust install lock and the wizard allow the same prompting harnesses', () => {
  const source = readFileSync(new URL('../src-tauri/src/pandaos.rs', import.meta.url), 'utf8');
  const lock = source.match(/fn enforce_install_provider_lock\b[\s\S]*?\n\}/)?.[0];
  assert.ok(lock, 'missing Rust install provider lock');
  const allowlist = lock.match(/!matches!\(provider,\s*([^)]*)\)\s*&&\s*is_locked\(\)/)?.[1];
  assert.ok(allowlist, 'missing Rust allowlist check');
  const providers = allowlist.split('|').map(id => JSON.parse(id.trim()));
  assert.deepEqual(providers.sort(), [...PROMPTING_STANDARD_HARNESSES].sort());
});

test('drift: v0.2.0 release.yml publishes every ISO, boat_<os>_<arch>[.exe] and boat-guest-* asset the walkthrough downloads', t => {
  const box = checkout(t);
  if (!box) return;
  const release = box.atRelease('.github/workflows/release.yml');
  assert.equal(release, box.read('.github/workflows/release.yml'), 'the T3 commit publishes the same assets');
  // ISOs: pandaos-<tag>-<profile>-x86_64-linux.iso, one per profile, listed in SHA256SUMS.
  assert.match(release, /^ +for p in headless desktop server; do$/m);
  assert.ok(release.includes('cp -L "$iso" "dist/pandaos-${GITHUB_REF_NAME}-$p-x86_64-linux.iso"'));
  assert.match(release, /^ +sha256sum -- \*\.iso > SHA256SUMS$/m);
  for (const profile of ['headless', 'desktop', 'server']) {
    const iso = `pandaos-v0.2.0-${profile}-x86_64-linux.iso`;
    for (const os of OSES) {
      const download = block(buildSetupCommands(usb({ profile }), os), 'download').command;
      assert.ok(download.includes(os === 'windows' ? `$iso = '${iso}'` : `iso='${iso}'`), `${profile}/${os}`);
      assert.ok(download.includes('https://github.com/AICodeKing/pandaos/releases/download/v0.2.0'), `${profile}/${os}`);
    }
  }
  // boat CLI: boat_<os>_<arch> with .exe on Windows, for linux/darwin/windows × amd64/arm64, listed in boat_SHA256SUMS.
  assert.match(release, /^ +for os in linux darwin windows; do\n +ext=""\n +\[ "\$os" = windows \] && ext=\.exe\n +for arch in amd64 arm64; do$/m);
  assert.ok(release.includes('-o "$GITHUB_WORKSPACE/dist/boat_${os}_${arch}${ext}"'));
  assert.ok(release.includes('(cd dist && sha256sum boat_* > boat_SHA256SUMS)'));
  const sh = block(buildSetupCommands(boat(), 'linux'), 'boat-cli').command, ps = block(buildSetupCommands(boat(), 'windows'), 'boat-cli').command;
  for (const fact of ['Darwin) os=darwin', 'Linux) os=linux', 'x86_64|amd64) arch=amd64', 'arm64|aarch64) arch=arm64', 'asset="boat_${os}_${arch}"', '/boat_SHA256SUMS"']) {
    assert.ok(sh.includes(fact), `sh boat-cli: ${fact}`);
  }
  for (const fact of ["{ 'arm64' } else { 'amd64' }", '$asset = "boat_windows_$arch.exe"', "/boat_SHA256SUMS' $sums"]) assert.ok(ps.includes(fact), `PowerShell boat-cli: ${fact}`);
  // Guest images: the two slim files and the split full image, listed in boat_guest_SHA256SUMS.
  for (const fact of ['cp "$OUT/vmlinux" dist/boat-guest-vmlinux', 'cp "$OUT/rootfs-slim.ext4.zst" dist/boat-guest-rootfs-slim.ext4.zst',
    'split -b 1500M -d -a 2 "$OUT/rootfs-full.ext4.zst" dist/boat-guest-rootfs-full.ext4.zst.part', '(cd dist && sha256sum boat-guest-* > boat_guest_SHA256SUMS)',
    "printf '%s  boat-guest-rootfs-full.ext4.zst\\n' \"$full_sha\" >> dist/boat_guest_SHA256SUMS"]) assert.ok(release.includes(fact), `release.yml: ${fact}`);
  const guest = block(buildSetupCommands(remote()), 'guest-images');
  for (const file of ['boat-guest-vmlinux', 'boat-guest-rootfs-slim.ext4.zst', 'boat_guest_SHA256SUMS']) assert.ok(guest.command.includes(`"$base/${file}"`), file);
  const full = block(buildSetupCommands(remote()), 'guest-images-full');
  for (const suffix of ['part00', 'part01']) assert.ok(full.command.includes('"$base/boat-guest-rootfs-full.ext4.zst.' + suffix + '"'));
  const admin = box.atRelease('components/boat/boatd/boat-admin.sh');
  assert.ok(admin.includes('id=${id:-ubuntu-24.04}'));
  assert.match(admin, /declare it so boat-api offers it: services\.boat\.localImages/);
  for (const image of [guest, full]) {
    assert.match(image.detail, /--id ubuntu-24\.04-full/);
    assert.ok(image.detail.includes('services.boat.localImages = [ "ubuntu-24.04" "ubuntu-24.04-full" ];'));
  }
  // Every one of them is uploaded to the release and attested.
  for (const glob of ['dist/*.iso', 'dist/SHA256SUMS', 'dist/boat_*', 'dist/boat-guest-*']) assert.match(release, new RegExp(`^ +${escape(glob)}$`, 'm'), glob);
  assert.match(release, /uses: actions\/attest-build-provenance@/);
});

test('drift: explicit local image IDs replace the default list and the first ID is the default', t => {
  const box = checkout(t);
  if (!box) return;
  for (const module of [box.read('components/boat/module.nix'), box.atRelease('components/boat/module.nix')]) {
    assert.match(module, /imageIds\s*=\s*lib\.unique \(map .*\(lib\.attrNames cfg\.images\) \+\+ cfg\.localImages\);/);
    assert.match(module, /defaultImage\s*=\s*if imageIds == \[ \] then "ubuntu-24\.04" else lib\.head imageIds;/);
    assert.match(module, /lib\.optionalAttrs \(imageIds != \[ \]\) \{ defaultImage = lib\.head imageIds; \}/);
    assert.match(module, /lib\.optionals \(imageIds != \[ \]\) \[ "-images" \(lib\.concatStringsSep "," imageIds\) \]/);
  }
});

test('drift: pinned Boat CLI config contract and direct account requests', t => {
  const box = checkout(t);
  if (!box) return;
  const client = box.atRelease('components/boat/cli/client.go');
  for (const fragment of ['getenv("BOAT_CONFIG")', 'return p', 'json:"url"', 'json:"key"', 'json.Unmarshal', '0o600']) {
    assert.ok(client.includes(fragment), fragment);
  }
  assert.match(box.atRelease('components/boat/api/main.go'), /s\.route\("GET \/v1\/me", "", s\.me\)/);
  for (const setup of [boat({ boatApiUrl: 'https://proxy.example/team-a/api/v1' }), remote(), usb({ profile: 'server' })]) {
    for (const os of OSES) {
      const win = os === 'windows', blocks = buildSetupCommands(setup, os);
      const install = block(blocks, 'boat-cli').command;
      for (const fragment of ['boat_SHA256SUMS', 'gh attestation verify', PANDAOS_V0_2_0_SHA]) assert.ok(install.includes(fragment), fragment);
      const login = block(blocks, 'boat-login').command, whoami = block(blocks, 'boat-whoami').command;
      assert.match(login, /BOAT_CONFIG=/);
      assert.match(login, win ? /MoveFileEx/ : /chmod 600/);
      const base = setup.mode === 'boat-server' ? 'https://proxy.example/team-a' : 'https://api.boat.example.com';
      for (const command of [login, whoami]) {
        assert.ok(command.includes(base + '/v1/me'));
        assert.match(command, win ? /ConnectAsync\(\$ip, \$uri\.Port\)[\s\S]*SslProtocols\]::Tls12/ : /--proto '=https' --tlsv1\.2 --max-redirs 0/);
        assert.match(command, win ? /\.config\\boat\\servers\\[a-z0-9.-]+\.json/ : /\.config\/boat\/servers/);
        assert.doesNotMatch(command, /--api-url|--key-stdin|gh attestation verify|& \$bin/);
      }
    }
  }
  for (const setup of [remote(), remote({ installMethod: 'iso', t3Connect: true }), usb({ profile: 'server', t3Connect: true })]) {
    const steps = buildSetupCommands(setup);
    const verify = block(steps, 'server-verify');
    assert.match(verify.command, /for u in boatd boat-api boat-gateway caddy; do[\s\S]*systemctl show -p ActiveState,NeedDaemonReload[\s\S]*systemctl show -p MainPID[\s\S]*\/proc\/\$pid\/cmdline/);
    assert.match(verify.command, /cmp -s \/run\/booted-system\/kernel-params \/run\/current-system\/kernel-params/);
    assert.ok(steps.indexOf(verify) < steps.indexOf(block(steps, 'guest-images')));
    if (setup.t3Connect) {
      const update = block(steps, 'update-for-t3');
      assert.ok(update && steps.indexOf(update) < steps.indexOf(verify));
    }
  }
});

test('drift: the multi-tenant server sets private DNS credentials after first boot as documented by PandaOS', t => {
  const box = checkout(t);
  if (!box) return;
  assert.match(box.read('AGENT_SETUP.md'), /only \*\*after the first boot\*\*[\s\S]*\/var\/lib\/secrets\/caddy-dns\.env.{0,20}\n\s*\x600700\x60, file \x600600\x60[\s\S]*sudo systemctl restart caddy/);
  const steps = buildSetupCommands(remote({ trustMode: 'multi-tenant' }));
  const credentials = block(steps, 'dns-credentials');
  assert.equal(credentials.audience, 'private');
  assert.equal(steps[steps.indexOf(credentials) + 1].id, 'server-verify');
  assert.match(credentials.command, /0700 .*\/var\/lib\/secrets[\s\S]*chmod 0?600 \/var\/lib\/secrets\/caddy-dns\.env[\s\S]*sudo systemctl restart caddy/);
});

test('PandaCode device ID instructions share a stock awk command that extracts the full saved ID', () => {
  const source = name => readFileSync(new URL('../src/pandaos-' + name + '.ts', import.meta.url), 'utf8');
  assert.match(source('core'), /^export const REMOTE_DEVICE_ID_CMD = "sudo awk /m);
  for (const name of ['wizard-markup', 'walkthrough', 'prompt']) {
    const text = source(name);
    assert.match(text, /import\s*\{[^}]*\bREMOTE_DEVICE_ID_CMD\b[^}]*\}\s*from '\.\/pandaos-core'/);
    assert.equal(text.match(/\bREMOTE_DEVICE_ID_CMD\b/g).length, 2, name);
    assert.doesNotMatch(text, /\bsudo\s+jq\b/, name);
  }
  assert.match(source('wizard-markup'), /esc\(REMOTE_DEVICE_ID_CMD\)/);
  const setup = target('connect');
  assert.ok(block(buildSetupCommands(setup), 'panda-connect-verify').detail.includes(REMOTE_DEVICE_ID_CMD));
  assert.ok(buildInstallAgentPrompt(setup).prompt.includes(REMOTE_DEVICE_ID_CMD));
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-device-id-'));
  try {
    const file = join(dir, 'remote.json'), deviceId = '9b4f6f0e-6a53-4a38-9d6a-2f5a6b1b6a10';
    writeFileSync(file, JSON.stringify({ deviceName: 'Lab box', deviceId, account: { id: 'gh:1', login: 'operator' } }, null, 2));
    const path = '/var/lib/agent/.local/share/ai.pandacode.desktop/remote.json';
    assert.ok(REMOTE_DEVICE_ID_CMD.endsWith(' ' + path));
    assert.equal(execFileSync('/bin/sh', ['-c', 'sudo() { "$@"; }\n' + REMOTE_DEVICE_ID_CMD.replace(path, '"$1"'), 'sh', file],
      { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } }), deviceId + '\n');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('Windows PowerShell 5.1 CI runs both PandaOS shell test files', () => {
  const workflow = readFileSync(new URL('../.github/workflows/ci.yml', import.meta.url), 'utf8');
  const step = workflow.match(/^ +\- name: PandaOS parser, HTTP and Boat config smoke in Windows PowerShell 5\.1\n([\s\S]*?)(?=^ +\- name:|(?![\s\S]))/m)?.[1];
  assert.ok(step);
  assert.match(step, /shell: powershell[\s\S]*PANDACODE_WINDOWS_POWERSHELL: '1'/);
  assert.match(step, /node --test [^\n]*tests\/pandaos-shell\.test\.mjs[^\n]*tests\/pandaos-shell-boat\.test\.mjs/);
});

test('drift: panda-connect and panda-agents dispatch every verb the walkthrough and prompt use, and AGENT_CLIS launch the real binaries', t => {
  const box = checkout(t);
  if (!box) return;
  for (const read of [box.atRelease, box.read]) {
    const connect = read('components/pandacode-host/panda-connect.sh'), agents = read('components/agent-env/main.go');
    const connectVerbs = new Set([...connect.matchAll(/^ {2}([a-z-]+)\) /gm)].map(([, verb]) => verb));
    const used = { connect: new Set(), agents: new Set() };
    for (const text of ALL_TEXTS) {
      for (const [, verb] of text.matchAll(/\bpanda-connect ([a-z][a-z-]+)/g)) used.connect.add(verb);
      for (const [, verb] of text.matchAll(/\bpanda-agents ([a-z][a-z-]+)/g)) used.agents.add(verb);
    }
    assert.deepEqual([...used.connect].sort(), ['sign-in', 'status']);
    for (const verb of used.connect) assert.ok(connectVerbs.has(verb), `panda-connect.sh dispatches ${verb} (has: ${[...connectVerbs].join(' ')})`);
    // Newer PandaOS adds `--self` (the server's own relay signs its host in); the release has the older usage.
    assert.match(connect, /^usage: panda-connect sign-in (?:\[--self\] )?\[--device-name NAME\] \[--no-wait\]$/m);
    assert.match(connect, /^ +panda-connect status \[--json\]$/m);
    // Newer PandaOS also records that the name was given (`named=yes`, so a re-enrolment keeps it unless renamed).
    assert.match(connect, /^ +--device-name\) \[ \$# -ge 2 \] \|\| usage; name=\$2;(?: named=yes;)? shift ;;$/m);
    assert.match(connect, /^ +--json\) json=yes ;;$/m);
    assert.deepEqual([...used.agents].sort(), ['doctor', 'sync']);
    for (const verb of used.agents) assert.ok(agents.includes(`case len(args) > 0 && args[0] == "${verb}":`), `panda-agents dispatches ${verb}`);
    assert.match(agents, /fs\.String\("user", ""/);
    assert.match(connect, /\bsignedIn: \$signedIn, service: \$service\b/);
  }
  // The own-relay walkthrough step (gated until OWN_RELAY_MIN_PANDAOS names a pin) runs PandaOS's own switch, which only
  // newer PandaOS has: its usage line and dispatch must still be there.
  const latest = box.read('components/pandacode-host/panda-connect.sh');
  assert.equal(OWN_RELAY_COMMAND, 'sudo panda-connect own-relay on');
  // Usage `own-relay on|check` (newer: `own-relay on [--user LOGIN] | own-relay check`); the dispatch runs `check` without
  // root (the desktop menu asks whether `on` can work) and everything else, `on` included, through need_root.
  assert.match(latest, /^ +panda-connect own-relay on(?:\|check| \[--user LOGIN\] \| own-relay check)?$/m);
  const dispatch = latest.slice(latest.indexOf('\n  own-relay)'), latest.indexOf(';;', latest.indexOf('\n  own-relay)')) + 2);
  assert.ok(dispatch.startsWith('\n  own-relay)'), 'panda-connect dispatches own-relay');
  assert.match(dispatch, /if \[ \$# -eq 1 \] && \[ "\$1" = check \]; then\s+own_relay_check\s+else\s+need_root "\$cmd" "\$@"\s+own_relay "\$@"\s+fi ;;$/);
  assert.match(latest, /^own_relay_check\(\) \{$/m);
  assert.match(latest, /extra\.nix\.before-own-relay|\$extra\.before-own-relay/);
  // AGENT_CLIS ids are the agent-clis module's installable names, and each launch is its binary on PATH.
  const module = box.read('components/agent-clis/module.nix'), binaries = module.slice(module.indexOf('binaries = {'), module.indexOf('};', module.indexOf('binaries = {')));
  const real = Object.fromEntries([...binaries.matchAll(/^ +([a-z-]+) = "([a-z]+)";$/gm)].map(([, id, bin]) => [id, bin]));
  assert.deepEqual(Object.fromEntries(AGENT_CLIS.map(cli => [cli.id, cli.launch])), real);
  assert.deepEqual(real, { 'claude-code': 'claude', codex: 'codex', 'gemini-cli': 'gemini', opencode: 'opencode' });
  assert.match(module, /name = "panda-agents-install";/);
});

test('drift: the kernel-params reboot check, pandaos.desktop.autologinUser and the kexec panda-install.override expression exist', t => {
  const box = checkout(t);
  if (!box) return;
  const reboot = 'cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot';
  assert.ok(ALL_COMMANDS.some(item => item.command.includes(`{ ${reboot}; }`)), 'the walkthrough reboots only when kernel params changed');
  for (const rel of ['AGENT_SETUP.md', 'docs/install.md']) assert.ok(box.atRelease(rel).includes(reboot) && box.read(rel).includes(reboot), rel);
  assert.match(box.read('components/boat/ops.nix'), /cmp -s \/run\/booted-system\/kernel-params \/run\/current-system\/kernel-params \|\| reasons\+=\(kernel-params\)/);
  // The desktop greeter note's fallback option exists at the release and the T3 commit.
  for (const desktop of [box.atRelease('components/desktop/default.nix'), box.read('components/desktop/default.nix')]) {
    assert.match(desktop, /cfg = config\.pandaos\.desktop;/);
    assert.match(desktop, /options\.pandaos\.desktop = \{/);
    assert.match(desktop, /^ +autologinUser = lib\.mkOption \{$/m);
    assert.match(desktop, /user = cfg\.autologinUser;/);
  }
  // The kexec build overrides panda-install's `systems` with one nixosConfigurations toplevel, as docs/install.md does.
  for (const rev of ['release', 'T3']) {
    const read = rel => (rev === 'release' ? box.atRelease(rel) : box.read(rel)), flake = read('flake.nix');
    assert.match(read('docs/install.md'), /^ +f\.packages\.x86_64-linux\.panda-install\.override \{\n +systems\.server = f\.nixosConfigurations\.server\.config\.system\.build\.toplevel; \}'$/m, rev);
    assert.match(flake, /panda-install = pkgs\.callPackage \.\/nixos\/installer\/package\.nix \{[\s\S]{0,120}systems = lib\.genAttrs \[ "headless" "desktop" "server" \]/, rev);
    for (const profile of ['headless', 'desktop', 'server']) assert.match(flake, new RegExp(`^ +${profile} = mkPandaSystem \\{$`, 'm'), `${rev}: nixosConfigurations.${profile}`);
    assert.match(read('nixos/installer/package.nix'), /^ +systems,$/m, rev);
  }
  for (const profile of ['headless', 'desktop', 'server']) {
    for (const t3 of [{}, { t3Connect: true }]) {
      const kexec = block(buildSetupCommands(remote({ profile, ...t3 })), 'install').command.split('\n');
      assert.equal(kexec[3], '  f.packages.x86_64-linux.panda-install.override {', profile);
      assert.equal(kexec[4], `    systems.${profile} = f.nixosConfigurations.${profile}.config.system.build.toplevel; }' &&`, profile);
      assert.match(kexec[2], new RegExp(`builtins\\.getFlake "github:AICodeKing/pandaos\\?rev=${t3.t3Connect ? PANDAOS_T3_SHA : PANDAOS_V0_2_0_SHA}"`), profile);
    }
  }
});

test('drift: v0.2.0 panda-install.sh accepts every install flag, and --sudo-nopasswd without --password-hash locks the password', t => {
  const box = checkout(t);
  if (!box) return;
  const installer = box.atRelease('nixos/installer/panda-install.sh'), flags = new Set();
  for (const item of ALL_COMMANDS.filter(entry => entry.id === 'install')) {
    for (const [flag] of item.command.slice(item.command.indexOf('panda-install --')).matchAll(/(?<=\s)--[a-z-]+/g)) flags.add(flag);
  }
  assert.ok(flags.size >= 13, [...flags].join(' '));
  // The ISOs and the v0.2.0 kexec build run this installer, so every flag must parse there too.
  for (const flag of flags) assert.match(installer, new RegExp(`^\\s+${flag}\\)`, 'm'), `v0.2.0 panda-install.sh accepts ${flag}`);
  assert.match(installer, /^ +--password-hash HASH +crypt\(3\) hash/m);
  assert.match(installer, /^ +--sudo-nopasswd +sudo without a password; requires --build\. --password-hash\n +is optional; if omitted, requires --ssh-key and locks the password$/m);
  assert.match(installer, /elif \(\(sudo_nopasswd\)\); then\n +\(\(\$\{#ssh_keys\[@\]\}\)\) \|\| die "--sudo-nopasswd without --password-hash needs --ssh-key \(no way to log in\)"\n +password_hash='!' # locked: ssh keys only/);
  assert.match(installer, /die "--sudo-nopasswd requires --build/);
  // The walkthrough never passes a password hash, so the desktop greeter note is always the case it describes.
  assert.equal(ALL_COMMANDS.some(item => item.id === 'install' && item.command.includes('--password-hash')), false);
  const desktop = block(buildSetupCommands(remote({ profile: 'desktop' })), 'install').detail;
  assert.match(desktop, /Desktop greeter: --sudo-nopasswd \(without --password-hash\) leaves the local password unset on remote installs, so set one over SSH \(sudo passwd panda\) or set pandaos\.desktop\.autologinUser in extra\.nix/);
});

test('no drift check is parked as todo or skipped unconditionally, and PANDACODE_REQUIRE_DRIFT=1 fails loudly without a checkout', () => {
  const self = readFileSync(new URL(import.meta.url), 'utf8');
  for (const marker of ['test' + '.todo(', 'test' + '.skip(', '{ ' + 'skip:', '{ ' + 'todo:']) assert.equal(self.includes(marker), false, marker);
  // The only skip is checkout()'s, when PANDAOS_CHECKOUT is unset and not required; every drift check goes through it.
  assert.equal(self.split('t.' + 'skip(').length, 2, 'a single t.skip, in checkout()');
  assert.equal(self.split('const box = checkout(t);\n  if (!box) return;').length - 1, self.split("\ntest('drift: ").length - 1);
  // A required run with no checkout, or one that is not a PandaOS checkout, fails instead of skipping.
  for (const root of [undefined, tmpdir()]) {
    // NODE_TEST_CONTEXT would make the child report to this runner instead of printing TAP.
    const { NODE_TEST_CONTEXT, PANDAOS_CHECKOUT, ...inherited } = process.env;
    const env = { ...inherited, PANDACODE_REQUIRE_DRIFT: '1', ...(root ? { PANDAOS_CHECKOUT: root } : {}) };
    const run = spawnSync(process.execPath, ['--test', '--test-reporter=tap', '--test-name-pattern', '^drift: PANDACODE_REQUIRE_DRIFT=1 refuses',
      fileURLToPath(import.meta.url)], { encoding: 'utf8', env });
    const label = `PANDAOS_CHECKOUT=${root ?? '(unset)'}`;
    assert.notEqual(run.status, 0, `${label}: ${run.stdout}`);
    assert.match(run.stdout, /^# fail 1$/m, label);
    assert.match(run.stdout, /^# skipped 0$/m, label);
    assert.match(run.stdout, root ? /is not a PandaOS checkout/ : /needs PANDAOS_CHECKOUT to point at a PandaOS checkout \(it is unset\)/, label);
  }
});

test('preview Boat Connect and Boat and SSH probes refuse unsafe literal addresses', async () => {
  const { invokePandaOs } = await import('../src/preview-pandaos.ts');
  const { createPreviewCloud } = await import('../src/preview-vm.ts');
  const cloud = createPreviewCloud(), previousWindow = globalThis.window;
  globalThis.window = {
    __pandaosSshProbe: { reachable: true, banner: 'SSH-2.0-fixture' },
    __pandaosBoatProbe: { reachable: true, statusCode: 200 },
  };
  try {
    await assert.rejects(invokePandaOs('pandaos_probe_boat', { apiUrl: 'http://example.com' }), /Use https:/);
    const addresses = ['169.254.169.254', '[fd00:ec2::254]', '[fe80::1]', '0.0.0.0', '[::]', '255.255.255.255', '224.0.0.1', '[ff02::1]'];
    await Promise.all(addresses.map(async host => {
      const apiUrl = `https://${host}/api/v1`;
      assert.throws(() => cloud.connect('boat', 'fixture-key', { apiUrl }), /refused an unsafe destination address/, host);
      const [boat, ssh] = await Promise.all([
        invokePandaOs('pandaos_probe_boat', { apiUrl }),
        invokePandaOs('pandaos_probe_ssh', { host, port: 22 }),
      ]);
      assert.deepEqual([boat.reachable, boat.statusCode, boat.latencyMs], [false, null, null], host);
      assert.deepEqual([ssh.reachable, ssh.banner, ssh.latencyMs], [false, null, null], host);
      for (const result of [boat, ssh]) assert.match(result.error, /refused an unsafe destination address/, host);
    }));
  } finally {
    if (previousWindow === undefined) delete globalThis.window;
    else globalThis.window = previousWindow;
  }
});

test('CI always runs the PandaOS relay drift guard against the committed pin, and fails instead of skipping', () => {
  const workflow = readFileSync(new URL('../.github/workflows/ci.yml', import.meta.url), 'utf8');
  const step = workflow.match(/^ +- name: PandaOS relay drift guard[^\n]*\n([\s\S]*?)(?=^ +(?:#|- name:)|(?![\s\S]))/m)?.[1];
  assert.ok(step, 'the drift guard step exists');
  assert.match(step, /pin_file=\.github\/pandaos-relay-ref/);
  assert.match(step, /node --test tests\/panda-relay\/drift\.test\.mjs/);
  assert.doesNotMatch(step, /::warning|exit 0/, 'the step never skips with a warning');
  assert.doesNotMatch(step, /continue-on-error|^ +if:/m);
  const pin = readFileSync(new URL('../.github/pandaos-relay-ref', import.meta.url), 'utf8').trim();
  assert.match(pin, /^[0-9a-f]{40}$/, '.github/pandaos-relay-ref holds one 40-hex PandaOS commit');
});
