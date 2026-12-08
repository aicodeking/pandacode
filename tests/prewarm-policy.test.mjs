import test from 'node:test';
import assert from 'node:assert/strict';
import {
  NO_BROWSE, PREWARM_BROWSE_WINDOW_MS, PREWARM_DWELL_MS, PREWARM_REFUSED_RETRY_MS, PREWARM_SETTLED_DWELL_MS,
  PREWARM_STREAM_END_MS, PREWARM_TOUCH_MS,
  afterRequest, afterTyping, decidePrewarm, dwellDelay,
} from '../src/prewarm-policy.ts';

/** The native TTL main.ts learns from prewarm_claude's answer. */
const TTL = 15_000;

/** A minimal model of main.ts around the policy: one record per key, the browse record, and the requests sent. */
function harness() {
  let browse = NO_BROWSE;
  const keys = new Map();
  const sent = [];
  const input = (trigger, key, now, extra = {}) => {
    const mine = keys.get(key);
    return { trigger, now, draft: true, keyRequestedAt: mine?.at, keyAliveUntil: mine?.until, browse, ...extra };
  };
  const ask = (trigger, key, now, extra) => {
    const decision = decidePrewarm(input(trigger, key, now, extra));
    if (decision === 'skip') return decision;
    sent.push({ trigger, key, decision, now });
    keys.set(key, { at: now, until: now + TTL });
    browse = afterRequest(browse, trigger, now);
    return decision;
  };
  /** Opens a thread at `at` and leaves it at `leave`: its dwell fires if it stayed long enough. */
  const visit = (key, at, leave) => {
    const fireAt = at + dwellDelay(browse, at);
    if (fireAt <= leave) ask('dwell', key, fireAt, { openedAt: at });
  };
  return { ask, visit, sent, typed: () => { browse = afterTyping(browse); } };
}

test('browsing five threads for 3 s each sends at most two requests that could spawn', () => {
  const h = harness();
  for (let i = 0; i < 5; i++) h.visit(`thread-${i}`, i * 3_000, (i + 1) * 3_000);
  const spawns = h.sent.filter(r => r.decision === 'spawn');
  assert.ok(spawns.length <= 2, `spawns: ${spawns.length}`);
  assert.equal(spawns[0].key, 'thread-0', 'the first thread landed on still warms at its dwell');
  assert.equal(spawns[0].now, PREWARM_DWELL_MS);
});

test('a thread opened while browsing warms once it has settled, or as soon as the reader types', () => {
  const h = harness();
  h.visit('a', 0, 3_000);
  h.visit('b', 3_000, 20_000);
  assert.deepEqual(h.sent.map(r => [r.key, r.now]), [['a', PREWARM_DWELL_MS], ['b', 3_000 + PREWARM_SETTLED_DWELL_MS]]);

  const typed = harness();
  typed.visit('a', 0, 3_000);
  typed.typed();
  typed.visit('b', 3_000, 20_000);
  assert.deepEqual(typed.sent.map(r => r.now), [PREWARM_DWELL_MS, 3_000 + PREWARM_DWELL_MS], 'a keystroke ends browsing');

  const later = harness();
  later.visit('a', 0, 3_000);
  later.visit('b', PREWARM_DWELL_MS + PREWARM_BROWSE_WINDOW_MS, 60_000);
  assert.equal(later.sent[1].now, PREWARM_DWELL_MS * 2 + PREWARM_BROWSE_WINDOW_MS, 'past the window, the usual dwell');
});

test('a dwell inside its delay, or with a live spare for the key, sends nothing', () => {
  const browse = { lastDwellAt: 0, typedSinceDwell: false };
  assert.equal(decidePrewarm({ trigger: 'dwell', draft: false, now: 3_000, openedAt: 1_000, browse }), 'skip');
  assert.equal(decidePrewarm({ trigger: 'dwell', draft: false, now: 6_000, openedAt: 1_000, browse }), 'spawn');
  assert.equal(decidePrewarm({ trigger: 'dwell', draft: false, now: 6_000, openedAt: 1_000, keyRequestedAt: 5_000, browse }), 'skip');
});

