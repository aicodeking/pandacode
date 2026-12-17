import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';
import { join, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

const window = globalThis.window = new EventTarget();
window.clearTimeout = id => clearTimeout(id);
const surface = (parentElement = null) => ({
  parentElement, isConnected: true, hidden: false, inert: false, style: {}, dataset: {},
  classList: { contains: () => false }, matches: () => false,
});
const defaultSurface = surface();
const document = globalThis.document = Object.assign(new EventTarget(), {
  hidden: false, querySelectorAll: () => [], querySelector: () => defaultSurface,
});
globalThis.getComputedStyle = element => ({ display: element.style.display ?? 'block', visibility: element.style.visibility ?? 'visible' });
const hooks = registerHooks({
  resolve: (name, context, next) => next(/^\.\.?\/[\w/-]+$/.test(name) ? `${name}.ts` : name, context),
  load(url, context, next) {
    if (new URL(url).pathname.endsWith('.svg')) return { format: 'module', source: "export default '<svg/>';", shortCircuit: true };
    if (url.endsWith('.css')) return { format: 'module', source: '', shortCircuit: true };
    if (url.endsWith('/btw-panel.ts')) {
      const source = stripTypeScriptTypes(readFileSync(new URL(url), 'utf8'), { mode: 'transform' });
      return { format: 'module', source, shortCircuit: true };
    }
    return next(url, context);
  },
});
const { isCodeScrollObserved, markdownCache, syncCodeScrollIn } = await import('../src/dom.ts');
const memory = await import('../src/transcript-view-memory.ts');
const { lazyMarkdown } = await import('../src/transcript-window.ts');
const { createThreadPageCache } = await import('../src/thread-page-cache.ts');
const { TailText } = await import('../src/tail-text.ts');
const { formatDuration } = await import('../src/turn-activity.ts');
const { BtwPanel } = await import('../src/btw-panel.ts');
const { createDraftRestoreLedger, createResponseHandoff } = await import('../src/response-handoff.ts');
const { teamActive } = await import('../src/architect-types.ts');
const { CROWD_STREAMS } = await import('../src/sky-still.ts');
const gl = await import('../src/scenes/gl.ts');
const { mountStill } = await import('../src/sky-capture.ts');
const observedReplies = new Set();
const previousResizeObserver = globalThis.ResizeObserver;
globalThis.ResizeObserver = class {
  observe(target) { observedReplies.add(target); }
  unobserve(target) { observedReplies.delete(target); }
  disconnect() { observedReplies.clear(); }
};
const { openReply, replyOpen, watchReplies } = await import('../src/turn-card.ts');
globalThis.ResizeObserver = previousResizeObserver;
hooks.deregister();

// Exercise the workspace's event handler and handoff without starting the full app in Node.
function functionSource(file, name) {
  const source = ts.createSourceFile(file, readFileSync(new URL(`../src/${file}`, import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
  let found;
  const visit = node => {
    if (ts.isFunctionDeclaration(node) && node.name?.text === name) found = node.getText(source).replace(/^export /, '');
    ts.forEachChild(node, visit);
  };
  visit(source);
  assert.ok(found, `${name} exists in ${file}`);
  return stripTypeScriptTypes(found);
}
const i18nT = (s, ...values) => typeof s === 'string' ? s : s.reduce((acc, part, i) => acc + part + (i < values.length ? String(values[i]) : ''), '');
function loadFunction(file, name, scope) {
  return new Function(...Object.keys(scope), `${functionSource(file, name)}; return ${name};`)(...Object.values(scope));
}
const entry = (html = '') => {
  const node = { parentNode: null, isConnected: false, contains(other) { return this === other; } };
  return { rows: [{ html, nodes: [node] }], trimmed: new Map(), keys: ['1'] };
};
const shed = () => window.dispatchEvent(new Event('pandacode:memory-shed'));

test('linking a pending side send immediately preserves both drafts exactly once', () => {
  const fullText = 'Full-thread draft\nwith another line';
  let fullDraft = 'Older saved draft';
  let resized = 0, writes = 0;
  const fullPrompt = {
    dataset: { sessionId: 'side' }, value: fullText,
    selectionStart: 4, selectionEnd: 8, selectionDirection: 'forward',
    setSelectionRange(start, end, direction) {
      this.selectionStart = start; this.selectionEnd = end; this.selectionDirection = direction;
    },
  };
  const panel = new BtwPanel({
    committedDrafts: createDraftRestoreLedger(),
    mainId: () => 'side',
    draft: () => fullDraft,
    setDraft: (id, text) => { assert.equal(id, 'side'); fullDraft = text; writes++; },
    fullPrompt: () => fullPrompt,
    resizeFullPrompt: () => { resized++; },
  });
  const draft = { mainId: 'main', text: 'Panel follow-up\nwith another line', sending: true };
  panel.unlinkedDrafts.set('main', draft);
  panel.linkDraft('main', 'side');
  const merged = fullText + '\n\n' + draft.text;
  assert.equal(fullDraft, merged);
  assert.equal(fullPrompt.value, merged);
  assert.equal(panel.hasUnlinkedDraft('main'), false);
  assert.equal(draft.sideId, 'side');
  assert.equal(resized, 1);
  assert.equal(writes, 1);
  assert.deepEqual([fullPrompt.selectionStart, fullPrompt.selectionEnd, fullPrompt.selectionDirection], [4, 8, 'forward']);
  draft.sending = false;
  panel.linkDraft('main', 'side');
  assert.equal(fullDraft, merged);
  assert.equal(fullPrompt.value, merged);
  assert.equal(resized, 1);
  assert.equal(writes, 1);
});

test('tile removals coalesce into one foreground report without the removed thread', async t => {
  let removed;
  class Tile {
    constructor(id) { Object.assign(this, surface()); this.matches = selector => selector.includes('.thread-tile[data-tile]'); this.dataset = { tile: id }; }
    matches(selector) { return selector === '.thread-tile[data-tile]'; }
  }
  const previousElement = globalThis.Element, previousObserver = globalThis.MutationObserver;
  globalThis.Element = Tile;
  globalThis.MutationObserver = class {
    constructor(callback) { removed = callback; }
    observe() {}
  };
  t.after(() => { globalThis.Element = previousElement; globalThis.MutationObserver = previousObserver; });
  const tile = new Tile('removed'), kept = new Tile('kept');
  let tiles = [tile, kept];
  t.mock.method(document, 'querySelectorAll', () => tiles);
  const reports = [], listeners = new Set();
  let reconciled = 0;
  const observe = loadFunction('transcript-view-memory.ts', 'observeThreadViews', {
    threadViewListeners: listeners, surfaceStyles: new WeakMap(),
    reportForeground: painting => reports.push({ visible: memory.visibleThreads(), painting }),
  });
  observe(surface(), () => { reconciled++; });
  tiles = [kept];
  removed([{ type: 'childList', removedNodes: [tile], addedNodes: [] }]);
  removed([{ type: 'childList', removedNodes: [tile], addedNodes: [] }]);
  assert.deepEqual(reports, []);
  await Promise.resolve();
  assert.equal(reconciled, 1);
  assert.deepEqual(reports, [{ visible: ['kept'], painting: false }]);
});

test('covered and hidden transcript surfaces exclude their ids and coalesce cover/uncover reports', async t => {
  const workspace = surface(), main = surface(workspace), area = surface(main);
  const pane = surface(area), btw = surface(area), tile = surface(area);
  tile.dataset.tile = 'tile';
  const classes = new Set();
  workspace.classList.contains = name => classes.has(`workspace:${name}`);
  main.classList.contains = name => classes.has(`main:${name}`);
  pane.matches = () => true;
  t.mock.method(document, 'querySelector', selector => selector === '.btw-panel' ? btw : pane);
  t.mock.method(document, 'querySelectorAll', () => [tile]);
  const callbacks = [], watched = [], reports = [];
  const previousObserver = globalThis.MutationObserver;
  globalThis.MutationObserver = class {
    constructor(callback) { callbacks.push(callback); }
    observe(target, options) { watched.push({ target, options }); }
  };
  t.after(() => {
    globalThis.MutationObserver = previousObserver;
    memory.notePaneSession(''); memory.noteBtwSession(''); document.hidden = false;
  });
  memory.notePaneSession('pane'); memory.noteBtwSession('btw');
  memory.observeThreadViews(area, () => reports.push({ visible: memory.visibleThreads(), painting: false }));
  assert.deepEqual(memory.visibleThreads(), ['btw', 'pane', 'tile']);
  const changed = async target => {
    const observer = watched.findIndex(w => w.target === target || (w.target === area && w.options.subtree));
    assert.ok(observer >= 0, 'surface is observed');
    callbacks[0]([{ type: 'attributes', target, removedNodes: [], addedNodes: [] }]);
    callbacks[0]([{ type: 'attributes', target, removedNodes: [], addedNodes: [] }]);
    const count = reports.length;
    await Promise.resolve();
    assert.equal(reports.length, count + 1, 'changes coalesce');
    assert.equal(reports.at(-1).painting, false);
  };
  for (const [target, key] of [[main, 'main:terminal-maximized'], [workspace, 'workspace:settings-open']]) {
    classes.add(key); await changed(target);
    assert.deepEqual(reports.at(-1).visible, []);
    classes.delete(key); await changed(target);
    assert.deepEqual(reports.at(-1).visible, ['btw', 'pane', 'tile']);
  }
  for (const [key, value] of [['hidden', true], ['inert', true], ['display', 'none'], ['visibility', 'hidden']]) {
    const holder = key in pane ? pane : pane.style;
    holder[key] = value; await changed(pane);
    assert.deepEqual(reports.at(-1).visible, ['btw', 'tile']);
    delete holder[key]; await changed(pane);
    assert.deepEqual(reports.at(-1).visible, ['btw', 'pane', 'tile']);
  }
  document.hidden = true;
  document.dispatchEvent(new Event('visibilitychange'));
  await Promise.resolve();
  assert.deepEqual(reports.at(-1).visible, []);
  document.hidden = false;
  document.dispatchEvent(new Event('visibilitychange'));
  await Promise.resolve();
  assert.deepEqual(reports.at(-1).visible, ['btw', 'pane', 'tile']);
});

test('Markdown shedding drops finished deferred entries and clears rendered HTML while active streams survive', async () => {
  const html = 'x'.repeat(20_000);
  for (const key of ['old', 'middle', 'new']) markdownCache.set(key, html);
  markdownCache.defer('finished', async () => 'finished HTML');
  markdownCache.defer('streaming', async () => 'streaming HTML');
  markdownCache.shed(['streaming']);
  assert.equal(markdownCache.size(), 0);
  assert.equal(markdownCache.get('old'), undefined);
  assert.equal(markdownCache.get('middle'), undefined);
  assert.equal(markdownCache.get('new'), undefined);
  assert.equal(markdownCache.settle('finished'), undefined);
  assert.equal(await markdownCache.settle('streaming'), 'streaming HTML');
  for (const key of ['old', 'middle', 'new', 'streaming']) markdownCache.delete(key);
});

test('Markdown shedding unobserves detached code scrollers', t => {
  const frames = [];
  const { requestAnimationFrame, ResizeObserver } = globalThis;
  globalThis.requestAnimationFrame = fn => frames.push(fn);
  globalThis.ResizeObserver = class { observe() {} unobserve() {} };
  t.after(() => { Object.assign(globalThis, { requestAnimationFrame, ResizeObserver }); });
  const code = {
    localName: 'pre', isConnected: true, clientWidth: 0, clientHeight: 0,
    matches: selector => selector.includes('.markdown pre'), hasAttribute: () => false,
  };
  syncCodeScrollIn(code);
  frames.shift()();
  assert.equal(isCodeScrollObserved(code), true);
  code.isConnected = false;
  markdownCache.shed([]);
  assert.equal(isCodeScrollObserved(code), false);
});

test('MEMORY_SHED preserves mounted open replies and releases detached reply observations', t => {
  const mounted = { dataset: { replyKey: 'mounted' } };
  const visibleContent = { isConnected: true, closest: () => null };
  const detachedContent = { isConnected: true, closest: () => null };
  watchReplies({ querySelectorAll: () => [visibleContent, detachedContent] });
  assert.deepEqual([...observedReplies], [visibleContent, detachedContent]);
  detachedContent.isConnected = false;
  t.mock.method(document, 'querySelectorAll', selector => {
    if (selector === '.turn-card-reply[data-reply-key]') return [mounted];
    if (selector === '.turn-card-reply-content') return [visibleContent];
    return [];
  });
  openReply('mounted');
  openReply('detached');
  shed();
  assert.equal(replyOpen('mounted'), true);
  assert.equal(replyOpen('detached'), false);
  assert.deepEqual([...observedReplies], [visibleContent]);
  detachedContent.isConnected = true;
  watchReplies({ querySelectorAll: () => [detachedContent] });
  assert.deepEqual([...observedReplies], [visibleContent, detachedContent]);
});

test('the last left thread has its own expiry and remains fast to switch back within it', t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const cache = memory.leftRowsCache(2, 120, 40), last = entry();
  t.after(() => cache.clear());
  cache.keep('last', last);
  t.mock.timers.tick(120);
  assert.equal(cache.take('last'), last);
  cache.keep('last', last);
  t.mock.timers.tick(memory.LEFT_ROWS_LAST_KEEP_MS);
  assert.equal(cache.holds(last.rows[0].nodes[0]), false);
});

test('a demoted last thread uses the shorter expiry and keeping it again resets its own expiry', t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const cache = memory.leftRowsCache(2, 120, 40), older = entry(), newer = entry();
  t.after(() => cache.clear());
  cache.keep('older', older);
  t.mock.timers.tick(120);
  cache.keep('newer', newer);
  t.mock.timers.tick(40);
  assert.equal(cache.holds(older.rows[0].nodes[0]), false);
  assert.equal(cache.holds(newer.rows[0].nodes[0]), true);
  cache.take('newer'); cache.keep('newer', newer);
  t.mock.timers.tick(memory.LEFT_ROWS_LAST_KEEP_MS - 1);
  assert.equal(cache.holds(newer.rows[0].nodes[0]), true);
  t.mock.timers.tick(1);
  assert.equal(cache.holds(newer.rows[0].nodes[0]), false);
});

test('switching again near expiry cannot extend the original detached row deadline', t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const cache = memory.leftRowsCache();
  t.after(() => cache.clear());
  cache.keep('older', entry());
  t.mock.timers.tick(memory.LEFT_ROWS_LAST_KEEP_MS - 1);
  cache.keep('newer', entry());
  t.mock.timers.tick(1);
  assert.equal(cache.take('older'), undefined);
  assert.ok(cache.take('newer'));
});

test('shed drops all detached rows, even for a visible thread or the immediate switch-back target', () => {
  const cache = memory.leftRowsCache(), shown = entry(), last = entry();
  memory.notePaneSession('shown');
  document.hidden = false;
  cache.keep('shown', shown); cache.keep('last', last);
  shed();
  assert.equal(cache.holds(shown.rows[0].nodes[0]), false);
  assert.equal(cache.holds(last.rows[0].nodes[0]), false);
  assert.equal(cache.take('last'), undefined);
  cache.clear(); document.hidden = false; memory.notePaneSession('');
});

test('an oversized replacement cannot keep an absent last thread exempt from markup shedding', () => {
  const cache = memory.leftRowsCache();
  const last = entry();
  cache.keep('last', last);
  cache.keep('last', { ...last, rows: Array.from({ length: 121 }, () => entry().rows[0]) });
  assert.equal(cache.take('last'), undefined);
  cache.clear();
});

test('detached rows evict older markup before the row count fills and reject an oversized replacement', t => {
  const cache = memory.leftRowsCache(2, 120, undefined, 100);
  t.after(() => cache.clear());
  const older = entry('x'.repeat(30)), newest = entry('y'.repeat(30));
  cache.keep('older', older);
  cache.keep('newest', newest);
  assert.equal(cache.holds(older.rows[0].nodes[0]), false);
  assert.equal(cache.take('newest'), newest);

  cache.keep('newest', newest);
  cache.keep('newest', entry('z'.repeat(51)));
  assert.equal(cache.holds(newest.rows[0].nodes[0]), false);

  cache.keep('older', older);
  cache.keep('another', entry('z'.repeat(51)));
  cache.clear();
  assert.equal(cache.holds(older.rows[0].nodes[0]), false);
});

test('shed immediately releases every detached lazy Markdown target', t => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'] });
  const observed = new Set();
  class Row {
    attributes = new Set();
    nodeType = 1;
    TEXT_NODE = 3;
    isConnected = false;
    parentNode = null;
    contains(node) { return this === node; }
    matches() { return false; }
    querySelectorAll() { return []; }
    setAttribute(name) { this.attributes.add(name); }
    hasAttribute(name) { return this.attributes.has(name); }
    removeAttribute(name) { this.attributes.delete(name); }
  }
  const stubs = {
    Element: Row, HTMLElement: Row, NodeFilter: { SHOW_TEXT: 4 }, MutationObserver: class { observe() {} },
    IntersectionObserver: class {
      observe(node) { observed.add(node); }
      unobserve(node) { observed.delete(node); }
    },
  };
  for (const [name, stub] of Object.entries(stubs)) {
    const previous = globalThis[name];
    globalThis[name] = stub;
    t.after(() => { globalThis[name] = previous; });
  }
  const cache = memory.leftRowsCache(3, 120, undefined, 100);
  const lazy = lazyMarkdown({}, assert.fail, target => cache.holds(target));
  t.after(() => cache.clear());
  const make = (source, textLength = 0) => {
    const kept = entry('markup'), node = new Row();
    node.ownerDocument = {
      createTreeWalker() {
        const textNodes = [{ length: textLength }].values();
        return { nextNode: () => textNodes.next().value ?? null };
      },
    };
    kept.rows[0].nodes = [node];
    lazy.defer(node, () => {}, source);
    return kept;
  };
  const oversized = make('oversized', 50);
  cache.keep('oversized', oversized);
  assert.equal(observed.size, 0, 'hydrated text counts and its observer is released on rejection');
  const stale = make('stale'), last = make('last');
  cache.keep('stale', stale);
  cache.keep('last', last);
  shed();
  assert.equal(cache.take('last'), undefined);
  assert.equal(observed.size, 0);
  assert.equal(last.rows[0].nodes[0].hasAttribute('data-deferred-markdown'), false);
});

