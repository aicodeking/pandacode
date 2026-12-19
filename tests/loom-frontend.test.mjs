import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';
import { decodeRenderSegment, encodeRenderSegment, renderSegmentToFragment } from '../src/render-segment.ts';
import { LoomGovernor, ThreadPredictor } from '../src/loom-governor.ts';

// Exercise the production mount path without a browser, native IPC or an xterm canvas.
const source = readFileSync(new URL('../src/terminal.ts', import.meta.url), 'utf8');
const { outputText } = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
});
function terminalHarness() {
  const listeners = new Set(), writes = [], exports = {};
  let starts = 0, subscriptions = 0, releases = 0, callbacks = 0;
  function emit(event) {
    for (const listener of listeners) { callbacks++; listener(event); }
  }
  const bridge = {
    async subscribe(name, handler) {
      assert.equal(name, 'terminal-event');
      subscriptions++;
      listeners.add(handler);
      return () => { releases++; listeners.delete(handler); };
    },
    async call(name) {
      if (name === 'start_terminal') return String(++starts);
      if (name === 'get_terminal_preferences') return {};
      if (name !== 'close_terminal') throw new Error(name);
    },
  };
  class Terminal {
    options = {};
    output = [];
    constructor() { writes.push(this.output); }
    write(data) { this.output.push(data); }
    loadAddon() {}
    open() {}
    dispose() {}
    onData() { return { dispose() {} }; }
  }
  const imports = {
    './bridge': { call: (...args) => bridge.call(...args), subscribe: (...args) => bridge.subscribe(...args) },
    '@xterm/xterm': { Terminal }, '@xterm/addon-fit': { FitAddon: class {} },
    './theme': { currentTheme: () => 'dark' }, './palette': { paletteTerminal: () => ({}) },
    './ui-size': { textScale: () => 1 }, './css-metrics': { measureTokenPx: () => 12 },
  };
  const env = {
    document: { createElement: () => ({ style: {}, append() {}, remove() {} }) },
    window: { addEventListener() {}, removeEventListener() {}, dispatchEvent() {} }, getComputedStyle: () => ({ getPropertyValue: () => '' }),
    ResizeObserver: class { observe() {} disconnect() {} },
    cancelAnimationFrame() {}, requestAnimationFrame() { return 1; },
  };
  new Function('exports', 'require', ...Object.keys(env), outputText)(exports, key => imports[key], ...Object.values(env));
  const mount = attachTerminalId => exports.mountTerminal({ append() {} }, { projectId: 'test', attachTerminalId }, assert.fail);
  return { ...exports, mount, emit, bridge, writes, counts: () => ({ subscriptions, releases, callbacks }) };
}

test('20 mounted terminals share one bridge callback per event and one teardown', async () => {
  const h = terminalHarness();
  const tabs = await Promise.all(Array.from({ length: 20 }, () => h.mount()));
  for (const tab of tabs) h.emit({ terminalId: tab.terminalId, data: tab.terminalId });
  assert.deepEqual(h.writes, tabs.map(tab => [tab.terminalId]));
  await Promise.all(tabs.slice(1).map(tab => tab.dispose()));
  assert.deepEqual(h.counts(), { subscriptions: 1, callbacks: 20, releases: 0 });
  await tabs[0].dispose();
  await tabs[0].dispose();
  h.emit({ terminalId: '1', data: 'late' });
  assert.deepEqual(h.counts(), { subscriptions: 1, callbacks: 20, releases: 1 });
});

test('demux isolates pending starts, keeps a bounded tail and routes directly after binding', async () => {
  const h = terminalHarness(), register = h.createTerminalDemux(h.bridge.subscribe);
  const calls = Array.from({ length: 20 }, () => []);
  const slots = await Promise.all(calls.map(log => register(event => log.push(event))));
  h.emit({ terminalId: '3', data: 'early', exit: true });
  h.emit({ terminalId: '7', data: 'other' });
  h.emit({ terminalId: '3', data: 'x'.repeat(66000) });
  for (const [i, slot] of slots.entries()) slot.bind(String(i));
  assert.deepEqual(calls[3], [{ terminalId: '3', data: 'x'.repeat(65536), exit: true }]);
  assert.deepEqual(calls[7], [{ terminalId: '7', data: 'other', exit: false }]);
  h.emit({ terminalId: '7', data: 'live' });
  h.emit({ terminalId: 'unknown', data: 'ignored' });
  assert.equal(calls.flat().length, 3);
  assert.equal(calls[7][1].data, 'live');
  for (const slot of slots) slot.dispose();
  assert.equal(h.counts().releases, 1);
});

