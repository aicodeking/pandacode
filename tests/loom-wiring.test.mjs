import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { decodeLgpFrame, decodeRenderSegment, renderSegmentToFragment } from '../src/render-segment.ts';

// Load the actual bridge, preview and sky loop. Substitute only the browser,
// shader loader and worker-backed viewer. No wall-clock waits or native IPC.
const moduleSource = source => ({ format: 'module', shortCircuit: true, source });
registerHooks({
  resolve(name, context, next) {
    if (context.parentURL?.endsWith('/thread-tiles.ts?desktop') && (name === './bridge' || name === './streaming-markdown')) {
      return { shortCircuit: true, url: new URL('./tile-native.mock', context.parentURL).href };
    }
    if (name === './dom.ts' && context.parentURL?.endsWith('/streaming-markdown.ts')) {
      return { shortCircuit: true, url: new URL('./tile-dom.mock', context.parentURL).href };
    }
    if (name === './scenes') name = './scenes/index';
    return next(/^\.\.?\/[\w/-]+$/.test(name) ? name + '.ts' : name, context);
  },
  load(url, context, next) {
    if (url.endsWith('/tile-native.mock')) return moduleSource(`
      export { scanBlocks } from './streaming-markdown.ts';
      export const nativeDesktop = true, loomCompileSegment = source => window.compileTile(source);
      export function streamMarkdown(node, text) { node.tail = text; }
      export function disposeStreamMarkdown(node) { node.tail = undefined; }
    `);
    if (url.endsWith('/tile-dom.mock')) return moduleSource(`
      export * from './dom.ts';
      export const markdownNodes = text => window.parseTileBlock(text);
    `);
    if (url.endsWith('.json')) return next(url, { ...context, importAttributes: { type: 'json' } });
    if (url.endsWith('.css')) return moduleSource('');
    if (url.endsWith('/sky-governor.ts')) {
      return moduleSource(stripTypeScriptTypes(readFileSync(new URL(url), 'utf8'), { mode: 'transform' }));
    }
    if (url.endsWith('/scenes/index.ts')) return moduleSource(`
      const sky = { id: 'sky', idleFps: () => 3, fallback: c => [c.top, c.mid, c.horizon] };
      export const SCENES = [sky], sceneById = () => sky, sceneFor = () => sky;
      export const fragmentOf = () => 'shader', loadFragment = async () => 'shader';
    `);
    if (url.endsWith('/scenes/gl.ts')) return moduleSource(`
      export const context = canvas => ({ gl: { ...window.gl, drawArrays() { window.draws++; window.charge?.(canvas); canvas.draws = (canvas.draws ?? 0) + 1; } }, programs: new Map(), pending: new Map() });
      export const programFor = () => ({ locations: {} }), liveRatio = () => 1;
      export const bufferSize = () => ({ width: 100, height: 100 }), STILL_RATIO = 1, STILL_QUALITY = 1;
      export function cachedStill() {}
      export { cachedStill as release, cachedStill as copyFrame, cachedStill as onEncodeCapacity,
        cachedStill as rememberStill, cachedStill as reserveEncode, cachedStill as keptStills,
        cachedStill as setEncodeTimeout, cachedStill as setStillBudget };
    `);
    if (url.endsWith('/diff-viewer.ts')) return moduleSource(`
      await window.importGate;
      export async function preloadDiffViewer() { window.starts++; }
    `);
    return next(url, context);
  },
});

class Element extends EventTarget {
  dataset = {};
  style = { setProperty() {} };
  clientWidth = 100;
  clientHeight = 100;
  children = [];
  append(...nodes) { this.children.push(...nodes); }
  appendChild(node) { this.append(node); }
  prepend(node) { this.children.unshift(node); }
  remove() {}
  hasAttribute(name) { return name === 'data-ready'; }
  setAttribute() {}
  removeAttribute() {}
  matches() { return false; }
  closest() { return null; }
  querySelector() { return null; }
  getBoundingClientRect() { return { width: 100, height: 100, left: 0, top: 0 }; }
}
class Observer { observe() {} disconnect() {} }
const frames = new Map(), timers = new Map();
let sequence = 0, now = 1000;
function schedule(queue, fn) { queue.set(++sequence, fn); return sequence; }
function flush(queue) {
  const callbacks = [...queue.values()];
  queue.clear();
  for (const fn of callbacks) fn(now);
}
const window = Object.assign(new EventTarget(), {
  setTimeout: fn => schedule(timers, fn), clearTimeout: id => timers.delete(id),
  starts: 0, draws: 0,
  gl: {
    useProgram() {}, viewport() {}, uniform1f() {}, uniform2f() {}, uniform3f() {}, uniform3fv() {},
    drawArrays() { window.draws++; },
  },
});
const document = Object.assign(new Element(), {
  hidden: false, documentElement: new Element(), getElementById: () => null,
  createElement: tag => tag !== 'template' ? Object.assign(new Element(), { tag }) : {
    set innerHTML(html) {
      this.content = { childNodes: [{ querySelector: () => ({ childNodes: [html] }) }],
        querySelectorAll: () => [html.replace(/<[^>]*>/g, '')] };
    },
  },
  createTreeWalker: data => ({ nextNode: () => { const node = data && { data }; data = ''; return node; } }),
  createDocumentFragment: () => new Element(), createTextNode: text => ({ text }),
});
Object.defineProperty(globalThis, 'localStorage', { value: { getItem: () => null, setItem() {}, removeItem() {} } });
Object.assign(globalThis, {
  document, window, NodeFilter: { SHOW_TEXT: 4 }, location: { search: '' }, Element, devicePixelRatio: 1,
  MutationObserver: Observer, ResizeObserver: class extends Observer { constructor(fn) { super(); this.fn = fn; } observe(layer) { layer.resize = this.fn; } }, IntersectionObserver: Observer,
  matchMedia: () => Object.assign(new EventTarget(), { matches: false }),
  requestAnimationFrame: fn => schedule(frames, fn), cancelAnimationFrame: id => frames.delete(id),
  setTimeout: window.setTimeout, clearTimeout: window.clearTimeout,
});
performance.now = () => now;
const bridge = await import('../src/bridge.ts');
const { defaultLoomGovernor: governor } = await import('../src/loom-governor.ts');
const { mountSky } = await import('../src/sky-window.ts');
const diff = await import('../src/diff-prefetch.ts');

function skyFixture(t) {
  const pane = new Element();
  const sky = mountSky(pane, new Element(), { wanted: () => true, streams: () => 0, fixedMinutes: 720 });
  t.after(() => sky.dispose());
  return { pane, sky };
}

test('sky samples display intervals, yields to input and visible streams, then resumes', t => {
  const { pane } = skyFixture(t);
  pane.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: 50, clientY: 50 }));
  const tick = ms => { now += ms; flush(frames); };
  tick(16);
  tick(16);
  assert.equal(governor.budgetMs, 5);
  tick(1000 / 120);
  assert.equal(governor.budgetMs, 2.5);
  assert.equal(window.draws, 3);
  governor.markInputActivity();
  tick(8);
  tick(8);
  assert.equal(window.draws, 3);
  let streamed = false;
  governor.enqueue({
    id: 'stream', kind: 'visible-stream', priority: 0, attentionProbability: 1,
    world: 'messages', frontier: 1, deadlineMs: Infinity, estimatedMs: 2.5,
    cancellable: false, run() { streamed = true; },
  });
  tick(150);
  assert.equal(streamed, true);
  assert.equal(window.draws, 3);
  assert.equal(governor.size, 0, 'a skipped draw must not retain the canvas');
  tick(8);
  assert.equal(window.draws, 4);
});

test('four moving skies share one 2.5 ms frame at 120 Hz and deferred tiles paint next', t => {
  const panes = Array.from({ length: 4 }, () => new Element());
  for (const pane of panes) {
    const sky = mountSky(pane, new Element(), { wanted: () => true, streams: () => 0, tileRoot: pane, fixedMinutes: 720 });
    t.after(() => sky.dispose());
    pane.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: 50, clientY: 50 }));
  }
  governor.recordFrameDelta(1000 / 120);
  for (let i = 0; i < 4; i++) {
    const before = window.draws;
    now += 1000 / 120;
    flush(frames);
    assert.equal(governor.budgetMs, 2.5);
    assert.equal(window.draws - before, 2, 'two 1 ms draws fit per display frame');
    if (i === 1) assert.ok(panes.every(pane => !pane.children[0].children[0].hidden), 'no tile starves');
  }
});

test('diff intent yields to reader input and cancels across thread switches, even with the same scene', async t => {
  const { sky } = skyFixture(t);
  sky.setThread('A');
  const intent = async () => {
    diff.preloadDiffsAfterPaint();
    flush(frames);
    flush(timers);
    await import('../src/loom-governor.ts');
  };
  const gate = Promise.withResolvers();
  window.importGate = gate.promise;
  const enqueued = t.mock.method(governor, 'enqueue');
  t.mock.method(document, 'closest', () => document);
  document.dispatchEvent(new Event('keydown'));
  await intent();
  assert.equal(enqueued.mock.calls[0].arguments[0].kind, 'prefetch-diff');
  assert.equal(enqueued.mock.calls[0].result, false);

  now += 151;
  diff.preloadDiffsAfterPaint();
  flush(frames);
  sky.setThread('B');
  sky.setThread('A');
  flush(timers);
  assert.equal(enqueued.mock.callCount(), 1, 'stale timer is inert after A → B → A');

  await intent();
  assert.equal(enqueued.mock.calls[1].result, true);
  sky.setThread('C');
  gate.resolve();
  await import('../src/diff-viewer.ts');
  assert.equal(window.starts, 0, 'late module cannot launch a stale worker pool');
  await intent();
  await import('../src/diff-viewer.ts');
  assert.equal(governor.size, 1);
  diff.noteDiffThread('D');
  assert.equal(governor.size, 0, 'switch immediately cancels queued worker startup');
  flush(frames);
  assert.equal(window.starts, 0);
  await intent();
  await import('../src/diff-viewer.ts');
  sky.setThread('D'); // the lazy sky finishes mounting on the already selected thread
  assert.equal(governor.size, 1, 'first sky paint preserves a same-thread hover');
  flush(frames);
  assert.equal(window.starts, 1);
  await intent();
  assert.equal(window.starts, 1, 'warm engine is shared');
});

