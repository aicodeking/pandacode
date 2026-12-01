import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { register } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
// pandaos-core.ts imports './approval-modes' without an extension, as Vite resolves it: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));
// Runtime tests for POSIX Boat setup and server verification.
const { PANDAOS_V0_2_0_SHA, buildSetupCommands, defaultTarget } = await import('../src/pandaos-model.ts');
const { boatCliInvocation } = await import('../src/pandaos-walkthrough-server.ts');
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const block = (blocks, id) => blocks.find(item => item.id === id);
const SIGNER = 'aicodeking/pandaos/.github/workflows/release.yml';
const ATTEST_ARGS =
  `--repo AICodeKing/pandaos --signer-workflow ${SIGNER} --source-ref refs/tags/v0.2.0 --source-digest ${PANDAOS_V0_2_0_SHA}`;
/** Logging stubs on PATH. Tests simulating a missing tool search only the stub directory. */
function sandbox(stubs = {}, isolated = Object.values(stubs).includes(null)) {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-sh-')), bin = join(dir, 'bin'), log = join(dir, 'calls.log');
  mkdirSync(bin);
  writeFileSync(log, '');
  for (const [name, body] of Object.entries(stubs).filter(([, body]) => body !== null)) {
    writeFileSync(join(bin, name), `#!/bin/sh\necho "${name} $*" >> "$CALLS_LOG"\n${body}\n`, { mode: 0o755 });
  }
  const path = isolated ? bin : `${bin}:/usr/bin:/bin`;
  const run = (script, env = {}) => {
    const options = { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { PATH: path, CALLS_LOG: log, HOME: dir,
      TMPDIR: dir, ...env } };
    const { status, stdout, stderr } = spawnSync('/bin/sh', ['-c', script], options);
    return { status, stdout, stderr };
  };
  return { dir, run, calls: () => readFileSync(log, 'utf8').split('\n').filter(Boolean) };
}
const survives = script => `${script}\necho "rc=$?"\ncase $- in *e*) echo ERREXIT-LEAKED;; esac\necho SURVIVED`;
const BOAT_SH = block(buildSetupCommands(boat(), 'linux'), 'boat-cli').command;
const RELEASE = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0';
const sha256 = text => createHash('sha256').update(text).digest('hex');
const BOAT_BYTES = name => `#!/bin/sh\ntouch "$HOME/BOAT-RAN"\necho ${name}\n`;
const BOAT_STUBS = {
  uname: 'case "$1" in -s) echo "${UNAME_S:-Linux}" ;; -m) echo "${UNAME_M:-x86_64}" ;; esac',
  curl: 'while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; -*) ;; *) url="$1" ;; esac; shift; done\n'
    + ('f="${url##*/}"; case " ${CURL_FAIL:-} " in *" $f "*) exit 22 ;; esac; [ -f "$FIXTURES/$f" ] || exit 22; cp '
      + '"$FIXTURES/$f" "$out"'),
  gh: ('[ -f "$3" ] && echo "gh-file $(tail -n 1 "$3")" >> "$CALLS_LOG"; [ -e "$HOME/.local/bin/boat" ] && echo '
    + '"gh-saw-installed $(tail -n 1 "$HOME/.local/bin/boat")" >> "$CALLS_LOG"; exit ${GH_RC:-0}'),
  mktemp: 'exec /usr/bin/mktemp -d "$TMPDIR/tmp.XXXXXXXXXX"',
};
const HOSTILE = { BOAT_REPO: 'evil/boat', BOAT_RELEASE_BASE: 'https://evil.example/dl', BOAT_INSTALL_DIR: '/tmp/evil-boat',
  BOAT_VERSION: 'v6.6.6' };
