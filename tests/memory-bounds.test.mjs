import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';

// These modules import browser UI; exercise their real cache logic with inert imports.
function load(name, globals = {}, modules = {}) {
  const source = readFileSync(new URL(`../src/${name}.ts`, import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } });
  const exports = {};
  const i18n = { t: (input, ...values) => typeof input === 'string' ? input : String.raw(input, ...values), tBackend: text => text, currentLocale: () => 'en', resolvedLocale: () => 'en', documentLang: () => 'en' };
  new Function('exports', 'require', ...Object.keys(globals), outputText)(exports, name => modules[name] ?? (name === './i18n.ts' ? i18n : {}), ...Object.values(globals));
  return exports;
}

test('a deferred Markdown builder does not retain its detached target or scroll container', () => {
  const script = `
    import assert from 'node:assert/strict';
    import { readFileSync } from 'node:fs';
    import ts from 'typescript';
    let build;
    const exports = {};
    const source = readFileSync('src/streaming-markdown.ts', 'utf8');
    const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } });
    const require = name => name === './dom.ts' ? {
      markdownCache: { defer: (_, fn) => { build = fn; }, forgo() {} },
      markdownHtml: async text => '<p>' + text + '</p>',
    } : { captureFileLinkContext: () => undefined };
    new Function('exports', 'require', 'Text', outputText)(exports, require, class {});
    const refs = (() => {
      const target = { isConnected: false, firstChild: null }, scroll = {};
      exports.streamMarkdown(target, 'hello', scroll);
      return [new WeakRef(target), new WeakRef(scroll)];
    })();
    await new Promise(setImmediate);
    global.gc();
    await new Promise(setImmediate);
    global.gc();
    for (const ref of refs) assert.equal(ref.deref(), undefined);
    assert.equal(await build(), '<p>hello</p>');
  `;
  const result = spawnSync(process.execPath, ['--expose-gc', '--input-type=module', '-e', script], {
    cwd: fileURLToPath(new URL('..', import.meta.url)), encoding: 'utf8', timeout: 30_000,
  });
  assert.equal(result.status, 0, result.stderr || String(result.error ?? ''));
});

test('file cache counts UTF-16 text and binary bytes together, preserving the shown tab', () => {
  const { trimDocumentCache } = load('file-tabs');
  const extra = { keep: true };
  const shown = { content: 'shown'.repeat(100), used: 1 };
  const oldest = { content: 'abc', used: 2, extra };
  const recent = { content: new ArrayBuffer(4), used: 3 };
  const newest = { content: '😀x', used: 4 };
  trimDocumentCache([shown, oldest, recent, newest], shown, 10);
  assert.equal(shown.content.length, 500);
  assert.equal(oldest.content, undefined);
  assert.equal(oldest.extra, extra);
  assert.equal(recent.content.byteLength, 4);
  assert.equal(newest.content, '😀x');
  // Binary bytes count: 6 bytes against a 5-byte budget evicts; a zero cost would keep it.
  const binary = { content: new ArrayBuffer(6) };
  trimDocumentCache([binary], undefined, 5);
  assert.equal(binary.content, undefined, 'binary bytes count toward the budget');
});

test('file cache keeps an unsaved draft and charges an empty string nothing', () => {
  const { trimDocumentCache } = load('file-tabs');
  const dirty = { content: 'x'.repeat(100), draft: 'edited' };
  trimDocumentCache([dirty], undefined, 1);
  assert.equal(dirty.content.length, 100, 'an unsaved draft keeps its base content');
  const empty = { content: '' };
  trimDocumentCache([empty], undefined, 0);
  assert.equal(empty.content, '', 'an empty text entry costs zero bytes');
});

test('file cache evicts oversized text and tolerates empty and already evicted entries', () => {
  const { trimDocumentCache } = load('file-tabs');
  const tabs = [{ content: 'large', used: 3 }, { content: '' }, {}];
  trimDocumentCache(tabs, undefined, 4);
  assert.equal(tabs[0].content, undefined);
  assert.equal(tabs[1].content, '');
  trimDocumentCache(tabs, undefined, 4);
});

test('file cache releases an undone draft and leaves an in-flight save intact', () => {
  const { trimDocumentCache } = load('file-tabs');
  const saved = 'original text';
  const undone = { content: saved, draft: 'edited' };
  const saving = { content: saved, draft: saved, saving: true };
  undone.draft = saved;
  trimDocumentCache([undone, saving], undefined, 0);
  assert.equal(undone.content, undefined);
  assert.equal(undone.draft, undefined, 'the draft must neither retain text nor block the next read');
  assert.equal(saving.content, saved);
  assert.equal(saving.draft, saved);
});