test('preview compile sends LMRS v1 bytes through the real decoder and DOM builder', async () => {
  assert.equal(bridge.preview, true);
  const body = '<img onerror=evil()> 🐼';
  const bytes = await bridge.loomCompileSegment('# Heading\n\n' + body);
  assert.ok(bytes instanceof Uint8Array);
  assert.deepEqual([...bytes.slice(0, 8)], [76, 77, 82, 83, 1, 0, 0, 0]);
  const fragment = renderSegmentToFragment(decodeRenderSegment(bytes), document);
  assert.deepEqual(fragment.children.map(node => [node.tag, node.children]), [
    ['h1', [{ text: 'Heading' }]], ['p', [{ text: body }]],
  ]);
  assert.deepEqual(decodeRenderSegment(await bridge.loomCompileSegment('')), { strings: [], ops: [] });
});

test('preview diff headers take precedence over added and removed lines', async () => {
  const text = 'diff --git a/x b/x\nindex 111..222 100644\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n';
  for (const language of ['diff', 'patch']) {
    const frame = decodeLgpFrame(await bridge.loomCompileHighlights(language, text));
    assert.deepEqual([...frame.palette], [11, 0, 11, 11, 11, 10, 9]);
  }
});

test('preview highlights cover UTF-16 lines and governor snapshots are independent', async () => {
  const text = '@@ patch\n+🐼\r\n-old\n';
  const frame = decodeLgpFrame(await bridge.loomCompileHighlights('Diff', text));
  assert.equal(frame.text, text);
  assert.deepEqual([...frame.runEnds], [9, 5, 5]);
  assert.deepEqual([...frame.palette], [11, 9, 10]);
  assert.equal(decodeLgpFrame(await bridge.loomCompileHighlights('ts', '')).text, '');
  assert.equal(await bridge.loomCompileHighlights('unknown', 'text'), null);
  assert.equal(await bridge.loomCompileHighlights('ts', '界'.repeat(350000)), null);
  assert.equal(await bridge.loomCompileHighlights('ts', '\n'.repeat(65537)), null);
  const stats = await bridge.loomMemoryGovernorStats();
  assert.equal(stats.cap, 384 * 1024 * 1024);
  assert.deepEqual(stats.classes[0], ['McpIngress', 0, 64 * 1024 * 1024]);
  assert.deepEqual(stats.classes[2], ['ToolImages', 0, 256 * 1024 * 1024]);
  stats.classes.length = 0;
  assert.equal((await bridge.loomMemoryGovernorStats()).classes.length, 6);
});

test('native highlights retain the raw buffer and tolerate unavailable or malformed replies', async t => {
  const raw = (await bridge.loomCompileHighlights('ts', 'hello')).buffer;
  const stats = await bridge.loomMemoryGovernorStats();
  const calls = [], replies = [raw, new ArrayBuffer(20), null];
  window.__TAURI_INTERNALS__ = { invoke(command, args) {
    calls.push([command, args]);
    if (command === 'loom_memory_governor_stats') return stats;
    if (replies.length) return replies.shift();
    throw new Error('unsupported');
  } };
  t.after(() => { delete window.__TAURI_INTERNALS__; });
  const native = await import('../src/bridge.ts?highlights');
  assert.equal(await native.loomMemoryGovernorStats(), stats);
  assert.equal((await native.loomCompileHighlights('ts', 'hello')).buffer, raw);
  assert.deepEqual(calls, [['loom_memory_governor_stats', {}], ['loom_compile_highlights', { language: 'ts', source: 'hello' }]]);
  for (let i = 0; i < 3; i++) assert.equal(await native.loomCompileHighlights('ts', 'hello'), null);
});

test('native highlights reject LGP1 frames whose header disagrees with the payload', async t => {
  const frame = (version, size, count, length = 20 + size + count * 9) => {
    const bytes = new Uint8Array(length);
    const view = new DataView(bytes.buffer);
    view.setUint32(0, 0x3150474c, true);
    view.setUint32(4, version, true);
    view.setUint32(8, size, true);
    view.setUint32(12, count, true);
    return bytes;
  };
  const valid = frame(1, 4, 1);
  const replies = [valid, frame(1, 1_048_577, 0), frame(1, 0, 65_537), frame(1, 4, 1, 32), frame(2, 4, 1)];
  window.__TAURI_INTERNALS__ = { invoke: () => replies.shift() };
  t.after(() => { delete window.__TAURI_INTERNALS__; });
  const native = await import('../src/bridge.ts?lgp-header');
  assert.equal(await native.loomCompileHighlights('ts', 'x'), valid, 'control: a consistent frame passes');
  for (const label of ['size over 1 MiB', 'count over 65536', 'length mismatch', 'version 2']) {
    assert.equal(await native.loomCompileHighlights('ts', 'x'), null, label);
  }
  assert.equal(replies.length, 0);
});

test('production observation follows the visible thread, side task, tiles and selected worker', async () => {
  // Run the real reporter without booting the rest of the desktop shell.
  const source = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const reporter = source.match(/function reportVisibleSessions\([\s\S]*?\n\}/)[0];
  const observations = [], reports = [];
  const env = {
    state: { sessionId: 'main', inspector: true, inspectorTab: 'btw' },
    transcriptVisible: () => true, inspectorSuppressed: false, btwSideTask: () => ({ id: 'side' }),
    visibleTileIds: () => new Set(['main', 'tile', 'draft']), isPendingDraft: id => id === 'draft',
    architectView: { selectedWorkerSessionId: () => 'worker' },
    webMode: false, webSocketViewerId: null, webViewerId: null,
    loomSetObservedSessions: async (...args) => { observations.push(args); throw new Error('optional'); },
    call: async (...args) => { reports.push(args); },
  };
  const report = new Function(...Object.keys(env), `
    let visibleReportsReady = true, visibleSessionReport = '', visibleSessionGen = 0;
    let visibleSessionRequest, visibleBtwSession;
    ${stripTypeScriptTypes(reporter)}
    return reportVisibleSessions;
  `)(...Object.values(env));
  await report();
  await report();
  assert.deepEqual(observations, [[['main', 'side', 'tile', 'worker'], 'main']]);
  assert.equal(reports.length, 1);
  assert.equal(reports[0][0], 'set_visible_session');
  assert.deepEqual(reports[0][1].extraSessionIds, ['tile', 'worker']);
});

test('preview tool output is scoped by session, message and role', async () => {
  assert.match(await bridge.getToolOutput('session-1', 5), /Sample output/);
  assert.equal(await bridge.getToolOutput('session-2', 5), null);
  assert.equal(await bridge.getToolOutput('session-1', 1), null);
});

test('preview observation, interference, telemetry and sealed summary search share state', async () => {
  const before = await bridge.loomTelemetry();
  await bridge.loomSetObservedSessions(['session-1', 'session-1', ''], 'session-2');
  await bridge.loomCompileSegment('hello');
  assert.deepEqual(await bridge.loomTelemetry(), {
    observedSessions: 2, foldedText: 0, foldedTools: 0, writePaths: 0, compiledSegments: before.compiledSegments + 1,
  });
  assert.deepEqual(await bridge.loomInterferenceReport(), []);
  await bridge.loomSetObservedSessions([]);
  assert.equal((await bridge.loomTelemetry()).observedSessions, 0);

  assert.deepEqual(await bridge.loomSearchCold('search'), []);
  await bridge.loomSealSessionCold('session-1');
  await bridge.loomSealSessionCold('session-1'); // A reseal replaces the summary, as native does.
  assert.deepEqual(await bridge.loomSearchCold('Search feels a little sl', 1), ['session-1']);
  assert.deepEqual(await bridge.loomSearchCold('search', 0), []);
  assert.deepEqual(await bridge.loomSearchCold('  '), []);
  assert.deepEqual(await bridge.loomSearchCold('sample output'), [], 'tool output stays outside the index');
  await assert.rejects(bridge.loomSealSessionCold('missing'), /Task not found/);
  await bridge.call('delete_session', { sessionId: 'session-1' });
  assert.deepEqual(await bridge.loomSearchCold('search'), [], 'deletion retires the cold summary');
});

test('preview archive seals settled tasks and a reseal replaces the cold summary', async () => {
  // Native update_session and archive_codex_task seal an archived settled task; a reseal replaces its document.
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), []);
  await bridge.call('update_session', { sessionId: 'session-4', archived: true });
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), ['session-4'], 'update_session archive seals');
  await bridge.call('update_session', { sessionId: 'session-4', archived: false });

  await bridge.call('orchestration_threads', { sessionId: 'session-4', ids: [] }); // Installs the sample message hooks.
  window.__machineWake('session-4');
  assert.deepEqual(await bridge.loomSearchCold('combined report'), [], 'the earlier summary predates the new content');
  await bridge.call('archive_codex_task', { sessionId: 'session-4' });
  assert.deepEqual(await bridge.loomSearchCold('combined report'), ['session-4'], 'archive_codex_task reseals');
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), ['session-4']);
  await bridge.loomSealSessionCold('session-4');
  assert.deepEqual(await bridge.loomSearchCold('combined report'), ['session-4'], 'an explicit reseal replaces, never throws');
  await bridge.call('update_session', { sessionId: 'session-4', archived: false });

  const draft = await bridge.call('create_session', { projectId: 'project-1', provider: 'codex', model: '', mode: 'ask', draft: true });
  await assert.rejects(bridge.loomSealSessionCold(draft.id), /Only a settled task can be sealed/);
  await bridge.call('update_session', { sessionId: draft.id, archived: true });
  assert.deepEqual(await bridge.loomSearchCold('new conversation'), [], 'a draft is never sealed on archive');
  await bridge.call('delete_session', { sessionId: draft.id });
});