test('writing one 2-minute message with a pause every 5 s keeps touching one spare and never asks for another', () => {
  const h = harness();
  h.visit('draft', 0, 200_000);
  for (let t = 5_000; t <= 120_000; t += 5_000) { h.typed(); h.ask('typing', 'draft', t); }
  const spawns = h.sent.filter(r => r.decision === 'spawn'), touches = h.sent.filter(r => r.decision === 'touch');
  assert.equal(spawns.length, 1, 'one new spare for the key');
  assert.ok(touches.length >= 10, `touches keep it alive: ${touches.length}`);
  for (let i = 1; i < h.sent.length; i++) {
    const gap = h.sent[i].now - h.sent[i - 1].now;
    assert.ok(gap < TTL, `no lapse between requests (${gap} ms)`);
    assert.ok(gap >= PREWARM_TOUCH_MS, `touches are spaced out (${gap} ms)`);
  }
});

test('typing: an empty draft asks nothing, a new key spawns, a lapsed spare spawns, a refused CLI is not touched', () => {
  const base = { trigger: 'typing', browse: NO_BROWSE, now: 20_000 };
  assert.equal(decidePrewarm({ ...base, draft: false }), 'skip');
  assert.equal(decidePrewarm({ ...base, draft: true }), 'spawn');
  assert.equal(decidePrewarm({ ...base, draft: true, keyRequestedAt: 1_000, keyAliveUntil: 16_000 }), 'spawn');
  assert.equal(decidePrewarm({ ...base, draft: true, keyRequestedAt: 18_000 }), 'skip', 'unanswered and recent');
  assert.equal(decidePrewarm({ ...base, draft: true, keyRequestedAt: 18_000, keyAliveUntil: 48_000, keyRefused: true }), 'skip', 'inside its retry');
});

test('a run ending sends one request, once the thread has stayed open its run-end delay', () => {
  const h = harness();
  assert.equal(h.ask('stream-end', 'thread', 0, { draft: false, endedAt: 0 }), 'skip', 'not at the end itself');
  assert.equal(h.ask('stream-end', 'thread', PREWARM_STREAM_END_MS, { draft: false, endedAt: 0 }), 'spawn');
  assert.equal(h.ask('stream-end', 'thread', PREWARM_STREAM_END_MS + 100, { draft: false, endedAt: 0 }), 'skip');
  assert.equal(h.sent.length, 1);
});

test('typing after a refusal asks again once its retry is due, never sooner', () => {
  const base = { trigger: 'typing', browse: NO_BROWSE, draft: true, keyRequestedAt: 10_000, keyAliveUntil: 40_000, keyRefused: true };
  assert.equal(decidePrewarm({ ...base, now: 10_000 + PREWARM_REFUSED_RETRY_MS - 1 }), 'skip');
  assert.equal(decidePrewarm({ ...base, now: 10_000 + PREWARM_REFUSED_RETRY_MS }), 'spawn');
  assert.equal(decidePrewarm({ ...base, draft: false, now: 30_000 }), 'skip', 'an empty draft still asks nothing');
});

/** Spares nobody adopts, for a scripted flow of [at, action, thread, key] (key defaults to the thread). A send adopts
 *  the key's spare when one was asked for; leaving a thread wastes its unadopted spare; the flow ends at `endAt`. */
function wasted(steps, endAt) {
  const h = harness();
  const open = new Map(); // key -> thread
  let ended, waste = 0, adopted = 0, shown;
  const flushRunEnd = until => {
    // The run-end timer fires PREWARM_STREAM_END_MS after the end if the reader is still on that thread.
    if (!ended || ended.at + PREWARM_STREAM_END_MS > until) return;
    const due = ended.at + PREWARM_STREAM_END_MS;
    if (ended.thread === shown && h.ask('stream-end', ended.key, due, { draft: false, endedAt: ended.at }) === 'spawn') open.set(ended.key, shown);
    ended = undefined;
  };
  for (const [at, action, thread, key = thread] of [...steps, [endAt, 'stop']]) {
    flushRunEnd(at);
    if (action === 'open') {
      for (const [spare, owner] of open) if (owner === shown && thread !== shown) { waste++; open.delete(spare); }
      ended = undefined; shown = thread;
    } else if (action === 'type') {
      h.typed();
      if (h.ask('typing', key, at) === 'spawn') open.set(key, thread);
    } else if (action === 'dwell') {
      if (h.ask('dwell', key, at, { openedAt: at - PREWARM_DWELL_MS }) === 'spawn') open.set(key, thread);
    } else if (action === 'send') {
      if (open.delete(key)) adopted++;
    } else if (action === 'end') {
      ended = { at, thread, key };
    }
  }
  return { waste: waste + open.size, adopted };
}

