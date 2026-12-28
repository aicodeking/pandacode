import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

const source = readFileSync(new URL('../src/message-queue-ops.ts', import.meta.url), 'utf8');
const mount = new Function('call', 'webMode', 'onQueueReorder', 'limitActive', 'errorText', 'remoteStart', stripTypeScriptTypes(
  source.replace(/^import .*$/gm, '').replace('export function createQueueOps', 'function createQueueOps')
) + '\nreturn createQueueOps;');

for (const result of ['undo during take', 'released', 'kept', 'failed', 'send now', 'event first', 'new hold', 'hold again', 'read failed', 'two releases', 'nothing asked']) test(`queue change during restart release: ${result}`, async () => {
  const taking = Promise.withResolvers(), undo = Promise.withResolvers();
  const release = Promise.withResolvers(), second = Promise.withResolvers(), taken = [], jobs = [];
  const changes = [], errors = [], sent = [];
  const newHold = result === 'new hold' ? 'limited' : result === 'hold again' ? 'stopped' : undefined;
  const task = { id: 't' }, fresh = { id: 'new', sessionId: 't', text: 'next', attachments: [] };
  const state = { sessionId: 't', sessions: [task], queueEditing: new Map(), queues: new Map(), queueHolds: new Map(), queueBusy: new Set(), messages: [], drafts: { reclaim() {} } };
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

const changedSend = 'This queued message was changed. Check it and try again.';
const changed = 'This queued message was changed. Check it and steer it again.';

function queuedTask({ running = true, saved = 'original', failure = changed, readFails = false, takeSteered, beforeRead, undo, update } = {}) {
  const task = { id: 't' }, entry = { id: 'q', sessionId: 't', text: 'original', attachments: [] };
  const state = { sessionId: 't', sessions: [task], queueEditing: new Map(), queues: new Map(), queueHolds: new Map(), queueBusy: new Set(), messages: [], drafts: { reclaim() {} } };
  const calls = [], errors = [], jobs = [], steered = [], sent = [];
  let shown, holdVersion = 0;
  const sendFirst = new Map();
  const create = mount(async (name, args) => {
    calls.push(name);
    if (name === 'steer_task') {
      steered.push(args.text);
      if (failure && steered.length === 1) throw failure;
      return { id: 'live' };
    }
    if (name === 'queue_take_steered') {
      assert.deepEqual(args, { id: entry.id, text: steered.at(-1) });
      return takeSteered;
    }
    if (name === 'queue_list') {
      await beforeRead?.();
      if (readFails) throw 'offline';
      return [{ ...entry, text: saved }];
    }
    if (name === 'queue_update') {
      await update.promise;
      saved = args.text;
      return { ...entry, text: saved };
    }
    if (name === 'queue_take') {
      if (undo && !undo.taken) { undo.taken = true; return null; }
      if (beforeRead) assert.equal(args.automatic, true);
      if (args.expected && args.expected.text !== saved) throw changedSend;
      return { ...entry, text: saved };
    }
    if (name === 'send_message') sent.push(args.text);
    if (name === 'queue_holds' && undo) { undo.reading.resolve(); return undo.snapshot.promise; }
    if (name === 'queue_holds') return {};
  }, false, () => {}, () => false, String, () => undefined);
  const ops = create({
    state, deletedSessions: new Set(), teams: new Map(), sendFirst, finishingStreams: new Map(),
    queueHoldVersion: () => holdVersion, noteQueueHold: () => { ++holdVersion; },
    runEndings: new Map(), pendingPromptActivity: new Map(), run: job => jobs.push(job), actionTask: () => task,
    btw: () => ({ event() {}, sent() {}, unsent() {} }), btwMainOf() {}, attachments: { contextFor: () => '', imageIds: () => [] },
    ensureBotProjects: async () => {}, isBotProject: () => false, threadLoading: () => false, isRunning: () => running,
    configuringSession: () => false, resetPrewarm() {}, sentPrompt: () => ({ id: -1 }), stream: () => ({}),
    renderComposer() { shown = ops.queueOf('t')[0]?.text; }, renderTranscript() {}, renderNavigation() {}, render() {},
    dropMirrorPrompt() {}, remoteRefusal: () => false, notify() {}, notifyError: text => errors.push(text),
  });
  ops.finishBootQueues();
  ops.setQueue('t', [entry]);
  return {
    ops, state, calls, errors, steered, sent,
    async resumeEvent() {
      ++holdVersion;
      state.queueHolds.delete('t');
      await ops.refreshChangedQueue('t');
    },
    async settle() { for (const job of jobs) await job; }, shown: () => shown,
    async click(action) {
      await ops.queueAction(action, { closest: () => ({ dataset: { queueId: 'q' } }) });
      for (const job of jobs) await job;
    },
    async endRun(edit) {
      if (edit) { saved = edit; await ops.refreshChangedQueue('t'); }
      running = false;
      // main.ts retains only the id when the stop completes.
      if (sendFirst.get('t')?.stopping) sendFirst.set('t', { id: sendFirst.get('t').id });
      await ops.dispatchQueue('t');
    },
  };
}

for (const takeSteered of [false, true, null, undefined]) test(`a successful steer with take result ${takeSteered} respects the saved queue`, async () => {
  const q = queuedTask({ failure: null, saved: 'phone edit', takeSteered });
  await q.click('queue-steer');
  assert.equal(q.shown(), takeSteered === false ? 'phone edit' : undefined);
  assert.deepEqual(q.steered, ['original']);
  assert.deepEqual(q.errors, []);
  assert.deepEqual(q.calls, ['steer_task', 'queue_take_steered', ...(takeSteered === false ? ['queue_list'] : [])]);
});

for (const action of ['queue-send-now', 'queue-steer']) test(`${action} shows the phone edit and waits for another click`, async () => {
  const q = queuedTask({ saved: 'phone edit', failure: action === 'queue-steer' ? 'Entry changed' : changed });
  await q.click(action);
  assert.deepEqual(q.calls, ['steer_task', 'queue_list']);
  assert.equal(q.shown(), 'phone edit');
  assert.deepEqual(q.errors, [action === 'queue-steer' ? 'Entry changed' : changed]);
  await q.click('queue-send-now');
  assert.deepEqual(q.steered, ['original', 'phone edit']);
  assert.equal(q.calls.at(-1), 'queue_take_steered');
  assert.equal(q.shown(), undefined);
});

for (const action of ['queue-steer', 'queue-send-now']) for (const held of [false, true]) {
  test(`${action} refused during run end leaves the edited message ${held ? 'held' : 'sent once'}`, async () => {
    const reading = Promise.withResolvers(), release = Promise.withResolvers();
    const q = queuedTask({ saved: 'phone edit', beforeRead: () => { reading.resolve(); return release.promise; } });
    const click = q.click(action);
    await reading.promise;
    if (held) q.state.queueHolds.set('t', 'stopped');
    await q.endRun();
    assert.deepEqual(q.calls, ['steer_task', 'queue_list']);
    release.resolve();
    await click;
    assert.deepEqual(q.errors, [changed]);
    assert.deepEqual(q.sent, held ? [] : ['phone edit']);
    assert.deepEqual(q.calls, ['steer_task', 'queue_list', ...(held ? [] : ['queue_take', 'send_message'])]);
    assert.equal(q.shown(), held ? 'phone edit' : undefined);
  });
}

test('Send now respects a changed-message refusal even if the refresh fails', async () => {
  const q = queuedTask({ readFails: true });
  await q.click('queue-send-now');
  assert.deepEqual(q.calls, ['steer_task', 'queue_list']);
  assert.deepEqual(q.errors, [changed]);
});

test('Send now stops and sends when a run cannot steer unchanged text', async () => {
  const q = queuedTask({ failure: 'Cannot steer' });
  await q.click('queue-send-now');
  assert.equal(q.calls.at(-1), 'stop_session');
  await q.endRun();
  assert.deepEqual(q.sent, ['original']);
});

for (const resume of [true, false]) test(`Cancel edit with a ${resume ? 'resumed' : 'held'} queue`, async () => {
  const q = queuedTask({ running: false });
  q.state.queueEditing.set('t', { id: 'q', text: '' });
  q.state.queueHolds.set('t', 'stopped');
  if (resume) await q.click('queue-resume');
  assert.ok(!q.calls.includes('queue_take'));
  await q.click('queue-cancel');
  assert.deepEqual(q.sent, resume ? ['original'] : []);
  assert.equal(q.calls.filter(name => name === 'queue_take').length, Number(resume));
});

for (const stopping of [false, true]) for (const held of [true, false]) test(`Send now refuses a phone edit ${stopping ? 'while stopping' : 'while idle'}${held ? ' and held' : ''}`, async () => {
  const q = queuedTask({ running: stopping, saved: stopping ? 'original' : 'phone edit', failure: 'Cannot steer' });
  if (held) q.state.queueHolds.set('t', 'stopped');
  await q.click('queue-send-now');
  if (stopping) {
    assert.equal(q.calls.at(-1), 'stop_session');
    await q.endRun('phone edit');
  }
  assert.deepEqual(q.sent, []);
  assert.equal(q.shown(), 'phone edit');
  assert.deepEqual(q.errors, [changedSend]);
  assert.equal(q.state.queueHolds.get('t'), 'stopped');
  await q.click('queue-send-now');
  assert.deepEqual(q.sent, ['phone edit']);
  assert.equal(q.shown(), undefined);
});

test('automatic delivery takes the current saved text', async () => {
  const q = queuedTask({ saved: 'phone edit' });
  await q.endRun();
  assert.deepEqual(q.sent, ['phone edit']);
  assert.deepEqual(q.errors, []);
});

for (const eventFirst of [true, false]) test(`Resume after a null take sends once with ${eventFirst ? 'event' : 'snapshot'} first`, async () => {
  const undo = { reading: Promise.withResolvers(), snapshot: Promise.withResolvers() };
  const q = queuedTask({ undo });
  const ending = q.endRun();
  await undo.reading.promise;
  if (eventFirst) await q.resumeEvent();
  undo.snapshot.resolve({ t: 'stopped' });
  await ending;
  if (!eventFirst) {
    assert.deepEqual(q.calls, ['queue_take', 'queue_holds']);
    await q.resumeEvent();
  }
  await q.settle();
  assert.deepEqual(q.sent, ['original']);
  assert.equal(q.calls.filter(name => name === 'queue_take').length, 2);
});

test('Send now holds an accepted steer when queue cleanup fails', async () => {
  const cleanup = Promise.withResolvers();
  const q = queuedTask({ failure: null, takeSteered: cleanup.promise });
  const click = q.click('queue-send-now');
  cleanup.reject(new Error('locked'));
  await click;
  await q.endRun();
  assert.deepEqual(q.steered, ['original']);
  assert.deepEqual(q.sent, []);
  assert.ok(!q.calls.includes('stop_session'));
  assert.equal(q.state.queueHolds.get('t'), 'failed');
  assert.equal(q.errors.length, 1);
  assert.equal(q.shown(), 'original');
  await q.click('queue-remove');
  assert.equal(q.shown(), undefined);
});

test('typing during queue save keeps the newer edit open and blocks dispatch', async () => {
  const update = Promise.withResolvers();
  const q = queuedTask({ update });
  const edit = { id: 'q', text: 'saved' };
  q.state.queueEditing.set('t', edit);
  const saving = q.click('queue-save');
  edit.text = 'newer';
  update.resolve();
  await saving;
  await q.endRun();
  assert.equal(q.shown(), 'saved');
  assert.equal(q.state.queueEditing.get('t')?.text, 'newer');
  assert.deepEqual(q.sent, []);
  await q.click('queue-save');
  assert.ok(!q.state.queueEditing.has('t'));
});

test('queue refresh forgets only departed Not steered reasons', async () => {
  const q = queuedTask();
  q.ops.setQueue('t', [...q.ops.queueOf('t'), { id: 'gone' }]);
  q.ops.notSteered.set('q', 'retained');
  q.ops.notSteered.set('gone', 'removed');
  await q.ops.refreshChangedQueue('t');
  assert.deepEqual([...q.ops.notSteered], [['q', 'retained']]);
});