test('preview completing a task seals its cold summary and reopening retires it', async () => {
  // Native launch settles archived tasks to completed, so completion is what keeps a transcript searchable.
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), []);
  await bridge.call('set_task_stage', { sessionId: 'session-4', stage: 'completed' });
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), ['session-4'], 'completion seals');
  await bridge.call('set_task_stage', { sessionId: 'session-4', stage: 'review' });
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), [], 'reopening to review retires the summary');

  await bridge.call('set_task_stage', { sessionId: 'session-4', stage: 'completed' });
  await bridge.call('update_session', { sessionId: 'session-4', archived: true });
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), ['session-4']);
  await bridge.call('update_session', { sessionId: 'session-4', archived: false });
  assert.deepEqual(await bridge.loomSearchCold('native workspace'), [], 'restoring retires the summary');
});

test('native bridge passes the command arguments and wraps raw ArrayBuffer without copying', async t => {
  const calls = [];
  const buffer = (await bridge.loomCompileSegment('raw')).buffer;
  window.__TAURI_INTERNALS__ = {
    invoke(command, args) {
      calls.push([command, args]);
      if (command === 'loom_compile_segment') return buffer;
    },
  };
  t.after(() => { delete window.__TAURI_INTERNALS__; });
  const native = await import('../src/bridge.ts?raw');
  await native.getToolOutput('a', 42);
  await native.loomSetObservedSessions(['a'], 'b');
  const segment = await native.loomCompileSegment('raw');
  assert.ok(segment instanceof Uint8Array);
  assert.equal(segment.buffer, buffer);
  await native.loomInterferenceReport();
  await native.loomSealSessionCold('a');
  await native.loomSearchCold('query', 4);
  await native.loomTelemetry();
  assert.deepEqual(calls, [
    ['get_tool_output', { sessionId: 'a', messageId: 42 }],
    ['loom_set_observed_sessions', { visible: ['a'], inspector: 'b' }],
    ['loom_compile_segment', { markdown: 'raw' }],
    ['loom_interference_report', {}],
    ['loom_seal_session_cold', { sessionId: 'a' }],
    ['loom_search_cold', { query: 'query', limit: 4 }],
    ['loom_telemetry', {}],
  ]);
});

test('idle tile timers and simultaneous resizes share the 120 Hz budget fairly', t => {
  governor.recordFrameDelta(1000 / 120);
  const layers = Array.from({ length: 4 }, () => {
    const pane = new Element();
    const sky = mountSky(pane, new Element(), { wanted: () => true, streams: () => 0, tileRoot: pane, fixedMinutes: 720 });
    t.after(() => sky.dispose());
    pane.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: 50, clientY: 50 }));
    pane.dispatchEvent(new Event('pointerleave'));
    return pane.children[0];
  });
  const counts = () => layers.map(layer => layer.children[0].draws ?? 0);
  now += 200;
  for (let pair = 0; pair < 5; pair++) {
    const before = counts();
    for (let tick = 0; tick < 2; tick++) {
      const start = window.draws;
      now += tick ? 1000 / 120 : 125;
      flush(frames);
      if (!tick && pair) flush(timers);
      assert.equal(window.draws - start, 2);
    }
    assert.deepEqual(counts(), before.map(n => n + 1));
  }
  now += 1000 / 120;
  const before = window.draws;
  for (const layer of layers) layer.resize([]);
  assert.equal(window.draws - before, 2);
  now += 1000 / 120;
  flush(frames);
  assert.equal(window.draws - before, 4);
});

for (const moving of [false, true]) {
  test(moving ? '120 Hz moving sky cannot starve three idle timers' : '120 Hz staggered idle timers share display slots fairly', t => {
    governor.recordFrameDelta(1000 / 120);
    const due = new Map();
    t.mock.method(window, 'setTimeout', (fn, delay) => schedule(due, { fn, at: now + delay }));
    t.mock.method(window, 'clearTimeout', id => due.delete(id));
    let pointer;
    const canvases = Array.from({ length: 4 }, (_, i) => {
      const pane = new Element();
      const sky = mountSky(pane, new Element(), { wanted: () => true, streams: () => 0, tileRoot: pane, fixedMinutes: 720 });
      t.after(() => sky.dispose());
      pane.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: 50, clientY: 50 }));
      if (!moving || i) pane.dispatchEvent(new Event('pointerleave'));
      else pointer = pane;
      if (!moving) { now += 1; flush(frames); }
      return pane.children[0].children[0];
    });
    const idle = canvases.slice(Number(moving));
    const start = now;
    window.charge = canvas => { if (moving && canvas === canvases[0]) now += 1.6; };
    document.timeline = {};
    t.after(() => { delete window.charge; delete document.timeline; });
    const last = idle.map(() => 0);
    for (let frame = 1; frame <= 240; frame++) {
      const before = window.draws, counts = idle.map(c => c.draws ?? 0);
      document.timeline.currentTime = now = start + frame * 1000 / 120;
      pointer?.dispatchEvent(Object.assign(new Event('pointermove'), { clientX: frame % 80 + 10, clientY: 50 }));
      flush(frames);
      for (const [id, item] of due) if (item.at <= now) { due.delete(id); item.fn(); }
      assert.ok(window.draws - before <= 2);
      idle.forEach((c, i) => {
        if (c.draws > counts[i]) last[i] = frame;
        assert.ok(frame - last[i] <= 17, 'idle tile missed a batch');
      });
    }
    const counts = idle.map(c => c.draws);
    assert.ok(Math.max(...counts) - Math.min(...counts) <= 1);
    assert.ok(canvases.every(c => !c.hidden));
    if (moving) assert.ok(canvases[0].draws > 180);
  });
}

test('saved tool expansion hydrates a long escaped output once without changing the compact message', async () => {
  const { decodeToolActivity, renderToolGroup, renderToolActivity } = await import('../src/tool-activity.ts');
  const output = 'x'.repeat(25000) + '<end>';
  const content = JSON.stringify({ type: 'tool_activity', version: 1, id: 'call', name: 'custom',
    status: 'completed', input: '', output: '', outputDeferred: true, outputBytes: output.length });
  const message = Object.freeze({ id: 5, sessionId: 'session-1', content });
  assert.equal(decodeToolActivity(content).outputDeferred, true);
  assert.equal(decodeToolActivity(content).outputBytes, output.length);
  for (const lazy of [true, false]) {
    assert.match(renderToolGroup([{ content, key: 'call', id: '5' }], false, false, lazy), /data-tool-msg-id="5"/);
  }
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  const calls = [];
  const fetchOutput = async (...args) => { calls.push(args); return output; };
  for (const lazy of [true, false]) {
    const tool = disclosure(lazy);
    await Promise.all([hydrateToolBody(tool, [message], fetchOutput), hydrateToolBody(tool, [message], fetchOutput)]);
    assert.match(tool.result, /x{25000}&lt;end&gt;/);
    assert.equal(decodeToolActivity(message.content).output, '');
  }
  assert.deepEqual(calls, [['session-1', 5]]);
});

function disclosure(lazy = false) {
  const body = { dataset: lazy ? { toolBody: '5' } : {}, removeAttribute() { delete this.dataset.toolBody; },
    replaceChildren(html) { tool.result = html; } };
  const tool = { querySelector: () => body, dataset: { toolMsgId: '5', toolKey: 'call' }, isConnected: true };
  return tool;
}

test('same-size running and completed snapshots hydrate independently and refresh Find', async () => {
  const { hydrateToolBody, findCounter } = await import('../src/transcript-host.ts');
  const counts = findCounter({});
  const prefix = 'x'.repeat(20000);
  const snapshot = status => Object.freeze({ id: 5, sessionId: 'changing', role: 'tool',
    content: JSON.stringify({ type: 'tool_activity', version: 1, id: 'call', name: 'custom', status,
      input: '', output: prefix, outputDeferred: true, outputBytes: 20005 }) });
  const tool = disclosure(), running = snapshot('running'), completed = snapshot('completed');
  let calls = 0;
  const fetchOutput = async () => prefix + (++calls === 1 ? 'tailA' : 'tailB');
  await hydrateToolBody(tool, [running], fetchOutput, counts.setToolOutput);
  assert.ok(tool.result.includes('tailA'));
  assert.equal(counts.count(completed, 'tailB', true), 0);
  await hydrateToolBody(tool, [completed], fetchOutput, counts.setToolOutput);
  assert.equal(calls, 2);
  assert.ok(tool.result.includes('tailB') && !tool.result.includes('tailA'));
  assert.equal(counts.count(completed, 'tailB'), 1);
  const late = Promise.withResolvers();
  const pending = hydrateToolBody(tool, [running], () => late.promise);
  await hydrateToolBody(tool, [completed], fetchOutput);
  late.resolve(prefix + 'tailA');
  await pending;
  assert.ok(tool.result.includes('tailB'));
  assert.equal(calls, 2);
});

