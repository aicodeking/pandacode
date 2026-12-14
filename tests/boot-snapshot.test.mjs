import test from 'node:test';
import assert from 'node:assert/strict';
import { createBootSnapshot } from '../src/boot-snapshot.ts';

const thread = id => ({ task: { id }, messages: [] });
function harness() {
  const set = [];
  return { set, snapshot: createBootSnapshot({ set: thread => set.push(thread?.task.id ?? null) }) };
}

test('an agent event for the startup thread drops its snapshot before it is opened', () => {
  const { set, snapshot } = harness();
  snapshot.hold(thread('a'));
  assert.equal(snapshot.event('b'), false, 'another thread leaves it');
  assert.equal(snapshot.event('a'), true);
  assert.deepEqual(set, ['a', null]);
  assert.equal(snapshot.event('a'), false, 'dropped once');
});

test('events after the snapshot was taken, or with none held, drop nothing', () => {
  const { set, snapshot } = harness();
  snapshot.event('a');
  snapshot.hold(thread('a')); snapshot.taken();
  assert.equal(snapshot.event('a'), false);
  snapshot.hold(undefined);
  assert.equal(snapshot.event('a'), false);
  assert.deepEqual(set, ['a', null]);
});

test('changes during the bootstrap read invalidate only the affected thread', () => {
  const { set, snapshot } = harness();
  snapshot.startRead();
  snapshot.event('mirror');
  snapshot.hold(thread('other'));
  snapshot.startRead();
  snapshot.event('mirror');
  snapshot.hold(thread('mirror'));
  assert.deepEqual(set, ['other', null]);
});
