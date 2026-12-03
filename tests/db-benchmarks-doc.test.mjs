import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';

const DOC = 'docs/db-benchmarks.md';

// Run the actual Python drivers with archived stdout and inert probes. No database or host sampling is needed.
function runWithProbeLog(driver, args, stdout) {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-probe-'));
  try {
    for (const dir of ['bin', 'bins', 'scripts', 'rb', 'fo']) mkdirSync(join(work, dir));
    symlinkSync(resolve('.'), join(work, 'repo'), 'dir');
    writeFileSync(join(work, 'bin/sysctl'), '#!/bin/sh\necho "{ 0 0 0 }"\n', { mode: 0o755 });
    writeFileSync(join(work, 'bin/shasum'), `#!/bin/sh\necho ${'a'.repeat(64)}\n`, { mode: 0o755 });
    writeFileSync(join(work, 'rb/fixture.db'), '');
    writeFileSync(join(work, 'scripts/add_rows.py'), '');
    const body = (log) => log.slice(log.indexOf('running 1 test\n'), log.indexOf('\nEXIT='));
    writeFileSync(join(work, 'open.log'), body(stdout));
    writeFileSync(join(work, 'report.log'), body(readFileSync('docs/db-benchmarks-data/rollback/01_after_report.txt', 'utf8')));
    const probe = '#!/bin/sh\ncase "$R9_MODE" in report) cat "$R19_ROOT/report.log";; *) cat "$R19_ROOT/open.log";; esac\n';
    for (const build of ['after', '0154', '0158', '0164', '0165', '0171']) {
      writeFileSync(join(work, `bins/probe_${build}`), probe, { mode: 0o755 });
    }
    return spawnSync('python3', ['-I', resolve('docs/db-benchmarks-data/instabox-runner', driver), ...args], {
      cwd: work, encoding: 'utf8', timeout: 10_000,
      env: { ...process.env, R19_ROOT: work, PATH: `${join(work, 'bin')}:${process.env.PATH}` },
    });
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

test('the rollback runner rejects an archived OPEN_ERR on the candidate seed', () => {
  const log = readFileSync('docs/db-benchmarks-data/rollback/03_v0.3.164_open.txt', 'utf8');
  assert.match(log, /^R9 OPEN_ERR .*error=malformed JSON$/m);
  const run = runWithProbeLog('rollback.py', [], log);
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /02_after_open\.txt: unexpected Store::open result: R9 OPEN_ERR/);
});

test('the first-open runner rejects one failed cold sample in a successful probe process', () => {
  const log = readFileSync('docs/db-benchmarks-data/first-open-cold/fo1.txt', 'utf8').replace('"ok":true', '"ok":false');
  assert.match(log, /"ok":false/);
  const run = runWithProbeLog('run_fo.py', ['cold', 'out', 'cafe', '1'], log);
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /fo1\.txt: an open failed/);
});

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
    env: { PATH: bin, HOME: work, TMPDIR: work, LANG: 'C.UTF-8' },
    timeout: 60_000,
  });
}

function validateWithEditedResults(directory, edit) {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-completion-'));
  const archive = resolve('docs/db-benchmarks-data');
  try {
    for (const dir of ['first-open-cold', 'first-open-warm', 'rollback', 'recheck-v0.3.129', 'recheck-v0.3.165', 'recheck-v0.3.171']) {
      if (dir === directory) cpSync(join(archive, dir), join(work, dir), { recursive: true });
      else symlinkSync(join(archive, dir), join(work, dir), 'dir');
    }
    cpSync(join(archive, 'delta-d15b6726/final.txt'), join(work, 'final.txt'));
    if (edit) edit(join(work, directory));
    return gitFreePython(work, ['scripts/db-bench-compare.py', '--validate-instabox-results', work]);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

test('the archived InstaBox results pass the completion validator', () => {
  const run = validateWithEditedResults();
  assert.equal(run.status, 0, run.stderr);
});

test('the completion validator checks the rebuilt tracker state in the supplied results', () => {
  const run = validateWithEditedResults('rollback', dir => {
    const steps = readFileSync(join(dir, 'steps.txt'), 'utf8');
    const chain = steps.split('\n').find(line => line.includes('→ AFTER: AFTER opens it ('));
    assert.ok(chain);
    const path = join(dir, chain.split('\t')[0]);
    const repaired = readFileSync(path, 'utf8');
    assert.match(repaired, /^R9 r17_stale=0\/0\/completed$/m);
    writeFileSync(path, repaired.replace('R9 r17_stale=0/0/completed', 'R9 r17_stale=1/1/running'));
  });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /chain: the final tree did not repair the trackers/);
});

test('the completion validator rejects user_version 38 on a rollback step', () => {
  const run = validateWithEditedResults('rollback', dir => {
    const path = join(dir, '03_v0.3.164_open.txt');
    const log = readFileSync(path, 'utf8');
    assert.match(log, /^R9 user_version=37$/m);
    writeFileSync(path, log.replace('R9 user_version=37', 'R9 user_version=38'));
  });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /03_v0\.3\.164_open\.txt: expected user_version=37/);
});