test('main, worker and launcher route saved message ids into shared hydration', () => {
  const read = name => readFileSync(new URL('../src/' + name + '.ts', import.meta.url), 'utf8');
  const main = read('main').match(/function fillToolBody\([\s\S]*?\n\}/)[0];
  const requests = [];
  const fill = new Function('hydrateToolBody', 'state', 'getToolOutput', 'findCounts',
    stripTypeScriptTypes(main) + '; return fillToolBody')((...args) => requests.push(args.slice(2)), { messages: [] }, 'fetch', { setToolOutput: 'find' });
  for (const open of [false, true]) fill({ open, closest: () => null });
  assert.deepEqual(requests, [[undefined, 'find'], ['fetch', 'find']]);
  assert.match(read('architect'), /renderToolActivity\(tool, 'tool:' \+ tool.id, undefined, String\(message.id\)/);
  assert.match(read('architect'), /architect-worker-history'\)!.addEventListener\('toggle',[^}]*hydrateToolBody\(tool, .*historyMessages.*getToolOutput/);
  assert.match(read('overlay-thread'), /renderToolGroup\(run.items.map.*id:String\(message.id\)/);
  assert.match(read('overlay-thread'), /history.addEventListener\('toggle',[^}]*hydrateToolBody\(tool, .*messages[^}]*overlayCall<string \| null>\('get_tool_output'/);
});

test('diff navigation records real transitions and predicts repeat visits before recording', async t => {
  const { ThreadPredictor } = await import('../src/loom-governor.ts');
  const record = t.mock.method(ThreadPredictor.prototype, 'recordTransition');
  const predict = t.mock.method(ThreadPredictor.prototype, 'predict');
  diff.noteDiffThread(null);
  for (const id of ['one', 'two', 'two', 'one', 'two']) {
    diff.noteDiffThread(id);
    await import('../src/loom-governor.ts');
  }
  assert.deepEqual(record.mock.calls.map(call => call.arguments), [['one', 'two'], ['two', 'one'], ['one', 'two']]);
  assert.deepEqual(predict.mock.calls.map(call => call.result), [undefined, undefined, 'two']);
});

function completedTool(output, deferred = true) {
  return Object.freeze({ id: 5, sessionId: 'worker', role: 'tool',
    content: JSON.stringify({ type: 'tool_activity', version: 1, id: 'call', name: 'custom', status: 'completed',
      input: deferred ? '' : output, output, outputDeferred: deferred, outputBytes: Buffer.byteLength(output) + (deferred ? 5 : 0) }) });
}

test('equal-length completed replacements with identical previews fetch their own tails', async () => {
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  const prefix = 'x'.repeat(20000), tool = disclosure();
  const calls = [];
  const fetch = async (...args) => { calls.push(args); return prefix + (calls.length === 1 ? 'tailA' : 'tailB'); };
  for (const tail of ['tailA', 'tailB']) {
    const message = completedTool(prefix);
    await hydrateToolBody(tool, [message], fetch);
    assert.ok(tool.result.includes(prefix + tail));
    await hydrateToolBody(disclosure(), [message], fetch);
  }
  assert.deepEqual(calls, [['worker', 5], ['worker', 5]]);
});

test('failed or missing replacement output drops stale text and permits a retry', async () => {
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  for (const fetch of [async () => null, async () => { throw new Error('offline'); }]) {
    const tool = disclosure(), next = completedTool('current preview');
    await hydrateToolBody(tool, [completedTool('old preview')], async () => 'stale tail');
    assert.match(tool.result, /stale tail/);
    await hydrateToolBody(tool, [next], fetch);
    assert.doesNotMatch(tool.result, /stale tail/);
    assert.match(tool.result, /current preview/);
    await hydrateToolBody(tool, [next], async () => 'retried tail');
    assert.match(tool.result, /retried tail/);
  }
});

test('Find retains both multibyte tool matches across expansion without IPC', async () => {
  const { findCounter, hydrateToolBody } = await import('../src/transcript-host.ts');
  const message = completedTool('界'.repeat(7000) + 'needle', false);
  const counts = findCounter({}), tool = disclosure(true);
  assert.equal(counts.count(message, 'needle', true), 2);
  await hydrateToolBody(tool, [message], assert.fail, counts.setToolOutput);
  assert.equal(tool.result.match(/needle/g).length, 2);
  assert.equal(counts.count(message, 'needle'), 2);
});

for (const open of [false, true]) {
  test('worker repaint hydrates a completed saved tool ' + (open ? 'already open' : 'on expansion'), async () => {
    const { decodeToolActivity, renderToolActivity } = await import('../src/tool-activity.ts');
    const { hydrateToolBody } = await import('../src/transcript-host.ts');
    const source = readFileSync(new URL('../src/architect.ts', import.meta.url), 'utf8');
    // Exercise the history handoff, full paintLive method and captured toggle
    // listener without constructing the rest of the team panel.
    const handoff = source.match(/const current = this.live.get\(worker.sessionId\);\s+if \(tool.status[^;]+;\s+article.dataset.savedToolId[^;]+; article.innerHTML[^;]+;/)[0];
    const repaint = source.match(/private paintLive\(\)[\s\S]*?\n  \}/)[0];
    const listener = source.match(/panel.querySelector\('.architect-worker-history'\)!.addEventListener\('toggle'[\s\S]*?}, true\);/)[0];
    const message = completedTool('x'.repeat(20000)), tool = decodeToolActivity(message.content);
    let details, toggle;
    const article = {
      dataset: { messageId: '5' }, querySelector: () => details,
      set innerHTML(html) {
        details = disclosure();
        details.dataset.toolMsgId = html.match(/data-tool-msg-id="([^"]+)"/)?.[1];
      },
    };
    const history = { children: [article], addEventListener: (_, fn) => { toggle = fn; } };
    const panel = { querySelector: selector => selector === '.architect-worker-history' ? history : new Element() };
    const worker = { id: 'w', sessionId: 'worker', status: 'running' };
    const live = { tools: new Map([['call', { ...tool, status: 'running' }]]), inputs: new Map() };
    const calls = [];
    const env = { panel, worker, article, message, tool, renderToolActivity, hydrateToolBody,
      bindFileLinkContext() {}, streamMarkdown() {}, messageActionsHtml() {},
      async getToolOutput(...args) { calls.push(args); return tool.output + 'tailB'; } };
    const View = new Function(...Object.keys(env), stripTypeScriptTypes(`
      class View {
        install() { ${listener} }
        save() { ${handoff} }
        ${repaint}
      }
    `) + '; return View')(...Object.values(env));
    const view = Object.assign(new View(), { panel, worker: () => worker, options: {}, needsApproval: () => false,
      live: new Map([['worker', live]]), paintedWorker: 'w', paintedTools: new Map(), historyMessages: new Map([[5, message]]) });
    view.install();
    view.save();
    assert.equal(live.tools.get('call').status, 'completed');
    details.open = open;
    const previous = details;
    view.paintLive();
    assert.notEqual(details, previous);
    assert.equal(details.dataset.toolMsgId, '5');
    assert.equal(Boolean(details.open), open);
    assert.equal(calls.length, Number(open));
    details.open = true;
    toggle({ target: details });
    await Promise.resolve();
    await Promise.resolve();
    assert.deepEqual(calls, [['worker', 5]]);
    assert.ok(details.result.includes('tailB'));
  });
}

test('Find fills a closed remount synchronously from the hydrated snapshot', async t => {
  const { hydrateToolBody, findCounter, fillMatchingToolBodies } = await import('../src/transcript-host.ts');
  const prefix = 'x'.repeat(20000), message = completedTool(prefix), counts = findCounter({});
  let calls = 0;
  await hydrateToolBody(disclosure(true), [message], async () => { calls++; return prefix + 'needle'; }, counts.setToolOutput);
  const tool = disclosure(true), body = tool.querySelector();
  globalThis.HTMLDetailsElement = class {};
  t.after(() => { delete globalThis.HTMLDetailsElement; });
  body.parentElement = Object.setPrototypeOf(tool, HTMLDetailsElement.prototype);
  tool.open = false;
  assert.equal(counts.count(message, 'needle'), 1);
  fillMatchingToolBodies({ querySelectorAll: () => [body] }, 'needle', [message], counts.count);
  assert.equal(tool.result.match(/needle/g).length, 1);
  body.replaceChildren = assert.fail;
  tool.open = true;
  await hydrateToolBody(tool, [message], assert.fail, counts.setToolOutput);
  assert.equal(calls, 1);
});

test('Find fills a closed remount of a running tool and opening still refreshes its output', async t => {
  const { hydrateToolBody, findCounter, fillMatchingToolBodies } = await import('../src/transcript-host.ts');
  const prefix = 'x'.repeat(20000), preview = completedTool(prefix), counts = findCounter({});
  const message = Object.freeze({ ...preview, content: preview.content.replace('completed', 'running') });
  let calls = 0;
  const fetch = async () => prefix + (++calls === 1 ? 'needle' : 'latest');
  await hydrateToolBody(disclosure(true), [message], fetch, counts.setToolOutput);
  const tool = disclosure(true), body = tool.querySelector();
  globalThis.HTMLDetailsElement = class {};
  t.after(() => { delete globalThis.HTMLDetailsElement; });
  body.parentElement = Object.setPrototypeOf(tool, HTMLDetailsElement.prototype);
  tool.open = false;
  assert.equal(counts.count(message, 'needle'), 1);
  fillMatchingToolBodies({ querySelectorAll: () => [body] }, 'needle', [message], counts.count);
  assert.equal(tool.result.match(/needle/g)?.length, 1);
  const eager = Object.setPrototypeOf(disclosure(), HTMLDetailsElement.prototype);
  eager.querySelector().parentElement = eager;
  fillMatchingToolBodies({ querySelectorAll: () => [eager.querySelector()] }, 'needle', [message], counts.count);
  assert.match(eager.result, /needle/);
  assert.equal(calls, 1);
  tool.open = true;
  await hydrateToolBody(tool, [message], fetch, counts.setToolOutput);
  assert.equal(calls, 2);
  assert.match(tool.result, /latest/);
  assert.equal(counts.count(message, 'needle'), 0);
});

test('a short terminal replacement cancels an outstanding running output', async () => {
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  const tool = disclosure(true), late = Promise.withResolvers(), preview = completedTool('pending');
  const running = { ...preview, content: preview.content.replace('completed', 'running') };
  const pending = hydrateToolBody(tool, [running], () => late.promise);
  await hydrateToolBody(tool, [completedTool('done', false)], assert.fail);
  late.resolve('obsolete');
  await pending;
  assert.match(tool.result, /done/);
  assert.doesNotMatch(tool.result, /obsolete/);
});

test('preview truncation preserves Unicode and hydrated Find reaches past 262144 units', async () => {
  const { renderToolActivity, decodeToolActivity } = await import('../src/tool-activity.ts');
  const { hydrateToolBody, findCounter } = await import('../src/transcript-host.ts');
  const output = 'x'.repeat(262143) + '🙂needle';
  const message = completedTool(output.slice(0, 20000)), tool = disclosure(true), counts = findCounter({});
  const preview = renderToolActivity({ ...decodeToolActivity(message.content), output }, 'call', undefined, '5', 262144);
  assert.ok(preview.isWellFormed() && preview.includes('[Display truncated]'));
  await hydrateToolBody(tool, [message], async () => output, counts.setToolOutput);
  assert.ok(tool.result.isWellFormed() && tool.result.includes(output));
  assert.equal(counts.count(message, 'needle'), 1);
});

const sourceOf = name => readFileSync(new URL('../src/' + name + '.ts', import.meta.url), 'utf8');

test('worker and launcher replace identical deferred previews only on snapshot change', async () => {
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  const reuse = sourceOf('architect').match(/if \((previous && painted\?\.content[^{}]+)\) \{/)[1];
  const redraw = sourceOf('overlay-thread').match(/if \((!previous \|\| previous.length !== turn.activity.length[^{}]+)\) \{/)[1];
  for (const replace of [
    new Function('painted', 'message', 'const previous = true; return !(' + reuse + ')'),
    new Function('a', 'b', 'const previous = [a], turn = { activity: [b] }; return ' + redraw),
  ]) {
    const a = completedTool('preview'), b = completedTool('preview');
    assert.equal(replace(a, a), false);
    let row = disclosure();
    await hydrateToolBody(row, [a], async () => 'tailA');
    assert.match(row.result, /tailA/);
    if (replace(a, b)) {
      row = disclosure();
      await hydrateToolBody(row, [b], async () => 'tailB');
    }
    assert.match(row.result, /tailB/);
  }
});

test('a woken tile hydrates the earlier exchange excluded from saved turns', async () => {
  const { hydrateToolBody } = await import('../src/transcript-host.ts');
  const { splitLiveExchange } = await import('../src/turn-activity.ts');
  const main = sourceOf('main'), message = completedTool('preview'), rows = { dataset: {}, querySelector: () => null, querySelectorAll: () => [] };
  const draw = main.match(/function drawTile\([\s\S]*?\n\}/)[0];
  const fill = main.match(/function fillToolBody\([\s\S]*?\n\}/)[0];
  const env = {
    finishingStreams: new Map(), tilePages: new Map([['worker', { messages: [message] }]]),
    state: { sessions: [], streams: new Map([['worker', {}]]), messages: [] },
    tagDesignOwner() {}, liveVisibleMessages: items => items, hiddenErrorsRevision: 0,
    captureAccountSwitches() {}, taskOf() {}, cardTurns: timeline => [{ timeline }], splitLiveExchange,
    markupEnv() {}, turnLeadHtml() {}, tileLiveCard(earlier) { assert.equal(earlier.activity[0], env.tilePages.get('worker').messages[0]); },
    tileWindows: { draw(_, saved) { assert.deepEqual(saved, []); return { from: 0, added: [] }; } },
    watchReplies() {}, releaseTileReply() {}, hydrateToolBody, findCounts: {}, getToolOutput: async () => 'tile tail',
  };
  const [paint, expand] = new Function(...Object.keys(env), stripTypeScriptTypes(
    'const tileMessages = new WeakMap();\n' + draw + '\n' + fill) + '; return [drawTile,fillToolBody]')(...Object.values(env));
  paint('worker', rows, {});
  const tool = Object.assign(disclosure(true), { open: true, closest: () => rows });
  expand(tool);
  await Promise.resolve();
  await Promise.resolve();
  assert.match(tool.result, /tile tail/);
  const replacement = completedTool('preview');
  env.tilePages.set('worker', { messages: [replacement] });
  // Both snapshots have the same key and preview. The replacement must miss
  // the full-output cache associated with the original Message object.
  await hydrateToolBody(disclosure(), [replacement], async () => 'fresh tail');
  paint('worker', rows, {});
  expand(tool);
  assert.match(tool.result, /fresh tail/);
});

test('desktop tile commits only new LMRS blocks, falls back for enriched or missing output and ignores late commits', async t => {
  const { paintTileReply, releaseTileReply } = await import('../src/thread-tiles.ts?desktop');
  const output = Object.assign(new Element(), {
    isConnected: true,
    replaceChildren(...nodes) { this.children = nodes; },
    insertBefore(fragment, tail) { this.children.splice(this.children.indexOf(tail), 0, ...fragment.children); },
  });
  t.mock.method(document, 'createDocumentFragment', () => new class extends Element {
    get firstChild() { return this.children[0]; }
  }());
  const scroller = { querySelector: () => output }, inputs = [], epoch = {};
  const paint = (text, run = epoch, end = text.length) => paintTileReply(output, scroller, text, run, end);
  const settle = () => new Promise(setImmediate);
  const late = Promise.withResolvers();
  window.compileTile = source => {
    inputs.push(source);
    if (source.startsWith('Missing')) return null;
    if (source.startsWith('Late')) return late.promise;
    return bridge.loomCompileSegment(source);
  };
  t.after(() => { delete window.compileTile; });
  paint('## First\n\nOpen\n');
  paint('## First\n\nOpen\nmore');
  await settle();
  const first = output.children[0];
  assert.equal(first.tag, 'h2');
  assert.equal(output.children.at(-1).tail, 'Open\nmore');
  paint('## First\n\nOpen\nmore\n\nNext\n');
  await settle();
  assert.equal(output.children[0], first);
  assert.equal(output.children.at(-1).tail, 'Next\n');
  assert.deepEqual(inputs, ['## First\n\n', 'Open\nmore\n\n']);
  for (const rich of ['$x$', '\\(x\\)', '<b>x</b>', '```ui\n{}\n```', '[link](file)']) {
    const text = rich + '\n\nNext\n';
    paint(text, {});
    assert.equal(output.tail, text);
  }
  assert.equal(inputs.length, 2);
  paint('Missing\n\nNext\n', {});
  await settle();
  assert.equal(output.tail, 'Missing\n\nNext\n');
  paint('Late\n\nNext\n');
  paint('Trimmed', epoch, 40);
  assert.equal(output.tail, 'Trimmed');
  paint('Late\n\nNext\n', {});
  releaseTileReply(scroller);
  late.resolve(await bridge.loomCompileSegment('Late\n\n'));
  await settle();
  assert.equal(output.children.length, 0);
  assert.equal(output.tail, undefined);
});

test('desktop tile scans linearly while a fence containing a blank line stays open', async t => {
  const { paintTileReply, releaseTileReply } = await import('../src/thread-tiles.ts?desktop');
  const output = new Element(), scroller = { querySelector: () => output }, epoch = {};
  const indexOf = String.prototype.indexOf;
  let searches = 0;
  String.prototype.indexOf = function (needle, from) {
    if (needle === '\n') searches++;
    return indexOf.call(this, needle, from);
  };
  t.after(() => { String.prototype.indexOf = indexOf; });
  let text = '~~~ts\n\n';
  paintTileReply(output, scroller, text, epoch, text.length);
  for (let i = 0; i < 1024; i++) {
    text += 'x\n';
    paintTileReply(output, scroller, text, epoch, text.length);
  }
  assert.equal(output.tail, '~~~ts\n\n' + 'x\n'.repeat(1024));
  assert.ok(searches < 5000, searches + ' newline searches');
  releaseTileReply(scroller);
});

test('a mirror parses each settled prefix once and resets on replacement, trim and disposal', async t => {
  const { paintTileReply, releaseTileReply } = await import('../src/thread-tiles.ts');
  const parsed = [], childNodes = [];
  const output = Object.assign(new Element(), {
    isConnected: true, childNodes, classList: { add() {}, remove() {} },
    appendChild(node) { childNodes.push(node); },
  });
  Object.defineProperty(output, 'lastChild', { get: () => childNodes.at(-1) });
  const scroller = { scrollHeight: 100, clientHeight: 100, scrollTop: 0, querySelector: () => output };
  // Use the production scanner, paint scheduling and reconciliation. Count
  // actual parser inputs, returning one inert text node per Markdown block.
  globalThis.Text = class {};
  window.parseTileBlock = async text => {
    parsed.push(text);
    const node = { nodeValue: text, isEqualNode: other => node.nodeValue === other.nodeValue,
      remove() { childNodes.splice(childNodes.indexOf(node), 1); } };
    return { innerHTML: text, content: { childNodes: [node], querySelectorAll: () => [] } };
  };
  t.after(() => { delete window.parseTileBlock; delete globalThis.Text; });
  const paint = async (text, epoch, end = text.length) => {
    paintTileReply(output, scroller, text, epoch, end);
    await new Promise(setImmediate);
    assert.equal(childNodes.map(node => node.nodeValue).join(''), text);
  };
  const epoch = {}, replacement = {};
  let value = 'First paragraph.\n\nOpen.\n';
  await paint(value, epoch);
  const first = childNodes[0];
  for (let i = 0; i < 120; i++) {
    value += '\nParagraph ' + i + '.\n';
    await paint(value, epoch);
    assert.equal(childNodes[0], first);
  }
  assert.deepEqual(parsed.filter(s => s.includes('First paragraph.')), ['First paragraph.\n\n']);
  assert.ok(parsed.join('').length <= 2 * value.length);
  const edited = 'Other paragraph.\n\n' + 'x'.repeat(value.length - 18);
  assert.equal(edited.length, value.length);
  await paint(edited, replacement);
  await paint('Trimmed tail.', replacement, edited.length + 1);
  paintTileReply(output, scroller, 'Pending.', {}, 8);
  releaseTileReply(scroller);
  await new Promise(setImmediate);
  assert.equal(childNodes[0].nodeValue, 'Trimmed tail.');
});

test('open, reload and boot payloads track each thread\'s journal watermark, idle or running', () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => main.match(pattern)[0];
  const body = [
    take(/function hydrateThreadLive\([\s\S]*?\n\}/),
    take(/const journalWatermarks = new Map[^\n]*\n/),
    take(/const journalReconciled = new Map[^\n]*\n/),
    take(/const journalRefreshing = new Set[^\n]*\n/),
    take(/const journalRefreshQueued = new Set[^\n]*\n/),
    take(/const journalRefreshRetries = new Map[^\n]*\n/),
    take(/const journalSelfHydrating = new Set[^\n]*\n/),
    take(/const WATERMARK_FIELDS[^\n]*\n/),
    take(/const streamRuns = [\s\S]*?\nfunction streamRun\([\s\S]*?\n\}/),
    take(/function journalAheadOfUi\([\s\S]*?\n\}/),
    take(/function markJournalReconciled\([\s\S]*?\n\}/),
    take(/function scheduleJournalRefresh\([\s\S]*?\n\}/),
    take(/function consumeJournalWatermark\([\s\S]*?\n\}/),
    take(/function noteJournalWatermark\([\s\S]*?\n\}/),
  ].join('\n');
  const state = { sessionId: 'a', messages: [], streams: new Map() }, running = new Set(), hydrations = [];
  let tracked;
  const h = tracked = new Function('state', 'isRunning', 'stream', 'hydrateLiveText', 'refreshJournalBackingStore', 'tilePages', 'threadPages',
    stripTypeScriptTypes(body) + '; return { journalWatermarks, journalReconciled, hydrateThreadLive, noteJournalWatermark, markJournalReconciled };')(
    state, id => running.has(id) || state.streams.has(id),
    id => { let s = state.streams.get(id); if (!s) state.streams.set(id, s = { id, tools: [], approvals: new Map() }); return s; },
    (current, snapshot) => { hydrations.push([current.id, snapshot.liveText]); return true; },
    id => { tracked.markJournalReconciled(id); return Promise.resolve(true); }, new Map(), new Map());
  const mark = (sequence, transcript, tools = 0, terminal = 0, approvals = 0) => ({ sequence, transcript, tools, terminal, approvals });
  const held = id => h.journalWatermarks.get(id)?.mark;
  const page = { messages: [], hasOlder: false };
  const opened = (journalWatermark, extra = {}) => ({ page, task: { id: 'a' }, architect: null, ...(journalWatermark ? { journalWatermark } : {}), ...extra });

  // An interrupted, idle thread: no live text, but its recovered watermark is recorded on open (and on boot, the same payload).
  assert.equal(h.hydrateThreadLive('a', opened(mark(2, 42))), false);
  assert.deepEqual(held('a'), mark(2, 42));
  assert.deepEqual(hydrations, [], 'no live text to hydrate');
  // A reload whose recovered watermark advanced replaces it; a late or repeated read changes nothing.
  assert.equal(h.noteJournalWatermark('a', opened(mark(4, 43, 1, 2, 1))), true);
  assert.equal(h.hydrateThreadLive('a', opened(mark(3, 42, 1))), false);
  assert.equal(h.noteJournalWatermark('a', opened(mark(4, 99))), false);
  assert.deepEqual(held('a'), mark(4, 43, 1, 2, 1));
  // Malformed counters never replace a verified watermark.
  for (const bad of [mark(9, -1), mark(9, 1.5), { ...mark(9, 1), tools: undefined }, mark(Number.MAX_SAFE_INTEGER + 1, 1)]) {
    assert.equal(h.noteJournalWatermark('a', { journalWatermark: bad }), false);
  }
  assert.deepEqual(held('a'), mark(4, 43, 1, 2, 1));
  // The record is a copy: the payload object is not kept.
  const payload = mark(5, 44);
  h.hydrateThreadLive('a', opened(payload));
  payload.sequence = 1;
  assert.equal(held('a').sequence, 5);
  // Reopened once its run is retired: an idle read with none clears it.
  h.hydrateThreadLive('a', opened(undefined));
  assert.equal(h.journalWatermarks.has('a'), false);

  // A running thread: its reader's watermark comes with live text, and a read before the first record keeps it.
  running.add('b');
  assert.equal(h.hydrateThreadLive('b', { journalWatermark: mark(3, 7, 2), liveText: 'hi', liveMsgSeq: 7 }), true);
  assert.deepEqual(hydrations, [['b', 'hi']]);
  assert.deepEqual(held('b'), mark(3, 7, 2), 'recorded under the stream created while hydrating');
  h.hydrateThreadLive('b', {});
  assert.equal(h.noteJournalWatermark('b', { journalWatermark: mark(2, 7) }), false, 'the same run read late');
  assert.deepEqual(held('b'), mark(3, 7, 2));
  // The run ends and the next starts: its journal begins again at a lower sequence and is taken as its own.
  state.streams.delete('b');
  state.streams.set('b', { id: 'b', tools: [], approvals: new Map() });
  assert.equal(h.noteJournalWatermark('b', { journalWatermark: mark(1, 8) }), true);
  assert.deepEqual(held('b'), mark(1, 8));
  // Recovered after that run was cut short, with no stream left: also a new record.
  state.streams.delete('b');
  running.delete('b');
  assert.equal(h.noteJournalWatermark('b', { journalWatermark: mark(1, 8) }), true);
  assert.equal(h.journalWatermarks.get('b').run, 0);
  assert.equal(h.journalWatermarks.has('a'), false, 'threads are tracked apart');

  // Every payload path reaches it: open_thread and bootstrap_state through openThread's hydrateThreadLive, get_messages
  // pages through setMessagePage, tiles and visible-live refreshes through hydrateThreadLive.
  assert.match(main, /const hydratedLive = hydrateThreadLive\(id, opened \?\? page\);/);
  assert.match(take(/function setMessagePage\([\s\S]*?\n\}/), /if \(page\.journalWatermark\) noteJournalWatermark\(state\.sessionId, page\);/);
  assert.match(main, /hydrateThreadLive\(id, fresh\);/);
  assert.match(main, /hydrateThreadLive\(id, snapshot\)\) repaintLiveText\(id\)/);
});

const WATERMARK_KEYS = ['sequence', 'transcript', 'tools', 'terminal', 'approvals'];
function assertWatermarkShape(mark, label) {
  assert.ok(mark && typeof mark === 'object', `${label} emits journalWatermark`);
  for (const key of WATERMARK_KEYS) {
    assert.equal(Number.isSafeInteger(mark[key]) && mark[key] >= 0, true, `${label}.${key} is a native counter`);
  }
}

test('preview open_thread, get_messages and bootstrap_state emit journalWatermark in native shape', async () => {
  const preview = await import('../src/preview.ts');
  // session-1 is deleted by an earlier preview test in this file.
  const page = await preview.invoke('get_messages', { sessionId: 'session-4' });
  const opened = await preview.invoke('open_thread', { sessionId: 'session-4' });
  const boot = await preview.invoke('bootstrap_state', { initialSessionId: 'session-4' });
  assertWatermarkShape(page.journalWatermark, 'get_messages');
  assertWatermarkShape(opened.journalWatermark, 'open_thread');
  assertWatermarkShape(boot.activeThread?.journalWatermark, 'bootstrap_state');
  assert.deepEqual(opened.journalWatermark, page.journalWatermark);
  assert.deepEqual(boot.activeThread.journalWatermark, opened.journalWatermark);
  const older = await preview.invoke('get_messages', { sessionId: 'session-4', beforeId: 6 });
  assert.equal(older.journalWatermark, undefined, 'older pages stay history-only');

  await preview.invoke('send_message', { sessionId: 'session-2', text: 'Track a live preview watermark.' });
  const livePage = await preview.invoke('get_messages', { sessionId: 'session-2' });
  const liveOpen = await preview.invoke('open_thread', { sessionId: 'session-2' });
  const liveBoot = await preview.invoke('bootstrap_state', { initialSessionId: 'session-2' });
  assertWatermarkShape(livePage.journalWatermark, 'live get_messages');
  assert.deepEqual(liveOpen.journalWatermark, livePage.journalWatermark);
  assert.deepEqual(liveBoot.activeThread.journalWatermark, livePage.journalWatermark);
  await preview.invoke('stop_session', { sessionId: 'session-2' });
});

test('journal watermarks ahead of UI state trigger one coalesced backing-store refresh', async () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => {
    const match = main.match(pattern);
    assert.ok(match, `main.ts is missing ${pattern}`);
    return match[0];
  };
  const body = [
    take(/function hydrateThreadLive\([\s\S]*?\n\}/),
    take(/const journalWatermarks = new Map[^\n]*\n/),
    take(/const journalReconciled = new Map[^\n]*\n/),
    take(/const journalRefreshing = new Set[^\n]*\n/),
    take(/const journalRefreshQueued = new Set[^\n]*\n/),
    take(/const journalRefreshRetries = new Map[^\n]*\n/),
    take(/const journalSelfHydrating = new Set[^\n]*\n/),
    take(/const WATERMARK_FIELDS[^\n]*\n/),
    take(/const streamRuns = [\s\S]*?\nfunction streamRun\([\s\S]*?\n\}/),
    take(/function journalAheadOfUi\([\s\S]*?\n\}/),
    take(/function markJournalReconciled\([\s\S]*?\n\}/),
    take(/function scheduleJournalRefresh\([\s\S]*?\n\}/),
    take(/function consumeJournalWatermark\([\s\S]*?\n\}/),
    take(/function noteJournalWatermark\([\s\S]*?\n\}/),
  ].join('\n');
  const refreshes = [];
  const state = { sessionId: 'a', messages: [{ id: 4 }], streams: new Map(), generation: 1 };
  const running = new Set();
  let api;
  const h = api = new Function('state', 'isRunning', 'stream', 'hydrateLiveText', 'refreshJournalBackingStore', 'tilePages', 'threadPages',
    stripTypeScriptTypes(body) + '; return { journalWatermarks, journalReconciled, hydrateThreadLive, noteJournalWatermark, markJournalReconciled };')(
    state, id => running.has(id) || state.streams.has(id),
    id => { let s = state.streams.get(id); if (!s) state.streams.set(id, s = { id, tools: [], approvals: new Map() }); return s; },
    () => true,
    id => { refreshes.push(id); api.markJournalReconciled(id); return Promise.resolve(true); },
    new Map(), new Map());
  const mark = (sequence, transcript, tools = 0, terminal = 0, approvals = 0) => ({ sequence, transcript, tools, terminal, approvals });
  const flush = async () => { await Promise.resolve(); await Promise.resolve(); };

  // Recovered watermark whose transcript is ahead of the loaded page refreshes once, not just a map write.
  assert.equal(h.hydrateThreadLive('a', { journalWatermark: mark(2, 42) }), false);
  await flush();
  assert.deepEqual(refreshes, ['a']);
  h.markJournalReconciled('a');
  refreshes.length = 0;

  // The same already-reconciled watermark does not loop.
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(2, 42) }), false);
  await flush();
  assert.deepEqual(refreshes, []);

  // A later snapshot that advances tools/terminal/approvals coalesces into one refresh.
  state.messages = [{ id: 42 }];
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(3, 42, 1) }), true);
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(4, 42, 2, 1, 1) }), true);
  await flush();
  assert.deepEqual(refreshes, ['a']);
  h.markJournalReconciled('a');
  refreshes.length = 0;

  // A late snapshot with a lower sequence on the same run does not roll UI state backward or refresh.
  const held = { ...h.journalWatermarks.get('a').mark };
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(3, 40, 1) }), false);
  await flush();
  assert.deepEqual(h.journalWatermarks.get('a').mark, held);
  assert.deepEqual(refreshes, []);
  assert.equal(state.messages[0].id, 42);

  // Production refresh reloads through the existing message path and records reconciled state afterwards.
  assert.match(main, /async function refreshJournalBackingStore\(/);
  assert.match(take(/async function refreshJournalBackingStore\([\s\S]*?\n\}/), /latestMessagePage\(/);
  assert.match(take(/async function refreshJournalBackingStore\([\s\S]*?\n\}/), /markJournalReconciled\(/);
  assert.match(take(/function setMessagePage\([\s\S]*?\n\}/), /state\.messages = [\s\S]*noteJournalWatermark/);
});

test('a recovered idle watermark refreshes once whatever the loaded SQLite message ids', async () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => main.match(pattern)[0];
  const body = [
    take(/function hydrateThreadLive\([\s\S]*?\n\}/),
    take(/const journalWatermarks = new Map[^\n]*\n/),
    take(/const journalReconciled = new Map[^\n]*\n/),
    take(/const journalRefreshing = new Set[^\n]*\n/),
    take(/const journalRefreshQueued = new Set[^\n]*\n/),
    take(/const journalRefreshRetries = new Map[^\n]*\n/),
    take(/const journalSelfHydrating = new Set[^\n]*\n/),
    take(/const WATERMARK_FIELDS[^\n]*\n/),
    take(/const streamRuns = [\s\S]*?\nfunction streamRun\([\s\S]*?\n\}/),
    take(/function journalAheadOfUi\([\s\S]*?\n\}/),
    take(/function markJournalReconciled\([\s\S]*?\n\}/),
    take(/function scheduleJournalRefresh\([\s\S]*?\n\}/),
    take(/function consumeJournalWatermark\([\s\S]*?\n\}/),
    take(/function noteJournalWatermark\([\s\S]*?\n\}/),
  ].join('\n');
  const loaded = Array.from({ length: 40 }, (_, i) => ({ id: 9001 + i, role: 'assistant' }));
  const state = { sessionId: 'a', messages: loaded, streams: new Map() }, refreshes = [];
  let api;
  const h = api = new Function('state', 'isRunning', 'stream', 'hydrateLiveText', 'refreshJournalBackingStore', 'tilePages', 'threadPages',
    stripTypeScriptTypes(body) + '; return { noteJournalWatermark, markJournalReconciled };')(
    state, id => state.streams.has(id), () => { throw new Error('idle'); }, () => false,
    id => { refreshes.push(id); api.markJournalReconciled(id); return Promise.resolve(true); }, new Map(), new Map());
  const flush = async () => { for (let i = 0; i < 4; i++) await Promise.resolve(); };
  const recovered = { sequence: 3, transcript: 3, tools: 0, terminal: 0, approvals: 0 };

  assert.equal(h.noteJournalWatermark('a', { journalWatermark: recovered }), true);
  await flush();
  assert.deepEqual(refreshes, ['a'], 'msg_seq 3 is not compared with SQLite ids 9001..9040');
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: { ...recovered } }), false);
  await flush();
  assert.deepEqual(refreshes, ['a'], 'a duplicate delivery adds no refresh');
});

