import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';
import { decodeLgpFrame, decodeRenderSegment, encodeRenderSegment, renderSegmentToFragment } from '../src/render-segment.ts';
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
    './i18n.ts': { t: (text, ...values) => typeof text === 'string' ? text : text.map((part, i) => part + (values[i] ?? '')).join('') },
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

test('LMRS bounds the string table before decoding 100,001 empty strings', () => {
  const emptyTable = count => {
    const bytes = new Uint8Array(16 + count * 4);
    bytes.set(frame([], 0, []));
    new DataView(bytes.buffer).setUint32(8, count, true);
    return bytes;
  };
  assert.equal(decodeRenderSegment(emptyTable(65_536)).strings.length, 65_536);
  assert.throws(() => decodeRenderSegment(emptyTable(65_537)), /string count/);
  assert.throws(() => decodeRenderSegment(emptyTable(100_001)), /string count/);
});

test('LMRS caps the whole string table at 1,048,576 UTF-8 bytes in both directions, as render_ir.rs does', () => {
  // Two strings, zero ops: 524,288 two-byte 'π' (1,048,576 bytes) and 'a', laid out by hand.
  const wide = 'π'.repeat(524_288), wideBytes = new TextEncoder().encode(wide);
  assert.equal(wideBytes.length, 1_048_576);
  const bytes = new Uint8Array(16 + 4 + wideBytes.length + 4 + 1), view = new DataView(bytes.buffer);
  view.setUint32(0, 0x53524d4c, true);
  view.setUint16(4, 1, true);
  view.setUint16(6, 0, true);
  view.setUint32(8, 2, true);
  view.setUint32(12, 0, true);
  view.setUint32(16, wideBytes.length, true);
  bytes.set(wideBytes, 20);
  view.setUint32(20 + wideBytes.length, 1, true);
  bytes[bytes.length - 1] = 0x61;
  assert.throws(() => decodeRenderSegment(bytes), /string table size/, '1,048,577 bytes in all');
  // Without its final byte the second string is empty and the table holds exactly 1,048,576 bytes.
  const exact = bytes.slice(0, -1);
  new DataView(exact.buffer).setUint32(20 + wideBytes.length, 0, true);
  const decoded = decodeRenderSegment(exact);
  assert.deepEqual(decoded.strings.map(text => text.length), [524_288, 0]);
  assert.equal(decoded.strings[0], wide);
  assert.equal(decoded.ops.length, 0);
  assert.deepEqual(encodeRenderSegment(decoded), exact);
  assert.throws(() => encodeRenderSegment({ strings: [wide, 'a'], ops: [] }), /string table size/);
  assert.throws(() => encodeRenderSegment({ strings: ['x'.repeat(600_000), 'π'.repeat(224_289)], ops: [] }), /string table size/);
  assert.equal(encodeRenderSegment({ strings: ['x'.repeat(600_000), 'π'.repeat(224_288)], ops: [] }).length, 16 + 8 + 1_048_576);
});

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

test('preview lines keep complete surrogate pairs and the 400 UTF-16 unit budget', async () => {
  const { linesPre } = await import('../src/tool-trace-cards.ts');
  const fits = 'x'.repeat(398) + '😀', prefix = 'x'.repeat(399);
  const html = linesPre([fits, prefix + '😀', prefix + 'x😀'], 'Output');
  assert.ok(html.isWellFormed());
  assert.ok(html.includes('<!--trace-partial-->'));
  assert.ok(html.endsWith(`>${fits}\n${prefix}\n${prefix}x</pre>`));
  assert.ok(!linesPre([fits], 'Output').includes('<!--trace-partial-->'));
});

// Independent bitwise Castagnoli writer so malformed payloads get past the checksum.
function lgp(source, runs) {
  const utf8 = typeof source === 'string' ? new TextEncoder().encode(source) : source;
  const bytes = new Uint8Array(20 + utf8.length + 9 * runs.length);
  const view = new DataView(bytes.buffer);
  bytes.set([76, 71, 80, 49, 1]);
  view.setUint32(8, utf8.length, true);
  view.setUint32(12, runs.length, true);
  bytes.set(utf8, 16);
  let offset = 16 + utf8.length;
  for (const [start, length, token] of runs) {
    view.setUint32(offset, start, true);
    view.setUint32(offset + 4, length, true);
    bytes[offset + 8] = token;
    offset += 9;
  }
  let crc = -1;
  for (const byte of bytes.subarray(0, offset)) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0x82f63b78 : 0);
  }
  view.setUint32(offset, ~crc, true);
  return bytes;
}