test('page churn stays within the text budget and shed reloads the dropped page on open', async () => {
  let shown;
  const opened = [];
  const cache = createThreadPageCache({
    shown: () => shown, isBotThread: () => false,
    call: async (command, { sessionId }) => {
      opened.push([command, sessionId]);
      return { task: { id: sessionId }, page: page(sessionId, 230_000), architect: null };
    },
  });
  const page = (id, size) => ({ messages: [{ id: 1, sessionId: id, content: 'x'.repeat(size) }], hasOlder: false });
  for (let i = 0; i < 20; i++) {
    const id = `thread-${i}`;
    shown = page(id, 230_000);
    cache.rememberThread(id);
    assert.ok(cache.pages.size <= 3);
    assert.ok([...cache.pages.values()].reduce((total, page) => total + page.chars, 0) <= 512_000);
  }
  const previous = cache.pages.get('thread-18'), active = cache.pages.get('thread-19');
  assert.equal(previous?.messages.length, 1);
  assert.equal(active?.messages.length, 1);
  cache.cacheThreadPage('background', page('background', 80_000));
  cache.seedEmptyThread('new-draft');
  cache.setBootThread({ task: { id: 'old-boot' }, page: page('old-boot', 10_000) });
  cache.shed('thread-19');
  assert.deepEqual([...cache.pages.keys()], ['thread-19']);
  assert.equal(cache.pages.get('thread-19'), active);
  assert.equal(cache.takeBootThread('old-boot'), undefined);
  assert.deepEqual((await cache.openThreadRead('thread-18')).page.messages, previous.messages);
  assert.deepEqual(opened, [['open_thread', 'thread-18']]);
});

