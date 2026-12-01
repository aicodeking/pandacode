import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

test('the native release version has matching release notes', () => {
  const { version } = JSON.parse(readFileSync('package.json', 'utf8'));
  const native = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
  assert.equal(native.version, version);
  assert.match(readFileSync(`releases/${version}.md`, 'utf8'), /^# \S/);
});
