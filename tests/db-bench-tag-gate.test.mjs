import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';

// `scripts/db-bench-compare.py --check-upstream-tag TAG` must refuse a missing tag, a tag that changes src-tauri on a
// measured path since the measured base, and a tag the release does not contain. The synthetic repository
// exercises these cases even in a shallow checkout.
const DELTA = resolve('docs/db-benchmarks-data/delta-d15b6726');
const final = readFileSync(join(DELTA, 'final.txt'), 'utf8');
const fieldOf = (name) => final.match(new RegExp(`^${name}=(.+)$`, 'm'))?.[1];
const base = fieldOf('MEASURED_BASE') ?? fieldOf('UPSTREAM')?.split('..')[1];
const env = {
  ...process.env, GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1',
  GIT_AUTHOR_NAME: 'tag gate test', GIT_AUTHOR_EMAIL: 'tag-gate@example.invalid',
  GIT_COMMITTER_NAME: 'tag gate test', GIT_COMMITTER_EMAIL: 'tag-gate@example.invalid',
};
const git = (repo, ...args) => {
  const run = spawnSync('git', ['-C', repo, ...args], { encoding: 'utf8', env });
  assert.equal(run.status, 0, `git ${args.join(' ')} failed:\n${run.stderr}`);
  return run.stdout.trim();
};
const gitMissing = spawnSync('git', ['--version']).status !== 0;
const hasCommit = (ref) => !gitMissing && Boolean(ref)
  && spawnSync('git', ['cat-file', '-e', `${ref}^{commit}`], { encoding: 'utf8', env }).status === 0;
const skip = gitMissing && 'needs git';

const gate = (repo, tag, delta = DELTA) => spawnSync('python3', ['-I', 'scripts/db-bench-compare.py',
  '--check-upstream-tag', ...(tag ? [tag] : []), '--repo', repo, '--delta', delta],
{ encoding: 'utf8', env, timeout: 60_000 });

test('the release tag gate uses v0.3.171 by default', {
  skip: !(hasCommit(base) && hasCommit('refs/tags/v0.3.171')) && 'needs the archived base and v0.3.171 (a full clone)',
}, () => {
  const run = gate(resolve('.'));
  if (fieldOf('REPIN_PENDING')) {
    assert.equal(run.status, 1);
    assert.match(run.stderr, /v0\.3\.171 .*changes src-tauri on a measured path.*pending InstaBox re-pin/);
  } else {
    assert.equal(run.status, 0, run.stderr);
    assert.match(run.stdout, /v0\.3\.171 .* is an ancestor of HEAD/);
  }
});

test('the tag gate refuses a missing upstream tag', { skip }, () => {
  const run = gate(resolve('.'), 'v0.0.0-tag-gate-missing');
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /tag v0\.0\.0-tag-gate-missing does not exist here/);
});

test('the tag gate refuses a rename from a measured file to an unlisted file', { skip }, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-tag-rename-'));
  try {
    git(work, 'init', '-q');
    git(work, 'config', 'diff.renames', 'true');
    mkdirSync(join(work, 'src-tauri/src'), { recursive: true });
    const source = 'src-tauri/src/storage.rs';
    writeFileSync(join(work, source), 'measured source\n');
    git(work, 'add', source);
    git(work, 'commit', '-qm', 'measured base');
    const delta = join(work, 'delta');
    mkdirSync(delta);
    writeFileSync(join(delta, 'delta.txt'), '');
    writeFileSync(join(delta, 'final.txt'), `MEASURED_PATH=${source}\nMEASURED_BASE=${git(work, 'rev-parse', 'HEAD')}\n`);
    git(work, 'mv', source, 'src-tauri/src/unlisted.rs');
    git(work, 'commit', '-qm', 'rename measured file');
    git(work, 'tag', 'renamed');

    const run = gate(work, 'renamed', delta);
    assert.equal(run.status, 1, run.stdout);
    assert.match(run.stderr, /changes src-tauri on a measured path .*src-tauri\/src\/storage\.rs/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('the tag gate checks a fake tag against the measured base, the measured paths and HEAD', { skip }, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-tag-gate-'));
  try {
    git(work, 'init', '-q');
    git(work, 'commit', '-q', '--allow-empty', '-m', 'fake measured base');
    const base = git(work, 'rev-parse', 'HEAD');
    const delta = join(work, 'delta');
    cpSync(DELTA, delta, { recursive: true });
    writeFileSync(join(delta, 'final.txt'), `${final.replace(/^MEASURED_BASE=.*\n/gm, '')}MEASURED_BASE=${base}\n`);
    // A commit on the measured base adding one src-tauri file, built from a temporary index.
    const commitWith = (path) => {
      const index = { ...env, GIT_INDEX_FILE: join(work, 'index') };
      const run = (...args) => {
        const done = spawnSync('git', ['-C', work, ...args], { encoding: 'utf8', env: index, input: 'fake\n' });
        assert.equal(done.status, 0, done.stderr);
        return done.stdout.trim();
      };
      run('read-tree', base);
      const blob = run('hash-object', '-w', '--stdin');
      run('update-index', '--add', '--cacheinfo', `100644,${blob},${path}`);
      return run('commit-tree', run('write-tree'), '-p', base, '-m', `fake upstream change to ${path}`);
    };
    git(work, 'tag', 'v9.9.9-at-base', base);
    git(work, 'tag', 'v9.9.9-measured', commitWith('src-tauri/src/storage/tag_gate_fake.rs'));
    const offPathCommit = commitWith('src-tauri/icons/tag-gate-fake.txt');
    git(work, 'tag', 'v9.9.9-off-path', offPathCommit);

    const atBase = gate(work, 'v9.9.9-at-base', delta);
    assert.equal(atBase.status, 0, atBase.stderr);
    assert.match(atBase.stdout, /has the same src-tauri as the measured base .* and it is an ancestor of HEAD/);

    const measured = gate(work, 'v9.9.9-measured', delta);
    assert.notEqual(measured.status, 0);
    assert.match(measured.stderr, /changes src-tauri on a measured path .*tag_gate_fake\.rs \(src-tauri\/src\/storage\)/);

    // Off the measured paths the src-tauri check passes, and only the missing ancestry fails.
    const offPath = gate(work, 'v9.9.9-off-path', delta);
    assert.notEqual(offPath.status, 0);
    assert.match(offPath.stderr, /only off the measured paths: src-tauri\/icons\/tag-gate-fake\.txt; but v9\.9\.9-off-path is not an ancestor of HEAD/);

    git(work, 'update-ref', 'HEAD', offPathCommit);
    const includedOffPath = gate(work, 'v9.9.9-off-path', delta);
    assert.equal(includedOffPath.status, 0, includedOffPath.stderr);
    assert.match(includedOffPath.stdout, /only off the measured paths: src-tauri\/icons\/tag-gate-fake\.txt, and it is an ancestor of HEAD/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
