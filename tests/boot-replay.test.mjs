import test from 'node:test';
import assert from 'node:assert/strict';
import { createBootReplay, createBootWork, holdBootEvent, MAX_BOOT_AGENT_EVENTS } from '../src/boot-replay.ts';

const ev = (sessionId, kind, text = '', extra = {}) => ({ sessionId, kind, text, ...extra });

function replayHarness() {
  const delivered = [];
  const deps = {
    deliver: event => delivered.push(event), deleted: () => false,
    state: { projects: [], sessions: [] }, reloadSessions: async () => {}, report: error => { throw error; }, setBootThread: () => {},
  };
  return { boot: createBootReplay(deps), delivered };
}

test('consecutive deltas of a thread join into one held event, in order', () => {
  let held = [];
  for (const event of [ev('a', 'turn_start'), ev('a', 'text', 'Hel'), ev('b', 'text', 'x'), ev('a', 'text', 'lo'), ev('a', 'thinking', 'hm'), ev('a', 'thinking', 'm'), ev('a', 'text', '!')]) {
    const before = held;
    held = holdBootEvent(held, event);
    assert.notEqual(held, before, 'returns a new list');
  }
  assert.deepEqual(held.map(e => [e.sessionId, e.kind, e.text]), [
    ['a', 'turn_start', ''], ['a', 'text', 'Hello'], ['b', 'text', 'x'], ['a', 'thinking', 'hmm'], ['a', 'text', '!'],
  ]);
});

test('a full buffer never drops lifecycle events, only superseded state', () => {
  let held = [];
  const important = ['turn_start', 'approval', 'input_request', 'error', 'turn_complete', 'turn_changes', 'done'];
  for (let i = 0; i < MAX_BOOT_AGENT_EVENTS * 2; i++) {
    held = holdBootEvent(held, ev('a', important[i % important.length], String(i), { requestId: 'r' + i }));
    held = holdBootEvent(held, ev('a', 'status', 's' + i));
  }
  const kept = held.filter(e => e.kind !== 'status');
  assert.equal(kept.length, MAX_BOOT_AGENT_EVENTS * 2, 'every lifecycle event is kept');
  assert.equal(kept[0].text, '0');
  assert.ok(held.length <= MAX_BOOT_AGENT_EVENTS * 2 + 1, 'stale statuses are shed');
  assert.equal(held.at(-1).text, 's' + (MAX_BOOT_AGENT_EVENTS * 2 - 1), 'the newest status stays');
});

test('a long stream of deltas stays one event and keeps its whole text', () => {
  let held = [ev('a', 'turn_start')];
  for (let i = 0; i < 5000; i++) held = holdBootEvent(held, ev('a', 'text', 'x'));
  assert.equal(held.length, 2);
  assert.equal(held[1].text.length, 5000);
});

test('finish() on a failed boot replays everything it held', () => {
  const { boot, delivered } = replayHarness();
  boot.start();
  boot.receive(ev('a', 'turn_start'));
  boot.receive(ev('a', 'text', 'hi'));
  boot.receive(ev('a', 'approval', 'Run ls?', { requestId: 'r1' }));
  assert.equal(delivered.length, 0, 'held during boot');
  boot.finish();
  assert.deepEqual(delivered.map(e => e.kind), ['turn_start', 'text', 'approval']);
  boot.finish();
  assert.equal(delivered.length, 3, 'idempotent');
  boot.receive(ev('a', 'done'));
  assert.equal(delivered.at(-1).kind, 'done', 'delivered directly after boot');
});

test('finish() after a successful hydrate does not deliver twice', async () => {
  const { boot, delivered } = replayHarness();
  boot.start();
  boot.receive(ev('a', 'text', 'hi'));
  await boot.hydrate(null, () => true, async () => {});
  boot.finish();
  assert.equal(delivered.length, 1);
});

const nextTask = () => new Promise(resolve => setImmediate(resolve));

function bootWorkHarness(t) {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const browser = new EventTarget();
  let frame;
  const requestAnimationFrame = callback => { frame = callback; return 1; };
  Object.assign(browser, {
    performance: { now: Date.now },
    setTimeout,
    clearTimeout,
    requestAnimationFrame,
    cancelAnimationFrame: () => { frame = undefined; },
  });
  Object.assign(globalThis, { window: browser, requestAnimationFrame });
  t.after(() => { delete globalThis.window; delete globalThis.requestAnimationFrame; });
  const errors = [];
  return {
    boot: createBootWork(error => errors.push(error)), errors,
    paint: () => frame?.(),
    input: () => browser.dispatchEvent(new Event('keydown')),
    advance: async ms => { t.mock.timers.tick(ms); await nextTask(); },
  };
}

