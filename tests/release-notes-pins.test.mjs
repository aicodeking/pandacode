import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('the native release version has matching release notes', () => {
  const { version } = JSON.parse(readFileSync('package.json', 'utf8'));
  const native = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
  assert.equal(native.version, version);
  assert.match(readFileSync(`releases/${version}.md`, 'utf8'), /^# \S/);
});

test('the historical benchmark report cites its archived native subtree', () => {
  const archive = readFileSync('docs/db-benchmarks-data/delta-d15b6726/final.txt', 'utf8');
  const subtree = archive.match(/^TO_SUBTREE=([0-9a-f]{40})$/m)[1];
  const report = readFileSync('docs/db-benchmarks.md', 'utf8');
  assert.ok(report.includes(`src-tauri subtree \`${subtree}\``));
});
