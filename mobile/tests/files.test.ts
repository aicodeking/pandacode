/// <reference types="node" />
import assert from 'node:assert/strict';
import { existsSync, readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';
import type { DesignComments, DesignList, DesignPreviewOptions } from '../src/connect/api/design.ts';
import { appendPage, assembleData, canEdit, draftProblem, EDIT_LIMIT, isDirty, isWriteConflict, savedText, startEdit, bytesLabel, commentPrefix, crumbs, fileIcon, folderTitle, highlight, matchCount, parentOf, splitLines, tokenize, utf8Length, type DataPage } from '../src/store/files.ts';
import { CHAR_WIDTH, codeWidth, expandTabs, GUTTER_PAD, gutterWidth, MAX_CHARS, TAB_SIZE } from '../src/ui/hub/code-lines.ts';
import { DEMO_FILES, demoHash, demoListing, handlers, resetDemoEdits } from '../src/demo/files.ts';
import { handlers as demoDesign } from '../src/demo/design.ts';
import { draftTarget } from '../src/ui/design/target.ts';

const page = (data: string, offset: number, total: number, done: boolean, mime = 'image/png'): DataPage => ({ mime, data, offset, total, done });

test('a paged image without revision keys assembles into one data URL', async () => {
  const pages = [page('QUJD', 0, 8, false), page('REVG', 4, 8, true)];
  const asked: number[] = [];
  const url = await assembleData(async offset => { asked.push(offset); return pages[asked.length - 1]; });
  assert.equal(url, 'data:image/png;base64,QUJDREVG');
  assert.deepEqual(asked, [0, 4]);
});

test('a paged image with the same revision key assembles into one data URL', async () => {
  const url = await assembleData(async offset => ({
    ...(offset === 0 ? page('QUJD', 0, 8, false) : page('REVG', 4, 8, true)),
    key: 'revision-1',
  }));
  assert.equal(url, 'data:image/png;base64,QUJDREVG');
});

test('a paged image rejects a changed or missing revision key', async () => {
  const first = { ...page('QUJD', 0, 8, false), key: 'revision-1' };
  const second = page('REVG', 4, 8, true);
  for (const next of [{ ...second, key: 'revision-2' }, second]) {
    await assert.rejects(assembleData(async offset => (offset === 0 ? first : next)), {
      message: 'The image changed while loading.',
    });
  }
});

test('a paged image without revision keys rejects when total changes between pages', async () => {
  const first = page('QUJD', 0, 8, false);
  for (const next of [page('REVGSElK', 4, 12, true), page('RE', 4, 6, true)]) {
    await assert.rejects(assembleData(async offset => (offset === 0 ? first : next)), {
      message: 'The image changed while loading.',
    });
  }
});

test('a paged image refuses replies that do not add up', async () => {
  await assert.rejects(assembleData(async () => page('QUJD', 4, 4, true)), /Invalid image reply/);
  await assert.rejects(assembleData(async () => page('', 0, 8, false)), /no progress/);
  await assert.rejects(assembleData(async () => page('QUJD', 0, 8, true)), /length/);
  await assert.rejects(assembleData(async () => page('QUJD', 0, 4, true, 'text/html')), /Invalid image reply/);
  let n = 0;
  await assert.rejects(assembleData(async offset => (n++ ? page('REVG', offset, 8, true, 'image/gif') : page('QUJD', 0, 8, false))), /changed/);
});

test('text pages append by byte offset', () => {
  const first = appendPage(null, { kind: 'text', path: 'a', text: 'héllo\n', offset: 0, total: 12, done: false });
  assert.equal(first.bytes, 7);
  const both = appendPage(first, { kind: 'text', path: 'a', text: 'world\n', offset: 7, total: 13, done: true });
  assert.equal(both.text, 'héllo\nworld\n');
  assert.equal(both.done, true);
  assert.throws(() => appendPage(first, { kind: 'text', path: 'a', text: 'x', offset: 6, total: 13, done: true }), /changed/);
  assert.equal(utf8Length('a€😀'), 1 + 3 + 4);
});

test('paths, crumbs and titles', () => {
  assert.deepEqual(crumbs('src/ui/hub', 'app'), [{ name: 'app', path: '' }, { name: 'src', path: 'src' }, { name: 'ui', path: 'src/ui' }, { name: 'hub', path: 'src/ui/hub' }]);
  assert.deepEqual(crumbs('', 'app'), [{ name: 'app', path: '' }]);
  assert.equal(parentOf('src/a.ts'), 'src');
  assert.equal(parentOf('a.ts'), '');
  assert.equal(folderTitle('', 'app'), 'app');
  assert.equal(folderTitle('src/ui', 'app'), 'ui');
  assert.equal(fileIcon('src', true).ios, 'folder');
  assert.equal(fileIcon('logo.PNG', false).ios, 'photo');
  assert.equal(fileIcon('Makefile', false).ios, 'doc');
  assert.equal(bytesLabel(900), '900 B');
  assert.equal(bytesLabel(2048), '2 KB');
});

test('lines split without a phantom last line', () => {
  assert.deepEqual(splitLines('a\nb\n'), ['a', 'b']);
  assert.deepEqual(splitLines('a\r\nb'), ['a', 'b']);
  assert.deepEqual(splitLines(''), ['']);
});

test('the light colouring finds comments, strings, keywords and numbers', () => {
  const tokens = tokenize('const url = "http://x"; // the // inside a string is not a comment', '//');
  assert.deepEqual(tokens.map(t => t.kind), ['keyword', 'plain', 'string', 'plain', 'comment']);
  assert.equal(tokens.map(t => t.text).join(''), 'const url = "http://x"; // the // inside a string is not a comment');
  assert.deepEqual(tokenize('x = 42  # note', '#').map(t => t.kind), ['plain', 'number', 'plain', 'comment']);
  assert.equal(tokenize('x'.repeat(500), '//').length, 1);
  assert.equal(commentPrefix('main.py'), '#');
  assert.equal(commentPrefix('lib.rs'), '//');
  assert.equal(commentPrefix('README.md'), null);
});

test('match highlights split the line around each range', () => {
  assert.deepEqual(highlight('let todo = 1; // todo', [[4, 8], [17, 21]]), [
    { text: 'let ', hit: false }, { text: 'todo', hit: true }, { text: ' = 1; // ', hit: false }, { text: 'todo', hit: true },
  ]);
  assert.deepEqual(highlight('abc', [[5, 9]]), [{ text: 'abc', hit: false }]);
  assert.equal(matchCount([{ path: 'a', matches: [{ line: 1, text: '', ranges: [] }] }, { path: 'b', matches: [] }]), 1);
});

test('the demo checkout lists folders first and answers the files methods', () => {
  const root = demoListing('');
  assert.equal(root[0].dir, true);
  assert.ok(root.some(e => e.name === 'README.md' && !e.dir));
  assert.ok(demoListing('src').every(e => e.path.startsWith('src/')));
  const state = { tasks: { studio: { tasks: [{ sessionId: 's1', projectId: 'web' }], projects: [{ id: 'web', name: 'web', repo: null }] } } };
  const ctx = { host: {} as never, deviceId: 'studio', state: state as never, reply: () => undefined };
  const read = handlers['files.read'](ctx, { projectId: 'web', path: 'README.md' }) as { kind: string; text: string; total: number };
  assert.equal(read.kind, 'text');
  assert.match(read.text, /^# web/);
  assert.equal(read.total, utf8Length(read.text));
  assert.equal((handlers['files.read'](ctx, { sessionId: 's1', path: 'assets/logo.svg' }) as { kind: string }).kind, 'image');
  const grep = handlers['files.grep'](ctx, { projectId: 'web', query: 'TODO' }) as { files: { path: string }[] };
  assert.deepEqual(grep.files.map(f => f.path), ['src/upload.ts']);
  assert.throws(() => handlers['files.list'](ctx, {}), /project/);
  assert.ok(Object.keys(DEMO_FILES).length > 5);
});

test('demo design comments round-trip with checkout and revision checks', async () => {
  const device = 'design-demo';
  const target = { projectId: 'web' };
  const name = 'home.html';
  const state = { tasks: { [device]: { tasks: [], projects: [{ id: 'web' }] } } };
  const ctx = { host: { now: () => 1700000000000 } as never, deviceId: device, state: state as never, reply: () => undefined };
  await withDesignApi(async (_device, method, params) => demoDesign[method](ctx, params), async ({
    addComment, hasPinRevision, listComments, previewArtboard, setCommentStatus,
  }) => {
    const before = await listComments(device, target, name);
    const preview = await previewArtboard(device, target, name);
    assert.equal(before.corrupt, false);
    assert.ok(typeof before.commentsModified === 'number');
    assert.ok(hasPinRevision(preview));
    assert.equal(preview.checkoutId, before.checkout);

    const add = (expected = preview) => addComment(device, target, name, 4, 8, 'Keep this line', expected);
    const otherPreview = await previewArtboard(device, target, 'settings.html');
    assert.ok(hasPinRevision(otherPreview));
    await assert.rejects(add({ ...preview, checkoutId: 'stale-checkout' }), /checkout/i);
    await assert.rejects(add(otherPreview), /artboard|preview|revision/i);
    assert.throws(() => demoDesign['design.comment'](ctx, {
      ...target, artboard: name, x: 4, y: 8, text: 'Keep this line', expectedCheckout: preview.checkoutId,
    }), /artboard|preview|revision/i);
    assert.deepEqual(await listComments(device, target, name), before);

    const added = await add();
    assert.equal(added.status, 'open');
    const afterAdd = await listComments(device, target, name);
    // The list adds each comment's comments.json position, which the add and resolve replies omit (as on the host).
    assert.deepEqual(afterAdd.comments.at(-1), { ...added, index: 3 });
    assert.ok(afterAdd.commentsModified !== undefined && afterAdd.commentsModified > before.commentsModified);

    await assert.rejects(setCommentStatus(device, target, added.id, 'resolved', 'stale-checkout'), /checkout/i);
    await assert.rejects(setCommentStatus(device, target, added.id, 'resolved', preview.checkoutId, before.commentsModified), /comments/i);
    assert.deepEqual(await listComments(device, target, name), afterAdd);

    const resolved = await setCommentStatus(device, target, added.id, 'resolved', preview.checkoutId, afterAdd.commentsModified);
    assert.equal(resolved.status, 'resolved');
    const afterResolve = await listComments(device, target, name);
    assert.deepEqual(afterResolve.comments.at(-1), { ...resolved, index: 3 });
    assert.ok(afterResolve.commentsModified !== undefined && afterResolve.commentsModified > afterAdd.commentsModified);

    const reopened = await setCommentStatus(device, target, added.id, 'open', preview.checkoutId);
    assert.equal(reopened.status, 'open');
    const afterReopen = await listComments(device, target, name);
    assert.deepEqual(afterReopen.comments.at(-1), { ...reopened, index: 3 });
    assert.ok(afterReopen.commentsModified !== undefined && afterReopen.commentsModified > afterResolve.commentsModified);
    assert.equal(afterReopen.checkout, before.checkout);
    assert.equal(afterReopen.corrupt, false);
    assert.deepEqual(await previewArtboard(device, target, name), preview);
  });
});

test('pages of one file share a version; a page of another version is refused', () => {
  const first = appendPage(null, { kind: 'text', path: 'a', text: 'one\n', offset: 0, total: 8, done: false, hash: 'h1' });
  assert.equal(first.hash, 'h1');
  assert.equal(appendPage(first, { kind: 'text', path: 'a', text: 'two\n', offset: 4, total: 8, done: true, hash: 'h1' }).hash, 'h1');
  assert.throws(() => appendPage(first, { kind: 'text', path: 'a', text: 'two\n', offset: 4, total: 8, done: true, hash: 'h2' }), /changed/);
});

test('only whole, versioned, small text is editable', () => {
  const loaded = { text: 'a', bytes: 1, total: 1, done: true, hash: 'h' };
  assert.equal(canEdit(loaded), true);
  assert.equal(canEdit(null), false);
  assert.equal(canEdit({ ...loaded, done: false }), false);
  assert.equal(canEdit({ ...loaded, hash: undefined }), false, 'an older host sends no version');
  assert.equal(canEdit({ ...loaded, total: EDIT_LIMIT + 1 }), false);
  assert.equal(draftProblem('fine'), null);
  assert.match(draftProblem('a\0b') ?? '', /text/);
  assert.match(draftProblem('€'.repeat(EDIT_LIMIT / 3 + 1)) ?? '', /at most/);
});

test('an edit is dirty once its draft differs, and a save becomes the loaded text', () => {
  const edit = startEdit({ text: 'x\n', bytes: 2, total: 2, done: true, hash: 'h' });
  assert.equal(isDirty(edit), false);
  assert.ok(edit.mode === 'edit');
  assert.equal(isDirty({ ...edit, draft: 'y\n' }), true);
  assert.equal(isDirty({ mode: 'view' }), false);
  assert.equal(edit.base, 'h');
  assert.deepEqual(savedText('é', 'h2'), { text: 'é', bytes: 2, total: 2, done: true, hash: 'h2' });
  assert.equal(isWriteConflict(new Error('Changed on the computer since you opened it.')), true);
  assert.equal(isWriteConflict(new Error('Couldn’t save')), false);
  assert.equal(isWriteConflict('Changed on the computer'), false);
});

test('the demo saves an edit for the session and refuses a stale version', () => {
  resetDemoEdits();
  const state = { tasks: { studio: { tasks: [], projects: [{ id: 'web', name: 'web', repo: null }] } } };
  const ctx = { host: {} as never, deviceId: 'studio', state: state as never, reply: () => undefined };
  const read = () => handlers['files.read'](ctx, { projectId: 'web', path: 'README.md' }) as { text: string; hash: string };
  const before = read();
  assert.equal(before.hash, demoHash(before.text));
  assert.equal(before.hash.length, 64);
  const saved = handlers['files.write'](ctx, { projectId: 'web', path: 'README.md', text: '# edited\n', baseHash: before.hash }) as { hash: string };
  assert.equal(read().text, '# edited\n');
  assert.equal(read().hash, saved.hash);
  assert.throws(() => handlers['files.write'](ctx, { projectId: 'web', path: 'README.md', text: 'again', baseHash: before.hash }), (e: Error) => isWriteConflict(e));
  assert.throws(() => handlers['files.write'](ctx, { projectId: 'web', path: 'assets/logo.svg', text: 'x', baseHash: 'h' }), /text/);
  resetDemoEdits();
  assert.equal(read().text, before.text);
});

test('the code view expands tabs to the next stop before measuring', () => {
  assert.equal(TAB_SIZE, 4);
  assert.equal(expandTabs('no tabs'), 'no tabs');
  assert.equal(expandTabs('\tx'), '    x');
  assert.equal(expandTabs('ab\tc'), 'ab  c', 'to the next stop, not four more');
  assert.equal(expandTabs('abcd\te'), 'abcd    e');
  assert.equal(expandTabs('\t\t'), ' '.repeat(8));
  assert.equal(expandTabs('a\tb', 2), 'a b');
  assert.ok(!expandTabs('\ta\tbc\t').includes('\t'));
});

test('the code view width covers the gutter and the longest line, capped, at least the pane', () => {
  const gutter = gutterWidth(9);
  assert.equal(gutter, CHAR_WIDTH + GUTTER_PAD * 2);
  assert.equal(gutterWidth(0), gutter, 'an empty file still has one digit');
  assert.equal(gutterWidth(100), 3 * CHAR_WIDTH + GUTTER_PAD * 2);
  const lines = ['ab', expandTabs('\t\tx')];
  assert.equal(codeWidth(lines, 0), gutterWidth(2) + 9 * CHAR_WIDTH + GUTTER_PAD * 2, 'measured after expansion');
  assert.equal(codeWidth(lines, 5000), 5000, 'a short file fills the pane');
  assert.equal(codeWidth(['x'.repeat(MAX_CHARS + 50)], 0), gutterWidth(1) + MAX_CHARS * CHAR_WIDTH + GUTTER_PAD * 2);
});

type RecordedHostCall = { deviceId: string; method: string; params: Record<string, unknown>; options?: unknown };
type MockHostCall = (deviceId: string, method: string, params: Record<string, unknown>, options?: unknown) => Promise<unknown>;

const DESIGN_HOST_CALL = Symbol.for('pandacode.test.designHostCall');
let designImportNonce = 0;

/** Loads `connect/api/design.ts` with stubbed client/rpc modules so tests run without mobile/node_modules. */
async function withDesignApi<T>(mockHostCall: MockHostCall, run: (api: typeof import('../src/connect/api/design.ts')) => Promise<T>): Promise<T> {
  const hostStore = globalThis as unknown as Record<symbol, MockHostCall | undefined>;
  hostStore[DESIGN_HOST_CALL] = mockHostCall;
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (context.parentURL?.includes('/src/connect/api/design.ts')) {
        if (specifier === '../client.ts') return { url: 'mock:design-client', shortCircuit: true };
        if (specifier === '../rpc.ts') return { url: 'mock:design-rpc', shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
    load(url, context, nextLoad) {
      if (url === 'mock:design-client') {
        return {
          format: 'module',
          shortCircuit: true,
          source: `export const hostCall = (deviceId, method, params, options) => globalThis[Symbol.for('pandacode.test.designHostCall')](deviceId, method, params, options);`,
        };
      }
      if (url === 'mock:design-rpc') {
        return { format: 'module', shortCircuit: true, source: 'export const registerMethods = names => names;' };
      }
      return nextLoad(url, context);
    },
  });
  try {
    const moduleUrl = `${new URL('../src/connect/api/design.ts', import.meta.url).href}?t=${++designImportNonce}`;
    const api = (await import(moduleUrl)) as typeof import('../src/connect/api/design.ts');
    return await run(api);
  } finally {
    hooks.deregister();
    delete hostStore[DESIGN_HOST_CALL];
  }
}

test('listDesigns preserves truncated, warning, and unreadable artboard errors on DesignList', async () => {
  const calls: RecordedHostCall[] = [];
  const reply: DesignList = {
    artboards: [
      { name: 'home.html', size: 1200, modified: 1700000000 },
      { name: 'broken.html', size: 0, modified: 0, error: 'Invalid UTF-8 in artboard' },
    ],
    open: { 'home.html': 2 },
    preview: true,
    truncated: true,
    warning: 'Design folder has more than 100 artboards; showing the first 100.',
  };
  const plainReply: DesignList = {
    artboards: [{ name: 'home.html', size: 1200, modified: 1700000000 }],
    open: {},
    preview: false,
  };
  let callIndex = 0;

  await withDesignApi(async (deviceId, method, params, options) => {
    calls.push({ deviceId, method, params, options });
    return callIndex++ === 0 ? reply : plainReply;
  }, async ({ listDesigns }) => {
    const listed = await listDesigns('studio', { projectId: 'web' });
    assert.deepEqual(listed, reply);
    assert.equal(listed.truncated, true);
    assert.equal(listed.warning, 'Design folder has more than 100 artboards; showing the first 100.');
    assert.equal(listed.artboards[0].error, undefined);
    assert.equal(listed.artboards[1].error, 'Invalid UTF-8 in artboard');

    const plain = await listDesigns('studio', { sessionId: 's1' });
    assert.equal(plain.truncated, undefined);
    assert.equal(plain.warning, undefined);
    assert.equal(plain.artboards[0].error, undefined);
  });

  assert.deepEqual(calls.map(c => ({ deviceId: c.deviceId, method: c.method, params: c.params })), [
    { deviceId: 'studio', method: 'design.list', params: { projectId: 'web' } },
    { deviceId: 'studio', method: 'design.list', params: { sessionId: 's1' } },
  ]);
});

test('an unreadable artboard row shows the read error and opens its comments', () => {
  const source = readFileSync(new URL('../src/app/designs.tsx', import.meta.url), 'utf8');
  const row = source.match(/if \(typeof board\.error === 'string'\) \{[\s\S]*?(<Row\b[\s\S]*?^\s*\/>)/m)?.[1];
  assert.ok(row, 'unreadable artboard row');
  assert.match(row, /tone="danger"/);
  assert.match(row, /<Icon \{\.\.\.ERROR_ICON\}/);
  assert.match(row, /subtitle=\{[^\n]*boardError/);
  assert.match(row, /\bchevron\b/);
  assert.match(row, /onPress=\{\(\) => router\.push\(\{ pathname: '\/design', params: \{ \.\.\.base, name: board\.name, boardError \} \}\)\}/);
  assert.match(row, /accessibilityHint="Opens the artboard comments"/);
});

test('an empty artboard list says where artboards come from', () => {
  const source = readFileSync(new URL('../src/app/designs.tsx', import.meta.url), 'utf8');
  assert.match(source, /title="No artboards here"[^\n]*'Ask an agent in a thread to design something, and its artboards will appear here\.'/);
  assert.doesNotMatch(source, /design something in Design/);
});

test('a failed artboard list refresh offers Retry above the retained list or empty state', () => {
  const source = readFileSync(new URL('../src/app/designs.tsx', import.meta.url), 'utf8');
  const header = source.match(/const listHeader = \(([\s\S]*?)\n  \);/)?.[1];
  assert.ok(header, 'header for the retained results');
  assert.match(header, /<Banner visible=\{error !== undefined\} tone="warning"[\s\S]*?out of date[\s\S]*?label: 'Retry', onPress: \(\) => void reload\(\)/);
  assert.match(source, /if \(!value\) return page\([^\n]*\n[\s\S]*?const listHeader =/);
  assert.match(source, /\{listHeader\}\s*<EmptyState/);
  assert.match(source, /\{listHeader\}\s*<RowsCard>\s*\{value\.artboards\.map/);
});

test('the artboard detail retries the preview on refresh and prefers live results over the list warning', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /loadPreview = useCallback\(\(\) => previewArtboard\(device, t, name, /);
  assert.match(source, /useLoad\(supported \? loadPreview : null, keyAndView\)/);
  assert.match(source, /<RefreshControl refreshing=\{refreshing\} onRefresh=\{refresh\}/);
  assert.match(source, /const refresh = async \(\) => \{[\s\S]*?Promise\.all\(\[preview\.reload\(\), reloadComments\(\)\]\)/);
  assert.match(source, /const activePreview = preview\.value/);
  assert.match(source, /const previewCard = activePreview \? \([\s\S]*?\{previewContent\}[\s\S]*?: preview\.error \? \([\s\S]*?body=\{preview\.error\}[\s\S]*?: boardError \? \([\s\S]*?body=\{boardError\}/);
  assert.match(source, /useLoad\(supported \? loadComments : null, key\)/);
  assert.match(source, /const list = comments\.value \? \(/);
  assert.match(source, /status=\{canResolve \? \{[^\n]*onPress: \(\) => void toggle\(c\) \}/);
  assert.match(source, /\{previewCard\}[\s\S]*\{list\}/);
});

test('a failed artboard detail refresh keeps the preview and draft, and blocks pins through Retry', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const loader = readFileSync(new URL('../src/ui/hub/common.tsx', import.meta.url), 'utf8');
  assert.match(loader, /catch \(e\) \{[\s\S]*?setState\(s => \(\{ key, value: s\.key === key \? s\.value : undefined, error \}\)\)/);
  assert.match(source, /const refreshError = preview\.error \?\? comments\.error/);
  assert.match(source, /const checking = preview\.loading \|\| comments\.loading/);
  assert.match(source, /const currentPreview = !!activePreview && !checking && refreshError === undefined/);
  assert.match(source, /const canPin = canComment && ownWidth && ownTheme && currentPreview && !!pinPreview/);
  assert.match(source, /<Banner visible=\{showRefreshError\} tone="warning"[\s\S]*?label: 'Retry', onPress: \(\) => void refresh\(\)[\s\S]*?\/>\s*\{previewCard\}/);
  assert.match(source, /const previewContent = activePreview && \([\s\S]*?<Image source=\{\{ uri: activePreview\.uri \}\}/);
  assert.match(source, /const previewCard = activePreview \? \([\s\S]*?\{previewContent\}/);
  assert.match(source, /const composer = draft && \([\s\S]*?Retry the refresh before posting your comment\.[\s\S]*?<TextInput value=\{text\} onChangeText=\{setText\}/);
  assert.match(source, /const tap = \(shown: Point\) => \{\s*if \([^\n]*!canPin[^\n]*\) return;/);
  assert.match(source, /const submit = async \(\) => \{[^}]*if \([^\n]*!canPin[^\n]*\) return;[^}]*await addComment\(/);
  assert.match(source, /<Button label=\{saving \? 'Saving…' : 'Comment'\}[^\n]*disabled=\{[^}]*!canPin[^}]*\}/);
});

test('pin submission uses the revision from placement and keeps the draft when saving fails', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const submit = source.match(/const submit = async \(\) => \{([\s\S]*?)\n  \};/)?.[1];
  assert.ok(submit, 'pin submission handler');
  assert.match(submit, /try \{\s*await addComment\(device, t, name, draft\.at\.x, draft\.at\.y, body, draft\.expected\);[\s\S]*?setDraft\(null\);\s*setText\(''\);[\s\S]*?\} catch \(e\)/);
  const onFailure = submit.slice(submit.indexOf('} catch (e)'));
  assert.match(onFailure, /setError\(/);
  assert.doesNotMatch(onFailure, /setDraft\(null\)|setText\(|release\(/);
  assert.match(source, /<Banner visible=\{!!error\} tone="danger" title="Couldn’t save" body=\{error\}/);
});

test('different preview and comment checkouts hide pins and block writes until a paired refresh', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const checkoutMismatch = .*activePreview\?\.checkoutId.*checkout.*activePreview\.checkoutId !== checkout/);
  assert.match(source, /const currentPreview = [^\n]*!checkoutMismatch && !refreshing/);
  assert.match(source, /const currentComments = [^;]*!checkoutMismatch && !refreshing/);
  assert.match(source, /const showPins = ownWidth && ownTheme && !checkoutMismatch && !refreshing && !!size;/);
  assert.match(source, /const pinAt = [^\n]*\n[^\n]*showPins && size \? pinPoint\(/);
  assert.match(source, /const draftPin = [^\n]*!checkoutMismatch && !refreshing/);
  assert.match(source, /<Banner visible=\{checkoutMismatch\}[^\n]*title="Checkout mismatch"[\s\S]*?label: 'Refresh', onPress: \(\) => void refresh\(\)/);
  assert.match(source, /setRefreshing\(true\);[\s\S]*?const \[previewOk\] = await Promise\.all\(\[preview\.reload\(\), reloadComments\(\)\]\);\s*if \(previewOk\) setError\(''\);\s*setRefreshing\(false\);/);
});

test('pending submission locks Cancel and shows a saving state', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const saving = busy === 'new'/);
  assert.match(source, /<Button label="Cancel"[^\n]*disabled=\{saving\} onPress=\{cancel\}/);
  assert.match(source, /const cancel = \(\) => \{\s*if \(saving\) return;/);
  assert.match(source, /const release = useDiscardGuard\(!!draft && !!text\.trim\(\), \{ message: 'Your comment isn’t posted\.' \}\);/);
  assert.match(source, /<Button label=\{saving \? 'Saving…' : 'Comment'\}[^\n]*loading=\{saving\}/);
});

/** Where the host keeps comment writes: design/comments/mutate.rs since the comments module split, else design/comments.rs. */
const COMMENTS_RS = existsSync(new URL('../../src-tauri/src/design/comments/mutate.rs', import.meta.url)) ? 'design/comments/mutate.rs' : 'design/comments.rs';

test('a host pin conflict requires a refreshed preview and keeps the draft text', async () => {
  await withDesignApi(async () => { throw new Error('Unexpected host call'); }, async ({ isPinRevisionConflict }) => {
    // The host's own wording, read from the Rust source, so rewording a message there breaks this test.
    const rust = (path: string) => readFileSync(new URL(`../../src-tauri/src/${path}`, import.meta.url), 'utf8');
    const constant = (path: string, name: string) => {
      const text = rust(path).match(new RegExp(`const ${name}: &str =\\s*"([^"]+)";`))?.[1];
      assert.ok(text, `${name} in ${path}`);
      return text;
    };
    const noArtboard = rust('design/artboards.rs').match(/format!\("(No artboard named )\{name\}\."\)/)?.[1];
    assert.ok(noArtboard, 'no-artboard message in design/artboards.rs');
    const hostMessages = [
      constant('design/artboards.rs', 'CHANGED'),
      constant('remote/methods/design/preview.rs', 'CHANGED'),
      constant('checkout/mod.rs', 'CHECKOUT_CHANGED'),
      constant(COMMENTS_RS, 'BOARD_CHANGED'),
      `${noArtboard}home.html.`,
    ];
    for (const message of [
      ...hostMessages,
      // The demo host's wording (src/demo/design.ts).
      'The artboard preview changed. Refresh and place the pin again.',
      'The checkout changed. Refresh and try again.',
    ]) assert.equal(isPinRevisionConflict(new Error(message)), true, message);
    for (const message of ['The computer is offline.', 'The comments changed. Refresh and try again.']) {
      assert.equal(isPinRevisionConflict(new Error(message)), false, message);
    }
  });

  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /if \(isPinRevisionConflict\(e\)\) \{\s*setDraft\(\{ \.\.\.draft, staleAnchor: true, rejectedPreview: activePreview \}\)/);
  assert.match(source, /const canPin = [^\n]*activePreview !== draft\?\.rejectedPreview/);
  assert.match(source, /disabled=\{staleAnchor \|\| !canPin \|\| !text\.trim\(\) \|\| limit\.over \|\| !!busy\}/);
  assert.match(source, /title="Couldn’t save" body=\{error\}\s*action=\{draft\?\.rejectedPreview \? \{ label: 'Refresh preview', onPress: \(\) => void refresh\(\)/);
});

/** One `&str` message from Rust source, read-only: every `const NAME: &str = "…"` in `file`, or `format!("…")`
 *  strings starting with `prefix` (placeholders filled with `home.html`). Fails clearly when none is found. */
function rustMessages(file: string, find: { constant: string } | { formatPrefix: string }): string[] {
  const url = new URL(`../../src-tauri/src/${file}`, import.meta.url);
  let source: string;
  try {
    source = readFileSync(url, 'utf8');
  } catch (error) {
    assert.fail(`Can't read src-tauri/src/${file} for the stale-pin messages: ${error instanceof Error ? error.message : String(error)}`);
  }
  const body = '(?:[^"\\\\]|\\\\.)*';
  const pattern = 'constant' in find
    ? new RegExp(`\\bconst ${find.constant}: &str =\\s*"(${body})";`, 'g')
    : new RegExp(`format!\\(\\s*"(${find.formatPrefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}${body})"`, 'g');
  const found = [...source.matchAll(pattern)].map(match => match[1].replace(/\{[^}]*\}/g, 'home.html'));
  assert.ok(found.length > 0, 'constant' in find
    ? `const ${find.constant}: &str is gone from src-tauri/src/${file}; point this test at the message the host now sends.`
    : `No format!("${find.formatPrefix}…") left in src-tauri/src/${file}; point this test at the message the host now sends.`);
  return found;
}

test('every host message that invalidates a pin matches the stale-pin pattern', async () => {
  // The phone re-pins when a save fails with one of these, so rewording one on the computer must fail here.
  const messages = [
    ...rustMessages('checkout/mod.rs', { constant: 'CHECKOUT_CHANGED' }),
    ...rustMessages(COMMENTS_RS, { constant: 'BOARD_CHANGED' }),
    ...rustMessages('design/artboards.rs', { constant: 'CHANGED' }),
    ...rustMessages('remote/methods/design/preview.rs', { constant: 'CHANGED' }),
    ...rustMessages('design/artboards.rs', { formatPrefix: 'No artboard named ' }),
  ];
  assert.ok(messages.includes('Design checkout changed. Reload before editing.'), `CHECKOUT_CHANGED read as ${JSON.stringify(messages[0])}`);
  await withDesignApi(async () => { throw new Error('Unexpected host call'); }, async ({ isPinRevisionConflict }) => {
    for (const message of messages) assert.equal(isPinRevisionConflict(new Error(message)), true, `the stale-pin pattern misses the host's "${message}"`);
  });
});

test('the comment composer checks UTF-8 bytes like the computer, not UTF-16 length', async () => {
  await withDesignApi(async () => { throw new Error('Unexpected host call'); }, async ({ commentLimit, MAX_COMMENT_BYTES }) => {
    const host = readFileSync(new URL('../../src-tauri/src/design/mod.rs', import.meta.url), 'utf8');
    assert.equal(MAX_COMMENT_BYTES, Number(host.match(/const MAX_COMMENT_BYTES: usize = (\d+);/)?.[1]), 'MAX_COMMENT_BYTES matches the host');
    // 1,500 CJK letters and 1,000 emoji fit a 4,000-unit field but are 4,500 and 4,000+ bytes.
    const cjk = commentLimit('字'.repeat(1500));
    assert.deepEqual({ bytes: cjk.bytes, over: cjk.over }, { bytes: 4500, over: true });
    assert.match(cjk.hint ?? '', /^500 bytes over the 4000-byte limit\. Emoji and many non-Latin letters count as several bytes each\.$/);
    const emoji = commentLimit('😀'.repeat(1001));
    assert.deepEqual({ bytes: emoji.bytes, over: emoji.over, hint: emoji.hint?.slice(0, 15) }, { bytes: 4004, over: true, hint: '4 bytes over th' });
    assert.equal(commentLimit('😀'.repeat(1000)).over, false);
    // At the limit is allowed, surrounding whitespace is trimmed as the host does, and the hint only appears near the end.
    assert.deepEqual(commentLimit(`  ${'a'.repeat(4000)}\n`), { bytes: 4000, remaining: 0, over: false, hint: '0 bytes left' });
    assert.deepEqual(commentLimit('a'.repeat(3999)), { bytes: 3999, remaining: 1, over: false, hint: '1 byte left' });
    assert.deepEqual(commentLimit('a'.repeat(4001)).hint?.slice(0, 26), '1 byte over the 4000-byte ');
    assert.deepEqual(commentLimit('Make this bolder'), { bytes: 16, remaining: 3984, over: false });
  });
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const limit = commentLimit\(text\);/);
  assert.match(source, /\{limit\.hint && <Text accessibilityLiveRegion="polite"[^\n]*color: limit\.over \? colors\.danger : colors\.muted[^\n]*>\{limit\.hint\}<\/Text>\}/);
  assert.match(source, /if \(!draft \|\| staleAnchor \|\| !canPin \|\| !body \|\| busy \|\| commentLimit\(body\)\.over\) return;/);
});

test('a refreshed preview requires re-placing a stale pin and keeps the comment text', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /if \(draft && activePreview && !staleAnchor && !samePreviewRevision\(draft\.expected, activePreview\)\) \{\s*setDraft\(\{ \.\.\.draft, staleAnchor: true \}\);\s*\}/);
  assert.match(source, /const staleAnchor = draft\?\.staleAnchor/);
  assert.match(source, /const submit = async \(\) => \{[^}]*if \([^\n]*staleAnchor[^\n]*\) return;[^}]*await addComment\(/);
  assert.match(source, /<Button label=\{saving \? 'Saving…' : 'Comment'\}[^\n]*disabled=\{[^}]*staleAnchor[^}]*\}/);
  assert.match(source, /!staleAnchor[^\n]*pinPoint\(/);
  assert.match(source, /Tap the preview to place your pin again\./);
  assert.match(source, /const composer = draft && \([\s\S]*?<TextInput value=\{text\} onChangeText=\{setText\}/);

  const refresh = source.match(/const refresh = async \(\) => \{([\s\S]*?)\n  \};/)?.[1];
  const tap = source.match(/const tap = \(shown: Point\) => \{([\s\S]*?)\n  \};/)?.[1];
  assert.ok(refresh && tap, 'refresh and pin placement handlers');
  assert.doesNotMatch(refresh, /setText\(|setDraft\(/);
  assert.doesNotMatch(tap, /setText\(|staleAnchor: true/);
  assert.match(tap, /setDraft\(\{\s*at: tapToArtboard\(shown, size, drawnWidth\),[\s\S]*?expected: \{[\s\S]*?checkoutId: pinPreview\.checkoutId,\s*modified: pinPreview\.modified,\s*renderRevision: pinPreview\.renderRevision,/);
});

test('listComments preserves checkout, revision and corruption metadata when supplied', async () => {
  const calls: RecordedHostCall[] = [];
  const sampleComment = {
    id: 'c1',
    artboard: 'home.html',
    selector: 'body',
    bbox: { x: 10, y: 20, width: 24, height: 24 },
    text: 'Tighten spacing',
    status: 'open' as const,
    createdAt: 1700000000,
  };
  const warnedReply: DesignComments = {
    comments: [sampleComment],
    truncated: false,
    warning: 'Skipped 2 invalid entries in comments.json.',
    checkout: 'checkout-1',
    commentsModified: 0,
    corrupt: false,
  };
  const corruptReply: DesignComments = {
    comments: [],
    truncated: false,
    checkout: 'checkout-2',
    commentsModified: 123,
    corrupt: true,
  };
  const plainReply: DesignComments = {
    comments: [],
    truncated: false,
  };
  const replies = [warnedReply, corruptReply, plainReply];

  await withDesignApi(async (deviceId, method, params, options) => {
    calls.push({ deviceId, method, params, options });
    return replies[calls.length - 1];
  }, async ({ listComments }) => {
    const warned = await listComments('studio', { projectId: 'web' }, 'home.html');
    assert.deepEqual(warned, warnedReply);
    assert.equal(warned.warning, 'Skipped 2 invalid entries in comments.json.');
    assert.equal(warned.checkout, 'checkout-1');
    assert.equal(warned.commentsModified, 0);
    assert.equal(warned.corrupt, false);

    const corrupt = await listComments('studio', { sessionId: 's1' }, 'home.html');
    assert.deepEqual(corrupt, corruptReply);
    assert.equal(corrupt.corrupt, true);

    const plain = await listComments('studio', { sessionId: 's1' });
    assert.deepEqual(plain, plainReply);
    for (const field of ['warning', 'checkout', 'commentsModified', 'corrupt']) {
      assert.equal(field in plain, false);
    }
  });

  assert.deepEqual(calls.map(c => ({ deviceId: c.deviceId, method: c.method, params: c.params })), [
    { deviceId: 'studio', method: 'design.comments', params: { projectId: 'web', artboard: 'home.html' } },
    { deviceId: 'studio', method: 'design.comments', params: { sessionId: 's1', artboard: 'home.html' } },
    { deviceId: 'studio', method: 'design.comments', params: { sessionId: 's1' } },
  ]);
});

test('setCommentStatus pins resolve and reopen to the checkout and any available comments revision', async () => {
  const calls: Record<string, unknown>[] = [];
  await withDesignApi(async (device, method, params) => {
    assert.equal(device, 'studio');
    assert.equal(method, 'design.resolve');
    calls.push(params);
    return { comment: { id: 'c1', status: params.status } };
  }, async ({ setCommentStatus }) => {
    const resolved = await setCommentStatus('studio', { projectId: 'web' }, 'c1', 'resolved', 'checkout-1', 0);
    const reopened = await setCommentStatus('studio', { sessionId: 's1' }, 'c1', 'open', 'checkout-2', 123);
    await setCommentStatus('studio', { projectId: 'web' }, 'c1', 'resolved', 'checkout-1');
    assert.equal(resolved.status, 'resolved');
    assert.equal(reopened.status, 'open');
  });
  assert.deepEqual(calls, [
    { projectId: 'web', commentId: 'c1', status: 'resolved', expectedCheckout: 'checkout-1', expectedCommentsModified: 0 },
    { sessionId: 's1', commentId: 'c1', status: 'open', expectedCheckout: 'checkout-2', expectedCommentsModified: 123 },
    { projectId: 'web', commentId: 'c1', status: 'resolved', expectedCheckout: 'checkout-1' },
  ]);
});

test('replyToComment sends design.reply with the comment id, filtered text, checkout and comments revision', async () => {
  const calls: Record<string, unknown>[] = [];
  await withDesignApi(async (device, method, params) => {
    assert.equal(device, 'studio');
    assert.equal(method, 'design.reply');
    calls.push(params);
    return { comment: { id: params.commentId, status: 'open', replies: [{ id: 'r1', author: 'user', text: params.text, createdAt: 1 }], origin: 'phone' } };
  }, async ({ replyToComment, DESIGN_METHODS }) => {
    assert.ok((DESIGN_METHODS as readonly string[]).includes('design.reply'));
    const replied = await replyToComment('studio', { projectId: 'web' }, 'c1', '  Done\u200B\r\nthanks ', 'checkout-1', 4);
    assert.deepEqual(replied.replies, [{ id: 'r1', author: 'user', text: 'Done\nthanks', createdAt: 1 }]);
    assert.equal(replied.origin, undefined, 'the reply is cleaned like design.resolve');
    await replyToComment('studio', { sessionId: 's1' }, 'c2', 'ok', 'checkout-2', 0);
  });
  assert.deepEqual(calls, [
    { projectId: 'web', commentId: 'c1', text: 'Done\nthanks', expectedCheckout: 'checkout-1', expectedCommentsModified: 4 },
    { sessionId: 's1', commentId: 'c2', text: 'ok', expectedCheckout: 'checkout-2', expectedCommentsModified: 0 },
  ]);
});

test('design.reply sends the parameter names read by the Rust host', async () => {
  const rust = (file: string) => readFileSync(new URL(`../../src-tauri/src/remote/methods/${file}`, import.meta.url), 'utf8');
  const reply = rust('design/reply.rs');
  const revisions = reply.match(/require_current_phone\(params, &\[([^\]]+)\]\)/)?.[1];
  const textParam = reply.match(/text_param\(params, "(\w+)"\)/)?.[1];
  assert.match(reply, /comment_id: comment_id_param\(params\)\?/);
  assert.match(reply, /target: target_param\(params\)\?/);
  const commentParam = rust('design.rs').match(/fn comment_id_param[^\n]*\n\s*let id = params\.get\("(\w+)"\)/)?.[1];
  const targets = [...(rust('files.rs').split('fn target_param(')[1]?.split('\n}')[0] ?? '').matchAll(/params\.get\("(\w+)"\)/g)];
  assert.ok(revisions && textParam && commentParam);
  assert.equal(targets.length, 2);
  const shared = [textParam, commentParam, ...Array.from(revisions.matchAll(/"(\w+)"/g), match => match[1])];
  const calls: string[][] = [];
  await withDesignApi(async (_device, _method, params) => {
    calls.push(Object.keys(params).sort());
    return { comment: { id: 'c1', status: 'open' } };
  }, async ({ replyToComment }) => {
    await replyToComment('studio', { sessionId: 's1' }, 'c1', 'ok', 'checkout-1', 0);
    await replyToComment('studio', { projectId: 'web' }, 'c1', 'ok', 'checkout-1', 0);
  });
  assert.deepEqual(calls, targets.map(([, targetParam]) => [...shared, targetParam].sort()));
});

test('older hosts refuse design.reply with the update note, which the screen turns into its hint', async () => {
  await withDesignApi(async () => { throw new Error('Update PandaCode on Mac Studio to use this.'); }, async ({ replyToComment }) => {
    const { isOutdatedError } = await import('../src/ui/design/reply.ts');
    const error = await replyToComment('studio', { projectId: 'web' }, 'c1', 'hi', 'checkout-1', 0).then(() => null, (e: unknown) => e);
    assert.ok(isOutdatedError(error));
  });
});

test('Resolve and Reopen require current, readable comments and a checkout', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  // The revision comes from the first page in view: useLoad's, or the one a write's refresh fetched to keep the loaded window.
  assert.match(source, /const \{ checkout, commentsModified \} = commentSnapshot \?\? \{\}/);
  assert.match(source, /const commentSnapshot = comments\.value && refreshed\?\.under === comments\.value \? refreshed\.page : comments\.value/);
  assert.match(source, /const currentComments = !!comments\.value && !commentsCorrupt && !checking\s*&& comments\.error === undefined && !statusError/);
  assert.match(source, /const canToggle = canResolve && currentComments && !!checkout && !archived;/);
  assert.match(source, /const showRefreshError = [^\n]*\(!!comments\.value && comments\.error !== undefined\)/);
  assert.match(source, /status=\{canResolve \? \{ loading: busy === c\.id, disabled: !canToggle \|\| !!busy, onPress: \(\) => void toggle\(c\) \} : undefined\}/);
  assert.match(source, /const toggle = async \(comment: DesignComment\) => \{\s*if \(busy \|\| !canToggle \|\| !checkout\) return;/);
  assert.match(source, /await setCommentStatus\(device, t, comment\.id, comment\.status === 'open' \? 'resolved' : 'open', checkout, commentsModified\);\s*haptic\('success'\);\s*await refreshAfterWrite\(written\);/);
  assert.match(source, /const toggle = [\s\S]*?catch \(e\) \{\s*haptic\('error'\);\s*setStatusError\(\(e as Error\)\.message\);\s*\} finally/);
  assert.match(source, /<Banner visible=\{!!statusError\} tone="danger" title="Couldn’t update the comment" body=\{statusError\}\s*action=\{\{ label: 'Refresh', onPress: \(\) => void refresh\(\), loading: checking \}\} \/>/);
});

test('older design hosts keep writes disabled and show the desktop update hint', async () => {
  const comment = {
    id: 'c1', artboard: 'home.html', selector: 'body', text: 'Tighten spacing',
    bbox: { x: 10, y: 20, width: 24, height: 24 }, createdAt: 1700000000, status: 'open',
  } as const;
  const legacyComments: DesignComments = {
    comments: [comment, { ...comment, id: 'c2', status: 'resolved' }],
    truncated: false,
  };
  await withDesignApi(async (_device, method) => {
    if (method === 'design.comments') return legacyComments;
    assert.equal(method, 'design.preview');
    return page('QUJD', 0, 4, true);
  }, async ({ hasPinRevision, listComments, previewArtboard }) => {
    const target = { projectId: 'web' };
    const comments = await listComments('studio', target, 'home.html');
    const preview = await previewArtboard('studio', target, 'home.html');
    assert.deepEqual(comments, legacyComments);
    assert.equal(comments.checkout, undefined);
    assert.equal(hasPinRevision(preview), false);
    assert.equal(hasPinRevision({ ...preview, renderRevision: 'render-1' }), false);
    assert.equal(hasPinRevision({ ...preview, checkoutId: 'checkout-1' }), false);
  });

  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const pinPreview = hasPinRevision\(activePreview\) \? activePreview : undefined/);
  assert.match(source, /const canPin = canComment && ownWidth && ownTheme && currentPreview && !!pinPreview/);
  assert.match(source, /const canToggle = canResolve && currentComments && !!checkout/);
  assert.match(source, /const updateForPin = canComment && currentPreview && !pinPreview/);
  assert.match(source, /const updateForStatus = canResolve && currentComments && !checkout/);
  assert.match(source, /\{\(updateForPin \|\| updateForStatus\) && <Text[^\n]*colors\.muted[^\n]*>\s*Update PandaCode on desktop to \{updateForPin && updateForStatus \? 'add, resolve, or reopen' : updateForStatus \? 'resolve or reopen' : 'add'\} comments from mobile\./);
});

test('a damaged comments file blocks pins and posting even when the preview loaded', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const commentsCorrupt = commentSnapshot\?\.corrupt === true/);
  assert.match(source, /const currentPreview = !!activePreview && !checking && refreshError === undefined && !commentsCorrupt/);
  assert.match(source, /<Pressable disabled=\{!canPin \|\| saving\} onPress=\{e => tap\(/);
  assert.match(source, /\{previewCard\}\s*\{viewControls\}\s*<Banner visible=\{commentsCorrupt\} tone="warning" title="Comments file damaged"\s*body="comments\.json is damaged\. Open Design Studio on desktop and choose Reset comments before adding or updating comments\./);
});

test('a host preview’s hit map names a tapped link in the composer', async () => {
  // As the host sends it: the first page carries the render's CSS size and its elements (tag, label, bbox in CSS px).
  const elements = [
    { tag: 'body', label: '', bbox: { x: 0, y: 0, width: 1280, height: 2400 } },
    { tag: 'nav', label: '.site-nav', bbox: { x: 0, y: 0, width: 1280, height: 72 } },
    { tag: 'h1', label: 'Ship faster with PandaCode', bbox: { x: 160, y: 180, width: 960, height: 120 } },
    { tag: 'a', label: '  Start\n free   trial ', bbox: { x: 540, y: 340, width: 200, height: 48 } },
    { tag: 'a', label: 'broken', bbox: { x: 'oops', y: 0, width: 10, height: 10 } },
  ];
  await withDesignApi(async (_device, method, params) => {
    assert.equal(method, 'design.preview');
    return Number(params.offset ?? 0) === 0
      ? { ...page('QUJD', 0, 8, false), scale: 2, width: 1280, height: 2400, elements, checkoutId: 'checkout-1', renderRevision: 'render-1' }
      : page('REVG', 4, 8, true);
  }, async ({ previewArtboard }) => {
    const preview = await previewArtboard('studio', { projectId: 'web' }, 'home.html');
    assert.equal(preview.elements?.length, 4, 'the malformed element is dropped');
    const css = { width: preview.width ?? 0, height: preview.height ?? 0 };
    assert.equal(draftTarget({ x: 640, y: 364 }, css, preview.elements), 'Comment on \u201cStart free trial\u201d (link)');
    assert.equal(draftTarget({ x: 300, y: 240 }, css, preview.elements), 'Comment on \u201cShip faster with PandaCode\u201d (heading)');
    assert.equal(draftTarget({ x: 20, y: 20 }, css, preview.elements), 'Comment on navigation .site-nav');
    assert.equal(draftTarget({ x: 640, y: 2000 }, css, preview.elements), 'Comment on body');
  });
});

test('previewArtboard forwards theme and width when set and omits them when unset', async () => {
  const calls: RecordedHostCall[] = [];
  const mockPages: MockHostCall = async (deviceId, method, params, options) => {
    calls.push({ deviceId, method, params, options });
    const offset = Number(params.offset ?? 0);
    return offset === 0
      ? { ...page('QUJD', 0, 8, false), scale: 2, key: 'rev-1' }
      : { ...page('REVG', 4, 8, true), scale: 2, key: 'rev-1' };
  };

  await withDesignApi(mockPages, async ({ previewArtboard }) => {
    // 1. Omitted options (backward compatibility)
    const defaultPreview = await previewArtboard('studio', { projectId: 'web' }, 'home.html');
    assert.deepEqual(defaultPreview, { uri: 'data:image/png;base64,QUJDREVG', scale: 2 });

    // 2. Empty / undefined options object
    const emptyOpts: DesignPreviewOptions = { theme: undefined, width: undefined };
    await previewArtboard('studio', { projectId: 'web' }, 'home.html', {});
    await previewArtboard('studio', { projectId: 'web' }, 'home.html', emptyOpts);

    // 3. Both theme and width defined (forwarded on every page)
    await previewArtboard('studio', { sessionId: 's1' }, 'home.html', { theme: 'dark', width: 390 });

    // 4. Only theme defined
    await previewArtboard('studio', { projectId: 'web' }, 'home.html', { theme: 'light' });

    // 5. Only width defined
    await previewArtboard('studio', { projectId: 'web' }, 'home.html', { width: 1280 });
  });

  assert.equal(calls.length, 12);
  for (const call of calls) {
    assert.equal(call.deviceId, 'studio');
    assert.equal(call.method, 'design.preview');
    assert.deepEqual(call.options, { background: true, timeoutMs: 40_000 });
  }

  // Omitted options
  assert.deepEqual(calls[0].params, { projectId: 'web', name: 'home.html', offset: 0 });
  assert.deepEqual(calls[1].params, { projectId: 'web', name: 'home.html', offset: 4, key: 'rev-1' });
  assert.equal('theme' in calls[0].params, false);
  assert.equal('width' in calls[0].params, false);

  // Empty / undefined options omit both keys
  for (const idx of [2, 3, 4, 5]) {
    assert.equal('theme' in calls[idx].params, false);
    assert.equal('width' in calls[idx].params, false);
  }

  // Both theme and width forwarded on page 0 and page 1
  assert.deepEqual(calls[6].params, { sessionId: 's1', name: 'home.html', offset: 0, theme: 'dark', width: 390 });
  assert.deepEqual(calls[7].params, { sessionId: 's1', name: 'home.html', offset: 4, theme: 'dark', width: 390, key: 'rev-1' });

  // Only theme forwarded
  assert.deepEqual(calls[8].params, { projectId: 'web', name: 'home.html', offset: 0, theme: 'light' });
  assert.equal('width' in calls[8].params, false);
  assert.deepEqual(calls[9].params, { projectId: 'web', name: 'home.html', offset: 4, theme: 'light', key: 'rev-1' });

  // Only width forwarded
  assert.deepEqual(calls[10].params, { projectId: 'web', name: 'home.html', offset: 0, width: 1280 });
  assert.equal('theme' in calls[10].params, false);
  assert.deepEqual(calls[11].params, { projectId: 'web', name: 'home.html', offset: 4, width: 1280, key: 'rev-1' });
});

test('previewArtboard captures the checkout, modified time and render revision from page zero only', async () => {
  await withDesignApi(async (_device, _method, params) => params.offset === 0
    ? { ...page('QUJD', 0, 8, false), scale: 2, key: 'rev-1', checkoutId: 'checkout-1', modified: 0, renderRevision: 'render-1' }
    : { ...page('REVG', 4, 8, true), scale: 3, key: 'rev-1', checkoutId: 'checkout-2', modified: 123, renderRevision: 'render-2' },
  async ({ previewArtboard }) => {
    assert.deepEqual(await previewArtboard('studio', { projectId: 'web' }, 'home.html'), {
      uri: 'data:image/png;base64,QUJDREVG', scale: 2, checkoutId: 'checkout-1', modified: 0, renderRevision: 'render-1',
    });
  });
});

test('each preview revision field can invalidate a draft anchor', async () => {
  await withDesignApi(async () => assert.fail('revision comparison needs no host call'), async ({ samePreviewRevision }) => {
    const placed = { checkoutId: 'checkout-1', modified: 0, renderRevision: 'render-1' };
    assert.equal(samePreviewRevision(placed, { ...placed }), true);
    assert.equal(samePreviewRevision(placed, { ...placed, checkoutId: 'checkout-2' }), false);
    assert.equal(samePreviewRevision(placed, { ...placed, modified: 123 }), false);
    assert.equal(samePreviewRevision(placed, { ...placed, renderRevision: 'render-2' }), false);
    assert.equal(samePreviewRevision(placed, { ...placed, renderRevision: undefined }), false);
    assert.equal(samePreviewRevision({}, {}), true);
  });
});

test('addComment sends the checkout and render revision with the optional modified time', async () => {
  const calls: Record<string, unknown>[] = [];
  await withDesignApi(async (device, method, params) => {
    assert.equal(device, 'studio');
    assert.equal(method, 'design.comment');
    calls.push(params);
    return { comment: { id: 'c1' } };
  }, async ({ addComment }) => {
    const target = { sessionId: 's1' };
    const add = (expected: Parameters<typeof addComment>[6]) =>
      addComment('studio', target, 'home.html', 4, 8, 'Keep this line', expected);
    await add({ checkoutId: 'checkout-1', modified: 0, renderRevision: 'render-1' });
    await add({ checkoutId: 'checkout-2', renderRevision: 'render-2' });
  });

  const pin = { sessionId: 's1', artboard: 'home.html', x: 4, y: 8, text: 'Keep this line' };
  assert.deepEqual(calls, [
    { ...pin, expectedCheckout: 'checkout-1', expectedModified: 0, expectedRenderRevision: 'render-1' },
    { ...pin, expectedCheckout: 'checkout-2', expectedRenderRevision: 'render-2' },
  ]);
});