test('LGP1 decodes Rust bytes and indexes packed UTF-16 runs by line', () => {
  const rust = Uint8Array.of(76,71,80,49,1,0,0,0,5,0,0,0,1,0,0,0,34,195,169,34,10,0,0,0,0,4,0,0,0,2,60,158,235,146);
  assert.deepEqual(decodeLgpFrame(rust), {
    text: '"é"\n', lineOffsets: Uint32Array.of(0, 1, 1), runEnds: Uint32Array.of(4), palette: Uint8Array.of(2),
  });
  const text = '\ufeff😀x\n\n+abc';
  const frame = lgp(text, [[0, 3, 0], [3, 2, 1], [5, 1, 4], [6, 4, 11]]);
  const padded = Uint8Array.of(9, ...frame, 9);
  assert.deepEqual(decodeLgpFrame(padded.subarray(1, -1)), {
    text, lineOffsets: Uint32Array.of(0, 2, 3, 4), runEnds: Uint32Array.of(3, 5, 1, 4), palette: Uint8Array.of(0, 1, 4, 11),
  });
  assert.equal(decodeLgpFrame(lgp('', [])).text, '');
  for (let i = 0; i < rust.length; i++) {
    assert.throws(() => decodeLgpFrame(rust.subarray(0, i)));
    const corrupt = rust.slice();
    corrupt[i] ^= 1;
    assert.throws(() => decodeLgpFrame(corrupt));
  }
  assert.throws(() => decodeLgpFrame(padded.subarray(1)), /length/);
});

test('LGP1 rejects invalid UTF-8, sizes, token ids, gaps, overlaps, split pairs and line crossings', () => {
  assert.throws(() => decodeLgpFrame(lgp([0xff], [[0, 1, 0]])), TypeError);
  for (const runs of [[[0, 2, 12]], [[0, 0, 1]], [[1, 1, 1]], [[0, 1, 1]], [[0, 3, 0]], [[0, 1, 0], [0, 1, 0]]]) {
    assert.throws(() => decodeLgpFrame(lgp('ab', runs)), /LGP1/);
  }
  assert.throws(() => decodeLgpFrame(lgp('😀', [[0, 1, 0], [1, 1, 0]])), /run/);
  assert.throws(() => decodeLgpFrame(lgp('\na', [[0, 2, 0]])), /run/);
  const runs = Array.from({ length: 65536 }, (_, i) => [i, 1, 0]);
  assert.equal(decodeLgpFrame(lgp('x'.repeat(65536), runs)).runEnds.length, 65536);
  assert.throws(() => decodeLgpFrame(lgp('x'.repeat(65537), [...runs, [65536, 1, 0]])), /count/);
  assert.throws(() => decodeLgpFrame(lgp('x'.repeat(1048577), [[0, 1048577, 0]])), /length/);
});

