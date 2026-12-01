import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile, execFileSync, spawnSync } from 'node:child_process';
import { createHash, X509Certificate } from 'node:crypto';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { createServer as createHttpServer } from 'node:http';
import { createServer as createHttpsServer } from 'node:https';
import { register } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
// pandaos-core.ts imports './approval-modes' without an extension, as Vite resolves it: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));
// Runtime tests for generated sh and PowerShell blocks. Windows CI selects tests named "PowerShell".
const { PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA, T3_RETURN_TO_RELEASE, agentsNixCommands, buildSetupCommands, defaultTarget } = await import('../src/pandaos-model.ts');
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com',
  ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const usbServer = (over = {}) => target('install-usb', { profile: 'server', domain: 'boat.example.com', acmeEmail: 'ops@example.com',
  ...over });
const block = (blocks, id) => blocks.find(item => item.id === id);
const OSES = ['macos', 'linux', 'windows'];
const SIGNER = 'aicodeking/pandaos/.github/workflows/release.yml';
const ATTEST_ARGS =
  `--repo AICodeKing/pandaos --signer-workflow ${SIGNER} --source-ref refs/tags/v0.2.0 --source-digest ${PANDAOS_V0_2_0_SHA}`;
const SH_SHELLS = ['sh', ...(existsSync('/bin/dash') ? ['/bin/dash'] : [])];
/** Logging stubs on PATH. Tests simulating a missing tool search only the stub directory. */
function sandbox(stubs = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-sh-')), bin = join(dir, 'bin'), log = join(dir, 'calls.log');
  mkdirSync(bin);
  writeFileSync(log, '');
  const all = { sudo: 'exec "$@"', nix: 'exit 0', 'nixos-rebuild': 'exit 0', 'panda-agents': 'exit 0', gh: 'exit 0', ...stubs };
  for (const [name, body] of Object.entries(all).filter(([, body]) => body !== null)) {
    writeFileSync(join(bin, name), `#!/bin/sh\necho "${name} $*" >> "$CALLS_LOG"\n${body}\n`, { mode: 0o755 });
  }
  const path = Object.values(all).includes(null) ? bin : `${bin}:/usr/bin:/bin`;
  const run = (script, env = {}) => {
    const options = { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { PATH: path, CALLS_LOG: log, HOME: dir,
      TMPDIR: dir, ...env } };
    const { status, stdout, stderr } = spawnSync('/bin/sh', ['-c', script], options);
    return { status, stdout, stderr };
  };
  const raw = () => readFileSync(log, 'utf8').split('\n').filter(Boolean);
  return { dir, bin, run, calls: () => raw().filter(line => !line.startsWith('sudo ')), raw };
}
function withSandbox(stubs, body) {
  const box = sandbox(stubs);
  try { return body(box); } finally { rmSync(box.dir, { recursive: true, force: true }); }
}
const survives = script => `${script}\necho "rc=$?"\ncase $- in *e*) echo ERREXIT-LEAKED;; esac\necho SURVIVED`;
test('sh: agents.nix never rebuilds when tee fails, and writes the exact nix list when it succeeds', () => {
  const script = agentsNixCommands(['claude-code', 'codex']).join('\n');
  withSandbox({ tee: 'exit 1' }, ({ run, calls }) => {
    assert.equal(run(survives(script)).stdout, 'rc=1\nSURVIVED\n');
    assert.deepEqual(calls(), ['tee /etc/pandaos/agents.nix']);
  });
  withSandbox({ tee: 'exec /usr/bin/tee "$@"' }, ({ dir, run, calls }) => {
    const file = join(dir, 'agents.nix');
    const result = run(script.replace('/etc/pandaos/agents.nix', file));
    assert.equal(result.status, 0, result.stderr);
    assert.equal(readFileSync(file, 'utf8'), '{ ... }: { pandaos.agents.clis = [ "claude-code" "codex" ]; }\n');
    assert.deepEqual(calls(), [`tee ${file}`, 'nixos-rebuild switch --flake /etc/pandaos#pandaos', 'panda-agents sync --user agent',
      'panda-agents doctor --user agent']);
  });
});
const KEXEC = block(buildSetupCommands(remote()), 'kexec').command;
const KEXEC_STUBS = { mktemp: 'exec /usr/bin/mktemp -d "$TMPDIR/tmp.XXXXXXXXXX"', tar: 'exit 0', sha256sum: 'exec /usr/bin/shasum -a 256 "$@"' };
test('sh: kexec script is a ( set -eu; … ) subshell: a failed download stops it without closing the root session', () => {
  assert.ok(KEXEC.startsWith('(\n  set -eu\n') && KEXEC.endsWith('\n)'), KEXEC);
  withSandbox({ ...KEXEC_STUBS, curl: 'exit 22' }, ({ dir, run, calls }) => {
    const result = run(survives(KEXEC));
    assert.equal(readdirSync(dir).some(name => name.startsWith('tmp.')), false, 'kexec temp dir removed');
    assert.equal(result.status, 0);
    assert.equal(result.stdout, 'rc=22\nSURVIVED\n', 'non-zero, outer shell alive, no errexit leak');
    const log = calls(), archive = 'nixos-kexec-installer-noninteractive-x86_64-linux.tar.gz';
    assert.deepEqual(log, ['mktemp -d', `curl -q --proto =https --tlsv1.2 --proto-redir =https -fL -o ${archive} `
      + `https://github.com/nix-community/nixos-images/releases/download/nixos-25.05/${archive}`]);
  });
});
test('sh: kexec script refuses an archive with the wrong sha256: never unpacks or runs it, and the outer shell survives', () => {
  const curl = 'while [ $# -gt 0 ]; do if [ "$1" = "-o" ]; then echo tampered > "$2"; fi; shift; done';
  withSandbox({ ...KEXEC_STUBS, curl }, ({ dir, run, calls }) => {
    const result = run(survives(KEXEC));
    assert.equal(readdirSync(dir).some(name => name.startsWith('tmp.')), false, 'kexec temp dir removed');
    assert.equal(result.stdout, 'nixos-kexec-installer-noninteractive-x86_64-linux.tar.gz: FAILED\nrc=1\nSURVIVED\n');
    assert.doesNotMatch(result.stdout, /ERREXIT-LEAKED/);
    assert.deepEqual(calls().map(line => line.split(' ')[0]), ['mktemp', 'curl', 'sha256sum'], 'tar and /root/kexec/run never ran');
  });
});
/* boat CLI (sh): the direct-attest script, run against fixture release assets with stubbed uname, curl and gh. */
const RELEASE = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0';
const sha256 = text => createHash('sha256').update(text).digest('hex');
const GNU_SHA256SUM = (() => {
  try { return /GNU coreutils/.test(execFileSync('sha256sum', ['--version'], { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } }));
    } catch { return false; }
})();
const SHA_STUB = GNU_SHA256SUM ? {} : { sha256sum: 'exec /usr/bin/shasum -a 256 "$@"' };
const GUEST = block(buildSetupCommands(remote()), 'guest-images').command, FULL = 'boat-guest-rootfs-full.ext4.zst';
const sumOf = (name, bytes) => `${sha256(bytes)}  ${name}\n`, bad = name => `${'0'.repeat(64)}  ${name}\n`;
const SLIM = { 'boat-guest-vmlinux': 'kernel bytes', 'boat-guest-rootfs-slim.ext4.zst': 'rootfs bytes' };
const FULL_FILES = { 'boat-guest-vmlinux': 'kernel bytes', [`${FULL}.part00`]: 'full part one|', [`${FULL}.part01`]: 'full part two' };
const [[KERNEL, ROOTFS], [, PART0, PART1]] = [SLIM, FULL_FILES].map(files => Object.entries(files).map(entry => sumOf(...entry)));
const JOINED = sumOf(FULL, 'full part one|full part two');
/** gh passes only for the lowercase Sigstore signer identity (R8): `AICodeKing/...` would fail on real artifacts. */
const LOWER_GH = `case " $* " in *" --signer-workflow ${SIGNER} "*) exit 0 ;; esac; exit 1`;
/** The slim and full guest-image steps: release files, manifest, every name checked, and the rootfs boat-admin imports. */
const GUESTS = {
  slim: { script: GUEST, files: SLIM, sums: KERNEL + ROOTFS, checked: Object.keys(SLIM), image: 'rootfs bytes', rootfs: Object.keys(SLIM)[1] },
  full: { script: block(buildSetupCommands(remote()), 'guest-images-full').command, files: FULL_FILES, sums: KERNEL + PART0 + PART1 + JOINED,
    checked: [...Object.keys(FULL_FILES), FULL], image: 'full part one|full part two', rootfs: FULL },
};
/** `boat-admin images import` saves the rootfs it was given ($4) and the working directory listing beside it. */
const IMPORT_STUB = '[ "$2" = import ] && { cat "$4" > "$HOME/imported"; ls > "$HOME/listing"; }; exit 0';
const saved = (dir, name) => existsSync(join(dir, name)) ? readFileSync(join(dir, name), 'utf8') : null;
/** curl -fLO copies the named release file from $FIXTURES into the working directory (404 → exit 22). */
const FIXTURE_CURL = 'for a in "$@"; do url="$a"; done; f="${url##*/}"; [ -f "$FIXTURES/$f" ] || exit 22; cp "$FIXTURES/$f" "./$f"';
function runGuest(kind, { sums = GUESTS[kind].sums, gh = LOWER_GH } = {}) {
  return withSandbox({ ...SHA_STUB, curl: `pwd > "$HOME/staging"\n${FIXTURE_CURL}`, gh, 'boat-admin': IMPORT_STUB, mktemp: 'out=$(/usr/bin/mktemp "$@") || exit; echo "$out" > "$HOME/staging-dir"; echo "$out"' }, ({ dir, run, calls }) => {
    const fixtures = join(dir, 'release');
    mkdirSync(fixtures);
    for (const [name, bytes] of Object.entries(GUESTS[kind].files)) writeFileSync(join(fixtures, name), bytes);
    writeFileSync(join(fixtures, 'boat_guest_SHA256SUMS'), sums);
    const after = 'echo "rc=$?"; echo "base=${base-unset} attest=$(command -v attest || echo none) pwd=$(pwd)"';
    const result = run(`cd "$HOME" || exit 9\n${GUESTS[kind].script}\n${after}`, { FIXTURES: fixtures });
    const staging = saved(dir, 'staging-dir')?.trim();
    const leftovers = staging && existsSync(staging) ? [staging] : [];
    // Keep the fixture isolated even if the generated cleanup fails.
    if (staging?.startsWith('/var/tmp/pandaos-guest.')) rmSync(staging, { recursive: true, force: true });
    assert.match(staging ?? '', /^\/var\/tmp\/pandaos-guest\.[^/]+$/, kind);
    assert.equal(saved(dir, 'staging')?.trim(), staging, 'curl downloads in the staging directory');
    return { ...result, dir, leftovers, imported: saved(dir, 'imported'), listing: saved(dir, 'listing'),
      calls: calls().filter(line => !/^(?:sha256sum|mktemp) /.test(line)) };
  });
}
test('sh: guest images fail fast before any download when gh is not on PATH', () => withSandbox({ curl: 'exit 0', 'boat-admin': 'exit 0',
  gh: null }, ({ run, calls }) => {
  assert.notEqual(run('command -v gh').status, 0, 'precondition: no gh on the sandbox PATH');
  assert.equal(run(survives(GUEST)).stdout, 'rc=1\nSURVIVED\n');
  assert.deepEqual(calls(), [], 'curl never ran');
  assert.equal(run(GUEST).stderr.trim(), 'Install gh first (e.g. nix shell nixpkgs#gh) and run gh auth login');
}));
test(('sh: slim and full guest images parse in sh -n and dash -n, run in a subshell temp dir, check and attest every file '
  + '(lowercase signer), join the full parts with cat and re-check them, then import; nothing leaks or stays behind'), () => {
  for (const [kind, { script, files, checked, image, rootfs }] of Object.entries(GUESTS)) {
    for (const shell of SH_SHELLS) assert.deepEqual(spawnSync(shell, ['-n', '-c', script], { encoding: 'utf8' }).stderr, '', `${kind}/${shell}`);
    const ok = runGuest(kind), names = Object.keys(files);
    assert.equal(ok.stdout, `${checked.map(name => `${name}: OK\n`).join('')}rc=0\nbase=unset attest=none pwd=${ok.dir}\n`, ok.stderr);
    assert.deepEqual(ok.calls, [
      ...[...names, 'boat_guest_SHA256SUMS'].map(file => `curl -q --proto =https --tlsv1.2 --proto-redir =https -fLO ${RELEASE}/${file}`),
      ...['boat_guest_SHA256SUMS', ...names].map(file => `gh attestation verify ${file} ${ATTEST_ARGS}`),
      `boat-admin images import boat-guest-vmlinux ${rootfs}`, 'boat-admin images list',
    ], kind);
    assert.deepEqual([ok.imported, ok.listing, ok.leftovers], [image, `${rootfs}\nboat-guest-vmlinux\nboat_guest_SHA256SUMS\n`, []],
      `${kind}: the checked rootfs is imported, the full parts are gone, and the EXIT trap removed the temp dir`);
  }
});
test(('sh: guest images fail closed (unlisted file, bad hash, failed or uppercase-signer attestation, bad joined image), '
  + 'import nothing and remove the temp dir'), () => {
  const listed = name => `${name} is not listed in boat_guest_SHA256SUMS`;
  const [rootfs, part0, part1] = [Object.keys(SLIM)[1], `${FULL}.part00`, `${FULL}.part01`];
  const cases = [['slim', 'vmlinux not listed', { sums: ROOTFS }, listed('boat-guest-vmlinux')], ['slim', 'rootfs not listed',
    { sums: KERNEL }, listed(rootfs)], ['slim', 'bad rootfs hash', { sums: KERNEL + bad(rootfs) }], ['slim', 'failed rootfs attestation',
    { gh: `[ "$3" != ${rootfs} ] && ${LOWER_GH}` }], ['full', 'part00 not listed', { sums: KERNEL + PART1 + JOINED }, listed(part0)],
    ['full', 'bad part01 hash', { sums: KERNEL + PART0 + bad(part1) + JOINED }], ['full', 'failed part01 attestation',
    { gh: `[ "$3" != ${part1} ] && ${LOWER_GH}` }], ['full', 'uppercase-signer attestation', { gh: LOWER_GH.replace(SIGNER,
    'AICodeKing/pandaos/.github/workflows/release.yml') }], ['full', 'joined image not listed', { sums: KERNEL + PART0 + PART1 },
    listed(FULL)], ['full', 'bad joined image hash', { sums: KERNEL + PART0 + PART1 + bad(FULL) }]];
  for (const [kind, name, options, stderr] of cases) {
    const run = runGuest(kind, options), label = `${kind}/${name}`;
    assert.match(run.stdout, new RegExp(`(?:^|\\n)rc=[1-9]\\d*\\nbase=unset attest=none pwd=${run.dir.replace(/[.*+?^${}()|[\]\\]/g,
      '\\$&')}\\n$`), `${label}: ${run.stdout}`);
    if (stderr) assert.equal(run.stderr.trim(), stderr, label);
    assert.deepEqual([run.imported, run.calls.some(line => line.startsWith('boat-admin')), run.calls.some(line => line.startsWith('gh ')),
      run.leftovers], [null, false, /attestation|joined/.test(name), []], `${label}: nothing imported, gh only after every part checked`);
  }
});
test('PowerShell: /healthz succeeds only for HTTP 200 and never follows redirects', async t => {
  if (!requirePwsh(t)) return;
  let status = 200;
  const hits = [], server = createHttpServer((req, res) => {
    hits.push(req.url);
    res.writeHead(req.url === '/healthz' ? status : 200, { Location: '/elsewhere' }).end('ok');
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const setup = boat({ boatApiUrl: `http://127.0.0.1:${server.address().port}/api/v1` });
  const command = block(buildSetupCommands(setup, 'windows'), 'healthz').command;
  try {
    for (const code of [200, 204, 301, 302, 404, 500]) {
      [status, hits.length] = [code, 0];
      const [rc, stdout, stderr] = await pwshWebResult(command);
      assert.deepEqual([rc, stdout, hits], [code === 200 ? 0 : 1, code === 200 ? 'OK\n' : '', ['/healthz']], `HTTP ${code}: ${stderr}`);
    }
  } finally { server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
});
const ISO_NAME = 'pandaos-v0.2.0-headless-x86_64-linux.iso';
const downloadFor = os => block(buildSetupCommands(target('install-usb'), os), 'download').command;
const OTHER_ISO = 'pandaos-v0.2.0-desktop-x86_64-linux.iso';
const ISO_FAILURES = [
  ['interrupted transfer', null, null],
  ['hash mismatch', bad(ISO_NAME), /SHA-256 mismatch/],
  ['unlisted ISO', sumOf(OTHER_ISO, 'other'), /not listed in SHA256SUMS/],
];
function runDownload(os, sums, existing) {
  const curl = sums === null
    ? 'while [ "$1" != -o ]; do shift; done; printf partial > "$2"; exit 18'
    : 'while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; -*) ;; *) url="$1";; esac; shift; done\n'
      + 'cp "$FIXTURES/${url##*/}" "$out"';
  return withSandbox({ ...SHA_STUB, curl }, ({ dir, run }) => {
    writeFileSync(join(dir, ISO_NAME + '.part'), 'stale partial');
    if (existing) writeFileSync(join(dir, ISO_NAME), 'old iso');
    const fixtures = join(dir, 'release');
    mkdirSync(fixtures);
    writeFileSync(join(fixtures, ISO_NAME), 'iso bytes');
    writeFileSync(join(fixtures, 'SHA256SUMS'), sums ?? '');
    const result = run(survives(`cd "${dir}" || exit 9\n${downloadFor(os)}`), { FIXTURES: fixtures });
    assert.deepEqual(readdirSync(dir).filter(name => name.startsWith('.pandaos-dl.')), [], 'staging cleaned up');
    return { ...result, iso: saved(dir, ISO_NAME), part: saved(dir, ISO_NAME + '.part') };
  });
}
for (const os of ['linux', 'macos']) {
  test(`sh (${os}): ISO download only replaces the destination after verification and cleans partial files`, () => {
    for (const existing of [false, true]) for (const [name, sums, error] of ISO_FAILURES) {
      const result = runDownload(os, sums, existing);
      assert.match(result.stdout, /^rc=[1-9]\d*\nSURVIVED\n$/, name);
      if (error) assert.match(result.stderr, error, name);
      else assert.match(result.stdout, /^rc=18\n/, name);
      assert.deepEqual([result.iso, result.part], [existing ? 'old iso' : null, 'stale partial'], name);
    }
    const good = runDownload(os, sumOf(OTHER_ISO, 'other') + sumOf(ISO_NAME, 'iso bytes'), true);
    assert.deepEqual([good.stdout, good.iso, good.part], [`OK ${ISO_NAME}\nrc=0\nSURVIVED\n`, 'iso bytes', 'stale partial']);
  });
}
const attestFor = os => block(buildSetupCommands(target('install-usb'), os), 'attest').command;
test('sh: attest prints VERIFIED <iso> only after gh exits 0; a failed gh exits non-zero without VERIFIED', () => {
  assert.equal(attestFor('macos'), attestFor('linux'));
  for (const [rc, stdout] of [[0, `VERIFIED ${ISO_NAME}\nrc=0\nSURVIVED\n`], [1, 'rc=1\nSURVIVED\n'], [4, 'rc=4\nSURVIVED\n']]) {
    withSandbox({ gh: 'exit ${GH_RC:-0}' }, ({ run, calls }) => {
      assert.equal(run(survives(attestFor('linux')), { GH_RC: String(rc) }).stdout, stdout, `gh exit ${rc}`);
      assert.deepEqual(calls(), [`gh attestation verify ${ISO_NAME} ${ATTEST_ARGS}`], `gh exit ${rc}`);
    });
  }
  withSandbox({ gh: null }, ({ run }) => assert.doesNotMatch(run(survives(attestFor('linux'))).stdout, /VERIFIED/, 'no gh, no VERIFIED'));
});
const FLASH_GH = [
  '[ -z "$FLASH_PRIVILEGED" ] && [ "$(cat "$3")" = "ISO fixture bytes" ] || exit 99',
  'ls -ld "${3%/*}" "$3" | awk \'{ print substr($1, 1, 10) }\' > "$HOME/stage-permissions"',
  'touch "$HOME/attested"; exit "${GH_RC:-0}"',
].join('\n');
const FLASH_STUBS = {
  gh: FLASH_GH,
  sudo: [
    '[ "$1 $2 $3" = "sh -eu -c" ] && [ "$8" = "' + sha256('ISO fixture bytes') + '" ] && [ -n "$9" ] || exit 99',
    'case "$MUTATION" in',
    '  swapped) rm -- "$7"; ln -s -- "$HOME/$ISO_NAME" "$7";;',
    '  tampered) chmod 600 "$7"; printf "%s" "modified bytes" > "$7"; chmod 400 "$7";;',
    'esac',
    'export FLASH_PRIVILEGED=1; exec "$@"',
  ].join('\n'),
  mktemp: 'case "$2" in /tmp/pandaos-iso-root.*) [ "$FLASH_PRIVILEGED" = 1 ] || exit 99; set -- -d "$HOME/root-stage.XXXXXX";; esac; exec /usr/bin/mktemp "$@"',
  // Swap the destination pathname after it has been opened. Data must still reach the original file.
  dd: '[ "$FLASH_PRIVILEGED" = 1 ] && [ -f "$HOME/unmounted" ] || exit 99\n'
    + 'test "$(ls -ld "$HOME"/root-stage.* | cut -c1-10)" = drwx------ || exit 99\n'
    + 'mv "$HOME/drive" "$HOME/opened-drive"; printf replacement > "$HOME/drive"; exec cat',
};
const FLASH_MUTATIONS = [[{ MUTATION: 'swapped' }, /staged ISO was replaced/], [{ MUTATION: 'tampered' }, /staged ISO changed after attestation/]];
function flashFixture(box, script, env, identity, ddArgs, error) {
  const [local, privileged] = script.split('sudo sh -eu -c ');
  assert.match(local, /identity=\$\(disk_identity\)[\s\S]*stage=\$\(mktemp/);
  assert.match(privileged, /chmod 700 "\$root_stage"\n[\s\S]*cp -- "\$iso" "\$root_stage\/verified\.iso"\nchmod 400 "\$root_stage\/verified\.iso"\ndigest=\$\((?:shasum -a 256|sha256sum) < "\$root_stage\/verified\.iso"\)[\s\S]*\[ "\$actual" = "\$expected" \][\s\S]*exec 3< "\$root_stage\/verified\.iso"/);
  writeFileSync(join(box.dir, ISO_NAME), 'ISO fixture bytes');
  writeFileSync(join(box.dir, 'drive'), 'original disk');
  const result = box.run('cd "$HOME" &&\n' + script, { ISO_NAME, ...env });
  const trace = box.raw(), label = JSON.stringify(env);
  assert.equal(result.status, env.GH_RC ? 4 : error ? 1 : 0, label + ': ' + result.stderr);
  if (error) assert.match(result.stderr, error, label);
  const stage = trace.findIndex(line => line.startsWith('mktemp -d '));
  const attest = trace.findIndex(line => line.startsWith('gh attestation verify '));
  if (env.TRANSPORT || env.REMOVABLE === '0') assert.equal(stage, -1, label);
  else {
    assert.ok(trace.includes(identity) && trace.indexOf(identity) < stage && stage < attest, label);
    assert.ok(trace[attest].endsWith(' ' + ATTEST_ARGS), label);
    assert.equal(saved(box.dir, 'stage-permissions'), 'drwx------\n-r--------\n', label);
    const sudo = trace.findIndex(line => line.startsWith('sudo sh -eu -c '));
    if (env.GH_RC) assert.equal(sudo, -1, label);
    else assert.ok(sudo > attest && trace.slice(sudo + 1).some(line => line.startsWith('mktemp -d /tmp/pandaos-iso-root.')), label);
  }
  assert.deepEqual(readdirSync(box.dir).filter(name => /^(pandaos-flash|root-stage)\./.test(name)), [], label);
  const passed = result.status === 0;
  assert.deepEqual(box.calls().filter(line => line.startsWith('dd ') && !line.includes('<&3')), passed ? ['dd ' + ddArgs] : [], label);
  assert.equal(saved(box.dir, 'opened-drive'), passed ? 'ISO fixture bytes' : null, label);
  if (passed) assert.equal(saved(box.dir, 'drive'), 'replacement', label);
  return trace;
}
test('sh (macOS): USB transport, synthesized APFS unmount, early disk identity and FD-pinned writes', () => {
  const generated = block(buildSetupCommands(target('install-usb'), 'macos'), 'flash').command;
  assert.match(generated, /exec 4> "\$raw"\ncheck_disk\ndd bs=4m <&3 >&4/);
  const flash = generated.replace('disk=/dev/diskN', 'disk=/dev/disk2')
    .replace('test -c "$raw"', 'test -f "$HOME/drive"').replace('exec 4> "$raw"', 'exec 4> "$HOME/drive"');
  const stubs = {
    ...FLASH_STUBS,
    mount: 'if [ ! -f "$HOME/unmounted" ] || [ "$MOUNT_LEFT" = 1 ]; then echo "/dev/disk3s1 on /Volumes/USB Backup (apfs)"; fi',
    diskutil: `case "$1 $2" in
      'info /dev/disk2') printf '%s\\n' 'Whole: Yes' 'Part of Whole: disk2' 'Device Location: External' "Protocol: \${TRANSPORT:-USB}" 'Media Name: USB disk' 'Disk Size: 32 GB'
        if { [ -f "$HOME/unmounted" ] && [ "$CHANGED" = 1 ]; } || { [ -f "$HOME/attested" ] && [ "$CHANGED_EARLY" = 1 ]; }; then echo 'Media UUID: replacement'; else echo 'Media UUID: original'; fi ;;
      'info /dev/disk3s1') echo 'Part of Whole: disk3' ;;
      'info /dev/disk3') echo 'APFS Physical Store: disk2s2' ;;
      'unmountDisk /dev/disk3') touch "$HOME/unmounted" ;;
      'unmountDisk /dev/disk2') ;;
      *) exit 1 ;;
    esac`,
  };
  for (const [env, error] of [[{}, null], [{ MOUNT_LEFT: '1' }, /still has mounted volumes/], [{ CHANGED: '1' }, /external USB disk changed/],
    [{ CHANGED_EARLY: '1' }, /external USB disk changed/], ...['Thunderbolt', 'PCI-Express'].map(TRANSPORT => [{ TRANSPORT }, /whole external USB disk/]),
    ...FLASH_MUTATIONS, [{ GH_RC: '4' }, null]]) withSandbox(stubs, box => {
    const trace = flashFixture(box, flash, env, 'diskutil info /dev/disk2', 'bs=4m', error);
    const child = trace.indexOf('diskutil unmountDisk /dev/disk3'), disk = trace.indexOf('diskutil unmountDisk /dev/disk2');
    if (env.GH_RC || env.TRANSPORT || env.CHANGED_EARLY || env.MUTATION) assert.deepEqual([child, disk], [-1, -1]);
    else {
      assert.ok(child > trace.indexOf('diskutil info /dev/disk3'));
      assert.ok(env.CHANGED ? disk === -1 : disk > child);
    }
  });
});
test('sh (linux): USB flash pins identity early, refuses swaps and writes through verified FDs', () => {
  const generated = block(buildSetupCommands(target('install-usb'), 'linux'), 'flash').command;
  assert.match(generated, /exec 4> "\$disk"\ncheck_disk[\s\S]*\/proc\/self\/fd\/4[\s\S]*dd bs=4M conv=fsync status=progress <&3 >&4/);
  const disk = '/dev/disk/by-id/usb-REPLACE_ME';
  const flash = generated.replaceAll('[ -b "$disk" ]', 'test -f "$HOME/drive"')
    .replace('exec 4> "$disk"', 'exec 4> "$HOME/drive"').replace('[ -b /proc/self/fd/4 ]', 'test -f "$HOME/drive"');
  const fields = 'NAME,MAJ:MIN,TYPE,TRAN,RM,SIZE,MODEL,SERIAL,WWN';
  const stubs = {
    ...FLASH_STUBS, ...SHA_STUB,
    stat: 'if [ "$4" = /proc/self/fd/4 ] && [ "$FD_CHANGED" = 1 ]; then echo 8:20; else echo 8:10; fi',
    umount: '[ "$FLASH_PRIVILEGED" = 1 ] || exit 99; [ "${UNMOUNT_RC:-0}" = 0 ] || { echo "Fixture unmount failed" >&2; exit 1; }; touch "$HOME/unmounted"',
    lsblk: [
      'case "$2" in',
      '  TYPE) echo disk;;',
      '  TRAN) echo "${TRANSPORT:-usb}";;',
      '  RM) echo "${REMOVABLE:-1}";;',
      '  ' + fields + ')',
      '    if { [ "$CHANGED" = 1 ] && [ -f "$HOME/unmounted" ]; } || { [ "$CHANGED_EARLY" = 1 ] && [ -f "$HOME/attested" ]; }; then serial=other; else serial=original; fi',
      '    echo "sdX 8:16 disk usb 1 32000000000 model $serial wwn";;',
      '  PATH,MOUNTPOINT) printf "%s\\n" "/dev/sdX1 /media/USB Backup" "/dev/sdX2";;',
      '  MOUNTPOINT) if [ "$MOUNT_LEFT" = 1 ] || [ ! -f "$HOME/unmounted" ]; then echo "/media/USB Backup"; fi;;',
      '  *) exit 99;;',
      'esac',
    ].join('\n'),
  };
  const cases = [
    [{}, null], [{ TRANSPORT: 'sata' }, /whole removable USB disk/], [{ REMOVABLE: '0' }, /whole removable USB disk/],
    [{ CHANGED: '1' }, /selected USB disk changed/], [{ CHANGED_EARLY: '1' }, /selected USB disk changed/],
    [{ FD_CHANGED: '1' }, /opened USB device does not match/], [{ MOUNT_LEFT: '1' }, /still has mounted volumes/],
    [{ UNMOUNT_RC: '1' }, /Fixture unmount failed/],
    [{ GH_RC: '4' }, null], ...FLASH_MUTATIONS,
  ];
  for (const [env, error] of cases) withSandbox(stubs, box => {
    const trace = flashFixture(box, flash, env, 'lsblk -bdnro ' + fields + ' ' + disk, 'bs=4M conv=fsync status=progress', error);
    assert.equal(trace.includes('umount --all-targets -- /dev/sdX1'),
      !env.GH_RC && !env.TRANSPORT && env.REMOVABLE !== '0' && !env.CHANGED_EARLY && !env.MUTATION, JSON.stringify(env));
  });
});
test('sh: T3 pin and rollback rewrite exactly one active assignment and preserve comments', () => {
  const line = ref => '  inputs.pandaos.url = "github:AICodeKing/pandaos/' + ref + '";';
  const comments = ['/* ' + line('release') + ' */', '/*\n' + line('release') + '\n*/', '# ' + line('release')];
  const pin = block(buildSetupCommands(target('connect', { t3Connect: true })), 'update-for-t3').command;
  for (const [script, refs, to, next] of [
    [pin, ['release', 'v0.2.0', PANDAOS_T3_SHA], PANDAOS_T3_SHA,
      ['nix flake update pandaos --flake /etc/pandaos', 'nixos-rebuild switch --flake /etc/pandaos#pandaos']],
    [T3_RETURN_TO_RELEASE, [PANDAOS_T3_SHA, 'release'], 'release', ['panda-update run']],
  ]) {
    const active = line(refs[0]);
    const interpolated = '  example = "hello ${name}";\n';
    const preserved = interpolated + comments.join('\n') + '\n' + line('release').replace('pandaos.url', 'other.url') + '\n';
    const url = '"github:aicodeking/pandaos/release-lts"';
    const duplicates = ['inputs.pandaos."url"', '"inputs"."pandaos"."url"', 'inputs."pandaos".url',
      'inputs.\n  pandaos.\n  "url"', 'inputs.${"pandaos"}.url', 'inputs.pandaos.${"url"}'].map(attr => `${attr} = ${url};`);
    const nestedUrl = '"github:AICodeKing/pandaos/release-lts"';
    duplicates.push(`inputs.pandaos = { url = ${url}; };`,
      `inputs = { pandaos.url = ${nestedUrl}; };`,
      `inputs = { "pandaos"."url" = ${nestedUrl}; };`,
      `inputs = { pandaos = { url = ${nestedUrl}; }; };`);
    const cases = [
      ...duplicates.map(duplicate => [duplicate, `${active}\n${duplicate}\n`, null]),
      ...refs.map(ref => [ref, preserved + line(ref) + ' # keep\n', preserved + line(to) + ' # keep\n']),
      ...comments.map(comment => [comment, comment + '\n' + line('release-lts') + '\n', null]),
      ['split duplicate', active + '\n' + active.replace(' = ', '\n  =\n  ') + '\n', null],
    ];
    for (const [label, before, after] of cases) {
      withSandbox({ 'panda-update': 'exit 0',
        'nixos-rebuild': 'printf "#!/bin/sh\\nexit 0\\n" > "${0%/*}/t3-connect"; chmod +x "${0%/*}/t3-connect"' },
      ({ dir, run, calls }) => {
        const flake = join(dir, 'flake.nix');
        writeFileSync(flake, before);
        const result = run(survives(script.replaceAll('/etc/pandaos/flake.nix', flake)));
        assert.match(result.stdout, after ? /rc=0\nSURVIVED\n$/ : /^rc=1\nSURVIVED\n$/, label);
        if (!after) assert.match(result.stderr, /exactly one active inputs\.pandaos\.url/, label);
        assert.deepEqual(readFileSync(flake), Buffer.from(after ?? before), label);
        assert.equal(saved(dir, 'flake.nix.new'), null, label);
        assert.deepEqual(calls(), after ? next : [], label);
      });
    }
  }
});
/* ---------- PowerShell: run in pwsh when installed, structural checks always ---------- */
const PWSH = spawnSync('pwsh', ['-NoProfile', '-NonInteractive', '-Command', 'exit 0'], { stdio: 'ignore' }).status === 0 ? 'pwsh' : '';
function requirePwsh(t) {
  if (PWSH) return true;
  assert.notEqual(process.env.PANDACODE_REQUIRE_PWSH, '1', 'PANDACODE_REQUIRE_PWSH=1 requires pwsh');
  t.skip('pwsh is unavailable');
  return false;
}
const windowsPowerShell = process.env.PANDACODE_WINDOWS_POWERSHELL === '1';
const pwshWebResult = script => new Promise(resolve => execFile(windowsPowerShell ? 'powershell.exe' : PWSH,
  ['-NoProfile', '-NonInteractive', '-EncodedCommand', Buffer.from(script, 'utf16le').toString('base64')],
  { timeout: 20_000 }, (error, stdout, stderr) => resolve([error ? error.code : 0, stdout.replace(/\r\n/g, '\n'), stderr])));
async function withPwshDir(body) {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-pwsh-'));
  try { await body(dir); } finally { rmSync(dir, { recursive: true, force: true }); }
}
const pwsh = (script, options = {}) => new Promise((resolve, reject) => execFile(PWSH, ['-NoProfile', '-NonInteractive', '-Command', script], { encoding: 'utf8', ...options },
  (error, stdout, stderr) => (error ? reject(new Error(`${error.message}\n${stderr}`)) : resolve(stdout.replace(/\r\n/g, '\n')))));
const psq = text => `'${text.replace(/'/g, "''")}'`;
const RELEASE_PATH = '/AICodeKing/pandaos/releases/download/v0.2.0';
let tlsPair;
async function selfSigned() {
  const out = await pwsh(['$rsa = [Security.Cryptography.RSA]::Create(2048)',
    '$req = [Security.Cryptography.X509Certificates.CertificateRequest]::new(\'CN=localhost\', $rsa, '
    + '[Security.Cryptography.HashAlgorithmName]::SHA256, [Security.Cryptography.RSASignaturePadding]::Pkcs1)',
  '$san = [Security.Cryptography.X509Certificates.SubjectAlternativeNameBuilder]::new()',
  "$san.AddDnsName('localhost'); $req.CertificateExtensions.Add($san.Build())",
  '$cert = $req.CreateSelfSigned([DateTimeOffset]::Now.AddDays(-1), [DateTimeOffset]::Now.AddDays(1))',
  '[Convert]::ToBase64String($cert.RawData)', '[Convert]::ToBase64String($rsa.ExportPkcs8PrivateKey())'].join('\n'));
  const pem = (label, b64) => `-----BEGIN ${label}-----\n${b64.match(/.{1,64}/g).join('\n')}\n-----END ${label}-----\n`;
  const [cert, key] = out.trim().split('\n');
  return { cert: pem('CERTIFICATE', cert), key: pem('PRIVATE KEY', key) };
}
async function withServers(route, body, cert = null) {
  cert ??= tlsPair ??= await selfSigned();
  const hits = [], origins = {};
  const answer = scheme => async (req, res) => {
    hits.push(`${scheme} ${req.url}`);
    const { status = 200, headers = {}, data = '', chunks = [] } = await route(req.url, origins, req) ?? { status: 404, data: 'not found' };
    res.writeHead(status, headers);
    for (const chunk of chunks) res.write(chunk);
    res.end(data);
  };
  const servers = { https: createHttpsServer(cert, answer('https')), http: createHttpServer(answer('http')) };
  for (const [scheme, server] of Object.entries(servers)) {
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    origins[scheme] = `${scheme}://127.0.0.1:${server.address().port}`;
  }
  try { return await body(origins, hits, cert); } finally {
    for (const server of Object.values(servers)) { server.closeAllConnections(); await new Promise(resolve => server.close(resolve)); }
  }
}
test('PowerShell: boat login and whoami require account IDs in a direct HTTP 200', async t => {
  if (!requirePwsh(t)) return;
  const path = '/team-a/v1/me', key = 'boat_fixture_key', secretBody = 'private-response-body';
  const requests = [];
  const validAccount = '{"user":{"id":"u1","name":"Alice"},"team":{"id":"t1","name":"Acme"},"role":"owner"}';
  const invalidAccounts = ['<html>Sign in</html>', '{}', '{"user":{"name":"Alice"},"team":{"id":"t1"}}',
    '{"user":{"id":"u1"},"team":{"name":"Acme"}}', '{"user":{"id":42},"team":{"id":"t1"}}'];
  let status = 302, data = validAccount, chunks = [];
  await withServers((url, { http }, req) => {
    requests.push([url, req.method, req.headers.authorization, req.headers.host, req.socket.servername]);
    return { status, headers: { Location: http + '/elsewhere' }, chunks, data: status === 200 ? data : secretBody + key };
  }, async (origins, hits, { cert }) => withPwshDir(async dir => {
    const base = origins.https.replace('127.0.0.1', 'localhost') + '/team-a';
    const blocks = buildSetupCommands(boat({ boatApiUrl: base + '/api/v1' }), 'windows');
    const command = id => block(blocks, id).command;
    const stream = '[System.Net.Security.SslStream]::new($stream)';
    for (const id of ['healthz', 'boat-login', 'boat-whoami']) {
      assert.match(command(id), /TcpClient\]::new\(\$ip\.AddressFamily\)[\s\S]*ConnectAsync\(\$ip, \$uri\.Port\)/);
      assert.ok(command(id).includes(stream));
    }
    // macOS reports a name mismatch for this untrusted fixture. Pin its certificate and assert SNI separately.
    const thumbprint = new X509Certificate(cert).fingerprint.replaceAll(':', '');
    const trust = `[System.Net.Security.SslStream]::new($stream, $false, { param($sender, $cert, $chain, $errors)
      $null -ne $cert -and $cert.GetCertHashString() -eq '${thumbprint}'
    })`;
    const login = command('boat-login').replace(stream, trust), whoami = command('boat-whoami').replace(stream, trust);
    const configName = command => {
      const match = command.match(/servers\\([a-z0-9.-]+-[a-f0-9]{8}\.json)/);
      assert.ok(match, 'expected a slugged endpoint config filename');
      return match[1];
    };
    const slug = configName(whoami);
    const other = buildSetupCommands(boat({ boatApiUrl: 'https://other.example/api/v1' }), 'windows');
    assert.notEqual(configName(block(other, 'boat-whoami').command), slug);
    const configDir = join(dir, '.config', 'boat', 'servers'), file = join(configDir, slug);
    const run = script => pwshWebResult(`$ErrorActionPreference = 'Stop'\n$env:USERPROFILE = ${psq(dir)}\n${script}`);
    const refuse = async (script, error, count) => {
      const [rc, out, err] = await run(script);
      assert.equal(rc, 1, err);
      assert.equal(out, '');
      assert.match(err, error);
      assert.ok(!err.includes(key) && !err.includes(secretBody), err);
      assert.equal(hits.length, count);
    };
    await refuse(command('healthz'), /AuthenticateAsClient/, 0);
    await refuse(`'key with spaces' | ${login}`, /Pipe exactly one/, 0);
    await refuse(whoami, /Missing or invalid Boat config/, 0);
    for (const code of [302, 401]) {
      status = code;
      await refuse(`'${key}' | ${login}`, new RegExp('got ' + code), requests.length + 1);
      assert.equal(existsSync(file), false);
    }
    status = 200;
    for (const body of invalidAccounts) {
      data = body;
      await refuse("'" + key + "' | " + login, /Invalid Boat account response/, requests.length + 1);
      assert.equal(existsSync(configDir), false, body);
    }
    data = validAccount;
    const beforeLogin = requests.length;
    mkdirSync(configDir, { recursive: true });
    writeFileSync(file, JSON.stringify({ url: 'https://wrong.example', key }));
    await refuse(whoami, /Missing or invalid Boat config/, beforeLogin);
    if (process.platform === 'win32') {
      const [rc, out, err] = await run(`'${key}' | ${login}`);
      assert.equal(rc, 0, err);
      assert.match(out, /Verified Boat account.*BOAT_CONFIG=/);
      assert.ok(!out.includes(key));
      assert.deepEqual(JSON.parse(readFileSync(file, 'utf8')), { url: base, key });
      const acl = await run(`$acl = Get-Acl -LiteralPath ${psq(file)}
if (-not $acl.AreAccessRulesProtected -or $acl.Access.Count -ne 1 -or
    $acl.Access[0].IdentityReference.Translate([Security.Principal.SecurityIdentifier]) -ne [Security.Principal.WindowsIdentity]::GetCurrent().User) {
  throw 'Expected a protected owner-only ACL'
}`);
      assert.equal(acl[0], 0, acl[2]);
      assert.deepEqual(readdirSync(configDir), [slug]);
    } else {
      // Persistence calls Windows ACL APIs after the HTTP and JSON checks.
      await refuse("'" + key + "' | " + login, /Windows Principal functionality|WindowsIdentity/, beforeLogin + 1);
      assert.deepEqual(JSON.parse(readFileSync(file, 'utf8')), { url: 'https://wrong.example', key });
      writeFileSync(file, JSON.stringify({ url: base, key }));
    }
    for (const code of [302, 401]) {
      status = code;
      await refuse(whoami, new RegExp('got ' + code), requests.length + 1);
    }
    status = 200;
    chunks = [validAccount.slice(0, 30), validAccount.slice(30)];
    data = '';
    const [rc, out, err] = await run(whoami);
    assert.equal(rc, 0, err);
    assert.match(out, /HTTP 200/);
    assert.deepEqual(JSON.parse(out.trim().split('\n').at(-1)), { user: 'Alice', team: 'Acme', role: 'owner' });
    assert.ok(!out.includes(key));
    const expectedRequest = [path, 'GET', 'Bearer ' + key, new URL(base).host, 'localhost'];
    assert.deepEqual(requests, Array.from({ length: 6 + invalidAccounts.length }, () => expectedRequest));
  }));
});
test('PowerShell: Windows kexec upload parses without pipeline chains and gates SSH on successful SCP', async t => {
  if (!requirePwsh(t)) return;
  const upload = block(buildSetupCommands(remote(), 'windows'), 'upload-extra');
  assert.equal(upload.language, 'powershell');
  const parse = `$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput(${psq(upload.command)}, [ref]$null, [ref]$errors)
if ($errors.Count) { throw ($errors -join '; ') }
$ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.PipelineChainAst] }, $true).Count`;
  assert.equal((await pwsh(parse)).trim(), '0');
  for (const scpExit of [0, 1]) {
    const [rc, stdout, stderr] = await pwshWebResult(`
function scp { "scp $args"; $global:LASTEXITCODE = ${scpExit} }
function ssh { "ssh $args"; $global:LASTEXITCODE = 0 }
${upload.command}`);
    assert.equal(rc, scpExit);
    assert.match(stdout, /^scp -P 22 extra\.nix root@203\.0\.113\.10:\/root\/extra\.nix\n/);
    if (scpExit === 0) assert.match(stdout, /^ssh -p 22 root@203\.0\.113\.10 test -s \/root\/extra\.nix/m);
    else {
      assert.doesNotMatch(stdout, /^ssh /m);
      assert.match(stderr, /scp exited with code 1/);
    }
  }
});
const releaseRoute = (files, missing = '') => path => {
  const name = path.startsWith(`${RELEASE_PATH}/`) ? path.slice(RELEASE_PATH.length + 1) : '';
  return name && name !== missing && name in files ? { data: files[name] } : undefined;
};
function served(script, origin) {
  const handler = '$h = New-Object Net.Http.HttpClientHandler';
  assert.equal(script.split(handler).length, 2, 'exactly one HttpClientHandler');
  return script.replaceAll('https://github.com/', `${origin}/`)
    .replace(handler, (`${handler}; $h.ServerCertificateCustomValidationCallback = `
      + `[Net.Http.HttpClientHandler]::DangerousAcceptAnyServerCertificateValidator`));
}
test('PowerShell runtime is available when required', async t => {
  if (!requirePwsh(t)) return;
  assert.match((await pwsh('$PSVersionTable.PSVersion.Major')).trim(), /^\d+$/);
});
const WIN_DOWNLOAD = downloadFor('windows');
const WIN_LINES = WIN_DOWNLOAD.split('\n');
const GET_PREAMBLE = WIN_LINES.slice(3, WIN_LINES.indexOf('  }') + 1).map(line => line.slice(2)).join('\n');
test((`PowerShell $get: https→http redirects and plain http are refused before any request, >5 redirects and 404s `
  + `throw, 0 bytes written`), async t => {
  const at = text => GET_PREAMBLE.indexOf(text);
  assert.ok(at("if ($uri.Scheme -ne 'https')") < at('$c.GetAsync($uri') && at('$c.GetAsync($uri') < at('if ($code -ne 200)') && at(
    'if ($code -ne 200)') < at('[IO.File]::Create($o)'));
  assert.ok(GET_PREAMBLE.includes('for ($hop = 0; $hop -le 5; $hop++) {') && GET_PREAMBLE.includes('throw "Too many redirects from $u"'));
  if (!requirePwsh(t)) return;
  const route = (path, origins) => {
    if (path === '/file') return { data: 'payload' };
    if (path === '/relative') return { status: 302, headers: { Location: 'file' } };
    if (path === '/to-http') return { status: 301, headers: { Location: `${origins.http}/file` } };
    const hop = path.match(/^\/hop\/(\d+)$/)?.[1];
    return hop === undefined ? undefined : { status: 302, headers: { Location: hop === '0' ? '/file' : `/hop/${hop - 1}` } };
  };
  await withPwshDir(async dir => {
    await withServers(route, async ({ https, http }, hits) => {
      const cases = { ok: `${https}/file`, relative: `${https}/relative`, five: `${https}/hop/4`, downgrade: `${https}/to-http`,
        plain: `${http}/file`, six: `${https}/hop/5`, missing: `${https}/missing` };
      const script = [served(GET_PREAMBLE, https), ...Object.entries(cases).map(([name, url]) => `$out = ${psq(join(dir, name))}\n`
        + (`try { & $get ${psq(url)} $out; $r = 'OK ' + [IO.File]::ReadAllText($out) } catch { $r = "THREW `
          + `$($_.Exception.Message)" }\n"${name}: $r | exists=$(Test-Path $out)"`))].join('\n');
      const entries = (await pwsh(script)).trim().split('\n').map(line => line.split(': '));
      const out = Object.fromEntries(entries.map(([name, ...rest]) => [name, rest.join(': ')]));
      assert.deepEqual(Object.keys(out), Object.keys(cases), JSON.stringify(out));
      for (const name of ['ok', 'relative', 'five']) assert.equal(out[name], 'OK payload | exists=True', name);
      assert.equal(out.downgrade, `THREW Refusing non-HTTPS URL: ${http}/file | exists=False`);
      assert.equal(out.plain, `THREW Refusing non-HTTPS URL: ${http}/file | exists=False`);
      assert.equal(out.six, `THREW Too many redirects from ${https}/hop/5 | exists=False`);
      assert.equal(out.missing, `THREW HTTP 404 from ${https}/missing | exists=False`);
      assert.deepEqual(hits.filter(hit => hit.startsWith('http ')), [], 'no plain-HTTP request at all');
      assert.equal(hits.filter(hit => /^https \/hop\//.test(hit)).length, 5 + 6, hits.join(' '));
      assert.equal(hits.filter(hit => hit === 'https /file').length, 3, 'only ok, relative and five reached the file');
    });
    assert.deepEqual(readdirSync(dir).sort(), ['five', 'ok', 'relative'], 'refused and failed downloads write no file');
  });
});
test('PowerShell ISO download promotes verified bytes and cleans partial files on all failures', async t => {
  if (!requirePwsh(t)) return;
  await withPwshDir(async root => {
    const run = (dir, sums, existing) => {
      mkdirSync(dir);
      writeFileSync(join(dir, ISO_NAME + '.part'), 'stale partial');
      if (existing) writeFileSync(join(dir, ISO_NAME), 'old iso');
      const release = releaseRoute({ [ISO_NAME]: 'iso bytes', SHA256SUMS: sums ?? '' });
      const route = path => sums === null && path.endsWith('/' + ISO_NAME)
        ? { data: 'partial', headers: { 'Content-Length': '100', Connection: 'close' } } : release(path);
      return withServers(route, async ({ https }, hits) => {
        const script = `Set-Location ${psq(dir)}\ntry {\n${served(WIN_DOWNLOAD, https)}\n} catch { "THREW: $($_.Exception.Message)" }`;
        const out = await pwsh(script);
        assert.deepEqual(hits, [`https ${RELEASE_PATH}/${ISO_NAME}`, ...(sums === null ? [] : [`https ${RELEASE_PATH}/SHA256SUMS`])]);
        assert.deepEqual(readdirSync(dir).filter(name => name.startsWith('.pandaos-dl-')), [], 'staging cleaned up');
        return { out, iso: saved(dir, ISO_NAME), part: saved(dir, ISO_NAME + '.part') };
      });
    };
    for (const existing of [false, true]) for (const [name, sums, error] of ISO_FAILURES) {
      const result = await run(join(root, `${name}-${existing}`), sums, existing);
      assert.match(result.out, /^THREW:/, name);
      assert.doesNotMatch(result.out, /\bOK\b/, name);
      if (error) assert.match(result.out, error, name);
      assert.deepEqual([result.iso, result.part], [existing ? 'old iso' : null, 'stale partial'], name);
    }
    assert.deepEqual(await run(join(root, 'good'), sumOf(ISO_NAME, 'iso bytes'), true),
      { out: `OK ${ISO_NAME}\n`, iso: 'iso bytes', part: 'stale partial' });
  });
});
test('PowerShell: concurrent ISO downloads clean up only their own staging directories', async t => {
  if (!requirePwsh(t)) return;
  await withPwshDir(async dir => {
    writeFileSync(join(dir, ISO_NAME), 'old iso');
    const stagedBytes = () => readdirSync(dir).filter(name => name.startsWith('.pandaos-dl-'))
      .map(name => saved(join(dir, name), ISO_NAME)).sort();
    const manifests = new Set();
    let overlap, bothStaged, finishGood;
    const ready = new Promise(resolve => { bothStaged = resolve; });
    const goodManifest = new Promise(resolve => { finishGood = resolve; });
    await withServers(async path => {
      const [, name] = path.split('/');
      if (path.endsWith('/' + ISO_NAME)) return { data: name };
      if (!path.endsWith('/SHA256SUMS')) return;
      manifests.add(name);
      if (manifests.size === 2) { overlap = stagedBytes(); bothStaged(); }
      await ready;
      if (name === 'good') await goodManifest;
      return { data: sumOf(ISO_NAME, 'good') };
    }, async ({ https }) => {
      const run = name => pwsh(`Set-Location ${psq(dir)}\ntry {\n${served(WIN_DOWNLOAD, https + '/' + name)}\n} catch { "THREW: $($_.Exception.Message)" }`,
        { timeout: 30_000 });
      const good = run('good'), bad = run('bad');
      try {
        assert.match(await bad, /^THREW: SHA-256 mismatch/);
        assert.deepEqual(overlap, ['bad', 'good']);
        assert.equal(saved(dir, ISO_NAME), 'old iso');
        assert.deepEqual(stagedBytes(), ['good']);
      } finally { finishGood(); await good; }
      assert.equal(await good, `OK ${ISO_NAME}\n`);
    });
    assert.deepEqual(readdirSync(dir), [ISO_NAME]);
    assert.equal(saved(dir, ISO_NAME), 'good');
  });
});
const WIN_ATTEST = attestFor('windows');
test(`PowerShell attest: VERIFIED <iso> only on gh exit 0`, async t => {
  const lines = WIN_ATTEST.split('\n');
  assert.deepEqual([lines[0], lines[1], lines[2]], ['& {', "  $ErrorActionPreference = 'Stop'", `  $iso = '${ISO_NAME}'`]);
  assert.deepEqual(lines.slice(-3), ['  if ($LASTEXITCODE -ne 0) { throw "ISO attestation failed for $iso" }', '  "VERIFIED $iso"', '}']);
  assert.equal(lines.filter(line => line.includes('VERIFIED')).length, 1,
    'VERIFIED is printed by one statement, after the exit-code check');
  if (!requirePwsh(t)) return;
  await withPwshDir(async dir => {
    // A real native gh on an otherwise empty PATH (a .cmd on Windows, an sh script elsewhere) exits with $GH_RC.
    const windows = process.platform === 'win32', gh = join(dir, windows ? 'gh.cmd' : 'gh');
    writeFileSync(gh,
      windows ? '@echo gh %* >>"%CALLS_LOG%"\r\n@exit /b %GH_RC%\r\n' : '#!/bin/sh\necho "gh $*" >> "$CALLS_LOG"\nexit "$GH_RC"\n');
    chmodSync(gh, 0o755);
    const runWith = async rc => {
      const log = join(dir, `calls-${rc}.log`);
      const script = [`$env:PATH = ${psq(dir)}`, `$env:GH_RC = '${rc}'`, `$env:CALLS_LOG = ${psq(log)}`,
        "$ErrorActionPreference = 'Continue'",
        `try {\n${WIN_ATTEST}\n} catch { "THREW: $($_.Exception.Message)" }`, '"EAP=$ErrorActionPreference"'].join('\n');
      return { out: await pwsh(script), calls: readFileSync(log, 'utf8').trim() };
    };
    const ok = await runWith(0);
    assert.match(ok.out, new RegExp(`^VERIFIED ${ISO_NAME.replace(/\./g, '\\.')}\nEAP=Continue\n$`), ok.out);
    assert.equal(ok.calls, `gh attestation verify ${ISO_NAME} ${ATTEST_ARGS}`);
    for (const rc of [1, 4]) {
      const failed = await runWith(rc);
      assert.match(failed.out, new RegExp(`^THREW: ISO attestation failed for ${ISO_NAME.replace(/\./g, '\\.')}$`, 'm'),
        `gh exit ${rc}: ${failed.out}`);
      assert.doesNotMatch(failed.out, /VERIFIED/, `gh exit ${rc}`);
      assert.match(failed.out, /^EAP=Continue/m, 'Stop never leaks into the session');
    }
  });
});
const WIN_BOAT = block(buildSetupCommands(boat(), 'windows'), 'boat-cli').command;
const WIN_ASSETS = ['boat_windows_amd64.exe', 'boat_windows_arm64.exe'];
async function runBoatPs(dir, { gh = 0, sums, failDownload = '' } = {}) {
  const temp = join(dir, 'temp'), appdata = join(dir, 'appdata'), exe = join(appdata, 'boat', 'bin', 'boat.exe');
  for (const path of [temp, join(dir, 'empty'), join(appdata, 'boat', 'bin')]) mkdirSync(path, { recursive: true });
  const files = Object.fromEntries(WIN_ASSETS.map(name => [name, `binary ${name}`]));
  files.boat_SHA256SUMS = sums ?? WIN_ASSETS.map(name => `${sha256(`binary ${name}`)}  ${name}\n`).join('');
  writeFileSync(exe, 'old boat');
  const ghStub = gh === null ? [] : [
    (`function gh { $global:calls += 'gh:' + ($args -join ' '); $global:calls += 'gh-saw:' + (Get-Content -Raw `
    + `(Join-Path $env:LOCALAPPDATA 'boat\\bin\\boat.exe')); $global:LASTEXITCODE = ${gh} }`)];
  return withServers(releaseRoute(files, failDownload), async ({ https }, hits) => {
    const script = [
      "$ErrorActionPreference = 'Continue'", `$env:PATH = ${psq(join(dir, 'empty'))}`, `$env:TMPDIR = ${psq(`${temp}/`)}`,
        `$env:TMP = ${psq(temp)}`, `$env:TEMP = ${psq(temp)}`, `$env:LOCALAPPDATA = ${psq(appdata)}`,
      `$env:BOAT_INSTALL_DIR = ${psq(join(dir, 'evil'))}`, "$env:BOAT_REPO = 'evil/boat'",
        "$env:BOAT_RELEASE_BASE = 'https://evil.example/dl'", '$global:calls = @()',
      ...ghStub, `try {\n${served(WIN_BOAT, https)}\n} catch { "THREW: $($_.Exception.Message)" }`,
      '"CALLS=$($global:calls -join \'|\')"', '"EAP=$ErrorActionPreference"', '"PP=$ProgressPreference"',
    ].join('\n');
    const out = await pwsh(script);
    return { out, downloads: hits.map(hit => hit.replace(`https ${RELEASE_PATH}/`, '')), boat: existsSync(exe) ? readFileSync(exe,
      'utf8').trim() : null };
  });
}
test(`PowerShell boat CLI: $get download, SHA-256, attestation, then Move-Item`, async t => {
  if (!requirePwsh(t)) return;
  await withPwshDir(async dir => {
    const good = await runBoatPs(join(dir, 'good'));
    const asset = WIN_ASSETS.find(name => good.downloads[0] === name);
    assert.ok(asset, JSON.stringify(good));
    assert.deepEqual(good.downloads, [asset, 'boat_SHA256SUMS'], 'exactly the pinned release paths ($env:BOAT_RELEASE_BASE ignored)');
    assert.doesNotMatch(good.out, /THREW/);
    assert.equal(good.boat, `binary ${asset}`, 'the verified binary replaces boat.exe');
    assert.match(good.out, new RegExp(`^CALLS=gh:attestation verify \\S+${asset.replace('.',
      '\\.')} --repo AICodeKing/pandaos .*\\|gh-saw:old boat$`, 'm'), 'attested in the temp dir before anything was installed');
    assert.match(good.out, /^boat installed to .*boat\.exe$/m);
    const otherSums = sha256('x') + '  other.exe\n', badSums = WIN_ASSETS.map(name => '0'.repeat(64) + '  ' + name + '\n').join('');
    const failures = [
      ['missing gh', { gh: null }, /THREW: Install GitHub CLI \(gh\) first to verify boat\./, /^CALLS=$/m, 0],
      ['bad hash', { sums: badSums }, /THREW: SHA-256 mismatch for boat_windows_/, /^CALLS=$/m, 2],
      ['missing line', { sums: otherSums }, /THREW: boat_windows_\w+\.exe is not listed in boat_SHA256SUMS/, /^CALLS=$/m, 2],
      ['failed attestation', { gh: 1 }, /THREW: boat attestation failed/, /^CALLS=gh:attestation verify [^|]*\|gh-saw:old boat$/m, 2],
      ['download error', { failDownload: asset },
        /THREW: HTTP 404 from https:\/\/127\.0\.0\.1:\d+\/AICodeKing\/pandaos\/releases\/download\/v0\.2\.0\/boat_windows_/, /^CALLS=$/m,
        1],
    ];
    for (const [name, options, threw, calls, downloads] of failures) {
      const run = await runBoatPs(join(dir, name.replace(/ /g, '-')), options);
      assert.match(run.out, threw, `${name}: ${run.out}`);
      assert.match(run.out, calls, `${name}: ${run.out}`);
      assert.equal(run.downloads.length, downloads, `${name}: ${run.downloads}`);
      assert.equal(run.boat, 'old boat', `${name}: the existing boat.exe is untouched`);
      assert.doesNotMatch(run.out, /boat installed to/, name);
    }
    for (const sub of readdirSync(dir)) {
      const run = { leftovers: readdirSync(join(dir, sub, 'temp')), evil: existsSync(join(dir, sub, 'evil')) };
      assert.deepEqual(run, { leftovers: [], evil: false }, `${sub}: temp dir removed, $env:BOAT_INSTALL_DIR ignored`);
    }
    assert.match(good.out, /^EAP=Continue$/m, 'Stop never leaks into the session');
    assert.match(good.out, /^PP=Continue$/m, 'the quiet progress preference stays inside the block');
  });
});
test('only missing optional PowerShell can skip tests', () => {
  const self = readFileSync(new URL(import.meta.url), 'utf8');
  assert.equal(self.split('t.' + 'skip(').length, 2, 'only requirePwsh can skip');
  for (const marker of ['test' + '.todo(', 'test' + '.skip(', '{ ' + 'skip:', '{ ' + 'todo:']) assert.equal(self.includes(marker), false,
    marker);
});
