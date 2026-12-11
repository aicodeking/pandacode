import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';

async function fixture(t) {
  let now = 0, nextId = 0;
  const listeners = new Map(), frames = new Map(), timers = new Map();
  class Element {
    dataset = {};
    constructor(localName = 'textarea') { this.localName = localName; }
  }
  const globals = {
    HTMLElement: Element,
    document: {
      hidden: false,
      documentElement: { hasAttribute: name => name === 'data-streaming' },
      addEventListener: (type, listener) => listeners.set(type, listener),
    },
    requestAnimationFrame: callback => { frames.set(++nextId, callback); return nextId; },
    cancelAnimationFrame: id => frames.delete(id),
    setTimeout: (callback, delay) => { timers.set(++nextId, { callback, at: now + delay }); return nextId; },
    clearTimeout: id => timers.delete(id),
  };
  const originals = Object.getOwnPropertyDescriptors(globalThis);
  Object.assign(globalThis, globals);
  t.after(() => {
    for (const name of Object.keys(globals)) {
      if (originals[name]) Object.defineProperty(globalThis, name, originals[name]);
      else delete globalThis[name];
    }
  });
  t.mock.method(performance, 'now', () => now);
  const priority = await import(`../src/stream-priority.ts?${encodeURIComponent(t.name)}`);
  return {
    ...priority,
    prompt: new Element(),
    setHidden: hidden => { globals.document.hidden = hidden; listeners.get('visibilitychange')(); },
    edit: (target, type = 'input', extra = {}) => listeners.get(type)({ type, ...extra, composedPath: () => [target] }),
    advance: ms => {
      now += ms;
      for (const [id, { callback, at }] of timers) {
        if (at > now) continue;
        timers.delete(id);
        callback();
      }
    },
    flushFrame: () => {
      const pending = [...frames.values()];
      frames.clear();
      for (const callback of pending) callback();
      return pending.length;
    },
    frames,
    timers,
    now: () => now,
  };
}

function testComposer(name, run) {
  test(name, async t => run(await fixture(t)));
  test(`native composer: ${name}`, async t => {
    const composer = await fixture(t);
    composer.prompt.dataset.nativeInput = '1';
    await run(composer);
  });
}

testComposer('typing starts on editable keys and input, and skips modifier shortcuts', ({ prompt, edit, onTypingStart, typingRecently, typingQuietWait, frames, timers }) => {
  let calls = 0;
  const unsubscribe = onTypingStart(() => { calls++; });

  edit(new HTMLElement('div'), 'keydown', { key: 'a' });
  for (const shortcut of [{ key: 'Shift' }, { key: 'n', metaKey: true }, { key: 'k', ctrlKey: true }, { key: 'a', altKey: true }]) {
    edit(prompt, 'keydown', shortcut);
  }
  assert.equal(calls, 0);
  assert.equal(typingRecently(), false);
  assert.equal(typingQuietWait(), 0);

  for (const key of ['a', 'Backspace', 'Delete', 'Enter', 'Dead', 'Process']) edit(prompt, 'keydown', { key });
  edit(prompt, 'beforeinput', { inputType: 'insertCompositionText' });
  edit(prompt, 'input');
  assert.equal(calls, 8);
  assert.equal(typingRecently(), true);
  assert.equal(typingQuietWait(), 20);
  assert.equal(frames.size + timers.size, 0);

  unsubscribe();
  edit(prompt, 'keydown', { key: 'b' });
  assert.equal(calls, 8);
});

testComposer('only the first stream write after each edit waits for the post-frame slot', ({ prompt, edit, scheduleStreamWork, advance, flushFrame, frames, timers, now, typingRecently }) => {
  const writes = [];
  for (const stroke of [0, 250]) {
    edit(prompt, 'keydown', { key: 'a' });
    scheduleStreamWork('reply', () => assert.fail('replaced work ran'));
    for (const delay of [20, 33, 33]) {
      scheduleStreamWork('reply', () => {
        assert.equal(typingRecently(), true);
        writes.push(now());
      });
      advance(delay - 1);
      assert.equal(frames.size, 0);
      advance(1);
      assert.equal(flushFrame(), 1);
      if (delay === 20) {
        assert.notEqual(writes.at(-1), now());
        assert.equal(timers.size, 1);
        advance(0);
      }
      assert.equal(writes.at(-1), now());
      assert.equal(frames.size + timers.size, 0);
    }
    assert.equal(now(), stroke + 86);
    if (stroke === 0) advance(164);
  }
  assert.deepEqual(writes, [20, 53, 86, 270, 303, 336]);
});