async function flatFixture(t) {
  const { createDiffHighlights, retireDiffHighlights } = await import('../src/diff-highlights.ts');
  const observers = [], rules = [];
  const env = {
    CSS: {}, Highlight: class extends Set {},
    Text: class { constructor(value) { this.length = value.length; this.textContent = value; } },
    Range: class {
      setStart(node, start) { Object.assign(this, { node, start }); }
      setEnd(node, end) { assert.equal(node, this.node); assert.ok(end <= node.length); this.end = end; }
    },
    ShadowRoot: class { get adoptedStyleSheets() { return []; } },
    CSSStyleSheet: class {
      cssRules = rules;
      replaceSync(css) { assert.ok(css.includes('var(--diffs-bg-addition-emphasis)')); }
      insertRule() { return rules.push({ style: {} }) - 1; }
    },
    IntersectionObserver: class {
      constructor(callback) { this.callback = callback; this.rows = new Set(); observers.push(this); }
      observe(row) { this.rows.add(row); }
      unobserve(row) { this.rows.delete(row); }
      disconnect() { this.rows.clear(); }
      setVisible(isIntersecting) { this.callback([...this.rows].map(target => ({ target, isIntersecting }))); }
    },
  };
  const previous = new Map(Object.keys(env).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  Object.assign(globalThis, env);
  t.after(() => {
    retireDiffHighlights();
    for (const [key, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
  });
  assert.equal(createDiffHighlights({}), undefined);
  CSS.highlights = new Map();
  const lib = {
    FileDiff: class {
      getHunksRendererOptions() { return {}; }
      render(rows) { return this.createHunksRenderer({}).renderDiff(rows); }
    },
    VirtualizedFileDiff: class {},
    DiffHunksRenderer: class { renderDiff(rows) { return { unifiedContentAST: rows }; } },
  };
  const token = value => ({
    type: 'element', properties: { style: '--diffs-token-dark:#ffeedd;--diffs-token-light:#123456' },
    children: [{ type: 'text', value }],
  });
  return { lib, observers, rules, token, createDiffHighlights };
}

test('flat diff backfills the partial row when one of 64 visible rows leaves the viewport', async t => {
  const { lib, observers, token, createDiffHighlights } = await flatFixture(t);
  const controller = createDiffHighlights(lib);
  const rows = Array.from({ length: 64 }, (_, line) => ({
    type: 'element', properties: { 'data-line': line + 1 },
    children: Array.from({ length: 130 }, (_, i) => {
      const span = token('x');
      if (i % 2) span.properties['data-diff-span'] = '';
      return span;
    }),
  }));
  new controller.FileDiff().render(rows);
  const elements = rows.map(row => ({ getAttribute: key => row.properties[key], firstChild: new Text(row.children[0].value) }));
  controller.update({ shadowRoot: { querySelectorAll: () => elements, adoptedStyleSheets: [] } }, false);
  const count = () => [...CSS.highlights.values()].reduce((sum, group) => sum + group.size, 0);
  observers[0].setVisible(true);
  assert.equal(count(), 8_192);
  observers[0].callback([{ target: elements[0], isIntersecting: false }]);
  assert.equal(count(), 8_190);
  controller.dispose();
  assert.equal(count(), 0);
});

test('mounted plain diff rows take native colors only for a matching, current LGP1 frame', async t => {
  const { lib, observers, rules, createDiffHighlights } = await flatFixture(t);
  const late = Promise.withResolvers(), calls = [];
  const frame = lgp('let x', [[0, 3, 1], [3, 2, 0]]);
  const replies = [null, lgp('other', [[0, 5, 3]]), new Uint8Array(20), frame, late.promise];
  const controller = createDiffHighlights(lib, async (...args) => { calls.push(args); return replies.shift(); });
  const observer = observers[0];
  assert.equal(rules.length, 12);
  assert.ok(rules.every(rule => rule.style.color.startsWith('var(--')));
  for (let i = 0; i < 5; i++) {
    const row = { type: 'element', properties: { 'data-line': 1 }, children: [{ type: 'text', value: 'let x' }] };
    new controller.FileDiff().render([row]);
    const element = { getAttribute: key => row.properties[key], firstChild: new Text('let x') };
    const node = { shadowRoot: { querySelectorAll: () => [element], adoptedStyleSheets: [] } };
    controller.update(node, false, 'ts');
    observer.setVisible(true);
    await new Promise(setImmediate);
    assert.deepEqual(calls.at(-1), ['ts', 'let x']);
    assert.equal(CSS.highlights.size, i === 3 ? 1 : 0);
    if (i === 3) {
      const [range] = CSS.highlights.get('pandacode-diff-1');
      assert.deepEqual([range.start, range.end], [0, 3]);
    }
    controller.update(node, true);
  }
  controller.dispose();
  late.resolve(frame);
  await new Promise(setImmediate);
  assert.equal(CSS.highlights.size, 0);
  assert.equal(observer.rows.size, 0);
});

test('LGP1 coalesces partial additions while retaining all mounted rows', async t => {
  const { lib, observers, createDiffHighlights } = await flatFixture(t);
  const held = [Promise.withResolvers(), Promise.withResolvers()];
  const calls = [], elements = [];
  let inFlight = 0, peak = 0;
  const controller = createDiffHighlights(lib, async (language, source) => {
    const gate = held[calls.length];
    calls.push(source);
    peak = Math.max(peak, ++inFlight);
    try {
      if (gate) await gate.promise;
      return lgp(source, Array.from(source.matchAll(/[^\n]+\n?/g), match => [match.index, match[0].length, 1]));
    } finally { inFlight--; }
  });
  const file = new controller.FileDiff();
  const node = { shadowRoot: { querySelectorAll: () => elements, adoptedStyleSheets: [] } };
  for (const value of ['A', 'B', 'C', 'D']) {
    const row = {
      type: 'element', properties: { 'data-line': elements.length + 1, 'data-line-type': 'change-addition' },
      children: [{ type: 'text', value }],
    };
    file.render([row]);
    elements.push({ getAttribute: key => row.properties[key], firstChild: new Text(value) });
    controller.update(node, false, 'ts');
    observers[0].setVisible(true);
  }
  assert.deepEqual(calls, ['A', 'B']);
  for (const gate of held) gate.resolve();
  await new Promise(setImmediate);
  assert.deepEqual(calls, ['A', 'B', 'C\nD']);
  assert.equal(peak, 2);
  assert.equal(inFlight, 0);
  const painted = [...CSS.highlights.get('pandacode-diff-1')].map(range => range.node.textContent);
  assert.deepEqual(painted.sort(), ['A', 'B', 'C', 'D']);
  controller.dispose();
});

test('LGP1 coalesces 128 window changes and drops detached rows and pending work on disposal', async t => {
  const { lib, observers, createDiffHighlights } = await flatFixture(t);
  const calls = [];
  let inFlight = 0, peak = 0;
  const controller = createDiffHighlights(lib, async (language, source) => {
    const reply = Promise.withResolvers();
    calls.push({ source, finish: () => reply.resolve(lgp(source, [[0, source.length, 1]])) });
    peak = Math.max(peak, ++inFlight);
    try { return await reply.promise; } finally { inFlight--; }
  });
  const observer = observers[0], file = new controller.FileDiff();
  const elements = [];
  // Reuse the same DOM element so membership alone cannot validate an old response.
  const first = {};
  const node = { shadowRoot: { querySelectorAll: () => elements, adoptedStyleSheets: [] } };
  function mount(...values) {
    const rows = values.map((value, i) => ({
      type: 'element', properties: { 'data-line': 1, 'data-line-type': i ? 'change-deletion' : 'change-addition' },
      children: [{ type: 'text', value }],
    }));
    file.render(rows);
    elements.length = 0;
    for (const row of rows) elements.push(Object.assign(elements.length ? {} : first, {
      getAttribute: key => row.properties[key], firstChild: new Text(row.children[0].value),
    }));
    controller.update(node, false, 'ts');
    observer.setVisible(true);
  }
  for (let i = 0; i < 128; i++) {
    mount('let x' + i);
    assert.equal(observer.rows.size, 1);
    controller.update(node, true);
    assert.equal(observer.rows.size, 0);
  }
  mount('addition', 'deletion', 'detached');
  // Detach after the last post-render update, before either slot is free.
  elements.pop().isConnected = false;
  assert.equal(peak, 2);
  assert.equal(calls.length, 2);
  calls[1].finish();
  calls[0].finish();
  await new Promise(setImmediate);
  assert.deepEqual(calls.slice(2).map(call => call.source).sort(), ['addition', 'deletion']);
  assert.equal(CSS.highlights.size, 0);
  calls[2].finish();
  await new Promise(setImmediate);
  const [range] = CSS.highlights.get('pandacode-diff-1');
  assert.equal(range.node.textContent, calls[2].source);
  mount('running', 'queued');
  controller.dispose();
  assert.equal(observer.rows.size, 0);
  assert.equal(CSS.highlights.size, 0);
  calls[3].finish();
  calls[4].finish();
  await new Promise(setImmediate);
  assert.equal(calls.length, 5);
  assert.equal(peak, 2);
  assert.equal(inFlight, 0);
  assert.equal(observer.rows.size, 0);
  assert.equal(CSS.highlights.size, 0);
});

test('flat diff packs before DOM serialization, registers visible ranges only, and cleans up independent viewers', async t => {
  const { lib, observers, rules, token, createDiffHighlights } = await flatFixture(t);
  const { retireDiffHighlights, paintLine, removeRanges } = await import('../src/diff-highlights.ts');
  const row = {
    type: 'element', properties: { 'data-line': 27 },
    children: [token('🐼'), token('x'), { type: 'element', properties: { 'data-diff-span': '' }, children: [token('<b>')] }],
  };
  const result = { code: { additionLines: [row], deletionLines: [] } };
  function mount() {
    const controller = createDiffHighlights(lib);
    controller.compact(result);
    new controller.FileDiff().render([row]);
    assert.deepEqual(row.children, [{ type: 'text', value: '🐼x<b>' }]);
    assert.equal(row.properties['data-line'], 27);
    const element = { getAttribute: key => row.properties[key], firstChild: new Text(row.children[0].value) };
    const node = { shadowRoot: { querySelectorAll: () => [element], adoptedStyleSheets: [] } };
    controller.update(node, false);
    return { controller, node, observer: observers.at(-1) };
  }
  const a = mount(), b = mount();
  const spans = () => [...CSS.highlights.values()].flatMap(group => [...group].map(({ start, end }) => [start, end]));
  assert.equal(CSS.highlights.size, 0);
  a.observer.setVisible(true);
  assert.deepEqual(spans(), [[0, 3], [3, 6]]);
  assert.ok(rules.some(rule => rule.style.backgroundColor === 'var(--diffs-word-emphasis)'));
  assert.ok(rules.some(rule => rule.style.color === 'light-dark(#123456,#ffeedd)'));
  b.observer.setVisible(true);
  assert.equal(spans().length, 4);
  a.observer.setVisible(false);
  assert.equal(spans().length, 2);
  b.controller.update(b.node, true);
  assert.equal(CSS.highlights.size, 0);
  a.observer.setVisible(true);
  a.controller.dispose();
  b.controller.dispose();
  assert.equal(CSS.highlights.size, 0);
  assert.ok(observers.every(o => !o.rows.size));

  const frame = decodeLgpFrame(lgp('😀x\n', [[0, 2, 1], [2, 2, 2]]));
  const text = new Text('😀x');
  const first = paintLine(text, frame, 0, 1);
  assert.deepEqual(spans(), [[0, 2]]);
  removeRanges(first);
  paintLine(text, frame, 0, 10);
  assert.deepEqual(spans(), [[0, 2], [2, 3]]);
  CSS.highlights.set('unrelated', new Highlight());
  retireDiffHighlights();
  assert.deepEqual([...CSS.highlights.keys()], ['unrelated']);
});

// Older pages join above the open thread's turns (main.ts showFetchedPage): only the page and the seam are grouped.
async function backfillModules() {
  const { registerHooks } = await import('node:module');
  const hooks = registerHooks({
    resolve: (name, context, next) => next(/^\.\/[\w-]+$/.test(name) ? `${name}.ts` : name, context),
    load: (url, context, next) => url.endsWith('.css') ? { format: 'module', source: '', shortCircuit: true } : next(url, context),
  });
  try {
    return { ...await import('../src/transcript-view.ts'), ...await import('../src/turn-activity.ts') };
  } finally { hooks.deregister(); }
}
/** A seeded thread of turns at most MAX_TURN messages long, with every role groupTurns splits on. */
const MAX_TURN = 12;
function seededHistory(count, seed = 0x5eed) {
  let state = seed >>> 0;
  const next = () => (state = (Math.imul(state, 1664525) + 1013904223) >>> 0) / 2 ** 32;
  const messages = [];
  const tool = id => JSON.stringify({ type: 'tool_activity', version: 1, id: `t${id}`, name: 'Read', status: 'completed', input: '', output: '' });
  const push = (role, extra = {}) => {
    const id = messages.length + 1;
    messages.push({ id, sessionId: 's', role, content: role === 'tool' ? (next() < 0.3 ? 'Tool finished' : tool(id)) : `${role} ${id}`, createdAt: 1000 + id, ...extra });
  };
  while (messages.length < count) {
    const start = next();
    if (start < 0.08) { push('handoff'); continue; }
    // Some turns have no start at all, as a page can begin mid-turn.
    if (start < 0.75) push('user'); else if (start < 0.9) push('coordination');
    const body = Math.floor(next() * (MAX_TURN - 2));
    for (let i = 0; i < body; i++) {
      const pick = next();
      push(pick < 0.45 ? 'tool' : pick < 0.75 ? 'assistant' : pick < 0.85 ? 'error' : 'system');
    }
    if (next() < 0.3) push('changes', { turnChanges: { id: `c${messages.length}`, files: [], additions: 0, deletions: 0, truncated: false, concurrent: false } });
  }
  return messages.slice(0, count);
}

test('repeated older-page backfills group only the page and seam, matching a full regroup', async () => {
  const { groupTurns, turnGrouping, prependTurns } = await backfillModules();
  const history = seededHistory(3000), PAGE = 60;
  let visited = 0;
  const counted = messages => { visited += messages.length; return groupTurns(messages); };
  const grouping = turnGrouping(counted);
  let messages = history.slice(-PAGE), joins = 0, kept = 0;
  grouping.of(messages);
  assert.equal(visited, PAGE, 'the newest page groups once');
  assert.equal(grouping.of(messages), grouping.of(messages), 'a redraw of the same messages groups nothing');
  assert.equal(visited, PAGE);
  for (let end = history.length - PAGE; end > 0; end -= PAGE) {
    const older = history.slice(Math.max(0, end - PAGE), end), previous = messages, before = grouping.of(previous);
    messages = [...older, ...previous];
    visited = 0;
    grouping.prepend(older, previous, messages);
    const after = grouping.of(messages);
    // O(page): the page, plus the seam (at most one turn and its boundary) grouped twice. Never the history.
    assert.ok(visited <= older.length + 2 * (MAX_TURN + 1), `backfill at ${end} visited ${visited} of ${messages.length}`);
    assert.deepEqual(after, groupTurns(messages), `identical turns after backfill at ${end}`);
    if (groupTurns(older).length + before.length > after.length) joins++;
    // Every turn past the seam carries over as the same object, so its ids and markup stay cached.
    if (after.at(-1) === before.at(-1)) kept++;
  }
  assert.ok(joins > 0, 'some pages end mid-turn and join the turn below them');
  assert.equal(kept, Math.ceil((history.length - PAGE) / PAGE));
  assert.equal(messages.length, history.length);
  // An unrelated array (another thread, a fresh page) is not mistaken for the grouped one.
  visited = 0;
  grouping.prepend(history.slice(0, 1), history.slice(1), history);
  assert.equal(visited, 0);
  assert.deepEqual(prependTurns(groupTurns, [], [], []), []);
});

test('a live run\'s saved prefix and turn ids reuse the whole history\'s grouping', async () => {
  const { groupTurns, turnGrouping, cachedTurnIds } = await backfillModules();
  const { turnIds } = await import('../src/transcript-rows.ts');
  const history = seededHistory(800, 7);
  let visited = 0;
  const grouping = turnGrouping(messages => { visited += messages.length; return groupTurns(messages); });
  grouping.of(history);
  for (let length = 0; length <= history.length; length++) {
    const role = history[length - 1]?.role;
    visited = 0;
    assert.deepEqual(grouping.prefix(history, length), groupTurns(history.slice(0, length)), `prefix ${length}`);
    // liveVisibleMessages ends on the newest user, coordination or Changes row: only the run past it groups again.
    if (['user', 'coordination', 'changes', 'handoff'].includes(role)) assert.ok(visited <= history.length - length + 1 + MAX_TURN, `prefix ${length} visited ${visited}`);
  }
  let computed = 0;
  const ids = cachedTurnIds(turn => { computed++; return turnIds(turn); });
  const turns = grouping.of(history);
  assert.deepEqual(turns.map(ids), turns.map(turnIds));
  assert.deepEqual(turns.map(ids), turns.map(turnIds));
  assert.equal(computed, turns.length, 'each turn\'s ids are worked out once');
  assert.equal(ids(turns[0]).weight, turnIds(turns[0]).weight);
});