test('MEMORY_SHED keeps only the active pane page and visible tile pages', async t => {
  const cache = createThreadPageCache({});
  for (const id of ['pane', 'btw', 'last']) cache.seedEmptyThread(id);
  cache.setBootThread({ task: { id: 'hidden' } });
  const teams = new Map([
    ['pane', { status: 'idle' }], ['btw', { status: 'idle' }], ['tile', { status: 'idle' }],
    ['last', { status: 'idle' }], ['running', { status: 'running' }], ['waiting', { status: 'waiting' }],
    ['hidden', { status: 'idle' }],
  ]);
  const leftRows = memory.leftRowsCache();
  memory.notePaneSession('pane');
  memory.noteBtwSession('btw');
  document.querySelectorAll = selector => selector.startsWith('.thread-tile') ? [{ ...surface(), dataset: { tile: 'tile' } }] : [];
  const tilePages = new Map([['tile', {}], ['pane', {}], ['closed', {}]]);
  const threadPanels = new Map([['pane', {}], ['last', {}]]);
  leftRows.keep('last', entry());
  assert.deepEqual(memory.visibleThreads(), ['btw', 'pane', 'tile']);
  const earlier = { turn: {}, tools: [] };
  const active = { text: 'active', earlier }, visibleFinishing = { text: 'visible finishing' };
  const hidden = { earlier, get text() { assert.fail('shed read a hidden stream'); } };
  const hiddenFinishing = { get text() { assert.fail('shed read a hidden finishing stream'); } };
  const toolRecords = new WeakMap([[active, {}], [hidden, {}]]);
  const pendingPromptActivity = new Map([['pane', 1], ['hidden', 2], ['stale', 3], ['sending', 4]]);
  const handler = loadFunction('main.ts', 'shedThreadCaches', {
    visibleThreads: memory.visibleThreads, visibleTileIds: memory.visibleTileIds, tilePages, threadPageCache: cache, teams, teamActive, markdownCache,
    threadPanels, responseHandoff: { releaseHidden() {} }, savedSummaryCache: {}, toolRecords,
    pendingPromptActivity, configuringSessions: new Set(['sending']),
    finishingStreams: new Map([['btw', { stream: visibleFinishing }], ['hidden finishing', { stream: hiddenFinishing }]]),
    state: { sessionId: 'pane', streams: new Map([['pane', active], ['hidden', hidden]]) },
  });
  markdownCache.defer('active', async () => 'active HTML');
  markdownCache.defer('visible finishing', async () => 'visible finishing HTML');
  markdownCache.defer('hidden', assert.fail);
  markdownCache.defer('hidden finishing', assert.fail);
  window.addEventListener('pandacode:memory-shed', handler);
  t.after(() => {
    window.removeEventListener('pandacode:memory-shed', handler);
    leftRows.clear();
    memory.notePaneSession(''); memory.noteBtwSession('');
    document.querySelectorAll = () => [];
    for (const source of ['active', 'visible finishing', 'hidden', 'hidden finishing']) markdownCache.delete(source);
  });
  shed();
  assert.deepEqual([...tilePages.keys()], ['tile']);
  assert.deepEqual([...cache.pages.keys()], ['pane']);
  assert.deepEqual([...threadPanels.keys()], ['pane']);
  assert.equal(leftRows.take('last'), undefined);
  assert.deepEqual([...teams.keys()], ['pane', 'btw', 'tile', 'running', 'waiting']);
  assert.equal(cache.takeBootThread('hidden'), undefined);
  assert.equal(await markdownCache.settle('active'), 'active HTML');
  assert.equal(await markdownCache.settle('visible finishing'), 'visible finishing HTML');
  assert.equal(markdownCache.settle('hidden'), undefined);
  assert.equal(markdownCache.settle('hidden finishing'), undefined);
  assert.equal(toolRecords.has(active), true);
  assert.equal(toolRecords.has(hidden), false);
  assert.equal(active.earlier, earlier);
  assert.equal(hidden.earlier, undefined);
  assert.deepEqual([...pendingPromptActivity.keys()], ['pane', 'hidden', 'sending']);
  cache.seedEmptyThread('tile');
  cache.seedEmptyThread('running');
  cache.seedEmptyThread('hidden');
  shed();
  assert.deepEqual([...cache.pages.keys()], ['pane']);
  document.querySelectorAll = () => [];
  shed();
  assert.equal(tilePages.size, 0);
});