test('reopening an evicted text tab after undo reloads it cleanly', async () => {
  const body = { classList: { add() {} }, isConnected: true };
  const strip = { contains: () => false, querySelector: () => null, addEventListener() {} };
  const view = { ...strip, dataset: {}, querySelector: selector => selector === '.file-view-body' ? body : null };
  const pane = { ...strip, querySelector: selector => selector === '#file-tabs' ? strip : view, focus() {} };
  const document = { querySelector: selector => selector === '#file-panel' ? pane : { append() {} } };
  let edit, opened;
  const { createFileTabs } = load('file-tabs', { document, CSS: { escape: String } }, {
    './dom': { escape: String, fileIcon: () => '', icon: () => '' },
    './file-window': { createFileWindow: () => ({ show() {}, hide() {} }) },
    './file-links': { isPreviewableFile: () => false },
    './diff-viewer': {
      mountCodeEditor(_body, _path, content, _key, onChange) {
        edit = onChange;
        opened = content;
        return { dispose() {} };
      },
    },
    './error-text': { errorText: error => { throw error; } },
  });
  const context = { projectId: 'project' };
  const path = 'large.txt', original = 'x'.repeat(32 * 1024 * 1024 + 1);
  let reads = 0;
  const files = createFileTabs({
    async call(command) {
      if (command === 'workspace_file_stamp') return 'stamp';
      assert.equal(command, 'read_file');
      return ++reads === 1 ? original : 'updated on disk';
    },
    canAttach: () => false, changed() {},
  });
  const settle = () => new Promise(setImmediate);
  files.show('one', 'workspace');
  files.open(path, context);
  await settle();
  assert.equal(opened, original);
  edit('edited');
  assert.equal(files.hasChanges(context, path), true);
  edit(original);
  files.show('two', 'workspace');
  assert.equal(files.hasChanges(context, path), false);
  files.show('one', 'workspace');
  await settle();
  assert.equal(reads, 2);
  assert.equal(opened, 'updated on disk');
  assert.equal(files.hasChanges(context, path), false);
});

test('PR caches cap details and pending patches by count while protecting the mounted PR', () => {
  const { trimPullCaches } = load('github-pull');
  const details = new Map(Array.from({ length: 25 }, (_, i) => [`pr${i}`, {}]));
  const diffs = new Map(Array.from({ length: 25 }, (_, i) => [`pr${i}`, { bytes: 0 }]));
  trimPullCaches(details, diffs, 'pr0');
  assert.equal(details.size, 20);
  assert.equal(diffs.size, 20);
  for (const cache of [details, diffs]) {
    assert.ok(cache.has('pr0'));
    assert.ok(!cache.has('pr1'));
    assert.ok(cache.has('pr24'));
  }
});

test('PR patch bytes evict oldest entries and oversized mounted patches leave on disposal', () => {
  const { trimPullCaches } = load('github-pull');
  const mb = 1024 * 1024;
  const diffs = new Map([['mounted', { bytes: 20 * mb }], ['old', { bytes: mb }], ['new', { bytes: mb }]]);
  trimPullCaches(new Map(), diffs, 'mounted');
  assert.deepEqual([...diffs.keys()], ['mounted']);
  trimPullCaches(new Map(), diffs);
  assert.equal(diffs.size, 0);
  const fitting = new Map([['old', { bytes: 10 * mb }], ['new', { bytes: 8 * mb }]]);
  trimPullCaches(new Map(), fitting);
  assert.deepEqual([...fitting.keys()], ['new']);
});

test('detached thread rows reuse ordinary windows and evict by count, markup size and widened history', () => {
  const { leftRowsCache } = load('transcript-view-memory', {}, {
    './dom': { pruneCodeScroll() {}, syncCodeScrollIn() {}, unobserveCodeScrollInAll() {} },
    './transcript-window': { releaseDeferredRows() {} },
  });
  const node = { parentNode: null, contains: other => other === node };
  const entry = (html, trimmed = new Map()) => ({ rows: [{ html, nodes: [node] }], trimmed, keys: ['1'] });
  const cache = leftRowsCache(2, 3, undefined, 20);
  const ordinary = entry('abc');
  cache.keep('first', ordinary);
  assert.equal(cache.holds(node), true);
  assert.equal(cache.take('first'), ordinary, 'a normal return reuses the same DOM');
  assert.equal(cache.take('first'), undefined, 'a return consumes the entry');
  for (const id of ['first', 'second', 'third']) cache.keep(id, entry('abc'));
  assert.equal(cache.take('first'), undefined, 'oldest thread leaves the count budget');
  cache.keep('big', entry('abcdefghij'));
  assert.equal(cache.take('second'), undefined, 'old markup leaves the size budget');
  assert.ok(cache.take('big'));
  cache.keep('oversized', entry('abcdefghijk'));
  assert.equal(cache.take('oversized'), undefined, 'one oversized transcript is not retained');
  cache.keep('wide', entry('', new Map([['a', {}], ['b', {}], ['c', {}]])));
  assert.equal(cache.take('wide'), undefined, 'trimmed reader state also counts toward the row budget');
  const attached = { parentNode: {} };
  cache.keep('attached', { rows: [{ html: '', nodes: [attached] }], trimmed: new Map(), keys: ['1'] });
  assert.equal(cache.take('attached'), undefined, 'nodes already adopted elsewhere are not reused');
  // Individually small windows still leave when together they outgrow the markup budget (count 3 < limit 5).
  const aggregate = leftRowsCache(5, 100, undefined, 20);
  for (const id of ['a', 'b', 'c']) aggregate.keep(id, entry('abcd'));
  assert.equal(aggregate.take('a'), undefined, 'total markup over the budget evicts the oldest below the count limit');
  assert.ok(aggregate.take('c'), 'the newest window stays');
});