/** Runs BOAT_SH in a sandbox with fixtures for `asset`; `existing` pre-installs an old boat. Returns the run and its state. */
function runBoatSh({ os = 'Linux', cpu = 'x86_64', asset = 'boat_linux_amd64', sums, stubs = {}, env = {}, existing = false, prepare = () =>
  {} }) {
  const box = sandbox({ ...BOAT_STUBS, ...stubs }), fixtures = join(box.dir, 'fixtures'), bin = join(box.dir, '.local/bin/boat');
  try {
    mkdirSync(fixtures);
    for (const name of ['boat_darwin_arm64', 'boat_linux_amd64', 'boat_linux_arm64']) writeFileSync(join(fixtures, name), BOAT_BYTES(name),
      { mode: 0o600 });
    const good = ['boat_darwin_arm64', 'boat_linux_amd64', 'boat_linux_arm64'].map(name => `${sha256(BOAT_BYTES(name))}  ${name}\n`).join(
      '');
    writeFileSync(join(fixtures, 'boat_SHA256SUMS'), sums ?? good);
    if (existing) { mkdirSync(join(box.dir, '.local/bin'), { recursive: true }); writeFileSync(bin, '#!/bin/sh\necho old boat\n',
      { mode: 0o755 }); }
    prepare(box.dir);
    const vars = { FIXTURES: fixtures, UNAME_S: os, UNAME_M: cpu, ...HOSTILE, ...env };
    const result = box.run(BOAT_SH, vars), outer = box.run(survives(BOAT_SH), vars).stdout;
    const installed = existsSync(bin) ? { text: readFileSync(bin, 'utf8'), mode: statSync(bin).mode & 0o777 } : null;
    const leftovers = readdirSync(box.dir).filter(name => name.startsWith('tmp.'));
    return { result, outer, installed, leftovers, calls: box.calls(), ran: existsSync(join(box.dir, 'BOAT-RAN')), dir: box.dir, asset };
  } finally { rmSync(box.dir, { recursive: true, force: true }); }
}
test(('sh: boat CLI darwin/arm64 and linux/amd64: download to a temp dir, SHA-256, attest, then mv 0755 into '
  + '~/.local/bin; boat never runs; BOAT_* ignored'), () => {
  for (const [os, cpu, asset, stubs] of [['Darwin', 'arm64', 'boat_darwin_arm64', {}], ['Linux', 'x86_64', 'boat_linux_amd64',
    { sha256sum: 'exec /usr/bin/shasum -a 256 "$@"' }]]) {
    const run = runBoatSh({ os, cpu, asset, stubs, existing: true });
    assert.equal(run.result.status, 0, `${asset}: ${run.result.stderr}`);
    const done = `${asset}: OK\nboat installed to ${run.dir}/.local/bin/boat\n`;
    assert.equal(run.result.stdout, done, asset);
    assert.equal(run.outer, `${done}rc=0\nSURVIVED\n`, asset);
    assert.deepEqual(run.installed, { text: BOAT_BYTES(asset), mode: 0o755 },
      `${asset}: the verified binary replaces the old one, executable`);
    assert.equal(run.ran, false, `${asset}: boat is never executed during the install`);
    assert.deepEqual(run.leftovers, [], `${asset}: the temp dir is removed`);
    const curls = run.calls.filter(line => line.startsWith('curl ')).slice(0, 2);
    assert.deepEqual(curls.map(line => line.split(' ').at(-1)), [`${RELEASE}/${asset}`, `${RELEASE}/boat_SHA256SUMS`], asset);
    const outOf = line => line.split(' ')[line.split(' ').indexOf('-o') + 1];
    assert.ok(curls.every(line => line.startsWith('curl -q --proto =https --tlsv1.2 --proto-redir =https -fsSL -o ')), asset);
    const tmp = outOf(curls[0]).replace(/\/[^/]+$/, '');
    assert.match(tmp, new RegExp(`^${run.dir.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}/tmp\\.`), asset);
    assert.equal(outOf(curls[1]), `${tmp}/boat_SHA256SUMS`, asset);
    // Attestation runs on the temp-dir file, with the pinned identity, before anything is installed.
    const attest = run.calls.filter(line => line.startsWith('gh'));
    assert.deepEqual(attest.slice(0, 3), [`gh attestation verify ${tmp}/${asset} ${ATTEST_ARGS}`, `gh-file echo ${asset}`,
      'gh-saw-installed echo old boat'], asset);
    assert.equal(existsSync('/tmp/evil-boat/boat'), false, 'BOAT_INSTALL_DIR is never read');
  }
});
test(('sh: boat CLI failures (no gh, bad hash, unlisted asset, failed attestation, download error, unknown OS) exit '
  + 'non-zero, keep the old boat, clean up'), () => {
  const badHash = `${'0'.repeat(64)}  boat_linux_amd64\n`, unlisted = `${sha256(BOAT_BYTES('boat_linux_arm64'))}  boat_linux_arm64\n`;
  const cases = [
    ['missing gh', { stubs: { gh: null } }, 'Install GitHub CLI (gh) first to verify boat.', 0],
    ['bad hash', { sums: badHash }, null, 2],
    ['missing line', { sums: unlisted }, 'boat_linux_amd64 is not listed in boat_SHA256SUMS', 2],
    ['failed attestation', { env: { GH_RC: '1' } }, null, 2],
    ['binary download error', { env: { CURL_FAIL: 'boat_linux_amd64' } }, null, 1],
    ['SHA256SUMS download error', { env: { CURL_FAIL: 'boat_SHA256SUMS' } }, null, 2],
    ['unsupported OS', { os: 'FreeBSD' }, 'Unsupported OS: FreeBSD', 0],
  ];
  for (const [name, options, stderr, curls] of cases) {
    const run = runBoatSh({ ...options, stubs: { sha256sum: 'exec /usr/bin/shasum -a 256 "$@"', ...options.stubs }, existing: true });
    assert.notEqual(run.result.status, 0, name);
    if (stderr) assert.equal(run.result.stderr.trim(), stderr, name);
    assert.match(run.outer, /(?:^|\n)rc=[1-9]\d*\nSURVIVED\n$/, `${name}: the outer shell survives without set -e`);
    assert.doesNotMatch(run.outer, /ERREXIT-LEAKED|boat installed/, name);
    if (name === 'bad hash') assert.equal(run.result.stdout, 'boat_linux_amd64: FAILED\n', name);
    assert.deepEqual(run.installed, { text: '#!/bin/sh\necho old boat\n', mode: 0o755 }, `${name}: the existing boat is untouched`);
    assert.equal(run.ran, false, name);
    assert.deepEqual(run.leftovers, [], `${name}: the temp dir is removed`);
    assert.equal(run.calls.filter(line => line.startsWith('curl ')).length, curls * 2, `${name}: curl calls over two runs`);
    // Only a failed attestation ever reached gh; nothing installed beforehand.
    assert.equal(run.calls.some(line => line.startsWith('gh attestation')), name === 'failed attestation', name);
    assert.equal(run.calls.some(line => line.startsWith('gh-saw-installed') && !line.endsWith('old boat')), false, name);
  }
});
test('sh: boat CLI stops when mkdir -p "$HOME/.local/bin" fails ($HOME/.local is a file): non-zero, never "boat installed"', () => {
  const run = runBoatSh({ stubs: { sha256sum: 'exec /usr/bin/shasum -a 256 "$@"' }, prepare: dir => writeFileSync(join(dir, '.local'),
    'not a directory') });
  assert.notEqual(run.result.status, 0, run.result.stdout);
  assert.equal(run.result.stdout, 'boat_linux_amd64: OK\n', 'the checks passed; set -eu stopped right at mkdir');
  assert.match(run.result.stderr, /mkdir/);
  assert.match(run.outer, /\nrc=[1-9]\d*\nSURVIVED\n$/);
  for (const text of [run.result.stdout, run.result.stderr, run.outer]) assert.doesNotMatch(text, /boat installed|ERREXIT-LEAKED/);
  assert.deepEqual([run.installed, run.ran, run.leftovers], [null, false, []], 'nothing installed or run, and the temp dir is removed');
});