for (const [name, change, diagnostic] of [
  ['a repeated rollback step', (dir) => readFileSync(join(dir, '54_after_open.txt'), 'utf8'), /expected STEP=55/],
  ['a copied rollback observation with the scheduled header', (dir) =>
    readFileSync(join(dir, '54_after_open.txt'), 'utf8').replace(/^STEP=54 /, 'STEP=55 '), /duplicate rollback observation/],
  ['the wrong rollback fixture', (_, log) => log.replaceAll('w-v0.3.171.db', 'w-v0.3.165.db'), /expected STEP=55/],
  ['the wrong rollback build', (_, log) => log.replace(/^STEP=55 BUILD=after/, 'STEP=55 BUILD=v0.3.171'), /expected STEP=55/],
  ['the wrong rollback action', (_, log) => log.replace(/^(.+?) ACTION=open/, '$1 ACTION=report'), /expected STEP=55/],
]) {
  test(`the completion validator rejects ${name}`, () => {
    const run = validateWithEditedResults('rollback', dir => {
      const path = join(dir, '55_after_open.txt');
      const original = readFileSync(path, 'utf8');
      const edited = change(dir, original);
      assert.notEqual(edited, original);
      writeFileSync(path, edited);
    });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, diagnostic);
  });
}

for (const [name, change] of [
  ['a repeated cold sample ordinal', (samples) => samples.map(() => samples[0])],
  ['a cold sample from another build', (samples) => samples.map((line, i) =>
    i === 0 ? JSON.stringify({ ...JSON.parse(line), label: 'another-build' }) : line)],
  ['anonymous open results in a cold log', (samples) => samples.map(() => 'R9 OPEN_OK ms=1.0')],
]) {
  test(`the completion validator rejects ${name}`, () => {
    const run = validateWithEditedResults('first-open-cold', dir => {
      const path = join(dir, 'fo1.txt');
      const original = readFileSync(path, 'utf8');
      const samples = original.match(/^\{"r9":"first_open",.*$/gm);
      assert.equal(samples.length, 3);
      writeFileSync(path, original.replace(samples.join('\n'), change(samples).join('\n')));
    });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, /fo1\.txt: expected cold sample/);
  });
}

for (const [directory, file] of [
  ['recheck-v0.3.165', 'before_build.txt'],
  ['first-open-cold', 'probe_0165_build.txt'],
  ['rollback', 'probe_0165_build.txt'],
]) {
  test(`the completion validator rejects another tag's commit in ${directory}/${file}`, () => {
    const run = validateWithEditedResults(directory, dir => {
      const path = join(dir, file);
      const record = readFileSync(path, 'utf8');
      const other = readFileSync('docs/db-benchmarks-data/recheck-v0.3.171/before_build.txt', 'utf8')
        .match(/^BASE_COMMIT=(\w+)$/m)[1];
      const original = record.match(/^BASE_COMMIT=(\w+)$/m)[1];
      assert.notEqual(original, other);
      writeFileSync(path, record.replaceAll(original, other));
    });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, /published tag v0\.3\.165/);
  });
}