test('shedThreadMemory clears off-screen running stream buffers while preserving sidebar state and covered open stream', t => {
  const cache = createThreadPageCache({});
  const makeStream = (text, thought, tools, status) => {
    const body = new TailText(), thoughtBuf = new TailText();
    body.append(text);
    thoughtBuf.append(thought);
    return {
      body, bodyWritten: text.length, thought: thoughtBuf,
      get text() { return this.body.value; },
      tools, retainedMessageKey: tools[0]?.key, omittedActivity: false,
      revision: 1, status, startedAt: 1234, approvals: new Map([['a1', 'Run']]), inputs: new Map(),
      earlier: { turn: {}, tools: [] },
    };
  };
  const open = makeStream('open-text', 'x'.repeat(20_000), Array.from({ length: 12 }, (_, i) => ({
    key: `tool:${i}`, content: { id: `${i}`, name: 'shell', input: '', output: 'o'.repeat(4000), status: 'done' },
  })), 'Generating response');
  const background = makeStream('b'.repeat(80_000), 't'.repeat(20_000), [
    { key: 'commentary:1', content: 'narrated', commentary: true },
    { key: 'tool:1', content: { id: '1', name: 'shell', input: '', output: 'o'.repeat(4000), status: 'done' } },
  ], 'Running shell');
  const visibleTile = makeStream('tile-text', 'tile-thought', [{ key: 'tool:t', content: 'kept' }], 'Working…');

  document.hidden = true; // Simulate covered/hidden window so open pane is not in keep, while tile test checks visible too.
  document.querySelectorAll = () => [];
  memory.notePaneSession('open');
  t.after(() => {
    document.hidden = false;
    document.querySelectorAll = () => [];
    memory.notePaneSession('');
  });

  const streams = new Map([['open', open], ['background', background]]);
  const state = { sessionId: 'open', streams };
  let reusable = new Map([['k', {}]]);
  const build = new Function(
    'visibleThreads', 'visibleTileIds', 'tilePages', 'threadPageCache', 'teams', 'teamActive', 'markdownCache',
    'threadPanels', 'responseHandoff', 'savedSummaryCache', 'toolRecords', 'pendingPromptActivity',
    'configuringSessions', 'finishingStreams', 'state', 'modelCatalogs', 'composerDevice',
    'clearRemoteCatalog', 'remoteCatalogs', 'remoteModelCatalogs', 'isRunning', 'runHides',
    'openLiveErrors', 'mirrorPrompts', 'wakeHolds', 'stepImageForced', 'lastErrorToasts', 'getReusable', 'setReusable',
    `let reusableMarkdown = getReusable(), navParked = false, workTimerParked = false, cancelWorkTimer, idleShed = false, cancelIdleWake;
     ${functionSource('main.ts', 'shedThreadCaches')}
     ${functionSource('main.ts', 'shedThreadMemory')}
     return () => { shedThreadMemory(); setReusable(reusableMarkdown); };`,
  );
  const runShed = build(
    memory.visibleThreads, memory.visibleTileIds, new Map(), cache, new Map(), teamActive, markdownCache,
    new Map(), { releaseHidden() {} }, undefined, new WeakMap(), new Map(),
    new Set(), new Map(), state, new Map(), () => false,
    () => {}, new Map(), new Map(), id => streams.has(id), new Map(),
    new Map(), new Map(), new Map(), new Map(), new Map(), () => reusable, v => { reusable = v; },
  );

  runShed();
  assert.equal(reusable, undefined);
  // Off-screen background stream is cleared but stays live for sidebar status and rehydrates on reopen.
  assert.equal(streams.has('background'), true);
  assert.equal(background.body.value, '');
  assert.equal(background.bodyWritten, 0);
  assert.equal(background.thought.value, '');
  assert.deepEqual(background.tools, []);
  assert.equal(background.retainedMessageKey, undefined);
  assert.equal(background.omittedActivity, true);
  assert.equal(background.revision, 3);
  assert.equal(background.status, 'Running shell');
  assert.equal(background.startedAt, 1234);
  assert.equal(background.approvals.size, 1);
  // Covered active pane stream compacts rather than clearing so unhiding does not blank it.
  assert.equal(open.body.value, 'open-text');
  assert.equal(open.thought.value.length, 16384);
  assert.equal(open.tools.length, 11);
  assert.equal(open.tools[0].content.output.length, 2048);
  assert.equal(open.omittedActivity, true);

  // Visible streams keep all buffers untouched.
  document.hidden = false;
  document.querySelectorAll = selector => selector.startsWith('.thread-tile') ? [{ ...surface(), dataset: { tile: 'tile' } }] : [];
  streams.set('tile', visibleTile);
  runShed();
  assert.equal(visibleTile.body.value, 'tile-text');
  assert.equal(visibleTile.thought.value, 'tile-thought');
  assert.equal(visibleTile.tools.length, 1);
});