test('an attach observer cannot steal bytes from an overlapping pending start', async () => {
  const h = terminalHarness(), register = h.createTerminalDemux(h.bridge.subscribe);
  const started = [], attached = [];
  const start = await register(event => started.push(event.data));
  const attach = await register(event => attached.push(event.data), 'pty');
  h.emit({ terminalId: 'pty', data: 'prompt' });
  start.bind('pty');
  h.emit({ terminalId: 'pty', data: 'live' });
  assert.deepEqual(attached, ['prompt', 'live']);
  assert.deepEqual(started, attached);
  start.dispose();
  attach.dispose();
});

test('late terminal events trim UTF-8 replay overlap and emit exit just once', async () => {
  for (const exited of [false, true]) {
    const h = terminalHarness(), original = h.bridge.call;
    h.bridge.call = async (name, args) => name === 'read_terminal_output'
      ? { data: args.after ? '' : 'a🐼', next: 5, exited } : original(name);
    const tab = await h.mount('pty');
    const emit = (data, offset, exit) => h.emit({ terminalId: 'pty', data, offset, exit });
    emit('a🐼', 5);
    if (!exited) {
      emit('🐼π', 7);
      emit('π', 7);
    }
    emit('', exited ? 5 : 7, true);
    emit('', undefined, true);
    assert.equal(tab.exited, true);
    const text = h.writes[0].join('');
    assert.equal(text.split('\r\n')[0], exited ? 'a🐼' : 'a🐼π');
    assert.equal(text.match(/Process exited/g)?.length, 1);
    await tab.dispose();
  }
});

test('attach buffers only the matching ID and drops already replayed offsets', async () => {
  const h = terminalHarness(), original = h.bridge.call;
  const first = await h.mount();
  h.bridge.call = async (name, args) => {
    if (name !== 'read_terminal_output') return original(name);
    if (args.after) return { data: '', next: 4, exited: false };
    h.emit({ terminalId: '2', data: 'wrong' });
    h.emit({ terminalId: '1', data: 'past', offset: 4 });
    h.emit({ terminalId: '1', data: 'new', offset: 7 });
    h.emit({ terminalId: '1', data: 'no offset' });
    return { data: 'past', next: 4, exited: false };
  };
  const second = await h.mount('1');
  assert.deepEqual(h.writes, [['past', 'new', 'no offset'], ['past', 'new', 'no offset']]);
  await second.dispose();
  h.emit({ terminalId: '1', data: 'still live' });
  assert.equal(h.writes[0].at(-1), 'still live');
  assert.equal(h.writes[1].length, 3);
  await first.dispose();
  assert.equal(h.counts().releases, 1);
});

test('failed subscription, start and replay all release registrations and allow retry', async () => {
  const h = terminalHarness(), { subscribe, call } = h.bridge;
  h.bridge.subscribe = async () => { throw new Error('offline'); };
  await Promise.all([assert.rejects(h.mount(), /offline/), assert.rejects(h.mount('a'), /offline/)]);
  h.bridge.subscribe = subscribe;
  h.bridge.call = async name => { throw new Error(name); };
  await assert.rejects(h.mount(), /start_terminal/);
  await assert.rejects(h.mount('a'), /read_terminal_output/);
  h.bridge.call = call;
  const retry = await h.mount();
  await retry.dispose();
  assert.deepEqual(h.counts(), { subscriptions: 3, callbacks: 0, releases: 3 });
});

function node(tag) {
  return {
    tag, children: [], attributes: {},
    appendChild(child) { this.children.push(child); },
    setAttribute(key, value) { this.attributes[key] = value; },
  };
}
const doc = { createDocumentFragment: () => node('root'), createElement: node, createTextNode: text => text };
const open = tagId => ({ op: 'OpenAllowedTag', tagId });
const close = { op: 'Close' };
const link = kind => ({ op: 'LinkCandidate', labelIdx: 0, hrefIdx: 1, kind });
const messageId = 0xfedcba9876543210n;

