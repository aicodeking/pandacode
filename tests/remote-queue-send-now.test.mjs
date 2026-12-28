import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';

/* Send now and a start on another computer (src/message-queue-ops.ts): while the start is pending the button changes
 * nothing, and only a click on "Run on this computer" lets follow-ups meant for another computer run here. */
globalThis.document = { addEventListener() {}, querySelector: () => null };
const module = source => ({ format: 'module', source, shortCircuit: true });
const hooks = registerHooks({
  resolve: (name, context, next) => next(/^\.\.?\/[\w/-]+$/.test(name) ? `${name}.ts` : name, context),
  load(url, context, next) {
    if (url.endsWith('/bridge.ts')) return module('export const subscribe = async () => () => {}, call = (...args) => globalThis.__queueCall(...args), webMode = false;');
    if (url.endsWith('/message-queue.ts')) return module('export const onQueueReorder = () => {};');
    if (url.endsWith('/remote-target.ts')) return module("export { remoteStart } from './remote-progress';");
    if (url.endsWith('/usage-limit.ts')) return module('export const limitActive = () => false;');
    if (url.endsWith('/btw.ts')) return module('export const readLinks = () => ({}), writeLink = () => {};');
    if (url.endsWith('/dom.ts')) return module('export const escape = x => String(x), icon = () => "";');
    return next(url, context);
  },
});
const { createQueueOps } = await import('../src/message-queue-ops.ts');
const { trackRemoteStart, clearRemoteStart } = await import('../src/remote-progress.ts');
hooks.deregister();

const FILE = { kind: 'path', path: 'src/parser.ts' };
const button = { closest: () => ({ dataset: { queueId: 'q1' } }) };

/** The queue of task `s` with one entry, and what it asked native code and told the user. */
function workspace({ attachments = [], team = false, running = true, elsewhere = false } = {}) {
  const seen = { calls: [], notes: [], errors: [], running, configuring: false, steer: () => null };
  const task = { id: 's', projectId: 'p' };
  const entry = { id: 'q1', sessionId: 's', position: 0, text: 'Then deploy it', attachments, createdAt: 1, updatedAt: 1, elsewhere };
  const state = { sessionId: 'other', sessions: [task], messages: [], queues: new Map([['s', [entry]]]), queueHolds: new Map(), queueBusy: new Set(), queueEditing: '', drafts: { reclaim() {} } };
  const sendFirst = new Map(), runEndings = new Map();
  globalThis.__queueCall = async (command, args) => {
    seen.calls.push([command, args]);
    if (command === 'steer_task') return seen.steer();
    return command === 'queue_take' ? entry : null;
  };
  const ops = createQueueOps({
    state, deletedSessions: new Set(), teams: new Map(team ? [['s', {}]] : []), runEndings, sendFirst,
    finishingStreams: new Map(), pendingPromptActivity: new Map(),
    btw: () => ({ event() {}, sent() {}, unsent() {}, refresh() {} }), btwMainOf: () => undefined,
    isBotProject: () => false, ensureBotProjects: async () => {}, run: work => void work, report: error => { throw error; },
    notify: text => seen.notes.push(text), notifyError: text => seen.errors.push(text),
    render() {}, renderComposer() {}, renderTranscript() {}, renderNavigation() {}, resetPrewarm() {},
    sentPrompt: () => ({ id: -1 }), dropMirrorPrompt() {}, remoteRefusal: () => false, actionTask: () => task,
    isRunning: () => seen.running, threadLoading: () => false, configuringSession: () => seen.configuring,
    stream: () => ({ startedAt: 0 }), deleteStream() {}, projectFileText: async () => '',
    attachments: { contextFor: () => '', imageIds: () => [] },
  });
  ops.finishBootQueues();
  const asked = command => seen.calls.filter(([name]) => name === command).map(([, args]) => args);
  return { ops, seen, sendFirst, runEndings, asked, entry };
}

