import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const DOC = 'docs/db-benchmarks.md';

// The replay command the generated doc documents for itself ("Regenerate it from the archived text logs with:").
function replayCommand(doc) {
  const match = doc.match(/Regenerate it from the archived text logs with:\n\n```sh\n(python3 scripts\/db-bench-compare\.py [^\n]+)\n```/);
  assert.ok(match, `${DOC} must document its replay command`);
  const args = match[1].split(' ');
  const flag = args.indexOf('--write-doc');
  assert.ok(flag > 0 && args[flag + 1] === DOC, 'the replay command must write docs/db-benchmarks.md');
  return args;
}

// Spawn python3 from a PATH holding only python3, so a replay cannot reach git, cargo or any benchmark binary and
// behaves the same in a full checkout, a shallow CI clone or a source tarball.
function gitFreePython(work, args) {
  const probe = spawnSync('python3', ['-c', 'import sys; print(sys.executable)'], { encoding: 'utf8' });
  assert.equal(probe.status, 0, 'python3 is required');
  const bin = join(work, 'bin');
  mkdirSync(bin);
  symlinkSync(probe.stdout.trim(), join(bin, 'python3'));
  return spawnSync(join(bin, 'python3'), ['-I', ...args], {
    encoding: 'utf8',
    env: { PATH: bin, HOME: work, LANG: 'C.UTF-8' },
    timeout: 60_000,
  });
}