test('LMRS v1 matches fixed little-endian bytes for every opcode, UTF-8 and u64 IDs', () => {
  const segment = {
    strings: ['π', 'a.ts'],
    ops: [
      open(0), { op: 'Text', strIdx: 0 }, close, { op: 'CodeTokens', langIdx: 0, codeIdx: 1 }, link(1),
      { op: 'ToolSummary', toolNameIdx: 1, statusIdx: 0, summaryIdx: 1, outputBytes: 256, messageId },
      { op: 'MathPlaceholder', texIdx: 1, display: 0 },
      { op: 'DeferredBody', messageId, byteLen: 257, previewIdx: 0 },
      { op: 'TurnBoundary', turnIdIdx: 1, roleIdx: 0 },
    ],
  };
  const hex = [
    '4c4d5253 0100 0000 02000000 09000000', '02000000 cf80 04000000 612e7473',
    '01 00', '02 00000000', '03', '04 00000000 01000000', '05 00000000 01000000 01',
    '06 01000000 00000000 01000000 00010000 1032547698badcfe', '07 01000000 00',
    '08 1032547698badcfe 01010000 00000000', '09 01000000 00000000',
  ].join('').replaceAll(' ', '');
  assert.equal(Buffer.from(encodeRenderSegment(segment)).toString('hex'), hex);
  const bytes = Buffer.from('ff' + hex + 'ff', 'hex').subarray(1, -1);
  assert.deepEqual(decodeRenderSegment(bytes), segment);
  for (let i = 0; i < bytes.length; i++) assert.throws(() => decodeRenderSegment(bytes.subarray(0, i)));
  const calls = [];
  const hooks = Object.fromEntries(['code', 'file', 'tool', 'math', 'deferred', 'turn'].map(name =>
    [name, (element, ...args) => calls.push([name, element.tag, ...args])]));
  const root = renderSegmentToFragment(segment, doc, hooks);
  assert.deepEqual(root.children[0].children, ['π']);
  assert.deepEqual(root.children[1].children[0].children, ['a.ts']);
  assert.deepEqual(root.children[2].attributes, {});
  assert.deepEqual(calls, [
    ['code', 'code', 'π', 'a.ts'], ['file', 'span', 'a.ts'], ['tool', 'span', 'a.ts', 'π', messageId, 256],
    ['math', 'span', 'a.ts', false], ['deferred', 'span', messageId, 257], ['turn', 'span', 'a.ts', 'π'],
  ]);
});

test('DOM construction uses only the tag table, text nodes and approved web links', () => {
  const tags = 'p strong em code pre ul ol li blockquote h1 h2 h3 h4 hr br table thead tbody tr th td del span'.split(' ');
  const text = '\ufeff<img src=x onerror=alert(1)>';
  for (const href of ['https://example.org/', 'http://localhost', 'mailto:me@example.org']) {
    const segment = { strings: [text, href], ops: [...tags.flatMap((_, i) => [open(i), close]), open(0),
      { op: 'Text', strIdx: 0 }, link(0), close] };
    const { children } = renderSegmentToFragment(decodeRenderSegment(encodeRenderSegment(segment)), doc);
    assert.deepEqual(children.slice(0, -1).map(child => child.tag), tags);
    const [literal, anchor] = children.at(-1).children;
    assert.equal(literal, text);
    assert.deepEqual(anchor.attributes, { href });
    assert.deepEqual(anchor.children, [text]);
  }
});

// Assemble malformed frames independently of the validating encoder.
function frame(strings, opCount, ops) {
  const u32 = n => [n & 255, (n >>> 8) & 255, (n >>> 16) & 255, n >>> 24];
  const table = strings.flatMap(s => [...u32(Buffer.byteLength(s)), ...Buffer.from(s)]);
  return Uint8Array.of(76, 77, 82, 83, 1, 0, 0, 0, ...u32(strings.length), ...u32(opCount), ...table, ...ops);
}

test('LMRS rejects over 100,000 ops before decoding and amplified text before DOM allocation', () => {
  const header = frame(['x'], 100_001, []);
  const oversized = new Uint8Array(header.length + 100_001 * 5);
  oversized.set(header);
  for (let i = header.length; i < oversized.length; i += 5) oversized[i] = 2;
  assert.throws(() => decodeRenderSegment(oversized), /op count/);

  const text = { op: 'Text', strIdx: 0 };
  const strings = ['x'.repeat(64_000)];
  const bytes = encodeRenderSegment({ strings, ops: Array(4000).fill(text) });
  assert.ok(bytes.length < 86_000);
  const decoded = decodeRenderSegment(bytes);
  const noDom = { createDocumentFragment: () => assert.fail('allocated DOM before checking text') };
  assert.throws(() => renderSegmentToFragment(decoded, noDom), /expanded text/);
  const full = { strings: ['x'.repeat(1_048_576), ''], ops: Array(16).fill(text) };
  assert.equal(renderSegmentToFragment(full, doc).children.length, 16);
  full.ops.push({ op: 'CodeTokens', langIdx: 1, codeIdx: 0 });
  assert.throws(() => renderSegmentToFragment(full, noDom), /expanded text/);
});