test('seeding five threads (open, type, send, run ends, straight on to the next) wastes no spare', () => {
  // A scripted run opens the next thread one to five seconds after a run ends (measured from 1 Hz process samples).
  for (const gap of [1_000, 4_500, 9_000]) {
    const steps = [[0, 'open', 'seed-0']], every = 7_000 + gap;
    for (let i = 0; i < 5; i++) {
      const t = i * every, key = `seed-${i}`, next = i < 4 ? `seed-${i + 1}` : 'rep-1';
      // Each send is a new launch key (its lastPromptAt moves), as main.ts keys a spare.
      steps.push([t + 300, 'type', key], [t + 900, 'send', key], [t + 7_000, 'end', key, `${key}+1`], [t + 7_000 + gap, 'open', next]);
    }
    const { waste, adopted } = wasted(steps, 5 * every + 20_000);
    assert.equal(adopted, 5, `gap ${gap}`);
    assert.equal(waste, 0, `gap ${gap}: the run-end warm never fires for a thread left inside its delay`);
  }
});

test('a reader who stays on a finished run past its delay gets one spare for the reply', () => {
  const steps = [[0, 'open', 't'], [300, 'type', 't', 'k0'], [900, 'send', 't', 'k0'], [7_000, 'end', 't', 'k1'],
    [7_000 + PREWARM_STREAM_END_MS + 4_000, 'type', 't', 'k1'], [7_000 + PREWARM_STREAM_END_MS + 6_000, 'send', 't', 'k1']];
  const { waste, adopted } = wasted(steps, 60_000);
  assert.equal(adopted, 2, 'the run-end spare is ready for the answer, which only touches it');
  assert.equal(waste, 0);
});

test('repeated quick sends in one thread keep one adopted spare per send', () => {
  const steps = [[0, 'open', 't'], [1_000, 'dwell', 't', 'k0']];
  for (let i = 0; i < 5; i++) {
    const t = 2_000 + i * 6_000;
    steps.push([t, 'type', 't', `k${i}`], [t + 500, 'send', 't', `k${i}`], [t + 3_000, 'end', 't', `k${i + 1}`]);
  }
  const { waste, adopted } = wasted(steps, 60_000);
  assert.equal(adopted, 5);
  assert.equal(waste, 1, 'only the last run-end spare is left, alive for the next message');
});

test('a New task opened while browsing warms at the usual dwell', () => {
  const h = harness();
  h.visit('a', 0, 3_000);
  h.typed(); // main.ts marks a New task the same way as a keystroke
  h.visit('new-task', 3_000, 20_000);
  assert.deepEqual(h.sent.map(r => r.now), [PREWARM_DWELL_MS, 3_000 + PREWARM_DWELL_MS]);
});

// Exercise the real scheduler with a fake clock: a zero-delay retry must fail promptly, not spin.
import { registerHooks } from 'node:module';
const hooks = registerHooks({ resolve(specifier, context, nextResolve) {
  return nextResolve(specifier === './prewarm-policy' || specifier === './ime-key' ? `${specifier}.ts` : specifier, context);
} });
const { installPrewarm, prewarmEnabled, prewarmPersistFailed, setPrewarmEnabled } = await import('../src/prewarm.ts');
hooks.deregister();