const account = '{"user":{"id":"u1","name":"Alice"},"team":{"id":"t1","name":"Acme"},"role":"owner"}';
const summary = '{"user":"Alice","team":"Acme","role":"owner"}';
const invalidAccounts = ['<html>Sign in</html>', '{}', '{"user":{"name":"Alice"},"team":{"id":"t1"}}',
  '{"user":{"id":"u1"},"team":{"name":"Acme"}}', '{"user":{"id":42},"team":{"id":"t1"}}'];
for (const hasJq of [true, false]) test('sh: Boat login requires account IDs in a direct HTTP 200 (' + (hasJq ? 'with jq installed' : 'stock awk') + ')', () => {
  const box = sandbox({
    boat: 'exit 99',
    getent: 'echo "192.168.1.5 STREAM $2"',
    curl: [
      '[ "$1 $2 $3" = "-q -s --noproxy" ] && [ "$4" = "*" ] || exit 99',
      'case "$*" in *" --proto =https --tlsv1.2 --max-redirs 0 "*) ;; *) exit 99;; esac',
      'IFS= read -r header || exit 99',
      'printf "%s\\n" "$header" >> "$CALLS_LOG"',
      'while [ "$1" != -o ]; do shift; done',
      '[ "$2" = /dev/null ] || printf "%s\\n" "$RESPONSE" >"$2"',
      'printf "%s" "$HTTP_CODE"',
    ].join('\n'),
    jq: hasJq ? 'exit 99' : null,
  }, true);
  try {
    const bin = join(box.dir, 'bin');
    // Keep jq absent from the awk run even when it is installed in /usr/bin.
    for (const tool of ['awk', 'chmod', 'mkdir', 'mktemp', 'mv', 'rm']) {
      const path = '/usr/bin/' + tool;
      symlinkSync(existsSync(path) ? path : '/bin/' + tool, join(bin, tool));
    }
    assert.equal(box.run('command -v jq').status === 0, hasJq);
    const env = { HTTP_CODE: '200', RESPONSE: account, BOAT_API_KEY: 'ambient-key' };
    const a = 'https://a.example/team', b = 'https://b.example/team', keyA = 'fixture-key-A', keyB = 'fixture-key-B';
    const request = (base, id) => block(buildSetupCommands(boat({ boatApiUrl: base + '/api/v1' }), 'linux'), id).command;
    assert.match(request(a, 'healthz'), /--noproxy '\*'/);
    assert.match(request(a, 'boat-login'), /--noproxy '\*'/);
    const login = (base, key, overrides = {}) => box.run("printf '%s\\n' '" + key + "' | " + request(base, 'boat-login'), { ...env, ...overrides });
    const whoami = (base, overrides = {}) => box.run(request(base, 'boat-whoami'), { ...env, ...overrides });
    const config = (result, base, key) => {
      assert.equal(result.status, 0, result.stderr);
      assert.ok(!result.stdout.includes(key));
      const file = result.stdout.match(/^Verified Boat account\. BOAT_CONFIG=(.+)$/m)[1];
      assert.equal(file.slice(0, file.lastIndexOf('/')), join(box.dir, '.config/boat/servers'));
      assert.match(file, /-[a-f0-9]{8}\.json$/);
      assert.deepEqual(JSON.parse(readFileSync(file, 'utf8')), { url: base, key });
      assert.equal(statSync(file).mode & 0o777, 0o600);
      return file;
    };
    for (const RESPONSE of invalidAccounts) {
      const result = login(a, keyA, { RESPONSE });
      assert.equal(result.status, 1, RESPONSE);
      assert.equal(result.stdout, '', RESPONSE);
      assert.match(result.stderr, /^Invalid Boat account response\.\n$/, RESPONSE);
      assert.equal(existsSync(join(box.dir, '.config')), false, RESPONSE);
    }
    const beforeLogin = box.calls().length;
    const fileA = config(login(a, keyA), a, keyA);
    const fileB = config(login(b, keyB), b, keyB);
    assert.notEqual(fileA, fileB);
    assert.deepEqual(JSON.parse(readFileSync(fileA, 'utf8')), { url: a, key: keyA });
    const requests = box.calls().slice(beforeLogin).filter(line => /^(curl|header)/.test(line));
    assert.equal(requests.length, 4);
    assert.ok(requests[0].endsWith(a + '/v1/me') && requests[1].includes(keyA));
    assert.ok(requests[2].endsWith(b + '/v1/me') && requests[3].includes(keyB));
    writeFileSync(fileB, JSON.stringify({ url: a, key: keyB }));
    const before = box.calls().filter(line => line.startsWith('curl '));
    assert.match(whoami(b).stderr, /Missing or invalid Boat config/);
    assert.deepEqual(box.calls().filter(line => line.startsWith('curl ')), before);
    writeFileSync(fileB, JSON.stringify({ url: b, key: keyB }));
    for (const code of ['302', '401']) {
      for (const result of [login(b, keyB, { HTTP_CODE: code }), whoami(b, { HTTP_CODE: code, RESPONSE: 'private response ' + keyB })]) {
        assert.equal(result.status, 1);
        assert.equal(result.stdout, '');
        assert.match(result.stderr, new RegExp('got ' + code));
        assert.doesNotMatch(result.stderr, /private response|fixture-key/);
      }
      assert.deepEqual(JSON.parse(readFileSync(fileB, 'utf8')), { url: b, key: keyB });
    }
    const result = whoami(b);
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /Verified Boat account.*HTTP 200/);
    assert.ok(result.stdout.includes(summary));
    assert.ok(box.calls().every(line => !line.startsWith('jq ')));
    assert.ok(!result.stdout.includes(keyB));
  } finally {
    rmSync(box.dir, { recursive: true, force: true });
  }
});