test('untrusted links fail in both binary and direct DOM paths', () => {
  for (const [kind, candidates] of [
    [0, ['javascript:alert(1)', 'data:text/html,x', 'VbScript:x', 'file:///tmp', 'https://a\nx', 'mailto:a%0Db', '//a']],
    [1, ['../secret', 'sub/../secret', 'a\\..\\b', 'a/%2e%2e/b', '%252e%252e/b', 'javascript:x', 'foo/bar%3Abaz', 'a\0b']],
    [2, ['https://example.org']],
  ]) {
    for (const href of candidates) {
      const strings = ['label', href];
      assert.throws(() => decodeRenderSegment(frame(strings, 1, [5, 0, 0, 0, 0, 1, 0, 0, 0, kind])), href);
      assert.throws(() => renderSegmentToFragment({ strings, ops: [link(kind)] }, doc), href);
    }
  }
});

test('LMRS rejects bad headers, UTF-8, lengths, opcodes, indices and unbalanced or deep trees', () => {
  for (const offset of [0, 4, 6, 8, 12, 20]) {
    const bad = frame(['x'], 0, []);
    bad[offset] = 255;
    assert.throws(() => decodeRenderSegment(bad));
  }
  for (const ops of [[3], [1, 0], [1, 23, 3], [255], [2, 1, 0, 0, 0], [7, 0, 0, 0, 0, 2]]) {
    assert.throws(() => decodeRenderSegment(frame(['x'], ops.length === 3 ? 2 : 1, ops)));
  }
  assert.throws(() => decodeRenderSegment(frame([], 0, [3])), /trailing/);
  const tree = n => frame([], n * 2, [...Array(n).fill([1, 0]).flat(), ...Array(n).fill(3)]);
  assert.equal(decodeRenderSegment(tree(64)).ops.length, 128);
  assert.throws(() => decodeRenderSegment(tree(65)), /depth/);
  const bytes = encodeRenderSegment({ strings: ['x'.repeat(1048576)], ops: [] });
  assert.equal(decodeRenderSegment(bytes).strings[0].length, 1048576);
  const oversized = new Uint8Array(bytes.length + 1);
  oversized.set(bytes);
  oversized[16] = 1;
  assert.throws(() => decodeRenderSegment(oversized), /length/);
});

function job(id, extra = {}) {
  return {
    id, world: 'w', frontier: 1, kind: 'background', priority: 0, deadlineMs: 200,
    attentionProbability: 0, estimatedMs: 1, cancellable: true, run() {}, ...extra,
  };
}

test('120 Hz and 60 Hz admission charge estimates and measured overruns', () => {
  let now = 0;
  const g = new LoomGovernor(() => now);
  g.recordFrameDelta(1000 / 120);
  assert.equal(g.budgetMs, 2.5);
  for (let i = 0; i < 7; i++) g.enqueue(job(String(i)));
  g.enqueue(job('small', { estimatedMs: .5 }));
  assert.deepEqual(g.runFrame(), ['0', '1', 'small']);
  for (let i = 0; i < 3; i++) g.recordFrameDelta(1000 / 60);
  assert.equal(g.budgetMs, 5);
  assert.deepEqual(g.runFrame(), ['2', '3', '4', '5', '6']);
  g.recordFrameDelta(8.33);
  g.recordFrameDelta(16.67);
  assert.equal(g.budgetMs, 2.5);
  g.enqueue(job('slow', { run() { now += 3; } }));
  g.enqueue(job('deferred'));
  assert.deepEqual(g.runFrame(), ['slow']);
  assert.deepEqual(g.runFrame(), ['deferred']);
});

test('input and approval lead, then visible stream, priority, deadline and attention', () => {
  const g = new LoomGovernor(() => 0);
  const add = (id, extra) => g.enqueue(job(id, { estimatedMs: .25, ...extra }));
  add('low', { priority: -1 });
  add('later', {});
  add('low attention', { deadlineMs: 100 });
  add('high attention', { deadlineMs: 100, attentionProbability: .9 });
  add('expired', { deadlineMs: 0 });
  add('urgent', { priority: 10 });
  add('visible', { kind: 'visible-stream' });
  add('approve', { kind: 'approval' });
  add('type', { kind: 'input' });
  assert.deepEqual(g.runFrame(), ['type', 'approve', 'visible', 'urgent', 'high attention', 'low attention', 'later', 'low']);
  assert.equal(g.size, 0);
});