function prewarmEnvironment(t, answer = () => 15_000) {
  let now = 0, timerId = 0;
  const timers = new Map(), saved = new Map(), calls = [];
  const win = new EventTarget(), doc = new EventTarget();
  const prompt = { id: 'prompt', value: '', disabled: false, dataset: { sessionId: 'claude-thread' } };
  Object.assign(win, {
    setTimeout(callback, delay) { const id = ++timerId; timers.set(id, { callback, delay }); return id; },
    clearTimeout(id) { timers.delete(id); },
  });
  const pane = { closest: () => null, getClientRects: () => [{}], parentElement: null };
  Object.assign(doc, { hidden: false, querySelector: selector => ({ '#prompt': prompt, '.conversation-pane': pane })[selector] ?? null });
  for (const [key, value] of Object.entries({ window: win, document: doc,
    requestAnimationFrame: callback => callback(), getComputedStyle: () => ({ visibility: 'visible' }),
    MutationObserver: class { observe() {} disconnect() {} }, localStorage: {
    getItem: key => saved.get(key) ?? null,
    setItem: (key, value) => saved.set(key, value),
  }, sessionStorage: { getItem: () => null, setItem() {} } })) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
  }
  t.mock.method(Date, 'now', () => now);
  t.mock.method(performance, 'now', () => now);
  const session = { id: 'claude-thread', provider: 'claude' };
  let running = false;
  const controls = installPrewarm({
    call: async (command, args) => { calls.push({ command, args }); return answer(args); },
    sessionId: () => session.id, sessions: () => [session], session: () => session,
    isPendingDraft: () => false, isRunning: () => running, botThread: () => false,
    hasTeam: () => false, connectionOf: () => undefined, queued: () => 0,
  });
  return { controls, saved, calls, prompt, session, timers, startRun: () => { running = true; }, at: value => { now = value; }, dispatch(type, target) {
    const event = new Event(type);
    Object.defineProperty(event, 'target', { value: target });
    doc.dispatchEvent(event);
  }, fire() {
    assert.equal(timers.size, 1);
    const [id, timer] = timers.entries().next().value;
    timers.delete(id); timer.callback();
  }, delay() { assert.equal(timers.size, 1); return timers.values().next().value.delay; } };
}

test('warm-up defaults on and preserves explicit enable and disable', t => {
  const h = prewarmEnvironment(t);
  assert.equal(prewarmEnabled(), true);
  assert.equal(h.controls.prewarmNow(), true);
  setPrewarmEnabled(false);
  assert.equal(h.saved.get('pandacode.prewarmClaude'), '0');
  assert.equal(prewarmEnabled(), false);
  setPrewarmEnabled(true);
  assert.equal(h.saved.get('pandacode.prewarmClaude'), '1');
  assert.equal(prewarmEnabled(), true);
  assert.equal(h.controls.prewarmNow(), true);
});

test('warm-up defaults on if the preference cannot be read', t => {
  const h = prewarmEnvironment(t);
  t.mock.method(globalThis.localStorage, 'getItem', () => { throw new Error('Storage unavailable'); });
  assert.equal(prewarmEnabled(), true);
  assert.equal(h.controls.prewarmNow(), true);
});

test('a failed opt-out save still blocks warm requests until the preference changes', t => {
  const h = prewarmEnvironment(t);
  h.saved.set('pandacode.prewarmClaude', '1');
  const write = t.mock.method(globalThis.localStorage, 'setItem', () => { throw new Error('Storage unavailable'); });
  let saved;
  try {
    assert.equal(prewarmPersistFailed(), false);
    assert.equal(setPrewarmEnabled(false), false);
    assert.equal(prewarmPersistFailed(), true);
    assert.equal(h.saved.get('pandacode.prewarmClaude'), '1');
    assert.equal(prewarmEnabled(), false);
    assert.equal(h.controls.prewarmNow(), false);
    assert.deepEqual(h.calls, []);
  } finally {
    write.mock.restore();
    saved = setPrewarmEnabled(true);
  }
  assert.equal(saved, true);
  assert.equal(prewarmPersistFailed(), false);
  assert.equal(prewarmEnabled(), true);
  h.saved.set('pandacode.prewarmClaude', '0');
  assert.equal(prewarmEnabled(), false, 'a successful save clears the in-memory override');
});

test('a saved opt-out stops all warm requests', t => {
  const h = prewarmEnvironment(t);
  h.saved.set('pandacode.prewarmClaude', '0');
  assert.equal(prewarmEnabled(), false);
  h.controls.prewarmAfterDwell('claude-thread');
  h.prompt.value = 'Fix the test';
  h.dispatch('input', h.prompt);
  h.dispatch('pointerover', { closest: () => true });
  h.dispatch('paste', h.prompt);
  for (const reason of ['dwell', 'stream-end', 'typing', 'intent']) {
    assert.equal(h.controls.prewarmNow(undefined, h.prompt.value, false, reason), false, reason);
  }
  assert.deepEqual(h.calls, []);
});

