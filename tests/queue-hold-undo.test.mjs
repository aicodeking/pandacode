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

const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
const finishStop = new Function('sessionId', 'sendFirst', 'setQueueHold', 'queueHoldVersion', `
  const webMode = false, s = null, ending = 'stopped';
  ${main.slice(main.indexOf('const first = sendFirst.get(sessionId);'), main.indexOf('scheduleLimitResumes();', main.indexOf('const first = sendFirst.get(sessionId);')))}
`);

function queuedTask({ native, web = false, running = true, saved = 'original', failure = changed, readFails = false, takeSteered, beforeRead, undo, update } = {}) {
  const task = { id: 't' }, entry = { id: 'q', sessionId: 't', text: 'original', attachments: [] };
  const state = { sessionId: 't', sessions: [task], queueEditing: new Map(), queues: new Map(), queueHolds: new Map(), queueBusy: new Set(), messages: [], drafts: { reclaim() {} } };
  const calls = [], errors = [], jobs = [], steered = [], sent = [];
  let shown, holdVersion = 0;
  const sendFirst = new Map();
  const create = mount(async (name, args) => {
    calls.push(name);
    if (native?.[name]) return native[name](args);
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
  }, web, () => {}, () => false, String, () => undefined);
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
      if (sendFirst.get('t')?.stopping) finishStop('t', sendFirst, ops.setQueueHold, { get: () => holdVersion });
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

for (const change of ['Undo', 'Resume', 'none', 'still held']) test(`Send now during stop respects ${change}`, async () => {
  const q = queuedTask({ failure: 'cannot steer' });
  if (change === 'Resume' || change === 'still held') q.ops.setQueueHold('t', 'failed');
  await q.click('queue-send-now');
  assert.ok(q.calls.includes('stop_session'));
  if (change === 'Undo') q.ops.setQueueHold('t', 'stopped');
  if (change === 'Resume') await q.resumeEvent();
  await q.endRun();
  await q.settle();
  assert.deepEqual(q.sent, ['original']);
  assert.equal(q.state.queueHolds.get('t'), change === 'Undo' ? 'stopped' : change === 'still held' ? 'failed' : undefined);
});

for (const action of ['queue-steer', 'queue-send-now']) test(`${action} never retries an accepted unsaved steer`, async () => {
  const q = queuedTask({ native: { steer_task: () => ({ id: 'live', unsaved: true }) } });
  await q.click(action);
  await q.endRun();
  assert.deepEqual(q.calls, ['steer_task', 'set_queue_hold']);
  assert.equal(q.errors.length, 1);
  assert.equal(q.state.queueHolds.get('t'), 'failed');
  assert.equal(q.shown(), 'original');
});

test('a mirrored steer blocks the other client without polling until native cleanup', async () => {
  const accepted = Promise.withResolvers();
  let takes = 0;
  const native = {
    steer_task: () => accepted.promise,
    // Bound the old polling loop by allowing a second take to demonstrate the duplicate.
    queue_take: () => ++takes === 1 ? null : { id: 'q', text: 'original', attachments: [] },
    queue_list: () => [],
  };
  const tab = queuedTask({ native, web: true }), desktop = queuedTask({ native });
  const click = tab.click('queue-steer');
  await desktop.endRun();
  accepted.resolve({ id: 'remote' });
  await desktop.ops.refreshChangedQueue('t');
  await click;
  assert.equal(takes, 1);
  assert.deepEqual(desktop.sent, []);
  assert.equal(tab.calls.filter(name => name === 'steer_task').length, 1);
});

test('a direct unsaved steer keeps its sent bubble and never queues the text', async () => {
  const q = queuedTask({ native: { steer_task: () => ({ id: 'live', unsaved: true }) } });
  await q.ops.steerOrQueue(q.state.sessions[0], 'direct');
  assert.deepEqual(q.calls, ['steer_task']);
  assert.equal(q.state.messages.length, 1);
  assert.equal(q.errors.length, 1);
});

test('a refusal event during a blocked take wakes the desktop once', async () => {
  const reading = Promise.withResolvers(), release = Promise.withResolvers();
  let takes = 0;
  const q = queuedTask({ native: {
    queue_take: () => ++takes === 1 ? null : { id: 'q', text: 'original', attachments: [] },
    queue_holds: () => { reading.resolve(); return release.promise; },
  } });
  const ending = q.endRun();
  await reading.promise;
  await q.ops.refreshChangedQueue('t');
  release.resolve({});
  await ending;
  assert.equal(takes, 2);
  assert.deepEqual(q.sent, ['original']);
});

test('Send now cannot stop a steer another client is still delivering', async () => {
  const q = queuedTask({ failure: 'This message is already being steered.' });
  await q.click('queue-send-now');
  assert.ok(!q.calls.includes('stop_session'));
});

test('Send now never stops a run for a message another client already delivered', async () => {
  const gone = 'This queued message was already sent or removed.';
  const q = queuedTask({ failure: gone, native: { queue_list: () => [] } });
  await q.click('queue-send-now');
  assert.ok(!q.calls.includes('stop_session'));
  assert.deepEqual(q.errors, [gone]);
  assert.equal(q.state.queues.get('t')?.length ?? 0, 0);
});

for (const scenario of ['unsaved', 'early unsaved', 'early saved', 'removed', 'edited', 'take error']) {
  test(`failed next-turn steer keeps one queued copy (${scenario})`, async () => {
    const reply = Promise.withResolvers();
    const q = queuedTask({ native: {
      steer_task: () => reply.promise,
      queue_take_steered: () => { if (scenario === 'take error') throw 'offline'; return true; },
      queue_add: args => ({ ...args, id: 'copy' }),
    } });
    const fail = () => q.ops.steerEvent({ sessionId: 't', text: 'original',
      data: { id: 'live', mode: 'next-turn', status: 'failed', reason: 'turn ended' } });
    const click = q.click('queue-steer');
    const early = scenario.startsWith('early');
    if (early) fail();
    const held = scenario !== 'early saved';
    reply.resolve({ id: 'live', mode: 'next-turn', unsaved: held && scenario !== 'take error' });
    await click;
    if (scenario === 'removed') q.ops.setQueue('t', []);
    if (scenario === 'edited') q.ops.setQueue('t', [{ ...q.ops.queueOf('t')[0], text: 'edit' }]);
    if (!early) fail();
    await new Promise(resolve => setImmediate(resolve));
    const reuse = held && scenario !== 'removed' && scenario !== 'edited';
    const id = reuse ? 'q' : 'copy';
    const expected = scenario === 'edited' ? [['q', 'edit']] : [];
    assert.deepEqual(q.ops.queueOf('t').map(item => [item.id, item.text]), [...expected, [id, 'original']]);
    assert.equal(q.calls.filter(name => name === 'queue_add').length, reuse ? 0 : 1);
    assert.equal(q.ops.notSteered.get(id), 'turn ended');
    assert.equal(q.errors.at(-1), 'The agent could not take that message, so it was queued.');
    assert.equal(q.state.queueHolds.get('t'), held ? 'failed' : undefined);
  });
}

test('only the desktop requeues its failed steer when web tabs also receive the event', async () => {
  const copies = [];
  const native = { queue_add: args => { copies.push(args); return { ...args, id: 'copy' }; } };
  const desktop = queuedTask({ native, failure: null });
  await desktop.ops.steer(desktop.state.sessions[0], 'typed');
  for (const page of [desktop, queuedTask({ native, web: true }), queuedTask({ native, web: true })]) {
    page.ops.steerEvent({ sessionId: 't', text: 'typed', data: { id: 'live', status: 'failed' } });
  }
  assert.deepEqual(copies, [{ sessionId: 't', text: 'typed', attachments: [], attended: true }]);
});

for (const action of ['queue-send-now', 'queue-steer']) test(`${action} reports the refusal once when the queue cannot be reread`, async () => {
  const q = queuedTask({ failure: 'Cannot steer', readFails: true });
  await q.click(action);
  assert.deepEqual(q.calls, ['steer_task', 'queue_list']);
  assert.deepEqual(q.errors, ['Cannot steer']);
  assert.equal(q.ops.queueOf('t')[0].text, 'original');
});