test('input sheds cancellable GPU and speculation during the frame and through the hold', () => {
  let now = 10;
  const g = new LoomGovernor(() => now);
  for (const kind of ['prefetch-thread', 'prefetch-diff', 'sky-gpu']) g.enqueue(job(kind, { kind }));
  g.enqueue(job('committed', { kind: 'prefetch-diff', cancellable: false }));
  g.enqueue(job('input', { kind: 'input', run() { g.markInputActivity(now); assert.equal(g.size, 1); } }));
  assert.deepEqual(g.runFrame(), ['input', 'committed']);
  assert.equal(g.enqueue(job('sky', { kind: 'sky-gpu' })), false);
  now += 150;
  assert.equal(g.enqueue(job('sky', { kind: 'sky-gpu' })), true);
  assert.deepEqual(g.runFrame(), ['sky']);
});

test('frontier changes invalidate queued and late work for only that world', () => {
  const g = new LoomGovernor(() => 0);
  g.setFrontier('w', 1);
  g.enqueue(job('stale'));
  g.enqueue(job('other', { world: 'other' }));
  g.enqueue(job('advance', { kind: 'input', run() { g.setFrontier('w', 2); } }));
  assert.deepEqual(g.runFrame(), ['advance', 'other']);
  assert.equal(g.size, 0);
  assert.equal(g.enqueue(job('late')), false);
  assert.equal(g.enqueue(job('current', { frontier: 2 })), true);
  assert.deepEqual(g.runFrame(), ['current']);
});

test('predictor ranks dwell, keyboard direction and recent transitions, forgetting old choices', () => {
  let now = 0;
  const p = new ThreadPredictor(() => now);
  const predict = () => p.predict('b', ['a', 'b', 'c', 'd']);
  assert.equal(predict(), undefined);
  p.recordTransition('b', 'c');
  p.recordTransition('b', 'd');
  p.recordTransition('b', 'd');
  assert.equal(predict(), 'd');
  p.keyboardNavigation(-1);
  p.pointerOver('c');
  assert.equal(predict(), 'a');
  now += 80;
  assert.equal(predict(), 'c');
  p.pointerOver();
  now += 500;
  assert.equal(predict(), 'd');
  for (let i = 0; i < 32; i++) p.recordTransition('a', 'c');
  assert.equal(predict(), undefined);
});

test('warm snapshots require matching identity and version, and waste suspends speculation temporarily', () => {
  let now = 0;
  const p = new ThreadPredictor(() => now);
  const warm = (costMs = 1) => p.storeWarm({ threadId: 'b', world: 'w', frontier: 1, snapshot: 'ready', costMs });
  p.recordTransition('a', 'b');
  warm();
  assert.equal(p.promote('b', 'w', 1), 'ready');
  assert.equal(p.promote('b', 'w', 1), undefined);
  warm();
  assert.equal(p.promote('b', 'x', 1), undefined);
  warm();
  assert.equal(p.promote('b', 'w', 2), undefined);
  warm();
  assert.equal(p.promote('c', 'w', 1), undefined);
  assert.equal(p.speculationEnabled, false);
  assert.equal(p.predict('a', ['a', 'b']), undefined);
  assert.equal(warm(), false);
  now += 10_000;
  assert.equal(p.predict('a', ['a', 'b']), 'b');
  assert.equal(warm(5), true);
  assert.equal(p.promote('b', 'w', 1), 'ready');
  for (let i = 0; i < 3; i++) { warm(); p.discard(); }
  assert.equal(p.speculationEnabled, true, 'weight actual costs instead of counting misses');
});

test('pending starts share one UTF-8 tail and replay only events since registration', async () => {
  const h = terminalHarness(), register = h.createTerminalDemux(h.bridge.subscribe);
  const calls = [];
  const starts = await Promise.all(Array.from({ length: 32 }, () => register(event => calls.push(event))));
  h.emit({ terminalId: 'p', data: 'old', exit: true });
  const later = await register(event => calls.push(event));
  let reads = 0;
  h.emit({ terminalId: 'p', get data() { reads++; return 'new'; } });
  assert.equal(reads, 1);
  later.bind('p');
  starts[17].bind('p');
  assert.deepEqual(calls, [
    { terminalId: 'p', data: 'new', exit: false },
    { terminalId: 'p', data: 'oldnew', exit: true },
  ]);
  h.emit({ terminalId: 'wide', data: '界'.repeat(30000) });
  starts[2].bind('wide');
  assert.equal(calls.at(-1).data, '界'.repeat(Math.floor(65536 / 3)));
  later.dispose();
  for (const start of starts) start.dispose();
});