const destinations = [
  ...['169.254.169.254', '[fe80::1]', '[fd00:ec2::254]', '0.0.0.0', '[::]', '224.0.0.1', '[ff02::1]']
    .map(host => ({ host, allowed: false })),
  { host: 'loopback.example', allowed: false, answers: ['127.0.0.1', '::1'] },
  { host: 'mixed.example', allowed: false, answers: ['192.168.1.5', '127.0.0.1'] },
  { host: 'unspecified.example', allowed: false, answers: ['0.0.0.0', '::'] },
  ...['127.0.0.1', '[::1]', 'localhost', '10.0.0.5', '172.16.1.5', '192.168.1.5', '[fd12:3456::1]']
    .map(host => ({ host, allowed: true })),
  { host: 'lan.example', allowed: true, answers: ['192.168.1.5', 'fd12:3456::1'] },
];
const boatAt = host => boat({ boatApiUrl: `https://${host}:8443/team/api/v1` });
const requestPath = id => id === 'healthz' ? '/healthz' : '/team/v1/me';

test('sh: Boat destination guards refuse unsafe addresses and pin allowed DNS results for both endpoints', () => {
  const box = sandbox({
    getent: 'for ip in $DNS_ANSWERS; do printf "%s STREAM %s\\n" "$ip" "$2"; done',
    curl: [
      '[ "$1" = -q ] && [ "$3 $4" = "--noproxy *" ] || exit 99',
      'case " $* " in *" --proto =https --tlsv1.2 --max-redirs 0 "*) ;; *) exit 99;; esac',
      'while [ "$1" != -o ]; do shift; done',
      '[ "$2" = /dev/null ] || printf "%s" "$RESPONSE" > "$2"',
      'printf 200',
    ].join('\n'),
  });
  try {
    for (const { host, allowed, answers } of destinations) {
      for (const id of ['healthz', 'boat-login']) {
        const command = block(buildSetupCommands(boatAt(host), 'linux'), id).command;
        const before = box.calls().length, label = host + ' ' + id;
        const result = box.run("printf '%s\\n' fixture-key | " + command, { DNS_ANSWERS: answers?.join(' ') ?? '', RESPONSE: account });
        const curls = box.calls().slice(before).filter(line => line.startsWith('curl '));
        assert.equal(result.status, allowed ? 0 : 1, label + ': ' + result.stderr);
        if (!allowed) {
          assert.match(result.stderr, /Unsafe or unresolved Boat destination/, label);
          assert.deepEqual(curls, [], label);
          continue;
        }
        assert.equal(curls.length, 1, label);
        assert.ok(curls[0].endsWith('https://' + host + ':8443' + requestPath(id)), label);
        assert.match(result.stdout, id === 'healthz' ? /^OK\n$/ : /^Verified Boat account/, label);
        if (host === 'lan.example') assert.ok(curls[0].includes('--resolve lan.example:8443:192.168.1.5,[fd12:3456::1] '), label);
        if (host === 'localhost') assert.ok(curls[0].includes('--resolve localhost:8443:127.0.0.1,[::1] '), label);
      }
    }
  } finally { rmSync(box.dir, { recursive: true, force: true }); }
});