test('the lazy Markdown parser sheds its engine on the window memory event', () => {
  const source = readFileSync(new URL('../src/enriched-markdown.ts', import.meta.url), 'utf8');
  assert.match(source, /window\.addEventListener\('pandacode:memory-shed',\s*shedMarkdownParser\)/);
});

test('transcript replacements transfer visibility and release the old thread failure', async t => {
  const previousObserver = globalThis.MutationObserver;
  globalThis.MutationObserver = class { observe() {} };
  t.after(() => { globalThis.MutationObserver = previousObserver; memory.notePaneSession(''); });
  const finishingStreams = new Map(), dispatched = [];
  const handoff = createResponseHandoff({
    streams: finishingStreams, hasLiveStream: () => false,
    visible: id => memory.visibleThreads().includes(id),
    dispatchQueue: async id => { dispatched.push(id); }, report: assert.fail,
  });
  memory.observeThreadViews(surface(), handoff.releaseHidden);
  const transcript = { removeAttribute() {}, querySelector: () => null, querySelectorAll: () => [], innerHTML: '' };
  t.mock.method(document, 'querySelectorAll', () => []);
  const task = Object.freeze({ id: 'new' });
  const cases = [
    { name: 'no selection', task: undefined },
    { name: 'projects loading', task: undefined, projectsListed: false },
    { name: 'project welcome', task },
    { name: 'chat welcome', task, chat: true },
    { name: 'bot welcome', task, bot: {} },
    { name: 'board welcome', task, state: { view: 'board' } },
    { name: 'channel loading', task, state: { sharedChannelId: 'channel' } },
    { name: 'channel history', task, state: { sharedChannelId: 'channel', sharedChannelDetail: {} } },
    { name: 'history loading', task, state: { messagesLoading: true } },
    { name: 'history error', task, state: { messagesError: 'unavailable' } },
  ];
  for (const scenario of cases) {
    memory.notePaneSession('old');
    await Promise.resolve();
    finishingStreams.set('old', { stream: { revision: 0 }, error: 'history unavailable' });
    const state = { streams: new Map(), messages: [], ...scenario.state };
    const render = loadFunction('main.ts', 'drawTranscript', {
      document: { getElementById: () => null },
      closeContentMenus() {}, session: () => scenario.task, showThreadScene() {}, syncNewTaskPage() {},
      transcriptRows: undefined, transcriptView: { view: { sessionId: '' } }, tailRoom: 0,
      $: () => transcript, state, captureTools: () => new Map(), captureToolGroups: () => [],
      captureTurns: () => [], captureChangeCards: () => new Map(), captureAccountSwitches: () => [],
      readingTranscriptTool: () => false, releaseTranscriptHold() {}, unobserveStreamThought() {},
      liveReplyToKeep: () => undefined,
      botThread: { noteThread() {}, welcomeHtml: () => 'bot welcome', decorateTranscript() {} },
      projectsListed: scenario.projectsListed ?? true, project: () => ({}), icon: () => '',
      newTaskView: () => true, botForThread: () => scenario.bot, isRunning: () => false,
      botThreadMetaLoaded: new Set(['new']), botSwitches: new Map(), botMessages: new Map(),
      chatTask: () => scenario.chat, projectWelcomeHtml: () => 'project welcome',
      sharedChannelThreadHtml: () => 'channel history', sidebarBots: [],
      finishingStreams, holdTranscript: () => false, transcriptHold: undefined,
      notePaneSession: memory.notePaneSession, tagDesignOwner() {}, tagTranscriptRows() {}, t: i18nT, tBackend: s => s,
    });
    render();
    await Promise.resolve();
    assert.deepEqual(memory.visibleThreads(), scenario.state?.sharedChannelId || !scenario.task ? [] : ['new'], scenario.name);
    assert.equal(finishingStreams.has('old'), false, `${scenario.name} releases the failed handoff`);
  }
  assert.equal(dispatched.length, cases.length);
});

test('foreground paints require a visible transcript surface', t => {
  const workspace = surface(), pane = surface(workspace);
  const covered = new Set();
  workspace.classList.contains = name => covered.has(name);
  t.mock.method(document, 'querySelector', () => pane);
  t.mock.method(document, 'querySelectorAll', () => []);
  memory.notePaneSession('pane');
  t.after(() => { document.hidden = false; memory.notePaneSession(''); });
  const reports = [];
  const report = loadFunction('transcript-view-memory.ts', 'reportForeground', {
    nativeWindow: true, visibleThreads: memory.visibleThreads, reportedVisible: undefined,
    sendReport: (visible, painting) => reports.push({ visible, painting }),
  });
  report(true);
  assert.deepEqual(reports.at(-1), { visible: ['pane'], painting: true });
  for (const cover of ['settings-open', 'terminal-maximized']) {
    covered.add(cover);
    report(true);
    assert.deepEqual(reports.at(-1), { visible: [], painting: false }, cover);
    covered.delete(cover);
  }
  document.hidden = true;
  report(true);
  assert.deepEqual(reports.at(-1), { visible: [], painting: false }, 'hidden window');
  document.hidden = false;
  report(true);
  assert.deepEqual(reports.at(-1), { visible: ['pane'], painting: true }, 'uncovered window');
});

test('foreground reports carry document hidden state even when surfaces were already covered', async t => {
  const workspace = surface(), pane = surface(workspace);
  workspace.classList.contains = name => name === 'settings-open';
  t.mock.method(document, 'querySelector', () => pane);
  t.mock.method(document, 'querySelectorAll', () => []);
  memory.notePaneSession('pane');
  t.after(() => { document.hidden = false; memory.notePaneSession(''); });
  const emitted = [];
  const emitEvents = async () => ({ emit: (_event, payload) => { emitted.push(payload); } });
  const run = new Function('visibleThreads', 'inputMs', 'events', 'FOREGROUND_EVENT', `
    let reportedVisible;
    const nativeWindow = true;
    ${functionSource('transcript-view-memory.ts', 'sendReport')}
    ${functionSource('transcript-view-memory.ts', 'reportForeground')}
    return reportForeground;
  `)(memory.visibleThreads, () => null, emitEvents, 'memory-release://foreground');
  run(false);
  await Promise.resolve();
  assert.deepEqual(emitted.at(-1), { visible: [], painting: false, hidden: false, inputMs: null });
  document.hidden = true;
  run(false);
  await Promise.resolve();
  assert.deepEqual(emitted.at(-1), { visible: [], painting: false, hidden: true, inputMs: null });
  run(false);
  await Promise.resolve();
  assert.equal(emitted.length, 2, 'duplicate hidden state does not re-emit');
  document.hidden = false;
  run(false);
  await Promise.resolve();
  assert.deepEqual(emitted.at(-1), { visible: [], painting: false, hidden: false, inputMs: null });
});

