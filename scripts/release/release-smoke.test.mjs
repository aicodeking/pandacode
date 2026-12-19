import test from 'node:test';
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
