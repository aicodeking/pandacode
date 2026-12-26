import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { releaseCreateProblems, skipCiProblems, workflowProblems } from './workflow-guards.mjs';

const WORKFLOWS = fileURLToPath(new URL('../../.github/workflows/', import.meta.url));

test('repository workflows keep non-desktop releases off latest and never push [skip ci] to main', () => {
  assert.deepEqual(workflowProblems(WORKFLOWS), []);
});

test('non-desktop gh release create must pass --latest=false, including on continuation lines', () => {
  const good = 'run: |\n  gh release create "ios-v$V" a.ipa \\\n    --latest=false --title x\n';
  assert.deepEqual(releaseCreateProblems('mobile.yml', good), []);
  for (const bad of [
    'run: gh release create "ios-v$V" a.ipa --title x\n',
    'run: |\n  gh release create "ios-v$V" a.ipa \\\n    --title x\n  echo --latest=false\n',
    'run: gh release create v1 --latest\n',
    'run: gh release create v1 --latest=falsey\n',
  ]) assert.equal(releaseCreateProblems('mobile.yml', bad).length, 1, bad);
  assert.deepEqual(releaseCreateProblems('mobile.yml', '# gh release create v1\n'), []);
  assert.deepEqual(releaseCreateProblems('release.yml', 'run: gh release create v1 assets/*\n'), []);
});

test('flags [skip ci] commits pushed to main but allows PR branches', () => {
  for (const bad of [
    'run: |\n  git commit -m "chore: bump [skip ci]"\n  git push\n',
    'run: |\n  git commit -m "x [ci skip]"\n  git push origin main\n',
    'run: |\n  git commit -m "x [skip ci]"\n  git push origin HEAD:refs/heads/main\n',
    'run: |\n  git commit -m "x [skip ci]"\n  git push --force origin "HEAD:main"\n',
  ]) assert.equal(skipCiProblems('w.yml', bad).length, 1, bad);
  for (const good of [
    'run: |\n  git commit -m "x [skip ci]"\n  git push --force origin "HEAD:refs/heads/appstore-source/1"\n',
    'run: |\n  git commit -m "chore: refresh"\n  git push origin main\n',
    'run: |\n  git commit -m "x [skip ci]"\n  git push origin HEAD:refs/heads/main-backup\n',
  ]) assert.deepEqual(skipCiProblems('w.yml', good), [], good);
});

test('release.yml publishes on a tag push or a checked publish, and otherwise only builds', () => {
  const release = readFileSync(`${WORKFLOWS}release.yml`, 'utf8');
  assert.match(release, /^on:\n {2}push:\n {4}tags: \['v\*'\]\n {2}workflow_dispatch:/m, 'only tags are pushed here');
  const condition = start => new RegExp(`${start}[\\s\\S]*?\\n +if: (.+)`).exec(release)[1];
  const runs = (start, event, ref, publish) =>
    Function('github', 'inputs', `return Boolean(${condition(start)})`)({ event_name: event, ref_type: ref }, { publish });
  const gate = 'Require a green CI run', preflight = '\n {2}verify_preflight:', publish = '\n {2}publish:', npm = '\n {2}npm:';
  for (const [event, ref, checked, publishes, publishesNpm] of [
    ['push', 'tag', undefined, true, true],
    ['workflow_dispatch', 'tag', false, false, false],
    ['workflow_dispatch', 'tag', true, true, true],
    ['workflow_dispatch', 'branch', false, false, false],
    ['workflow_dispatch', 'branch', true, true, false],
  ]) {
    const run = [event, ref, checked];
    assert.deepEqual([gate, preflight, publish, npm].map(start => runs(start, ...run)), [publishes, !publishes, publishes, publishesNpm], String(run));
  }
  assert.match(readFileSync(`${WORKFLOWS}mobile-release.yml`, 'utf8'), /\n {2}publish:\n {4}needs: ipa\n {4}if: github\.event_name == 'push' \|\| inputs\.publish\n/);
});
