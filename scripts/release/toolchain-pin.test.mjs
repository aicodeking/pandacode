import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const RELEASING = join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'docs', 'releasing.md');
const WORKFLOWS = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '.github', 'workflows');
const ACTION = 'dtolnay/rust-toolchain@';

// Every `uses: dtolnay/rust-toolchain@<ref>` step with the `toolchain:` from its own `with:` block.
function toolchainSteps(file, text) {
  const lines = text.split('\n');
  const steps = [];
  lines.forEach((line, index) => {
    const match = line.match(/^(\s*)(?:-\s+)?uses:\s*dtolnay\/rust-toolchain@(\S+)/);
    if (!match) return;
    const indent = line.search(/\S/);
    let toolchain = null;
    for (const next of lines.slice(index + 1)) {
      if (!next.trim() || next.trim().startsWith('#')) continue;
      if (next.search(/\S/) <= indent) break;
      const value = next.match(/^\s*toolchain:\s*['"]?([^'"\s#]+)/);
      if (value) toolchain = value[1];
    }
    steps.push({ where: `${file}:${index + 1}`, ref: match[2], toolchain });
  });
  return steps;
}

const steps = readdirSync(WORKFLOWS)
  .filter((file) => /\.ya?ml$/.test(file))
  .flatMap((file) => toolchainSteps(file, readFileSync(join(WORKFLOWS, file), 'utf8')));

test('ci.yml installs Rust through the pinned toolchain action', () => {
  assert.ok(steps.some((step) => step.where.startsWith('ci.yml:')), `no ${ACTION} step in ci.yml`);
});

test('every Rust toolchain step pins an explicit toolchain', () => {
  const floating = steps.filter((step) => !step.toolchain || step.toolchain === 'stable');
  assert.deepEqual(floating.map((step) => step.where), [], 'steps without a pinned `toolchain:`');
});

test('every workflow pins the same Rust toolchain on the same action commit', () => {
  const versions = new Set(steps.map((step) => step.toolchain));
  const refs = new Set(steps.map((step) => step.ref));
  assert.equal(versions.size, 1, `toolchains differ: ${steps.map((s) => `${s.where}=${s.toolchain}`).join(', ')}`);
  assert.equal(refs.size, 1, `action refs differ: ${steps.map((s) => `${s.where}=${s.ref}`).join(', ')}`);
});

test('docs/releasing.md names the pinned Rust toolchain', () => {
  const [version] = new Set(steps.map((step) => step.toolchain));
  assert.ok(readFileSync(RELEASING, 'utf8').includes(`\`${version}\``), `docs/releasing.md does not mention Rust \`${version}\``);
});