test('a refresh\'s own page never requeues another refresh of a running thread', async () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => main.match(pattern)[0];
  const body = [
    take(/function hydrateThreadLive\([\s\S]*?\n\}/),
    take(/const journalWatermarks = new Map[^\n]*\n/),
    take(/const journalReconciled = new Map[^\n]*\n/),
    take(/const journalRefreshing = new Set[^\n]*\n/),
    take(/const journalRefreshQueued = new Set[^\n]*\n/),
    take(/const journalRefreshRetries = new Map[^\n]*\n/),
    take(/const journalSelfHydrating = new Set[^\n]*\n/),
    take(/const WATERMARK_FIELDS[^\n]*\n/),
    take(/const streamRuns = [\s\S]*?\nfunction streamRun\([\s\S]*?\n\}/),
    take(/function journalAheadOfUi\([\s\S]*?\n\}/),
    take(/function markJournalReconciled\([\s\S]*?\n\}/),
    take(/function scheduleJournalRefresh\([\s\S]*?\n\}/),
    take(/function consumeJournalWatermark\([\s\S]*?\n\}/),
    take(/async function refreshJournalBackingStore\([\s\S]*?\n\}/),
    take(/function noteJournalWatermark\([\s\S]*?\n\}/),
  ].join('\n');
  const live = { tools: [{ id: 't1' }, { id: 't2' }], liveMsgSeq: 42, approvals: new Map() };
  const state = { sessionId: 'a', messages: [], streams: new Map([['a', live]]), generation: 1 };
  const mark = (sequence, transcript, tools = 0, terminal = 0, approvals = 0) => ({ sequence, transcript, tools, terminal, approvals });
  const refreshes = [], errors = [];
  let seq = 0, tools = 4, api, outside = null;
  const h = api = new Function('state', 'isRunning', 'stream', 'hydrateLiveText', 'latestMessagePage', 'setMessagePage', 'renderTranscript',
    'call', 'tilePages', 'threadPages', 'tiles', 'cacheThreadPage', 'report',
    stripTypeScriptTypes(body) + '; return { noteJournalWatermark, journalReconciled, journalWatermarks };')(
    state, id => state.streams.has(id), id => state.streams.get(id), () => false,
    async id => {
      refreshes.push(id);
      await new Promise(resolve => setImmediate(resolve));
      if (outside) {
        // An outside read lands mid-fetch, newer than the page this fetch returns: it must still be honoured once.
        api.noteJournalWatermark(id, { journalWatermark: outside });
        outside = null;
        return { messages: [], journalWatermark: mark(seq, 43, tools) };
      }
      // The journal advanced while the page was read: the page carries a newer sequence and another tool snapshot.
      return { messages: [], journalWatermark: mark(++seq, 43, ++tools, 1, 1) };
    },
    page => { state.messages = page.messages; api.noteJournalWatermark(state.sessionId, page); },
    () => {}, () => { throw new Error('not the open thread'); }, new Map(), new Map(), { event() {} }, () => {}, error => errors.push(error));
  const flush = async () => { for (let i = 0; i < 5; i++) { await Promise.resolve(); await new Promise(resolve => setImmediate(resolve)); } };

  // First read of the live run: 2 distinct tool rows but 4 progress snapshots, nothing past msg_seq 42: no refresh.
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(++seq, 42, tools, 1, 1) }), true);
  await flush();
  assert.deepEqual(refreshes, [], 'progress snapshots are not compared with distinct tool rows');

  // An outside watermark ahead of the reconciled one refreshes once; the fetched page reconciles itself instead of
  // queuing a chain of reloads.
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(++seq, 43, ++tools, 1, 1) }), true);
  await flush();
  assert.deepEqual(refreshes, ['a'], 'zero self-requeue');
  assert.equal(h.journalReconciled.get('a').mark.sequence, h.journalWatermarks.get('a').mark.sequence);
  assert.deepEqual(errors, []);

  // A newer outside watermark that lands while the fetch is in flight gets exactly one follow-up refresh.
  refreshes.length = 0;
  outside = mark(seq + 5, 45, tools + 3, 1, 1);
  assert.equal(h.noteJournalWatermark('a', { journalWatermark: mark(++seq, 44, ++tools, 1, 1) }), true);
  await flush();
  assert.deepEqual(refreshes, ['a', 'a'], 'the mid-fetch watermark is not swallowed, and does not chain');
  assert.deepEqual(errors, []);
});