test('MEMORY_SHED retains the selected idle team while its transcript is hidden or covered', t => {
  const pane = surface(), covered = new Set();
  pane.classList.contains = name => covered.has(name);
  t.mock.method(document, 'querySelector', () => pane);
  t.mock.method(document, 'querySelectorAll', () => []);
  memory.notePaneSession('selected');
  t.after(() => { document.hidden = false; memory.notePaneSession(''); });
  const selected = Object.freeze({ status: 'idle', workers: Object.freeze([]) });
  for (const cover of ['hidden', 'settings-open', 'terminal-maximized']) {
    document.hidden = cover === 'hidden';
    if (cover !== 'hidden') covered.add(cover);
    const teams = new Map([['selected', selected], ['other', { status: 'idle' }]]);
    const cache = createThreadPageCache({});
    cache.seedEmptyThread('selected');
    const handler = loadFunction('main.ts', 'shedThreadCaches', {
      visibleThreads: memory.visibleThreads, visibleTileIds: memory.visibleTileIds,
      tilePages: new Map(), threadPageCache: cache,
      threadPanels: new Map(), responseHandoff: { releaseHidden() {} }, savedSummaryCache: {}, finishingStreams: new Map(),
      pendingPromptActivity: new Map(),
      teams, teamActive, markdownCache, state: { sessionId: 'selected', streams: new Map() },
    });
    handler();
    assert.equal(teams.get('selected'), selected, cover);
    assert.equal(teams.has('other'), false);
    assert.equal(cache.pages.size, 0, 'hidden pages can still be shed');
    covered.delete(cover);
  }
});

test('disposing the side panel drops its messages and invalidates an outstanding history read', async t => {
  let complete;
  const panel = new BtwPanel({
    running: () => false,
    call: () => new Promise(resolve => { complete = resolve; }),
    hydrateLive: () => {},
    reportVisible: () => undefined,
  });
  t.mock.method(panel, 'update', () => {});
  const previous = globalThis.cancelAnimationFrame;
  globalThis.cancelAnimationFrame = () => {};
  t.after(() => { globalThis.cancelAnimationFrame = previous; });
  panel.root = { isConnected: true, querySelector: () => null };
  panel.loadedFor = 'side';
  const message = { id: 1, role: 'assistant', content: 'Saved reply' };
  panel.acceptPage('side', { messages: [message], hasOlder: false });
  assert.equal(panel.message(1), message);
  const pending = panel.reload();
  panel.dispose();
  assert.equal(panel.message(1), undefined);
  complete({ messages: [message], hasOlder: false });
  await pending;
  assert.equal(panel.message(1), undefined);
});

test('stream changes publish the count and wake both skies once when the crowd thins', () => {
  const state = { streams: new Map() };
  const refreshes = [], counts = [];
  const sky = { refresh: () => refreshes.push('pane') }, tiles = { refreshScenes: () => refreshes.push('tiles') };
  const build = new Function('state', 'sky', 'tiles', 'setPageStreamCount', 'CROWD_STREAMS', `let skyCrowded = false;
    ${functionSource('main.ts', 'syncSkyCrowd')}
    ${functionSource('main.ts', 'setLiveStream')}
    return setLiveStream;`);
  const setLiveStream = build(state, sky, tiles, count => counts.push(count), CROWD_STREAMS);
  for (const id of ['one', 'two', 'three']) setLiveStream(id, {});
  setLiveStream('one');
  assert.deepEqual(refreshes, []);
  setLiveStream('two');
  assert.deepEqual(refreshes, ['pane', 'tiles']);
  setLiveStream('two');
  setLiveStream('three');
  assert.deepEqual(refreshes, ['pane', 'tiles']);
  assert.deepEqual(counts, [1, 2, 3, 2, 1, 0]);
});

test('MEMORY_SHED keeps only cached stills displayed as sky backgrounds', () => {
  const sky = { url: 'data:image/jpeg;base64,AAAA', width: 2, height: 2, drift: 0, time: 0 };
  const rain = { ...sky, url: 'data:image/jpeg;base64,BBBB' };
  const otherSky = { ...sky, url: 'data:image/jpeg;base64,CCCC', width: 3 };
  const layer = { dataset: { threadScene: 'sky', skyState: 'static' }, style: { backgroundImage: '' } };
  document.querySelectorAll = () => [layer, { dataset: { threadScene: 'rain' } }];

  for (const quote of ['"', "'", '']) {
    layer.style.backgroundImage = `url(${quote}${sky.url}${quote})`;
    gl.rememberStill('sky,dark,2x2,0', sky);
    gl.rememberStill('rain,dark,2x2,0', rain);
    gl.rememberStill('sky,dark,3x2,1', otherSky);
    shed();
    assert.equal(gl.cachedStill('sky,dark,2x2,0'), sky);
    assert.equal(gl.cachedStill('rain,dark,2x2,0'), undefined);
    assert.equal(gl.cachedStill('sky,dark,3x2,1'), undefined);
    assert.equal(gl.keptStills().count, 1);
    assert.equal(gl.keptStills().bytes, gl.stillBytes(sky));
  }

  layer.style.backgroundImage = 'linear-gradient(black, white)';
  shed();
  assert.equal(gl.keptStills().count, 0);
  assert.equal(gl.keptStills().bytes, 0);
});

test('applying a still drops its decoded image unless a fade needs it, then releases it when the fade ends', async () => {
  const h = { scene: {}, layer: { style: {}, setAttribute() {} }, fading: null, hideFade() {}, looping: () => true };
  const build = new Function('h', `let stillUrl = '', stillImage, stillScene, stillTheme;
    const currentStillTheme = () => 'dark', releaseGl = () => {};
    ${functionSource('sky-capture.ts', 'applyStill')}
    return { applyStill, get image() { return stillImage; } };`);
  const state = build(h), image = { src: 'jpeg' };
  state.applyStill({ url: 'jpeg' }, 'sky', image);
  assert.equal(h.layer.style.backgroundImage, 'url("jpeg")');
  assert.equal(state.image, undefined);
  let finish;
  h.fading = { finished: new Promise(resolve => { finish = resolve; }) };
  state.applyStill({ url: 'jpeg' }, 'sky', image);
  assert.equal(state.image, image);
  finish(); await Promise.resolve();
  assert.equal(state.image, undefined);
});