const proxyNames = ['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'];
const boatNames = ['BOAT_API_KEY', 'BOAT_API_URL', 'BOAT_URL'];
const cliEnv = [...proxyNames, ...proxyNames.map(name => name.toLowerCase()), ...boatNames];
test('sh: the follow-up Boat CLI example clears proxy and Boat credentials and binds the verified config', () => {
  const box = sandbox();
  try {
    const dir = join(box.dir, '.local', 'bin');
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, 'boat'), '#!/bin/sh\nprintf "args=%s\\n" "$*"\nenv\n', { mode: 0o755 });
    const [command] = boatCliInvocation('linux', '$HOME/verified.json');
    const ambient = Object.fromEntries(cliEnv.map(name => [name, 'ambient']));
    const result = box.run(command.replace(' ...', ' whoami'), { ...ambient, BOAT_CONFIG: '/wrong.json' });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /^args=whoami$/m);
    assert.ok(result.stdout.split('\n').includes('BOAT_CONFIG=' + join(box.dir, 'verified.json')));
    for (const name of cliEnv) assert.ok(!result.stdout.split('\n').some(line => line.startsWith(name + '=')), name);
  } finally { rmSync(box.dir, { recursive: true, force: true }); }
});

const psLiteral = value => "'" + value.replaceAll("'", "''") + "'";
function runPowerShellFixture(t, script, env = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'pandaos-boat-ps-'));
  try {
    const file = join(dir, 'boat-tests.ps1');
    writeFileSync(file, script);
    const shell = process.env.PANDACODE_WINDOWS_POWERSHELL === '1' ? 'powershell.exe' : 'pwsh';
    const result = spawnSync(shell, ['-NoProfile', '-NonInteractive', '-File', file], {
      encoding: 'utf8', env: { ...process.env, USERPROFILE: dir, ...env }, timeout: 30_000,
    });
    if (result.error?.code === 'ENOENT' && process.env.PANDACODE_REQUIRE_PWSH !== '1') return t.skip('pwsh is unavailable');
    assert.equal(result.status, 0, result.error?.message || result.stderr);
    assert.equal(result.stderr, '');
    return result.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line));
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