/** A start of `s` that stays pending until `fail` or `link`. */
async function startThere() {
  let settle;
  const reply = new Promise((resolve, reject) => { settle = { resolve, reject }; });
  let called;
  const asked = new Promise(resolve => { called = resolve; });
  const over = trackRemoteStart('s', { deviceId: 'd', name: 'Office Mac' }, () => { called(); return reply; }).catch(() => undefined);
  await asked;
  return { fail: () => { settle.reject(new Error('The clone failed.')); return over; }, link: () => { settle.resolve({ sessionId: 's' }); return over; } };
}

for (const [name, options] of [['with a file', { attachments: [FILE] }], ['with text only', {}], ['of a team thread', { team: true }]]) {
  for (const action of ['queue-send-now', 'queue-steer']) test(`${action} on an entry ${name} changes nothing while its start is pending`, async () => {
    const { ops, seen, sendFirst, runEndings, asked } = workspace(options);
    const start = await startThere();
    await ops.queueAction(action, button);
    assert.deepEqual(seen.calls, []);
    assert.deepEqual([sendFirst.size, runEndings.size], [0, 0]);
    assert.deepEqual(seen.notes, ['Office Mac is still starting this task; the message stays queued.']);
    await start.fail();
    seen.running = false;
    ops.setQueueHold('s', 'failed');
    await ops.dispatchQueue('s');
    assert.deepEqual(asked('queue_take'), []);
    clearRemoteStart('s');
  });
}

test('Send now still stops a run of this computer, and works again after a failed start', async () => {
  const { ops, seen, sendFirst, runEndings, asked } = workspace({ attachments: [FILE] });
  await (await startThere()).fail();
  await ops.queueAction('queue-send-now', button);
  assert.equal(asked('stop_session').length, 1);
  assert.deepEqual([sendFirst.get('s')?.id, runEndings.get('s')], ['q1', 'stopped']);
  seen.running = false;
  ops.setQueueHold('s', 'stopped');
  await ops.dispatchQueue('s');
  assert.deepEqual(asked('queue_take'), [{ id: 'q1' }]);
  assert.equal(asked('send_message').length, 1);
  clearRemoteStart('s');
  const team = workspace({ team: true });
  await team.ops.queueAction('queue-send-now', button);
  assert.equal(team.asked('architect_control').length, 1);
});

/* Native code (`take_here`) refuses an entry meant for another computer unless `resume` is set. */
test('only a click that says it runs here lets another computer’s follow-up run here', async () => {
  const here = workspace({ running: false, elsewhere: true });
  await here.ops.queueAction('queue-send-now', button);
  assert.deepEqual(here.asked('queue_take'), [{ id: 'q1', resume: true }]);

  // Clicked as "Send now" before the task was sent to another computer, and delivered only after that start failed.
  const early = workspace({ running: false });
  early.seen.configuring = true;
  await early.ops.queueAction('queue-send-now', button);
  early.seen.configuring = false;
  early.entry.elsewhere = true;
  await early.ops.dispatchQueue('s');
  assert.deepEqual(early.asked('queue_take'), [{ id: 'q1' }]);

  // A page that does not know the start (a reload) sees a run that takes no steer, and the start ends meanwhile.
  const reloaded = workspace();
  reloaded.seen.steer = () => { reloaded.seen.running = false; reloaded.entry.elsewhere = true; throw new Error('No run.'); };
  await reloaded.ops.queueAction('queue-send-now', button);
  assert.deepEqual(reloaded.asked('queue_take'), [{ id: 'q1' }]);
});

test('a failed start forgets a Send now or Run on this computer clicked before it', () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const send = main.slice(main.indexOf('async function sendRemote('));
  const forget = send.indexOf('if (!started) sendFirst.delete(s.id);');
  assert.ok(forget > send.indexOf('await trackRemoteStart(') && forget < send.indexOf("'stopped' : 'failed');"), 'before its queue is held');
});