testComposer('typing starts a fresh pace, cancels the queued frame, and protects the next 20 ms', ({ prompt, edit, scheduleStreamWork, advance, flushFrame, frames }) => {
  const writes = [];
  scheduleStreamWork('reply', () => writes.push('idle'));
  assert.equal(flushFrame(), 1);
  scheduleStreamWork('reply', () => writes.push('typing'));
  assert.equal(frames.size, 1);
  edit(prompt);
  assert.equal(flushFrame(), 0);
  advance(19);
  assert.equal(flushFrame(), 0);
  assert.deepEqual(writes, ['idle']);
  advance(1);
  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, ['idle']);
  advance(0);
  assert.deepEqual(writes, ['idle', 'typing']);
});

test('nested writes drain in the same frame and a requeued key waits for the next frame', async t => {
  const { scheduleStreamWork, cancelStreamWork, flushFrame, frames, timers } = await fixture(t);
  const writes = [];
  scheduleStreamWork('outer', () => {
    writes.push('outer');
    cancelStreamWork('cancelled');
    scheduleStreamWork('outer', () => writes.push('outer again'));
    scheduleStreamWork('inner', () => writes.push('inner'));
  });
  scheduleStreamWork('cancelled', () => assert.fail('cancelled work ran'));

  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, ['outer', 'inner']);
  assert.equal(frames.size, 1);
  assert.equal(timers.size, 0);
  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, ['outer', 'inner', 'outer again']);
  assert.equal(frames.size + timers.size, 0);
});

test('repeated typing holds stream work for at most 100 ms before the next frame', async t => {
  const { prompt, edit, scheduleStreamWork, advance, flushFrame, typingQuietWait, streamPaintGuard, now } = await fixture(t);
  const writes = [];
  const write = () => {
    assert.ok(typingQuietWait() > 0);
    assert.equal(streamPaintGuard()?.(), true);
    writes.push(now());
    if (writes.length === 1) scheduleStreamWork('reply', write);
  };

  edit(prompt);
  scheduleStreamWork('reply', write);
  for (let i = 1; i <= 20; i++) {
    advance(10);
    edit(prompt);
    assert.equal(flushFrame(), i % 10 === 0 ? 1 : 0);
    assert.equal(writes.length, Math.floor((i - 1) / 10));
    advance(0);
  }
  assert.deepEqual(writes, [100, 200]);
});

test('a pending reply paint keeps its deadline when completion and handoff arrive during continuous edits', async t => {
  const { prompt, edit, advance, flushFrame, now, ...priority } = await fixture(t);
  const source = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const schedule = source.match(/^function scheduleStreamPaint\([\s\S]*?^}/m)?.[0];
  assert.ok(schedule);
  const handoffs = [];
  const scope = {
    ...priority,
    state: { sessionId: 'reply', generation: 1 },
    transcriptVisible: () => true,
    STREAM_PAINT_KEY: 'reply',
    paintResponseHandoff: () => handoffs.push(now()),
    renderStream: () => assert.fail('the pending paint did not merge the handoff'),
  };
  const scheduleStreamPaint = new Function(...Object.keys(scope), `
    let pendingStreamPaint;
    function cancelStreamPaint() {
      pendingStreamPaint?.cancel?.();
      cancelStreamWork(STREAM_PAINT_KEY);
      pendingStreamPaint = undefined;
    }
    ${stripTypeScriptTypes(schedule)}
    return scheduleStreamPaint;
  `)(...Object.values(scope));

  edit(prompt);
  scheduleStreamPaint();
  for (let elapsed = 10; elapsed <= 100; elapsed += 10) {
    advance(10);
    edit(prompt);
    if (elapsed === 40) scheduleStreamPaint({ end: true });
    if (elapsed === 70) scheduleStreamPaint({ handoff: true });
    flushFrame();
    advance(0);
    assert.deepEqual(handoffs, elapsed < 100 ? [] : [100]);
  }
  assert.ok(priority.typingQuietWait() > 0);
});

function evaluateTypeScript(scope, code) {
  const js = stripTypeScriptTypes(`(() => { ${code} })()`, { mode: 'transform' });
  return new Function(...Object.keys(scope), `return ${js}`)(...Object.values(scope));
}