test('a failed journal refresh is retried once instead of marked reconciled', async () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => { const match = main.match(pattern); assert.ok(match, `main.ts is missing ${pattern}`); return match[0]; };
  const body = [
    take(/function hydrateThreadLive\([\s\S]*?\n\}/),
    take(/const journalWatermarks = new Map[^\n]*\n/),
    take(/const journalReconciled = new Map[^\n]*\n/),
    take(/const journalRefreshing = new Set[^\n]*\n/),
    take(/const journalRefreshQueued = new Set[^\n]*\n/),
    take(/const journalRefreshRetries = new Map[^\n]*\n/),
    take(/const journalSelfHydrating = new Set[^\n]*\n/),
    take(/const WATERMARK_FIELDS[^\n]*\n/),
    take(/const streamRuns = [\s\S]*?\nfunction streamRun\([\s\S]*?\n\}/),
    take(/function journalAheadOfUi\([\s\S]*?\n\}/),
    take(/function markJournalReconciled\([\s\S]*?\n\}/),
    take(/function scheduleJournalRefresh\([\s\S]*?\n\}/),
    take(/function consumeJournalWatermark\([\s\S]*?\n\}/),
    take(/async function refreshJournalBackingStore\([\s\S]*?\n\}/),
    take(/function noteJournalWatermark\([\s\S]*?\n\}/),
  ].join('\n');
  const watermark = { sequence: 3, transcript: 1, tools: 0, terminal: 0, approvals: 0 };
  const state = { sessionId: 'open', messages: [], streams: new Map(), generation: 1 };
  const calls = [], errors = [], failing = new Map([['b', 1], ['c', Infinity]]);
  const h = new Function('state', 'isRunning', 'stream', 'hydrateLiveText', 'latestMessagePage', 'setMessagePage', 'renderTranscript',
    'call', 'tilePages', 'threadPages', 'tiles', 'cacheThreadPage', 'report',
    stripTypeScriptTypes(body) + '; return { noteJournalWatermark, journalReconciled };')(
    state, () => false, () => { throw new Error('idle'); }, () => false,
    () => { throw new Error('not the open thread'); }, () => {}, () => {},
    async (command, { sessionId }) => {
      calls.push([command, sessionId]);
      const left = failing.get(sessionId);
      if (left > 0) { failing.set(sessionId, left - 1); throw new Error('ipc down'); }
      return { messages: [], journalWatermark: { ...watermark } };
    },
    new Map(), new Map(), { event() {} }, () => {}, error => errors.push(error));
  const flush = async () => { for (let i = 0; i < 6; i++) { await Promise.resolve(); await new Promise(resolve => setImmediate(resolve)); } };

  // One transient failure on an idle (run 0) thread: retried once, reconciled only after the successful read.
  assert.equal(h.noteJournalWatermark('b', { journalWatermark: { ...watermark } }), true);
  await flush();
  assert.deepEqual(calls, [['get_messages', 'b'], ['get_messages', 'b']]);
  assert.equal(h.journalReconciled.get('b')?.mark.sequence, 3);
  assert.equal(errors.length, 1);

  // A permanent failure stops after one retry and never claims the thread is caught up.
  calls.length = 0;
  assert.equal(h.noteJournalWatermark('c', { journalWatermark: { ...watermark } }), true);
  await flush();
  assert.deepEqual(calls, [['get_messages', 'c'], ['get_messages', 'c']], 'one retry, no loop');
  assert.equal(h.journalReconciled.has('c'), false);
  await flush();
  assert.equal(calls.length, 2);
});