test('a later fade reacquires the CSS still for interrupted blends and releases it on cancellation', async t => {
  document.documentElement = { dataset: { theme: 'dark' } };
  const NativeImage = globalThis.Image;
  globalThis.Image = class { naturalWidth = 2; naturalHeight = 2; };
  t.after(() => { globalThis.Image = NativeImage; });
  const h = {
    canvas: {}, layer: { style: {}, setAttribute() {} }, scene: { id: 'sky' },
    fading: null, looping: () => false, hideFade() {},
  };
  const still = { url: 'jpeg', width: 2, height: 2, drift: 0, time: 0 };
  gl.rememberStill('fade-test', still);
  const state = mountStill(h);
  assert.equal(state.adoptStill('fade-test', false, true), true);
  assert.equal(state.stillImage, undefined);
  h.fadeFromStill = true;
  state.invalidate();
  let cancel;
  h.fading = { finished: new Promise((_, reject) => { cancel = reject; }) };
  await Promise.resolve();
  assert.equal(state.stillImage?.src, 'jpeg');
  cancel(new Error('cancelled')); await Promise.resolve();
  assert.equal(state.stillImage, undefined);
});

test('response handoff keeps visible failures, releases them when hidden and preserves replacements', async () => {
  const finishing = { stream: { revision: 0 } }, replacement = { stream: { revision: 1 } };
  const finishingStreams = new Map([['hidden', finishing]]);
  const saved = { messages: [], hasOlder: false }, pages = new Map();
  const redraws = [], dispatches = [], released = [];
  const visible = new Set(['visible', 'btw', 'tile']);
  let reload = async () => { throw new Error('history unavailable'); };
  let loadPage = async () => { throw new Error('history unavailable'); };
  const { finish, retry, releaseHidden } = createResponseHandoff({
    streams: finishingStreams, hasLiveStream: () => false,
    reloadSessions: () => reload(), generation: () => 0, visible: id => visible.has(id),
    redraw: id => redraws.push(id), dispatchQueue: async id => { dispatches.push(id); },
    acceptPage: async (id, page) => { pages.set(id, page); },
    latestMessagePage: () => loadPage(),
    released: stream => released.push(stream),
    report: error => { throw error; },
  });
  await finish('hidden', finishing);
  assert.equal(finishingStreams.has('hidden'), false);
  finishingStreams.set('visible', finishing);
  await finish('visible', finishing);
  assert.equal(finishingStreams.get('visible'), finishing);
  assert.equal(finishing.error, 'history unavailable');
  reload = async () => {};
  for (const id of ['btw', 'tile']) {
    const turn = { stream: { revision: 0 } };
    finishingStreams.set(id, turn);
    await finish(id, turn);
    assert.equal(finishingStreams.get(id), turn);
    assert.equal(turn.error, 'history unavailable');
    assert.ok(redraws.includes(id));
  }
  loadPage = async () => saved;
  await retry('btw');
  assert.equal(finishingStreams.has('btw'), false);
  assert.equal(pages.get('btw'), saved);
  visible.delete('tile');
  releaseHidden();
  assert.equal(finishingStreams.has('tile'), false);
  assert.equal(finishingStreams.get('visible'), finishing);
  assert.deepEqual(dispatches, ['btw', 'tile']);
  const pending = { stream: { revision: 0 } };
  finishingStreams.set('sleeping', pending);
  releaseHidden(true);
  assert.equal(finishingStreams.has('sleeping'), false);
  assert.equal(released.at(-1), pending.stream);
  assert.equal(finishingStreams.get('visible'), finishing);
  reload = async () => { finishingStreams.set('hidden', replacement); };
  finishingStreams.set('hidden', finishing);
  await finish('hidden', finishing);
  assert.equal(finishingStreams.get('hidden'), replacement);
});