test('saved /btw and tile replies replace live content during continuous edits', async t => {
  const { prompt, edit, advance, flushFrame, now, ...priority } = await fixture(t);
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const btw = readFileSync(new URL('../src/btw-panel.ts', import.meta.url), 'utf8');
  const tileSource = readFileSync(new URL('../src/thread-tiles.ts', import.meta.url), 'utf8');
  const panelClass = btw.match(/^export (class BtwPanel\b[\s\S]*?^})/m)[1];
  const tilePaint = tileSource.match(/^  function cancelPaint\([\s\S]*?(?=^  function focus\()/m)[0];
  const tileEvent = tileSource.match(/^    (event\(id:[\s\S]*?^    }),$/m)[1];
  const acceptPage = main.match(/^  (acceptPage: async \(id, saved, generation\) => \{[\s\S]*?^  }),$/m)[1];
  const panelPaints = [], tilePaints = [];
  const BtwPanel = evaluateTypeScript(priority, `${panelClass}\nreturn BtwPanel;`);
  const btwPanel = new BtwPanel({ hydrateLive() {}, running: () => false });
  btwPanel.loadedFor = 'btw';
  btwPanel.root = { isConnected: true };
  btwPanel.update = () => panelPaints.push([now(), btwPanel.messages[0].content]);

  const tilePages = new Map();
  const tile = { dirty: false, onScreen: true, mirror: {} };
  const tileScope = {
    ...priority, tiles: new Map([['tile', tile]]), focused: 'main', DRAW_MS: 250,
    available: () => true, paintBar() {},
    host: { draw: id => tilePaints.push([now(), tilePages.get(id).messages[0].content]) },
  };
  const event = evaluateTypeScript(tileScope, `${tilePaint}\nreturn ({ ${tileEvent} }).event;`);
  const handoff = new Function('btwPanel', 'tilePages', 'tiles', 'state', `return ({ ${acceptPage} }).acceptPage;`)(
    btwPanel, tilePages, { has: id => id === 'tile', event }, { sessionId: 'main' },
  );

  edit(prompt);
  btwPanel.refresh();
  event('tile');
  const page = { messages: [{ id: 1, content: 'saved answer' }], hasOlder: false };
  await handoff('btw', page, 1);
  await handoff('tile', page, 1);
  for (let elapsed = 10; elapsed <= 100; elapsed += 10) {
    advance(10);
    edit(prompt);
    if (elapsed === 60) { btwPanel.refresh(); event('tile'); }
    flushFrame();
    advance(0);
    const expected = elapsed < 100 ? [] : [[100, 'saved answer']];
    assert.deepEqual(panelPaints, expected, '/btw handoff');
    assert.deepEqual(tilePaints, expected, 'tile handoff');
  }
  assert.ok(priority.typingQuietWait() > 0);
});

test('a materialized live sequence stays retired while later text can hydrate and append', async () => {
  const source = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const functions = ['materializeTurn', 'hydrateLiveText', 'applyLiveDelta'].map(name =>
    source.match(new RegExp(`^function ${name}\\([\\s\\S]*?^}`, 'm'))[0]);
  const { TailText } = await import('../src/tail-text.ts');
  const current = { body: new TailText(), bodyWritten: 0, thought: new TailText(), revision: 0 };
  const state = { sessionId: 'main', streams: new Map([['side', current]]) };
  const { materializeTurn, hydrateLiveText, applyLiveDelta } = evaluateTypeScript({ state, tilePages: new Map(), threadPages: new Map() }, `
    let transientId = -1;
    ${functions.join('\n')}
    return { materializeTurn, hydrateLiveText, applyLiveDelta };
  `);
  const snapshot = (liveMsgSeq, liveText) => hydrateLiveText(current, { liveMsgSeq, liveText });
  const delta = (liveMsgSeq, liveOffset, text) => applyLiveDelta(current, { liveMsgSeq, liveOffset, text });

  assert.equal(delta(4, 0, 'old'), true);
  assert.equal(snapshot(4, 'old reply'), true);
  materializeTurn('side', { id: 1 });
  assert.equal(snapshot(4, 'old reply'), false);
  assert.equal(delta(4, 0, 'old reply'), true);
  assert.equal(current.body.value, '');
  materializeTurn('side', { id: 2 });
  assert.equal(snapshot(3, 'older reply'), false);
  assert.equal(snapshot(4, 'old reply'), false);
  assert.equal(delta(5, 0, 'new'), true);
  assert.equal(snapshot(5, 'new answer'), true);
  assert.equal(snapshot(5, 'new'), false);
  assert.equal(delta(5, 4, 'answer!'), true);
  assert.equal(current.body.value, 'new answer!');
});

testComposer('edits before every post-frame timer cannot starve stream writes', ({ prompt, edit, scheduleStreamWork, advance, flushFrame, now }) => {
  const frameMs = 16;
  const maxHoldMs = 100;
  const writes = [];
  const write = () => {
    writes.push(now());
    scheduleStreamWork('reply', write);
  };

  edit(prompt);
  scheduleStreamWork('reply', write);
  for (let frame = 0; frame < 32; frame++) {
    advance(frameMs);
    flushFrame();
    // The frame has posted its timer, but input arrives before the timer runs.
    edit(prompt);
    advance(0);
  }

  const drainInterval = Math.ceil(maxHoldMs / frameMs) * frameMs;
  assert.deepEqual(writes, [1, 2, 3, 4].map(slot => slot * drainInterval));
});

testComposer('typing protects passive work for 20 ms and endTypingBurst releases it immediately', ({ prompt, edit, schedulePassiveWork, afterTypingQuiet, endTypingBurst, typingQuietWait, typingRecently, typingSessionWait, advance, flushFrame }) => {
  const writes = [];
  edit(prompt);
  assert.equal(typingQuietWait(), 20);
  assert.equal(typingRecently(), true);
  assert.equal(typingSessionWait(), 400);

  schedulePassiveWork('sidebar', () => writes.push('passive-1'));
  advance(19);
  assert.equal(flushFrame(), 0);
  assert.deepEqual(writes, []);

  advance(1);
  assert.equal(typingQuietWait(), 0);
  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, []);
  advance(0);
  assert.deepEqual(writes, ['passive-1']);

  edit(prompt);
  afterTypingQuiet(() => writes.push('passive-2'));
  advance(5);
  assert.deepEqual(writes, ['passive-1']);
  endTypingBurst();
  assert.equal(typingQuietWait(), 0);
  assert.equal(typingRecently(), false);
  assert.equal(flushFrame(), 1);
  advance(0);
  assert.deepEqual(writes, ['passive-1', 'passive-2']);
});

