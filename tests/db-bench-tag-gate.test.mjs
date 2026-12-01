import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import test from 'node:test';

// `scripts/db-bench-compare.py --check-upstream-tag TAG` must refuse a missing tag, a tag that changes src-tauri on a
// measured path since the measured base, and a tag the release does not contain. The fake tags live in a throwaway
// clone that borrows this repository's objects (`git clone --shared`), so the real repository gains no tags.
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
// A shallow clone (CI's default checkout) lacks the measured base: skip rather than fail.
const hasBase = !gitMissing && Boolean(base)
  && spawnSync('git', ['cat-file', '-e', `${base}^{commit}`], { encoding: 'utf8', env }).status === 0;
const skip = gitMissing ? 'needs git' : !hasBase && `needs the measured base ${base?.slice(0, 8)} (a full clone)`;

const gate = (repo, tag) => spawnSync('python3', ['-I', 'scripts/db-bench-compare.py', '--check-upstream-tag', tag,
  '--repo', repo, '--delta', DELTA], { encoding: 'utf8', env, timeout: 60_000 });

test('the tag gate refuses a missing upstream tag', { skip }, () => {
  const run = gate(resolve('.'), 'v0.0.0-tag-gate-missing');
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /tag v0\.0\.0-tag-gate-missing does not exist here/);
});

test('the tag gate checks a fake tag against the measured base, the measured paths and HEAD', { skip }, () => {
  const work = mkdtempSync(join(tmpdir(), 'db-bench-tag-gate-'));
  try {
    const clone = join(work, 'clone');
    assert.equal(spawnSync('git', ['clone', '-q', '--shared', '--no-checkout', resolve('.'), clone], { env }).status, 0);
    // The release under test is this checkout's HEAD, whatever the clone's default branch is.
    git(clone, 'update-ref', 'refs/heads/tag-gate-head', git(resolve('.'), 'rev-parse', 'HEAD'));
    git(clone, 'symbolic-ref', 'HEAD', 'refs/heads/tag-gate-head');
    // A commit on the measured base adding one src-tauri file, built from a temporary index.
    const commitWith = (path) => {
      const index = { ...env, GIT_INDEX_FILE: join(work, 'index') };
      const run = (...args) => {
        const done = spawnSync('git', ['-C', clone, ...args], { encoding: 'utf8', env: index, input: 'fake\n' });
        assert.equal(done.status, 0, done.stderr);
        return done.stdout.trim();
      };
      run('read-tree', base);
      const blob = run('hash-object', '-w', '--stdin');
      run('update-index', '--add', '--cacheinfo', `100644,${blob},${path}`);
      return run('commit-tree', run('write-tree'), '-p', base, '-m', `fake upstream change to ${path}`);
    };
    git(clone, 'tag', 'v9.9.9-at-base', base);
    git(clone, 'tag', 'v9.9.9-measured', commitWith('src-tauri/src/storage/tag_gate_fake.rs'));
    git(clone, 'tag', 'v9.9.9-off-path', commitWith('src-tauri/icons/tag-gate-fake.txt'));

    const atBase = gate(clone, 'v9.9.9-at-base');
    assert.equal(atBase.status, 0, atBase.stderr);
    assert.match(atBase.stdout, /has the same src-tauri as the measured base .* and it is an ancestor of HEAD/);

    const measured = gate(clone, 'v9.9.9-measured');
    assert.notEqual(measured.status, 0);
    assert.match(measured.stderr, /changes src-tauri on a measured path .*tag_gate_fake\.rs \(src-tauri\/src\/storage\)/);

    // Off the measured paths the src-tauri check passes, and only the missing ancestry fails.
    const offPath = gate(clone, 'v9.9.9-off-path');
    assert.notEqual(offPath.status, 0);
    assert.match(offPath.stderr, /only off the measured paths: src-tauri\/icons\/tag-gate-fake\.txt; but v9\.9\.9-off-path is not an ancestor of HEAD/);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
