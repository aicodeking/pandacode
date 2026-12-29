import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { releaseCreateProblems, skipCiProblems, workflowProblems } from './workflow-guards.mjs';

const WORKFLOWS = fileURLToPath(new URL('../../.github/workflows/', import.meta.url));

// GitHub runs a step without `shell:` as `bash -e`. Node's stdin pipe is a socket, which bash takes for a
// remote login: it then reads ~/.bashrc, and the macOS runner's prints an error. Without stdin it does not.
// The noisy .bashrc here fails these tests on every machine if that comes back.
const home = mkdtempSync(join(tmpdir(), 'workflow-guards-'));
writeFileSync(join(home, '.bashrc'), 'echo "bashrc was read" >&2\n');
test.after(() => rmSync(home, { recursive: true, force: true }));
const runStep = (script, env) => spawnSync('bash', ['-e', '-c', script], {
  encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], env: { PATH: process.env.PATH, HOME: home, ...env },
});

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
  const gate = 'Require green CI, smoke and dry runs', preflight = '\n {2}verify_preflight:', publish = '\n {2}publish:', npm = '\n {2}npm:';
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

// The gate only ever runs on ubuntu-latest; Windows has no dependable bash and jq to run it with.
test('the release gate needs green CI, a green smoke and a complete dry run of the same commit', { skip: process.platform === 'win32' }, () => {
  const release = readFileSync(`${WORKFLOWS}release.yml`, 'utf8');
  const script = /- name: Require green CI, smoke and dry runs[\s\S]*?\n {8}run: \|\n([\s\S]*?)\n {6}- uses:/.exec(release)[1].replace(/^ {10}/gm, '');
  // Answers from the environment; "fail" makes that call fail.
  const gh = `gh() {
    echo "gh $*" >&2
    case "$*" in
      *ci.yml*) answer=$CI ;; *release-smoke.yml*) answer=$SMOKE ;; *release.yml*) answer=$DRY ;;
      "api repos/o/r/actions/runs/"*) answer=$JOBS ;; *) answer=fail ;;
    esac
    [ "$answer" != fail ] || return 1
    if [[ "$*" =~ --limit[[:space:]]+([0-9]+) && "$answer" == "["* ]]; then
      jq -c ".[:\${BASH_REMATCH[1]}]" <<<"$answer"
    else
      printf '%s' "$answer"
    fi
  }\n`;
  const run = (conclusion, databaseId = 1, status = 'completed') => ({ databaseId, status, conclusion, event: 'x', url: `https://run/${databaseId}` });
  const jobs = conclusion => ({ jobs: [{ name: 'publish', conclusion: 'skipped' }, { name: 'verify_preflight', conclusion }] });
  const gate = overrides => {
    const answers = { CI: [run('success')], SMOKE: [run('success', 2)], DRY: [run('success', 3)], JOBS: jobs('success'), ...overrides };
    const env = Object.fromEntries(Object.entries(answers).map(([key, value]) => [key, typeof value === 'string' ? value : JSON.stringify(value)]));
    const result = runStep(gh + script, { GITHUB_REPOSITORY: 'o/r', GITHUB_SHA: 'abc', GITHUB_RUN_ID: '99', ...env });
    return { ...result, errors: result.stdout.split('\n').filter(line => line.startsWith('::error::')) };
  };

  const passed = gate({});
  assert.equal(passed.status, 0, passed.stdout + passed.stderr);
  const calls = passed.stderr.split('\n').filter(line => line.startsWith('gh run list'));
  assert.equal(calls.length, 3);
  assert.ok(calls.every(call => call.includes('--commit abc ')));
  assert.match(calls[0], /--event push --branch main/);
  assert.doesNotMatch(calls[1] + calls[2], /--branch/, 'smoke and dry runs come from scratch branches');
  assert.match(calls[2], /--event workflow_dispatch/);
  assert.equal(gate({ SMOKE: [run('failure', 4), run('success', 2)] }).status, 0, 'an earlier success of the same commit counts');
  const newer = Array.from({ length: 100 }, (_, i) => run('failure', 200 - i));
  assert.equal(gate({ SMOKE: [...newer, run('success', 2)], DRY: [...newer, run('success', 3)] }).status, 0, 'successes beyond the first page count');
  assert.equal(gate({ DRY: [run('', 99, 'in_progress'), run('success', 3)] }).status, 0, 'the publishing run ignores itself');

  for (const [name, overrides, message] of [
    ['CI missing', { CI: [] }, /No CI run from a push to main/],
    ['CI failed', { CI: [run('failure')] }, /CI for abc concluded 'failure'/],
    ['CI pending', { CI: [run('', 1, 'in_progress')] }, /CI for abc is still in_progress/],
    ['CI lookup', { CI: 'fail' }, /The CI lookup for abc failed/],
    ['smoke missing', { SMOKE: [] }, /No successful release-smoke\.yml run for abc \(none found\)/],
    ['smoke failed', { SMOKE: [run('failure', 2)] }, /release-smoke\.yml run for abc \(the newest concluded failure, https:\/\/run\/2\)/],
    ['smoke pending', { SMOKE: [run('', 2, 'queued')] }, /the newest is still queued/],
    ['smoke lookup', { SMOKE: 'fail' }, /The release smoke lookup for abc failed/],
    ['smoke lookup empty', { SMOKE: '' }, /The release smoke lookup for abc failed/],
    ['dry run missing', { DRY: [] }, /No complete dry run of release\.yml for abc.*\(none found\)/],
    ['dry run failed', { DRY: [run('failure', 3)] }, /No complete dry run.*the newest concluded failure/],
    ['dry run is this run', { DRY: [run('success', 99)] }, /No complete dry run.*\(none found\)/],
    ['verify_preflight skipped', { JOBS: jobs('skipped') }, /No complete dry run/],
    ['dry run lookup', { DRY: '{"message":"x"}' }, /The dry run lookup for abc failed: gh did not return a list of runs/],
    ['jobs lookup', { JOBS: 'fail' }, /The dry run lookup for abc failed: gh did not return a list of jobs/],
    ['jobs lookup malformed', { JOBS: '{}' }, /did not return a list of jobs/],
  ]) {
    const refused = gate(overrides);
    assert.equal(refused.status, 1, name + refused.stdout + refused.stderr);
    assert.equal(refused.errors.length, 1, name + refused.stdout);
    assert.match(refused.errors[0], message, name);
  }
});