test('PowerShell: Boat destination guards allow loopback and LAN HTTPS and stop unsafe requests before transport', t => {
  const cases = destinations.flatMap(({ host, allowed, answers }) => ['healthz', 'boat-whoami'].map(id => ({ host, allowed, answers, id })));
  // Stop at the socket boundary and record the validated IP passed to TcpClient.
  const preamble = String.raw`
$ErrorActionPreference = 'Stop'
function Stop-AtBoatSocket([Net.IPAddress]$ip, [Uri]$uri) {
  $script:requests += @{ ip = $ip.ToString(); url = $uri.AbsoluteUri }
  throw 'Reached validated socket.'
}
`;
  const snippets = cases.map(({ host, answers, id }) => {
    const command = block(buildSetupCommands(boatAt(host), 'windows'), id).command;
    const create = '[System.Net.Sockets.TcpClient]::new($ip.AddressFamily)', resolve = '[System.Net.Dns]::GetHostAddresses($hostName)';
    assert.ok(command.includes(resolve) && command.includes(create) && command.includes('ConnectAsync($ip, $uri.Port)'), id);
    let script = command.replace(create, '(Stop-AtBoatSocket $ip $uri)');
    if (answers) script = script.replace(resolve, '@(' + answers.map(ip => '[Net.IPAddress]::Parse(' + psLiteral(ip) + ')').join(', ') + ')');
    const base = 'https://' + host + ':8443/team';
    const config = command.match(/\$config = Join-Path \$env:USERPROFILE '[^']+'/);
    const seed = id === 'boat-whoami' ? `
${config[0]}
$null = [IO.Directory]::CreateDirectory((Split-Path -Parent $config))
[IO.File]::WriteAllText($config, ${psLiteral(JSON.stringify({ url: base, key: 'fixture-key' }))})
` : '';
    return `
${seed}
$requests = @()
$errorText = ''
$out = @()
try { $out = @(${script}) } catch { $errorText = $_.Exception.Message }
[pscustomobject]@{ output = $out; error = $errorText; requests = $requests } | ConvertTo-Json -Compress
`;
  });
  const results = runPowerShellFixture(t, preamble + snippets.join('\n'));
  if (!results) return;
  assert.equal(results.length, cases.length);
  cases.forEach(({ host, allowed, answers, id }, index) => {
    const { output, error, requests } = results[index], label = host + ' ' + id;
    if (allowed) {
      assert.equal(error, 'Reached validated socket.', label);
      assert.deepEqual(output, [], label);
      const ips = answers ?? (host === 'localhost' ? ['127.0.0.1', '::1'] : [host.replace(/[\[\]]/g, '')]);
      assert.equal(requests.length, 1, label);
      // Windows PowerShell 5.1's Uri writes [::1] expanded ([0000:…:0001]); URL serialization compares the same address.
      assert.equal(new URL(requests[0].url).href, new URL('https://' + host + ':8443' + requestPath(id)).href, label);
      assert.ok(ips.includes(requests[0].ip), label);
    } else {
      const refused = ['0.0.0.0', '[::]'].includes(host) ? /Unsafe Boat destination address|unspecified addresses/ : /Unsafe Boat destination address/;
      assert.match(error, refused, label);
      assert.deepEqual([output, requests], [[], []], label);
    }
  });
});

