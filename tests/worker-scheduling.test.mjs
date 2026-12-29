import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { workerQueueReason } from '../src/worker-scheduling.ts';

const memory = 'Waiting for memory';
const worker = (id, changes = {}) => ({ id, name: id, status: 'queued', dependsOn: [], files: [`src/${id}.ts`], readOnly: false, ...changes });

test('a queued worker held only by memory says so, whether it edits files or only reads', () => {
  for (const readOnly of [false, true]) {
    const held = worker('held', { queueReason: memory, readOnly });
    assert.equal(workerQueueReason(held, [worker('other', { status: 'running' }), held], 4), memory);
  }
});

test('anything else that blocks the worker is shown before memory', () => {
  const held = worker('held', { queueReason: memory }), running = worker('writer', { status: 'running', files: ['src/held.ts'] });
  assert.equal(workerQueueReason({ ...held, dependsOn: ['writer'] }, [running, held], 4), 'Waiting for a dependency');
  assert.equal(workerQueueReason(held, [running, held], 1), 'Waiting for an available worker slot');
  assert.equal(workerQueueReason(held, [running, held], 4), 'Waiting for writer to finish editing shared files');
});

test('other saved reasons and workers that are not queued never show a stale reason', () => {
  assert.equal(workerQueueReason(worker('a', { queueReason: 'Waiting for a dependency' }), [], 4), undefined);
  assert.equal(workerQueueReason(worker('a', { queueReason: null }), [], 4), undefined);
  assert.equal(workerQueueReason(worker('a', { queueReason: memory, status: 'running' }), [], 4), undefined);
});

test('the text matches the one the native scheduler saves', () => {
  assert.ok(readFileSync(new URL('../src-tauri/src/architect/memory_gate.rs', import.meta.url), 'utf8').includes(`WAITING: &str = "${memory}"`));
});