testComposer('streamPaintGuard protects echo outside a drain and aborts stale async commits on newer input', ({ prompt, edit, scheduleStreamWork, streamPaintGuard, endTypingBurst, advance, flushFrame }) => {
  edit(prompt);
  assert.equal(streamPaintGuard(), undefined);
  advance(19);
  assert.equal(streamPaintGuard(), undefined);

  let guard;
  scheduleStreamWork('reply', () => { guard = streamPaintGuard(); });
  advance(1);
  assert.equal(flushFrame(), 1);
  advance(0);
  assert.equal(guard?.(), true);

  edit(prompt);
  assert.equal(guard(), false);
  endTypingBurst();
  assert.equal(guard(), true);
  assert.equal(typeof streamPaintGuard(), 'function');
});

testComposer('visibility changes and endTypingBurst replace wakes and leave no idle frames or timers', ({ prompt, edit, scheduleStreamWork, endTypingBurst, setHidden, advance, flushFrame, frames, timers }) => {
  const writes = [];
  edit(prompt);
  scheduleStreamWork('reply', () => writes.push('released'));
  assert.equal(timers.size, 1);
  advance(20);
  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, []);
  assert.equal(timers.size, 1);
  endTypingBurst();
  assert.equal(timers.size, 0);
  assert.equal(flushFrame(), 1);
  assert.deepEqual(writes, ['released']);

  scheduleStreamWork('reply', () => writes.push('hidden'));
  assert.equal(frames.size, 1);
  setHidden(true);
  assert.equal(frames.size, 0);
  assert.equal(timers.size, 1);
  advance(0);
  assert.deepEqual(writes, ['released', 'hidden']);
  setHidden(false);
  assert.equal(frames.size + timers.size, 0);
});

test('cancelStreamWork clears pending frames and timers when the stream queue empties', async t => {
  const { prompt, edit, scheduleStreamWork, cancelStreamWork, advance, flushFrame, frames, timers } = await fixture(t);
  const queueReply = () => scheduleStreamWork('reply', () => assert.fail('cancelled work ran'));
  queueReply();
  assert.equal(frames.size, 1);
  cancelStreamWork('reply');
  assert.equal(frames.size + timers.size, 0);

  edit(prompt);
  queueReply();
  assert.equal(timers.size, 1);
  cancelStreamWork('reply');
  assert.equal(frames.size + timers.size, 0);

  queueReply();
  advance(20);
  assert.equal(frames.size, 1);
  cancelStreamWork('reply');
  assert.equal(frames.size + timers.size, 0);

  queueReply();
  assert.equal(flushFrame(), 1);
  assert.equal(timers.size, 1);
  cancelStreamWork('reply');
  assert.equal(frames.size + timers.size, 0);
});