test('desktop releases only create a missing tag on a branch run', { skip: process.platform === 'win32' }, () => {
  const publish = readFileSync(`${WORKFLOWS}release.yml`, 'utf8')
    .split('      - name: Create GitHub Release\n        run: |\n')[1].split('\n  npm:')[0].replace(/^ {10}/gm, '');
  const mocks = `ls() { :; }
  git() {
    [[ "$*" == "ls-remote --tags origin refs/tags/v1 refs/tags/v1^{}" ]] || exit 2
    printf '%s' "$REFS"
  }
  gh() { echo "gh $*" >&2; }\n`;
  const run = (type, refs) => runStep(mocks + publish, { VERSION: '1', GITHUB_SHA: 'built', GITHUB_REF_TYPE: type, REFS: refs });
  const tag = 'refs/tags/v1';
  for (const [type, refs] of [['branch', ''], ['tag', `built\t${tag}`], ['tag', `object\t${tag}\nbuilt\t${tag}^{}`]]) {
    const created = run(type, refs);
    assert.equal(created.status, 0, created.stdout + created.stderr);
    assert.match(created.stderr, /^gh release create v1 .* --target built/);
  }
  for (const [type, refs] of [['tag', ''], ['branch', `other\t${tag}`], ['tag', `object\t${tag}\nother\t${tag}^{}`]]) {
    const refused = run(type, refs);
    assert.equal(refused.status, 1, refused.stdout + refused.stderr);
    assert.match(refused.stdout, /^::error::/);
    assert.doesNotMatch(refused.stderr, /^gh /m);
  }
});

test('mobile-release.yml names the repository for gh outside the checkout', () => {
  assert.match(readFileSync(`${WORKFLOWS}mobile-release.yml`, 'utf8').split('\n  publish:\n')[1], /\n {4}env:\n[\s\S]*? {6}GH_REPO: \$\{\{ github\.repository \}\}\n[\s\S]*?\n {4}steps:/);
});

test('mobile releases create and replace assets only at the built commit', { skip: process.platform === 'win32' }, () => {
  const publish = readFileSync(`${WORKFLOWS}mobile-release.yml`, 'utf8').split('\n  publish:\n')[1]
    .split('      - name: Publish the release\n        run: |\n')[1].split('\n      - name:')[0]
    .replace(/^ {10}/gm, '').replace(/^cd .*?\ncat .*?\nEOF$/ms, '');
  const mocks = `git() {
    [[ "$*" == "ls-remote --tags origin refs/tags/ios-v1 refs/tags/ios-v1^{}" ]] || exit 2
    printf '%s' "$REFS"
  }
  gh() {
    if [[ "$2" == view ]]; then [[ "$EXISTS" == yes ]]; else echo "$*"; fi
  }\n`;
  const run = (refs, exists) => runStep(mocks + publish, { VERSION: '1', GITHUB_SHA: 'built', REFS: refs, EXISTS: exists });
  const tag = 'refs/tags/ios-v1';
  assert.match(run('', 'no').stdout, /^release create ios-v1 .* --target built /);
  for (const refs of [`built\t${tag}`, `object\t${tag}\nbuilt\t${tag}^{}`]) {
    assert.match(run(refs, 'yes').stdout, /^release upload ios-v1 .* --clobber/);
  }
  for (const [refs, exists] of [['', 'yes'], [`other\t${tag}`, 'yes'], [`other\t${tag}`, 'no'], [`object\t${tag}\nother\t${tag}^{}`, 'yes']]) {
    const refused = run(refs, exists);
    assert.equal(refused.status, 1, refused.stderr);
    assert.match(refused.stdout, /^::error::/);
    assert.doesNotMatch(refused.stdout, /release (create|upload)/);
  }
});