test('Cmd+K cold search debounces, keeps one request in flight and lists only completed or archived tasks', async () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const take = pattern => { const match = main.match(pattern); assert.ok(match, `main.ts is missing ${pattern}`); return match[0]; };
  const body = [
    take(/const COMMAND_SEARCH_DEBOUNCE_MS = [^\n]*\n/),
    take(/let commandSearchSeq = [^\n]*\n/),
    take(/let commandSearchPending[^\n]*\n/),
    take(/function scheduleCommandColdSearch\([\s\S]*?\n\}/),
    take(/function cancelCommandColdSearch\([\s\S]*?\n\}/),
    take(/function runCommandColdSearch\([\s\S]*?\n\}/),
    take(/function archivedCommandMatches\([\s\S]*?\n\}/),
  ].join('\n');
  let clock = 0, timerId = 0;
  const timers = new Map();
  const fakeSetTimeout = (fn, ms) => { timers.set(++timerId, { fn, at: clock + ms }); return timerId; };
  const fakeClearTimeout = id => { timers.delete(id); };
  const advance = ms => {
    clock += ms;
    for (const [id, timer] of [...timers].sort((a, b) => a[1].at - b[1].at)) if (timer.at <= clock) { timers.delete(id); timer.fn(); }
  };
  const calls = [], shown = [];
  const loomSearchCold = (query, limit) => {
    let resolve, reject;
    const promise = new Promise((r, j) => { resolve = r; reject = j; });
    calls.push({ query, limit, resolve, reject });
    return promise;
  };
  const sessions = [
    { id: 'archived-1', archived: true },
    { id: 'restored', archived: false },
    { id: 'archived-2', archived: true },
    { id: 'title-hit', archived: true },
    { id: 'settled', archived: false, taskStage: 'completed' }, // Launch settles archived tasks to this state.
    { id: 'reopened', archived: false, taskStage: 'review' },
    { id: 'active', archived: false, taskStage: 'in_progress' },
  ];
  const h = new Function('setTimeout', 'clearTimeout', 'loomSearchCold', 'listedSessions', 'showArchivedCommandMatches',
    stripTypeScriptTypes(body) + '; return { scheduleCommandColdSearch, cancelCommandColdSearch };')(
    fakeSetTimeout, fakeClearTimeout, loomSearchCold, () => sessions, (query, tasks) => shown.push({ query, ids: tasks.map(task => task.id) }));
  const flush = async () => { for (let i = 0; i < 4; i++) await Promise.resolve(); };
  const titles = new Set(['title-hit']);

  // Rapid typing fires one call, for the last query, after the debounce.
  h.scheduleCommandColdSearch('na', titles);
  advance(50);
  h.scheduleCommandColdSearch('nat', titles);
  advance(50);
  h.scheduleCommandColdSearch('nati', titles);
  advance(119);
  assert.equal(calls.length, 0);
  advance(1);
  assert.deepEqual(calls.map(call => [call.query, call.limit]), [['nati', 8]]);

  // Typing while it is in flight does not overlap; only the latest pending query runs once it settles.
  h.scheduleCommandColdSearch('natio', titles);
  advance(120);
  h.scheduleCommandColdSearch('nation', titles);
  advance(120);
  assert.equal(calls.length, 1, 'one request in flight');
  calls[0].resolve(['archived-1']);
  await flush();
  assert.deepEqual(shown, [], 'a stale reply is dropped');
  assert.deepEqual(calls.map(call => call.query), ['nati', 'nation']);

  // Completed and archived tasks match; restored, reopened, active tasks and title hits stay out.
  calls[1].resolve(['restored', 'archived-2', 'title-hit', 'missing', 'settled', 'reopened', 'active']);
  await flush();
  assert.deepEqual(shown, [{ query: 'nation', ids: ['archived-2', 'settled'] }]);

  // Short queries and closing the dialog cancel a pending search.
  h.scheduleCommandColdSearch('nations', titles);
  h.scheduleCommandColdSearch('n', titles);
  advance(500);
  h.scheduleCommandColdSearch('nations', titles);
  h.cancelCommandColdSearch();
  advance(500);
  assert.equal(calls.length, 2);

  // A failed request still drains and runs the newest pending query.
  h.scheduleCommandColdSearch('broken', titles);
  advance(120);
  h.scheduleCommandColdSearch('settled', titles);
  advance(120);
  assert.equal(calls.length, 3);
  calls[2].reject(new Error('ipc down'));
  await flush();
  assert.deepEqual(calls.map(call => call.query).slice(2), ['broken', 'settled']);
  calls[3].resolve(['settled']);
  await flush();
  assert.deepEqual(shown.at(-1), { query: 'settled', ids: ['settled'] });
});

