import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const source = readFileSync(new URL('../src/message-queue-ops.ts', import.meta.url), 'utf8');
const mount = new Function('call', 'webMode', 'onQueueReorder', 'limitActive', 'errorText', stripTypeScriptTypes(
  source.replace(/^import .*$/gm, '').replace('export function createQueueOps', 'function createQueueOps')
) + '\nreturn createQueueOps;');

for (const result of ['undo during take', 'released', 'kept', 'failed', 'send now', 'event first', 'new hold', 'hold again', 'read failed', 'two releases', 'nothing asked']) test(`queue change during restart release: ${result}`, async () => {
  const taking = Promise.withResolvers(), undo = Promise.withResolvers();
  const release = Promise.withResolvers(), second = Promise.withResolvers(), taken = [], jobs = [];
  const changes = [], errors = [], sent = [];
  const newHold = result === 'new hold' ? 'limited' : result === 'hold again' ? 'stopped' : undefined;
  const task = { id: 't' }, fresh = { id: 'new', sessionId: 't', text: 'next', attachments: [] };
  const state = { sessionId: 't', sessions: [task], queues: new Map(), queueHolds: new Map(), queueBusy: new Set(), messages: [], drafts: { reclaim() {} } };
  const create = mount(async (name, args) => {
    if (name === 'set_queue_hold') {
      changes.push(args);
      if (args.held) return;
      if (changes.length === 3 && result === 'two releases') return second.promise;
      assert.equal(args.settled, true);
      return release.promise;
    }
    if (name === 'queue_holds') {
      if (result === 'read failed') throw new Error('hold snapshot unavailable');
      return result === 'kept' || (result === 'undo during take' && taken.length) ? { t: 'stopped' } : {};
    }
    if (name === 'queue_list') return result === 'undo during take' ? [fresh, { ...fresh, id: 'later' }] : [fresh];
    if (name === 'queue_take') {
      if (result === 'send now') assert.equal(args.automatic, false);
      taken.push(args.id);
      if (result === 'undo during take') {
        taking.resolve();
        await undo.promise;
        if (args.automatic) return null;
      }
      return fresh;
    }
    assert.equal(name, 'send_message'); sent.push(args.queueEntryId);
  }, false, () => {}, () => false, String);
  const ops = create({
    state, deletedSessions: new Set(), teams: new Map(), sendFirst: new Map(), finishingStreams: new Map(),
    pendingPromptActivity: new Map(), run: job => jobs.push(job), actionTask: () => task,
    btw: () => ({ event() {}, sent() {} }), btwMainOf() {}, attachments: { contextFor: () => '', imageIds: () => [] },
    ensureBotProjects: async () => {}, isBotProject: () => false, threadLoading: () => false, isRunning: () => false,
    configuringSession: () => false, resetPrewarm() {}, sentPrompt() {}, stream: () => ({}),
    renderComposer() {}, renderNavigation() {}, render() {}, notifyError: text => errors.push(text),
  });
  ops.restoreRestartQueues([{ ...fresh, id: 'old' }]); ops.finishBootQueues();
  ops.setQueue('t', [fresh]);
  if (result === 'event first' || result === 'read failed') state.queueHolds.delete('t');
  if (newHold) {
    ops.setQueueHold('t', newHold);
    assert.equal(state.queueHolds.get('t'), newHold);
    assert.deepEqual(changes.at(-1), { sessionId: 't', held: true, reason: newHold });
  }
  if (result === 'two releases') {
    ops.setQueueHold('t');
    assert.deepEqual(changes.slice(1), [
      { sessionId: 't', held: false, settled: true },
      { sessionId: 't', held: false },
    ]);
  }
  // Restoring an unheld queue after a failed send must not start its next message.
  if (result !== 'nothing asked') await ops.refreshChangedQueue('t');
  assert.deepEqual(taken, []);
  if (result === 'send now') {
    await ops.queueAction('queue-send-now', { closest: () => ({ dataset: { queueId: 'new' } }) });
    assert.deepEqual(taken, ['new']);
  }
  if (result === 'failed') release.reject(new Error('offline')); else release.resolve();
  if (result === 'two releases') {
    await jobs[0];
    assert.deepEqual(taken, [], 'the older release cannot dispatch');
    second.resolve();
  }
  if (result === 'undo during take') {
    await taking.promise;
    undo.resolve();
    for (const job of jobs) await job;
    assert.deepEqual(sent, []);
    assert.deepEqual(state.queues.get('t').map(entry => entry.id), ['new', 'later']);
    assert.equal(state.queueHolds.get('t'), 'stopped', 'Resume stays available');
    assert.deepEqual(errors, []);
    assert.ok(!changes.some(change => change.reason === 'failed'));
    return;
  }
  for (const job of jobs) await job;
  if (result === 'read failed') {
    assert.equal(state.queueHolds.get('t'), 'restart');
    assert.deepEqual(errors, ['Error: hold snapshot unavailable']);
  }
  if (result === 'kept' || result === 'failed' || result === 'read failed' || newHold) {
    if (result === 'kept') assert.equal(state.queueHolds.get('t'), 'stopped');
    if (newHold) assert.equal(state.queueHolds.get('t'), newHold);
    assert.ok(state.queueHolds.has('t'), 'Resume stays available');
    await ops.dispatchQueue('t');
    assert.deepEqual(taken, []);
  } else assert.deepEqual(taken, result === 'nothing asked' ? [] : ['new']);
  assert.deepEqual(sent, taken);
});