for (const state of ['running', 'fresh spare']) test(`typing with a ${state} skips draft trimming and scheduling`, async t => {
  const h = prewarmEnvironment(t);
  if (state === 'running') h.startRun();
  else {
    assert.equal(h.controls.prewarmNow(), true);
    await Promise.resolve();
    await Promise.resolve();
  }
  let trims = 0;
  h.prompt.value = {
    toString: () => 'plain text',
    trim: () => { trims++; return 'plain text'; },
    trimStart: () => { trims++; return 'plain text'; },
  };
  h.at(1_000);
  h.dispatch('input', h.prompt);
  assert.equal(h.controls.lastKeystrokeAt(), 1_000, 'typing still takes priority over stream painting');
  assert.equal(trims, 0);
  assert.equal(h.timers.size, 0);
  assert.equal(h.calls.length, state === 'running' ? 0 : 1);
});

test('a fresh spare still cancels for a command and follows a changed launch key', t => {
  const h = prewarmEnvironment(t);
  assert.equal(h.controls.prewarmNow(), true);
  h.prompt.value = 'plain text';
  h.session.model = 'changed-model';
  h.dispatch('input', h.prompt);
  h.prompt.value = '  /help';
  h.dispatch('input', h.prompt);
  assert.deepEqual(h.calls.map(({ command }) => command), ['prewarm_claude', 'prewarm_claude', 'cancel_prewarm']);
});

test('expired dwell waits for the remaining typing pause on every retry', t => {
  const h = prewarmEnvironment(t);
  h.saved.set('pandacode.prewarmClaude', '1');
  h.controls.prewarmAfterDwell('claude-thread');
  assert.equal(h.delay(), PREWARM_DWELL_MS);
  h.at(PREWARM_DWELL_MS - 50);
  h.controls.noteTyped();
  h.at(PREWARM_DWELL_MS);
  h.fire();
  assert.equal(h.delay(), 100, '50 ms quiet leaves 100 ms of the typing priority interval');
  h.at(PREWARM_DWELL_MS + 80);
  h.controls.noteTyped();
  h.at(PREWARM_DWELL_MS + 100);
  h.fire();
  assert.equal(h.delay(), 130, 'continued typing moves the next check forward');
  assert.deepEqual(h.calls, []);
});

for (const reason of ['typing', 'intent']) test(`a low-power dwell refusal lets ${reason} warm immediately`, async t => {
  const h = prewarmEnvironment(t, args => args.reason === 'dwell' ? null : 15_000);
  h.saved.set('pandacode.prewarmClaude', '1');
  h.controls.prewarmAfterDwell('claude-thread');
  h.at(PREWARM_DWELL_MS);
  h.fire(); // Dwell timer.
  h.fire(); // Idle callback.
  assert.deepEqual(h.calls.map(({ args }) => args.reason), ['dwell']);
  await Promise.resolve();
  await Promise.resolve(); // Deliver the native reply before the next user action.

  h.at(PREWARM_DWELL_MS + 10);
  h.prompt.value = 'Fix the test';
  if (reason === 'typing') h.dispatch('input', h.prompt);
  else h.dispatch('pointerover', { closest: () => true });
  assert.deepEqual(h.calls.map(({ args }) => args.reason), ['dwell', reason]);
});

test('an IME-committing Enter in the prompt still counts as a keystroke; a plain Enter does not', t => {
  const h = prewarmEnvironment(t);
  class KeyboardEvent extends Event {
    constructor(type, init) { super(type); Object.assign(this, { key: init.key, keyCode: init.keyCode ?? 13, isComposing: init.isComposing ?? false }); }
  }
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'KeyboardEvent');
  Object.defineProperty(globalThis, 'KeyboardEvent', { configurable: true, value: KeyboardEvent });
  t.after(() => previous ? Object.defineProperty(globalThis, 'KeyboardEvent', previous) : delete globalThis.KeyboardEvent);
  const press = (init, at) => {
    h.at(at);
    const event = new KeyboardEvent('keydown', init);
    Object.defineProperty(event, 'target', { value: h.prompt });
    globalThis.document.dispatchEvent(event);
  };
  h.controls.forgetKeystrokes();
  press({ key: 'Enter' }, 1_000);
  assert.equal(h.controls.lastKeystrokeAt(), -Infinity);
  press({ key: 'Enter', keyCode: 229 }, 2_000);
  assert.equal(h.controls.lastKeystrokeAt(), 2_000);
  press({ key: 'Enter', isComposing: true }, 3_000);
  assert.equal(h.controls.lastKeystrokeAt(), 3_000);
});