test('strict source checking requires a delta when pointed at an unrelated checkout', {
  skip: spawnSync('git', ['--version']).status !== 0 && 'needs git',
}, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-unrelated-'));
  try {
    const init = spawnSync('git', ['init', '-q', work], { encoding: 'utf8' });
    assert.equal(init.status, 0, init.stderr);
    const run = spawnSync('python3', ['-I', 'scripts/db-bench-compare.py', 'docs/db-benchmarks-data/baseline-f7961a0a',
      '--repo', work, '--check-src-tauri'], { encoding: 'utf8' });
    assert.notEqual(run.status, 0);
    assert.match(run.stderr, /--check-src-tauri requires --delta/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('the completion validator rejects a warm log copied into another slot for the same build', () => {
  const run = validateWithEditedResults('first-open-warm', dir => {
    const order = readFileSync(join(dir, 'schedule.txt'), 'utf8').match(/^ORDER=(.+)$/m)[1].split(' ');
    const next = order.indexOf(order[0], 1) + 1;
    assert.ok(next > 1);
    cpSync(join(dir, 'fo1.txt'), join(dir, `fo${next}.txt`));
  });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /fo\d+\.txt: expected RUN=FO\d+ SLOT=\d+ BUILD=/);
});

test('the completion validator rejects a schedule and logs missing a cold round', () => {
  const run = validateWithEditedResults('first-open-cold', cold => {
    const schedule = join(cold, 'schedule.txt');
    const short = readFileSync(schedule, 'utf8').replace(/^ORDER=(.*)$/m,
      (_, order) => `ORDER=${order.split(' ').slice(0, -3).join(' ')}`);
    writeFileSync(schedule, short);
    for (const slot of [16, 17, 18]) rmSync(join(cold, `fo${slot}.txt`));
  });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /incomplete or repeated first-open mode/);
});

test('the completion validator rejects a duplicate observation even with the scheduled header', () => {
  const run = validateWithEditedResults('first-open-warm', dir => {
    const order = readFileSync(join(dir, 'schedule.txt'), 'utf8').match(/^ORDER=(.+)$/m)[1].split(' ');
    const next = order.indexOf(order[0], 1) + 1;
    assert.ok(next > 1);
    const log = readFileSync(join(dir, 'fo1.txt'), 'utf8');
    writeFileSync(join(dir, `fo${next}.txt`), log.replace('RUN=FO1 SLOT=1', `RUN=FO${next} SLOT=${next}`));
  });
  assert.equal(run.status, 1, run.stdout);
  assert.match(run.stderr, /duplicate first-open observation/);
});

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
    assert.match(regenerated, /earlier form created by 0\.3\.156–0\.3\.171\./);
    assert.match(regenerated, /\| Forward from v0\.3\.171: benchmark fixture exported by v0\.3\.171 \|[^\n]+\| earlier \|/);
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
function replayWithFinal(edit, { withGit = false, historical = false } = {}) {
  const args = replayCommand(readFileSync(DOC, 'utf8'));
  const work = mkdtempSync(join(tmpdir(), 'db-bench-shipped-'));
  try {
    const delta = join(work, 'delta');
    cpSync(DELTA, delta, { recursive: true });
    const final = join(delta, historical ? 'historical-final.txt' : 'final.txt');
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

function field(name, historical = true) {
  return readFileSync(join(DELTA, historical ? 'historical-final.txt' : 'final.txt'), 'utf8').match(new RegExp(`^${name}=(.+)$`, 'm'))?.[1];
}

test('the InstaBox first-open and rollback probes must match the measured candidate tree', () => {
  const tree = field('TO_TREE', false);
  assert.ok(tree, 'expected the measured candidate tree');
  const run = replayWithFinal((text) => text.replace(`TO_TREE=${tree}`, `TO_TREE=${field('TO_TREE')}`));
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /the AFTER probe does not match the InstaBox candidate pin/);
});

test('the release archive requires the documented InstaBox host', () => {
  const run = replayWithFinal((text) => text.replace(/^HOST=.*$/m, 'HOST=local Mac'));
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /expected exact candidate Git hashes and the InstaBox host/);
});

test('the shipped pin refuses an upstream path on a measured path', { skip: !field('MEASURED_BASE') && 'no shipped pin' }, () => {
  const path = readFileSync(join(DELTA, 'historical-final.txt'), 'utf8').match(/^SHIPPED_PATH=(src-tauri\/.+)$/m)?.[1];
  assert.ok(path, 'expected a src-tauri SHIPPED_PATH');
  const run = replayWithFinal((text) => `${text}MEASURED_PATH=${path}\n`, { historical: true });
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
  const run = replayWithFinal((text) => text.replace(/^SHIPPED_PATH=.*\n/m, ''), { withGit: true, historical: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /SHIPPED_PATH= must list exactly the paths/);
});

test('the shipped subtree must differ from the measured one only by upstream files', {
  skip: !base ? 'no shipped pin' : !(hasObject(measured) && hasObject(shipped) && hasObject(`${end}^{commit}`)) && 'needs the pinned trees',
}, () => {
  const run = replayWithFinal((text) => text.replace(`SHIPPED_SUBTREE=${shipped}`, `SHIPPED_SUBTREE=${measured}`), { withGit: true, historical: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /differs from the measured one in paths besides/);
});

// A release tree rebased past the section 13 tree (final.txt's RELEASE_* fields) must be the tree sections 10 and 11
// re-measured, and must list every src-tauri file of its own that differs from the measured tree.
const releaseTree = field('RELEASE_TREE');
test('the first-open and rollback sections must pin the release tree\'s probe build', { skip: !releaseTree && 'no release tree' }, () => {
  const run = replayWithFinal((text) => text.replace(`RELEASE_TREE=${releaseTree}`, `RELEASE_TREE=${field('TO_TREE')}`), { historical: true });
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /the AFTER probe was built from tree .* not the release tree/);
});

test('the release tree must list its own src-tauri changes', {
  skip: !releaseTree ? 'no release tree' : !(hasObject(measured) && hasObject(shipped) && hasObject(`${end}^{commit}`) && hasObject(`${base}^{commit}`)) && 'needs the pinned trees',
}, () => {
  const run = replayWithFinal((text) => text.replace(/^RELEASE_CHANGED=.*\n/m, ''), { withGit: true, historical: true });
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
    const run = spawnSync('python3', ['-I', '-B', '-c', script, work, blob], { encoding: 'utf8', env });
    assert.equal(run.status, 0, run.stderr);
    assert.equal(run.stdout.trim(), 'True False False');
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
