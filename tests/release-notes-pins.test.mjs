import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const DOC = 'docs/db-benchmarks.md';
const version = '0.3.172';
const doc = readFileSync(DOC, 'utf8');
const record = readFileSync('docs/db-benchmarks-data/delta-d15b6726/final.txt', 'utf8');
const field = (name) => record.match(new RegExp(`^${name}=(.+)$`, 'm'))?.[1];
const pin = doc.match(/\*\*Candidate pin for v([\d.]+)\.\*\* The local release commit must reproduce src-tauri subtree `([0-9a-f]{40})` \(`git rev-parse HEAD:src-tauri`\)/);

test('the database benchmark report pins the measured source and host', () => {
  assert.ok(pin, `${DOC} must state its release pin`);
  assert.equal(pin[1], version);
  assert.equal(pin[2], field('TO_SUBTREE'));
  assert.equal(doc.match(/\*\*Candidate pin for v/g)?.length, 1);
  const historical = readFileSync('docs/db-benchmarks-data/delta-d15b6726/historical-final.txt', 'utf8');
  const tree = historical.match(/^TO_TREE=(.+)$/m)[1];
  const subtree = historical.match(/^TO_SUBTREE=(.+)$/m)[1];
  assert.ok(doc.includes(`**Historical probe tree after this check.** Git tree \`${tree}\` has src-tauri subtree \`${subtree}\``));
  for (const key of ['AFTER_COMMIT', 'TO_TREE', 'MEASURED_BASE', 'HOST']) {
    assert.ok(field(key) && doc.includes(field(key)), `${DOC} must include the measured ${key}`);
  }
  assert.match(doc, /Release evidence from InstaBox/);
});