test('Cmd+K appends sealed archive matches from loomSearchCold to Go to anything', () => {
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  assert.match(main, /import \{[^}]*\bloomSearchCold\b[^}]*\} from '\.\/bridge';/);
  const render = main.match(/function renderCommands\([\s\S]*?\n\}/)[0];
  const run = main.match(/function runCommandColdSearch\([\s\S]*?\n\}/)[0];
  const show = main.match(/function showArchivedCommandMatches\([\s\S]*?\n\}/)[0];
  assert.match(render, /scheduleCommandColdSearch\(query\.trim\(\), new Set\(tasks\.map\(task => task\.id\)\)\);/);
  assert.match(run, /loomSearchCold\(next\.query, 8\)\.then\(/);
  assert.match(run, /next\.seq === commandSearchSeq/);
  assert.match(run, /\.catch\(\(\) => undefined\)\.finally\(/);
  assert.match(show, /#command-query'\)\?\.value\.trim\(\) !== query/);
  assert.match(show, /Transcript matches/);
  assert.match(main, /'command-dialog'\)\.addEventListener\('close', cancelCommandColdSearch, \{ once: true \}\)/);
  assert.ok(render.indexOf("$('#command-results').innerHTML") < render.indexOf('scheduleCommandColdSearch('), 'titles render before the cold search');
});

test('journalWatermark recovery and web allowlists are documented', () => {
  const reference = readFileSync(new URL('../docs/agent-reference.md', import.meta.url), 'utf8');
  const crash = readFileSync(new URL('../docs/crash-recovery.md', import.meta.url), 'utf8');
  const remote = readFileSync(new URL('../docs/remote-access.md', import.meta.url), 'utf8');
  for (const doc of [reference, crash, remote]) {
    assert.match(doc, /journalWatermark/);
    assert.match(doc, /loom-journal-recovery/);
  }
  assert.match(reference, /get_messages/);
  assert.match(crash, /TEMP/);
  assert.match(remote, /loom_compile_segment/);
  assert.match(remote, /loom_compile_highlights/);
  assert.match(remote, /get_messages/);
});