test('PowerShell: the follow-up Boat CLI example clears proxy and Boat credentials and binds the verified config', t => {
  const [remove, configure, invoke] = boatCliInvocation('windows', '.config\\boat\\servers\\verified.json');
  assert.match(invoke, /boat\.exe/);
  // On Windows the spellings alias. On Unix seed both spellings in the same process.
  const windowsEnv = [...proxyNames, ...boatNames];
  const names = cliEnv.map(psLiteral).join(',');
  const variants = process.platform === 'win32'
    ? [windowsEnv, [...proxyNames.map(name => name.toLowerCase()), ...boatNames]]
    : [cliEnv];
  for (const variables of variants) {
    const env = Object.fromEntries(variables.map(name => [name, 'ambient']));
    const script = `
$before = @(${variables.map(psLiteral).join(',')} | Where-Object { (Get-Item "Env:$_").Value -eq 'ambient' })
${remove}
${configure}
$remaining = @(${names} | Where-Object { Test-Path "Env:$_" })
[pscustomobject]@{ before = $before; remaining = $remaining; config = $env:BOAT_CONFIG; expected = Join-Path $env:USERPROFILE '.config\\boat\\servers\\verified.json' } | ConvertTo-Json -Compress
`;
    const results = runPowerShellFixture(t, script, { ...env, BOAT_CONFIG: 'wrong.json' });
    if (!results) return;
    const [{ before, remaining, config, expected }] = results;
    assert.deepEqual(before, variables);
    assert.deepEqual(remaining, []);
    assert.equal(config, expected);
  }
});

