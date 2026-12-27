import test from 'node:test';
import { spawnSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// release-smoke.yml is ci.yml's darwin-aarch64 real-audio smoke without the codegen-units override,
// warmed from that row's rust-cache entry. These checks keep the two workflows in step.
const WORKFLOWS = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '.github', 'workflows');
const ci = readFileSync(join(WORKFLOWS, 'ci.yml'), 'utf8');
const smoke = readFileSync(join(WORKFLOWS, 'release-smoke.yml'), 'utf8');
const OVERRIDE = '--config profile.release.package.pandacode.codegen-units=16';

const smokeCommands = (text) =>
  text.split('\n').map((line) => line.trim()).filter((line) => line.startsWith('cargo test ') && line.includes('real_audio'));

test('release-smoke.yml runs ci.yml\'s smoke command minus the override', () => {
  const [shipped, ...extra] = smokeCommands(smoke);
  assert.ok(shipped, 'no real-audio cargo test in release-smoke.yml');
  assert.deepEqual(extra, [], 'release-smoke.yml has more than one real-audio cargo test');
  const platforms = smokeCommands(ci).filter((line) => line.includes('$CGU_OVERRIDE'));
  assert.equal(platforms.length, 1, 'ci.yml has no single smoke command using $CGU_OVERRIDE');
  assert.equal(platforms[0].replace(' $CGU_OVERRIDE', ''), shipped);
  // The Linux x64 job runs the same shipped-profile command.
  assert.ok(smokeCommands(ci).includes(shipped), 'ci.yml has no shipped-profile smoke matching release-smoke.yml');
});

test('release-smoke.yml never overrides the release profile', () => {
  const code = smoke.replace(/^\s*#.*$/gm, '');
  assert.ok(!code.includes('--config'), 'release-smoke.yml passes --config');
  assert.ok(!code.includes('codegen-units'), 'release-smoke.yml sets codegen-units');
});

test('ci.yml applies the codegen-units override only on darwin-aarch64 and linux-aarch64', () => {
  const uses = ci.split('\n').filter((line) => line.includes('codegen-units=') && !line.trim().startsWith('#'));
  assert.equal(uses.length, 1, `codegen-units override outside CGU_OVERRIDE: ${uses.join(' | ')}`);
  assert.equal(uses[0].trim(), `CGU_OVERRIDE: \${{ (matrix.target == 'darwin-aarch64' || matrix.target == 'linux-aarch64') && '${OVERRIDE}' || '' }}`);
  assert.ok(!/--config/.test(ci.replace(/^\s*#.*$/gm, '').replace(uses[0], '')), 'ci.yml passes another --config');
});

test('release-smoke.yml restores the rust-platforms cache read-only', () => {
  assert.match(ci, /^ {2}rust-platforms:$/m, 'ci.yml has no rust-platforms job');
  assert.ok(!ci.includes('shared-key:'), 'ci.yml sets a rust-cache shared-key, so rust-platforms is no longer the key');
  assert.match(smoke, /^\s+shared-key: rust-platforms$/m);
  assert.match(smoke, /^\s+save-if: false$/m);
});

const guide = readFileSync(join(WORKFLOWS, '../../docs/releasing.md'), 'utf8').replaceAll('\r\n', '\n');
const sha = 'a'.repeat(40);
const snippet = guide.split('```sh\n').find(block => block.includes('gh workflow run release-smoke.yml'))
  .split('```')[0].replace('<full 40-character commit to tag>', sha);

for (const shell of ['bash', 'zsh']) {
  const missing = spawnSync(shell, ['--version']).error?.code === 'ENOENT';
  const hasJq = spawnSync(shell, ['-f', '-c', 'command -v jq']).status === 0;
  for (const outcome of ['success', 'failure', 'missing', 'different SHA']) {
    const differentSha = outcome === 'different SHA';
    const noMatch = outcome === 'missing' || differentSha;
    test(`release smoke example in ${shell}: ${outcome}`, { skip: missing || (differentSha && !hasJq) }, () => {
      const script = `
        jq_path=$(command -v jq)
        PATH=/nonexistent
        git() { echo "git $*"; }
        sleep() { :; }
        gh() {
          echo "gh $*" >&2
          case "$1 $2" in
            "workflow run") return 0 ;;
            "run list")
              if [ "${outcome}" = "different SHA" ]; then
                while [ "$#" -gt 0 ] && [ "$1" != --jq ]; do shift; done
                echo '[{"databaseId":42,"headSha":"${'b'.repeat(40)}"}]' | "$jq_path" -r "$2"
              elif [ "${outcome}" != missing ]; then
                echo 42
              fi ;;
            "run watch") [ "${outcome}" = success ] ;;
            *) return 2 ;;
          esac
        }
        ${snippet}
        echo "returned $?"
      `;
      const run = spawnSync(shell, ['-f', '-c', script], { encoding: 'utf8' });
      assert.equal(run.status, 0, run.stderr || run.error?.message);
      const branch = `release-smoke-${sha}`;
      assert.deepEqual(run.stdout.trim().split('\n'), [
        `git push origin ${sha}:refs/heads/${branch}`,
        ...(noMatch ? [] : [`git push origin --delete ${branch}`]),
        `returned ${outcome === 'success' ? 0 : 1}`,
      ]);
      assert.ok(run.stderr.includes(`.headSha == "${sha}"`));
      if (differentSha) {
        assert.ok(run.stderr.includes(`no release-smoke run for ${sha} yet`), run.stderr);
        assert.ok(!run.stderr.includes('gh run watch '));
      }
      assert.equal(run.stderr.includes('gh run watch 42 --exit-status'), !noMatch);
    });
  }
}