test('idle shed parks #navigation, parks background work timers, and sets data-idle-shed until user wake', t => {
  let now = 1_000_000;
  const startedAt = now - 5000;
  const classes = new Set();
  const attrs = new Map();
  let hovered = false, activeEl = null;
  const nav = {
    scrollTop: 0,
    matches: selector => selector === ':hover' && hovered,
    contains: el => el !== null && el === activeEl,
    classList: {
      add: name => classes.add(name),
      remove: name => classes.delete(name),
      contains: name => classes.has(name),
    },
  };
  const root = {
    setAttribute: (name, value) => attrs.set(name, value),
    removeAttribute: name => attrs.delete(name),
    hasAttribute: name => attrs.has(name),
  };
  const taskTitle = 'Offline sync\nOrbit\nCodex · Running';
  const taskTip = elapsed => `Offline sync\nOrbit · Codex · Running · ${elapsed}`;
  const task = { title: taskTitle, dataset: { tip: taskTip('0s') }, ariaLabel: taskTip('0s') };
  const runtimeEl = {
    dataset: { startedAt: String(startedAt) }, textContent: '0s', title: 'Working for 0s',
    closest: selector => selector === '.task-item' ? task : null,
  };
  const assertRuntimeLabels = elapsed => {
    assert.equal(runtimeEl.title, `Working for ${elapsed}`);
    assert.equal(task.ariaLabel, taskTip(elapsed));
    assert.equal(task.dataset.tip, taskTip(elapsed));
    assert.equal(task.title, taskTitle);
  };
  const prevGetById = document.getElementById;
  const prevDocEl = document.documentElement;
  const prevActive = Object.getOwnPropertyDescriptor(document, 'activeElement');
  document.getElementById = id => (id === 'navigation' ? nav : null);
  document.documentElement = root;
  Object.defineProperty(document, 'activeElement', { configurable: true, get: () => activeEl });
  t.mock.method(document, 'querySelector', selector => (selector === '.task-runtime' ? runtimeEl : null));
  t.mock.method(document, 'querySelectorAll', selector => (selector === '.task-runtime' ? [runtimeEl] : []));
  t.after(() => {
    document.getElementById = prevGetById;
    document.documentElement = prevDocEl;
    if (prevActive) Object.defineProperty(document, 'activeElement', prevActive);
    else delete document.activeElement;
  });

  const mkStream = startedAt => ({ body: new TailText(), thought: new TailText(), bodyWritten: 0, tools: [], revision: 0, startedAt });
  const state = { sessionId: 'open', streams: new Map([['bg', mkStream(startedAt)]]) };
  let typing = false, scheduled = 0, cancelled = 0;
  const afterTypingQuiet = fn => {
    scheduled++;
    return () => { cancelled++; };
  };
  const frames = new Map(), timers = new Map();
  let nextHandle = 0;
  const schedule = queue => callback => { const id = ++nextHandle; queue.set(id, callback); return id; };
  const drain = queue => { for (const [id, callback] of queue) { queue.delete(id); callback(); } };
  const harness = new Function(
    'visibleThreads', 'visibleTileIds', 'tilePages', 'threadPageCache', 'teams', 'teamActive', 'markdownCache',
    'threadPanels', 'responseHandoff', 'savedSummaryCache', 'toolRecords', 'pendingPromptActivity',
    'configuringSessions', 'finishingStreams', 'state', 'modelCatalogs', 'composerDevice',
    'clearRemoteCatalog', 'remoteCatalogs', 'remoteModelCatalogs', 'isRunning', 'runHides',
    'openLiveErrors', 'mirrorPrompts', 'wakeHolds', 'stepImageForced', 'lastErrorToasts',
    'transcriptVisible', 'afterTypingQuiet', 'typingRecently', 'typingQuietWait', 'formatDuration', 'workStart',
    'requestAnimationFrame', 'cancelAnimationFrame', 'setTimeout', 'clearTimeout', 'Date', 't',
    `let reusableMarkdown, navParked = false, workTimerParked = false, cancelWorkTimer, idleShed = false, cancelIdleWake;
     ${functionSource('main.ts', 'shedThreadCaches')}
     ${functionSource('main.ts', 'unparkNavigation')}
     ${functionSource('main.ts', 'refreshWorkTimers')}
     ${functionSource('main.ts', 'unparkWorkTimer')}
     ${functionSource('main.ts', 'wakeIdleShed')}
     ${functionSource('main.ts', 'updateWorkTimer')}
     ${functionSource('main.ts', 'shedThreadMemory')}
     return {
       shedThreadMemory, unparkNavigation, unparkWorkTimer, wakeIdleShed, updateWorkTimer,
       get stateFlags() { return { navParked, workTimerParked, idleShed, hasTimer: Boolean(cancelWorkTimer) }; },
     };`,
  )(
    () => [], () => new Set(), new Map(), createThreadPageCache({}), new Map(), teamActive, markdownCache,
    new Map(), { releaseHidden() {} }, undefined, new WeakMap(), new Map(),
    new Set(), new Map(), state, new Map(), () => false,
    () => {}, new Map(), new Map(), id => state.streams.has(id), new Map(),
    new Map(), new Map(), new Map(), new Map(), new Map(),
    () => true, afterTypingQuiet, () => typing, () => 0, formatDuration, s => s.startedAt,
    schedule(frames), id => frames.delete(id), schedule(timers), id => timers.delete(id), { now: () => now }, i18nT,
  );

  // Start the background timer before idle shed.
  harness.updateWorkTimer();
  assert.equal(scheduled, 1);
  assert.equal(harness.stateFlags.hasTimer, true);

  // Non-idle shed (after handoff) must NOT park nav, timer, or set data-idle-shed.
  harness.shedThreadMemory(false);
  assert.equal(classes.has('nav-parked'), false);
  assert.equal(attrs.has('data-idle-shed'), false);
  assert.equal(harness.stateFlags.workTimerParked, false);
  assert.equal(harness.stateFlags.hasTimer, true);

  // Idle shed when scrolled, hovered, or focused does NOT add nav-parked, but still parks timer & sets data-idle-shed.
  nav.scrollTop = 20;
  harness.shedThreadMemory(true);
  assert.equal(classes.has('nav-parked'), false);
  assert.equal(attrs.has('data-idle-shed'), true);
  assert.equal(harness.stateFlags.workTimerParked, true);
  assert.equal(harness.stateFlags.hasTimer, false);
  assert.equal(cancelled, 1);

  // Background updateWorkTimer() while parked must NOT restart the 1 Hz timer.
  harness.updateWorkTimer();
  assert.equal(scheduled, 1);
  assert.equal(harness.stateFlags.hasTimer, false);

  // Idle shed with scrollTop === 0, not hovered, not focused parks #navigation.
  nav.scrollTop = 0; hovered = true;
  harness.shedThreadMemory(true);
  assert.equal(classes.has('nav-parked'), false);
  hovered = false; activeEl = {};
  harness.shedThreadMemory(true);
  assert.equal(classes.has('nav-parked'), false);
  activeEl = null;
  harness.shedThreadMemory(true);
  assert.equal(classes.has('nav-parked'), true);
  assert.equal(harness.stateFlags.navParked, true);

  // A second key reuses the pending wake. Even the frame callback leaves the page parked until the next task.
  typing = true;
  runtimeEl.textContent = '0s';
  harness.wakeIdleShed({ immediate: false });
  harness.wakeIdleShed({ immediate: false });
  assert.equal(frames.size, 1);
  drain(frames);
  assert.equal(timers.size, 1);
  assert.equal(attrs.has('data-idle-shed'), true);
  assert.equal(harness.stateFlags.workTimerParked, true);
  assert.equal(classes.has('nav-parked'), true);
  drain(timers);
  assert.equal(attrs.has('data-idle-shed'), false);
  assert.equal(harness.stateFlags.workTimerParked, false);
  assert.equal(runtimeEl.textContent, '0s', 'typing wake defers synchronous .task-runtime DOM writes');
  assertRuntimeLabels('0s');
  assert.equal(scheduled, 2);
  assert.equal(classes.has('nav-parked'), true, 'non-sidebar wake keeps #navigation parked');

  // Sidebar wake removes nav-parked immediately and refreshes .task-runtime when not typing.
  typing = false;
  harness.shedThreadMemory(true);
  assert.equal(classes.has('nav-parked'), true);
  assert.equal(harness.stateFlags.workTimerParked, true);
  harness.wakeIdleShed({ immediate: false });
  now += 2000;
  harness.wakeIdleShed({ unparkNav: true });
  assert.equal(frames.size, 0);
  assert.equal(classes.has('nav-parked'), false);
  assert.equal(attrs.has('data-idle-shed'), false);
  assert.equal(harness.stateFlags.workTimerParked, false);
  assert.equal(runtimeEl.textContent, '7s');
  assertRuntimeLabels('7s');

  harness.shedThreadMemory(true);
  harness.wakeIdleShed({ immediate: false });
  drain(frames);
  harness.shedThreadMemory(true);
  assert.equal(timers.size, 0, 'a newer idle shed cancels the pending timer');
  assert.equal(attrs.has('data-idle-shed'), true);
  now += 60_000;
  harness.wakeIdleShed();
  assert.equal(attrs.has('data-idle-shed'), false, 'a pointer wake is immediate');
  assert.equal(harness.stateFlags.workTimerParked, false);
  assert.equal(classes.has('nav-parked'), true);
  assert.equal(runtimeEl.textContent, '1m 7s');
  assertRuntimeLabels('1m 7s');

  // When the open thread starts streaming, updateWorkTimer unparks automatically and idle shed does not park it.
  harness.shedThreadMemory(true);
  assert.equal(harness.stateFlags.workTimerParked, true);
  now += 1000;
  state.streams.set('open', mkStream(now - 2000));
  harness.updateWorkTimer();
  assert.equal(harness.stateFlags.workTimerParked, false);
  assert.equal(harness.stateFlags.hasTimer, true);
  assert.equal(runtimeEl.textContent, '1m 8s');
  assertRuntimeLabels('1m 8s');
  harness.shedThreadMemory(true);
  assert.equal(harness.stateFlags.workTimerParked, false, 'open streaming thread stays unparked');
});

test('native code never forces WebKit process suspension or re-arms it with a helper web view', async () => {
  // A forced suspension makes WebKit hide the page until its next update: a blank window frame.
  const { readdir } = await import('node:fs/promises');
  const root = fileURLToPath(new URL('../src-tauri/src/', import.meta.url));
  const files = (await readdir(root, { recursive: true })).filter(file => file.endsWith('.rs'));
  assert.ok(files.includes(join('memory_release', 'macos.rs')), 'scans the idle memory release');
  const suspension = /_processWillSuspend|_processDidResume/;
  const helper = /_doAfterActivityStateUpdate|_setRelatedWebView/;
  const hits = files.filter(file => {
    const source = readFileSync(join(root, file), 'utf8');
    return suspension.test(source) || (file.startsWith(`memory_release${sep}`) && helper.test(source));
  });
  assert.deepEqual(hits, []);
});