function withSandbox(stubs, body) {
  const box = sandbox(stubs);
  try { body(box); } finally { rmSync(box.dir, { recursive: true, force: true }); }
}
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...over });
test('sh: failed extra.nix upload never checks for a stale remote file', () => {
  withSandbox({ scp: 'exit 1', ssh: 'echo extra-ok' }, ({ run, calls }) => {
    const result = run(block(buildSetupCommands(remote()), 'upload-extra').command);
    assert.equal(result.status, 1);
    assert.doesNotMatch(result.stdout, /extra-ok/);
    assert.deepEqual(calls(), ['scp -P 22 -- extra.nix root@203.0.113.10:/root/extra.nix']);
  });
});
test('sh: post-provider SSH handoffs override Port 2222 in ssh_config', () => {
  const setup = remote({ sshPort: 2222, t3Direct: true });
  const blocks = buildSetupCommands(setup);
  const [scp, reconnect] = block(blocks, 'upload-extra').command.split('\n');
  const liveIso = block(buildSetupCommands({ ...setup, installMethod: 'iso' }), 'iso-boot').command.match(/^# (ssh .+)$/m)[1];
  withSandbox({}, ({ dir }) => {
    const config = join(dir, '.ssh', 'config');
    mkdirSync(join(dir, '.ssh'));
    writeFileSync(config, 'Host *\n  Port 2222\n');
    const effective = args => execFileSync('ssh', ['-G', '-T', '-F', config, ...args], { encoding: 'utf8' });
    assert.match(effective(['root@203.0.113.10']), /^port 2222$/m);
    const usb = buildSetupCommands(target('install-usb', { t3Direct: true, sshHost: '203.0.113.10' }));
    for (const command of [block(buildSetupCommands(remote()), 'preflight').command, block(blocks, 't3-tunnel').command, liveIso, reconnect, block(usb, 't3-tunnel').command]) {
      const words = command.split(' '), args = words.slice(1, words.indexOf('--') + 2);
      assert.match(effective(args), /^port 22$/m);
    }
    assert.match(scp, /^scp -P 22 -- /);
  });
});

test('sh: server verify checks loaded units, live gateway args and unchanged kernel parameters', () => {
  const setup = target('install-remote', { domain: 'example.com' });
  const command = block(buildSetupCommands(setup, 'linux'), 'server-verify').command;
  const pidQuery = 'show -p MainPID --value boat-gateway.service';
  const stateQuery = 'show -p ActiveState,NeedDaemonReload --value ';
  assert.ok(command.includes('/proc/$pid/cmdline'));
  const cases = [
    { name: 'matching on-disk unit with stale live domain', args: ['-domain=boat.localhost'], error: /live boat-gateway -domain does not match/ },
    { name: 'wrong domain suffix', args: ['-domain=example.com.evil'], error: /live boat-gateway -domain does not match/ },
    { name: 'conflicting domain flags', args: ['-domain=example.com', '-domain=boat.localhost'], error: /live boat-gateway -domain does not match/ },
    { name: 'pending reload', env: { RELOAD: 'yes' }, error: /caddy is inactive or needs daemon reload/ },
    { name: 'inactive Caddy', env: { CADDY: 'inactive' }, error: /caddy is inactive or needs daemon reload/ },
    { name: 'zero MainPID', env: { PID: '0' }, error: /no running MainPID/ },
    { name: 'matching live domain and loaded units' },
    { name: 'matching two-token domain flag', args: ['--domain', 'example.com'] },
    { name: 'reboot required', env: { CMP_RC: '1' } },
  ];
  const stubs = {
    systemctl: [
      'case "$*" in',
      `  '${stateQuery}'boatd.service|'${stateQuery}'boat-api.service|'${stateQuery}'boat-gateway.service) printf 'active\\nno\\n';;`,
      `  '${stateQuery}caddy.service') printf '%s\\n%s\\n' "\${CADDY:-active}" "\${RELOAD:-no}";;`,
      `  '${pidQuery}') echo "\${PID:-1234}";;`,
      '  cat\\ boat-gateway*) cat "$HOME/boat-gateway.service";;',
      '  *) exit 99;;',
      'esac',
    ].join('\n'),
    cmp: '[ "$*" = "-s /run/booted-system/kernel-params /run/current-system/kernel-params" ] && exit "${CMP_RC:-0}"',
  };
  for (const { name, args = ['-domain=example.com'], env = {}, error } of cases) {
    const box = sandbox(stubs);
    try {
      writeFileSync(join(box.dir, 'boat-gateway.service'), '[Service]\nExecStart=/bin/boat-gateway -domain=example.com\n');
      mkdirSync(join(box.dir, 'proc/1234'), { recursive: true });
      writeFileSync(join(box.dir, 'proc/1234/cmdline'), ['/bin/boat-gateway', ...args, ''].join('\0'));
      const result = box.run(command.replace('/proc/$pid/cmdline', '$HOME/proc/$pid/cmdline'), env);
      assert.equal(result.status, error || env.CMP_RC ? 1 : 0, name + ': ' + result.stderr);
      if (error) assert.match(result.stderr, error, name);
      const expected = ['boatd', 'boat-api', 'boat-gateway', 'caddy'].map(unit => 'systemctl ' + stateQuery + unit + '.service');
      if (!env.CADDY && !env.RELOAD) expected.push('systemctl ' + pidQuery);
      if (!error) expected.push('systemctl ' + pidQuery, 'cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params');
      assert.deepEqual(box.calls(), expected, name);
    } finally { rmSync(box.dir, { recursive: true, force: true }); }
  }
});