test('boot work awaits each group, runs late work last, and continues after rejection', async t => {
  const { boot, errors, advance } = bootWorkHarness(t);
  const order = [], failure = new Error('optional feature failed');
  let reject;
  const pending = new Promise((_, fail) => { reject = fail; });
  boot.afterBootPaint(() => { order.push('first'); return pending; });
  boot.afterBootPaint(() => { order.push('late'); }, true);
  boot.afterBootPaint(() => { order.push('second'); });
  const draining = boot.flushBootWork();
  await advance(0);
  assert.deepEqual(order, ['first']);
  reject(failure);
  await nextTask();
  await advance(0);
  assert.deepEqual(order, ['first', 'second'], 'the next group gets its own turn');
  await advance(0);
  await draining;
  assert.deepEqual(order, ['first', 'second', 'late']);
  assert.deepEqual(errors, [failure]);
});

test('a scheduled flush waits for paint and input quiet, with a deadline for ongoing input', async t => {
  const { boot, paint, input, advance } = bootWorkHarness(t);
  const order = [];
  boot.afterBootPaint(() => { order.push('first'); });
  boot.afterBootPaint(() => { order.push('second'); }, true);
  boot.flushBootWorkAfterPaint();
  const draining = boot.flushBootWork();
  assert.deepEqual(order, [], 'startup cleanup cannot bypass the scheduled paint');
  paint();
  await advance(40);
  input();
  await advance(10);
  assert.deepEqual(order, [], 'recent input defers the first group too');
  await advance(40);
  assert.deepEqual(order, ['first']);
  for (let index = 0; index < 6; index++) {
    input();
    await advance(40);
  }
  await draining;
  assert.deepEqual(order, ['first', 'second'], 'ongoing input does not starve the next group');
});

test('on-demand work can reenter during a pending boot group or after the drain', async t => {
  const { boot, errors } = bootWorkHarness(t);
  const order = [], failure = new Error('on-demand feature failed');
  let release;
  const pending = new Promise(resolve => { release = resolve; });
  boot.afterBootPaint(() => { order.push('boot'); return pending; });
  const draining = boot.flushBootWork();
  boot.afterBootPaint(async () => { order.push('reentry'); throw failure; });
  assert.deepEqual(order, ['boot', 'reentry']);
  await nextTask();
  assert.deepEqual(errors, [failure]);
  release();
  await draining;
  boot.afterBootPaint(() => { order.push('later'); });
  assert.deepEqual(order, ['boot', 'reentry', 'later']);
});

for (const data of [undefined, null]) {
  test(`boot replay with data=${data} joins only contiguous UTF-16 deltas in the same stream`, () => {
    const delta = (text, extra) => ev('a', 'text', text, { data, liveMsgSeq: 2, ...extra });
    const first = delta('😀', { liveOffset: 0 });
    const next = delta('y', { liveOffset: 2 });
    const joined = holdBootEvent([first], next);
    assert.deepEqual(joined, [{ ...first, text: '😀y' }]);
    assert.deepEqual(holdBootEvent(joined, delta('z', { liveOffset: 3 })), [{ ...first, text: '😀yz' }]);
    assert.deepEqual(holdBootEvent([delta('a')], delta('b', { data: data === null ? undefined : null })), [delta('ab')]);
    const requested = { ...first, requestId: 'r' };
    assert.deepEqual(holdBootEvent([requested], { ...next, requestId: 'r' }), [{ ...requested, text: '😀y' }]);
    for (const change of [
      { liveOffset: 1 }, { liveOffset: 3 }, { liveOffset: undefined }, { liveMsgSeq: 3 }, { liveMsgSeq: undefined },
      { requestId: 'r' }, { sessionId: 'b' }, { kind: 'status' }, { data: {} }, { tool: {} },
    ]) {
      const different = { ...next, ...change };
      assert.deepEqual(holdBootEvent([first], different), [first, different]);
    }
    for (const change of [{ liveOffset: undefined }, { data: {} }, { requestId: 'q' }, { tool: {} }]) {
      const different = { ...first, ...change };
      assert.deepEqual(holdBootEvent([different], next), [different, next]);
    }
    assert.equal(holdBootEvent([delta('a')], delta('b', { liveMsgSeq: 3 })).length, 2);
  });
}
