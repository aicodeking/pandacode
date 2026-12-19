import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';
import { decodeRenderSegment, renderSegmentToFragment } from '../src/render-segment.ts';

// Load the actual bridge, preview and sky loop. Substitute only the browser,
// shader loader and worker-backed viewer. No wall-clock waits or native IPC.
const moduleSource = source => ({ format: 'module', shortCircuit: true, source });
registerHooks({
  resolve(name, context, next) {
    if (name === './scenes') name = './scenes/index';
    return next(/^\.\.?\/[\w/-]+$/.test(name) ? name + '.ts' : name, context);
  },
  load(url, context, next) {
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
  await assert.rejects(bridge.loomSealSessionCold('session-1'), /already sealed/);
  assert.deepEqual(await bridge.loomSearchCold('Search feels a little sl', 1), ['session-1']);
  assert.deepEqual(await bridge.loomSearchCold('search', 0), []);
  assert.deepEqual(await bridge.loomSearchCold('  '), []);
  assert.deepEqual(await bridge.loomSearchCold('sample output'), [], 'tool output stays outside the index');
  await assert.rejects(bridge.loomSealSessionCold('missing'), /Task not found/);
  await bridge.call('delete_session', { sessionId: 'session-1' });
  assert.deepEqual(await bridge.loomSearchCold('search'), [], 'deletion retires the cold summary');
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
    markupEnv() {}, turnLeadHtml() {}, tileLiveCard(earlier) { assert.equal(earlier.activity[0], message); },
    tileWindows: { draw(_, saved) { assert.deepEqual(saved, []); return { from: 0, added: [] }; } },
    watchReplies() {}, hydrateToolBody, findCounts: {}, getToolOutput: async () => 'tile tail',
  };
  const [paint, expand] = new Function(...Object.keys(env), stripTypeScriptTypes(
    'const tileMessages = new WeakMap();\n' + draw + '\n' + fill) + '; return [drawTile,fillToolBody]')(...Object.values(env));
  paint('worker', rows, {});
  const tool = Object.assign(disclosure(true), { open: true, closest: () => rows });
  expand(tool);
  await Promise.resolve();
  await Promise.resolve();
  assert.match(tool.result, /tile tail/);
});