test('docs/db-benchmarks.md is exactly what the archived logs regenerate', () => {
  const doc = readFileSync(DOC, 'utf8');
  const args = replayCommand(doc);
  const work = mkdtempSync(join(tmpdir(), 'db-bench-doc-'));
  try {
    const output = join(work, 'db-benchmarks.md');
    args[args.indexOf('--write-doc') + 1] = output;
    const run = gitFreePython(work, args.slice(1));
    assert.equal(run.status, 0, `replay failed:\n${run.stderr}`);
    const regenerated = readFileSync(output, 'utf8');
    assert.equal(regenerated, doc, 'docs/db-benchmarks.md differs from its replay; regenerate it with the documented command');
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

// The shipped pin (final.txt's MEASURED_BASE / SHIPPED_* fields) may move past the measured tree only by upstream
// files taken verbatim and off the measured paths; the report script must refuse anything else.
const DELTA = 'docs/db-benchmarks-data/delta-d15b6726';
// Upstream-object checks skip when git or the objects are absent (a shallow clone, as CI's default checkout makes).
const hasObject = (rev) => Boolean(rev) && spawnSync('git', ['cat-file', '-e', rev], { encoding: 'utf8' }).status === 0;

// `withGit` replays with the caller's PATH, for checks that read the upstream commits; every other replay runs git-free.
function replayWithFinal(edit, { withGit = false } = {}) {
  const args = replayCommand(readFileSync(DOC, 'utf8'));
  const work = mkdtempSync(join(tmpdir(), 'db-bench-shipped-'));
  try {
    const delta = join(work, 'delta');
    cpSync(DELTA, delta, { recursive: true });
    const final = join(delta, 'final.txt');
    const text = readFileSync(final, 'utf8');
    const edited = edit(text);
    assert.notEqual(edited, text, 'the edit must change final.txt');
    writeFileSync(final, edited);
    args[args.indexOf(DELTA)] = delta;
    args[args.indexOf('--write-doc') + 1] = join(work, 'db-benchmarks.md');
    if (!withGit) return gitFreePython(work, args.slice(1));
    return spawnSync('python3', ['-I', ...args.slice(1)], { encoding: 'utf8', timeout: 60_000 });
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

function field(name) {
  return readFileSync(join(DELTA, 'final.txt'), 'utf8').match(new RegExp(`^${name}=(.+)$`, 'm'))?.[1];
}

test('archived A/B results must match their own source pin', () => {
  const archive = field('RECHECK_TREE');
  assert.ok(archive, 'expected a separately pinned archived recheck');
  const run = replayWithFinal((text) => text.replace(`RECHECK_TREE=${archive}`, `RECHECK_TREE=${field('TO_TREE')}`));
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /after_build\.txt does not match the recheck pin/);
});

test('the shipped pin refuses an upstream path on a measured path', { skip: !field('MEASURED_BASE') && 'no shipped pin' }, () => {
  const path = readFileSync(join(DELTA, 'final.txt'), 'utf8').match(/^SHIPPED_PATH=(src-tauri\/.+)$/m)?.[1];
  assert.ok(path, 'expected a src-tauri SHIPPED_PATH');
  const run = replayWithFinal((text) => `${text}MEASURED_PATH=${path}\n`);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /is on a measured path .*re-measure the shipped tree/);
});

const base = field('MEASURED_BASE');
const end = field('UPSTREAM')?.split('..')[1];
const measured = field('TO_SUBTREE');
const shipped = field('SHIPPED_SUBTREE');
test('the shipped pin must list exactly the upstream paths', {
  skip: !base ? 'no shipped pin' : !(hasObject(`${base}^{commit}`) && hasObject(`${end}^{commit}`)) && 'needs the upstream commits',
}, () => {
  const run = replayWithFinal((text) => text.replace(/^SHIPPED_PATH=.*\n/m, ''), { withGit: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /SHIPPED_PATH= must list exactly the paths/);
});

test('the shipped subtree must differ from the measured one only by upstream files', {
  skip: !base ? 'no shipped pin' : !(hasObject(measured) && hasObject(shipped) && hasObject(`${end}^{commit}`)) && 'needs the pinned trees',
}, () => {
  const run = replayWithFinal((text) => text.replace(`SHIPPED_SUBTREE=${shipped}`, `SHIPPED_SUBTREE=${measured}`), { withGit: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /differs from the measured one in paths besides/);
});

// A release tree rebased past the section 13 tree (final.txt's RELEASE_* fields) must be the tree sections 10 and 11
// re-measured, and must list every src-tauri file of its own that differs from the measured tree.
const releaseTree = field('RELEASE_TREE');
test('the first-open and rollback sections must pin the release tree\'s probe build', { skip: !releaseTree && 'no release tree' }, () => {
  const run = replayWithFinal((text) => text.replace(`RELEASE_TREE=${releaseTree}`, `RELEASE_TREE=${field('TO_TREE')}`));
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /the AFTER probe was built from tree .* not the release tree/);
});

test('the release tree must list its own src-tauri changes', {
  skip: !releaseTree ? 'no release tree' : !(hasObject(measured) && hasObject(shipped) && hasObject(`${end}^{commit}`) && hasObject(`${base}^{commit}`)) && 'needs the pinned trees',
}, () => {
  const run = replayWithFinal((text) => text.replace(/^RELEASE_CHANGED=.*\n/m, ''), { withGit: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /differs from the measured one in paths besides/);
});

// A shallow clone has git but not the baseline commits: unresolvable hex names must fall back to prefix comparison,
// while a name that exists but is not a commit must still be refused.
test('same_revision falls back to prefixes when git lacks the objects', {
  skip: spawnSync('git', ['--version']).status !== 0 && 'needs git',
}, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-rev-'));
  try {
    const env = { ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' };
    assert.equal(spawnSync('git', ['init', '-q', work], { env }).status, 0);
    writeFileSync(join(work, 'blob.txt'), 'x\n');
    const blob = spawnSync('git', ['-C', work, 'hash-object', '-w', 'blob.txt'], { encoding: 'utf8', env }).stdout.trim();
    const script = [
      'import sys; sys.path.insert(0, "scripts")',
      'from db_bench.source import same_revision as s',
      'r = sys.argv[1]',
      'print(s(r, "f7961a0a", "f7961a0a903a6cd6a0978018ae3dcab1b7e35c09"), s(r, "f7961a0a", "b83127129b9b"),',
      '      s(r, sys.argv[2], sys.argv[2][:10]))',
    ].join('\n');
    const run = spawnSync('python3', ['-I', '-c', script, work, blob], { encoding: 'utf8', env });
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.trim(), 'True False False');
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
