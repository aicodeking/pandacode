import { expect, test, type Page } from '@playwright/test';

type File = { path: string; index: string; working: string };

function patch(path: string, adds: number, dels: number): string {
  const lines = [`diff --git a/${path} b/${path}`, 'index 1111111..2222222 100644', `--- a/${path}`, `+++ b/${path}`, `@@ -1,${dels + 1} +1,${adds + 1} @@`, ' const keep = true;'];
  for (let i = 0; i < dels; i++) lines.push(`-const removed${i} = ${i};`);
  for (let i = 0; i < adds; i++) lines.push(`+const added${i} = ${i};`);
  return `${lines.join('\n')}\n`;
}

async function mount(page: Page, files: File[], diffs: Record<string, string>, options: { hold?: boolean } = {}): Promise<void> {
  await page.goto('/tests/fixtures/changes-view.html');
  await page.waitForFunction(() => (window as any).harnessReady);
  await page.evaluate(({ files, diffs, hold }) => {
    const h = (window as any).harness;
    Object.assign(h.diffs, diffs);
    h.hold = !!hold;
    h.mount();
    h.status = { branch: 'main', isRepo: true, files };
    h.view.update(h.status);
  }, { files, diffs, hold: options.hold });
}

const calls = (page: Page) => page.evaluate(() => (window as any).harness.calls as unknown[][]);
const loads = async (page: Page) => (await calls(page)).filter(c => c[0] === 'loadDiff').map(c => `${c[1]}:${c[2]}`);
const pick = (page: Page, id: string) => page.evaluate(id => (window as any).harness.lastMenu.onSelect(id), id);

const FILES: File[] = [
  { path: 'src/app/main.ts', index: ' ', working: 'M' },
  { path: 'src/new-file.ts', index: 'A', working: ' ' },
  { path: 'README.md', index: ' ', working: 'D' },
  { path: 'notes/todo.txt', index: '?', working: '?' },
  { path: 'src/both.ts', index: 'M', working: 'M' },
];
const DIFFS = {
  'src/app/main.ts': patch('src/app/main.ts', 3, 1),
  'src/new-file.ts': patch('src/new-file.ts', 4, 0),
  'README.md': patch('README.md', 0, 2),
  'notes/todo.txt': patch('notes/todo.txt', 1, 0),
  'src/both.ts': patch('src/both.ts', 1, 1),
};

test('stacks every changed file with totals, pills and inline diffs', async ({ page }) => {
  test.slow();
  await mount(page, FILES, DIFFS);
  const view = page.locator('#host.changes-view');
  await expect(view.locator('.cv-scope-label')).toHaveText('All changes');
  await expect(view.locator('.cv-files')).toHaveText('5 files');
  await expect(view.locator('.cv-adds')).toHaveText('+9');
  await expect(view.locator('.cv-dels')).toHaveText('-4');
  await expect(view.locator('.cv-file')).toHaveCount(5);
  await expect(view.locator('.cv-file .cv-name')).toHaveText(['todo.txt', 'README.md', 'main.ts', 'both.ts', 'new-file.ts']);
  await expect(view.locator('.cv-file .cv-pill')).toHaveText(['Untracked', 'Deleted', 'Modified', 'Modified', 'Added']);
  const main = view.locator('.cv-file[data-path="src/app/main.ts"]');
  await expect(main.locator('.cv-dir')).toHaveText('src/app');
  await expect(main.locator('.cv-stat')).toHaveText('+3-1');
  await expect(view.locator('.cv-file[data-path="README.md"] .cv-stat')).toHaveText('-2');
  await expect(view.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(5, { timeout: 15_000 });
  await expect(view.locator('.diff-viewer-toolbar').first()).toBeHidden();
  // A file with staged and unstaged edits shows the working tree; staged-only shows the index.
  expect(await loads(page)).toEqual(expect.arrayContaining(['src/both.ts:false', 'src/new-file.ts:true', 'notes/todo.txt:false']));
  const box = await view.locator('.cv-header').boundingBox();
  expect(box!.height).toBeLessThanOrEqual(33);
  const fileBox = await main.locator('.cv-file-header').boundingBox();
  expect(fileBox!.height).toBeLessThanOrEqual(31);
  await page.screenshot({ path: 'test-results/changes-view.png', clip: { x: 0, y: 0, width: 470, height: 700 } });
});

test('loads the first eight eagerly and the rest near the viewport', async ({ page }) => {
  const files = Array.from({ length: 60 }, (_, i) => ({ path: `src/f${String(i).padStart(2, '0')}.ts`, index: ' ', working: 'M' }));
  const diffs = Object.fromEntries(files.map(f => [f.path, patch(f.path, 30, 0)]));
  await mount(page, files, diffs);
  await expect(page.locator('.cv-file')).toHaveCount(60);
  await expect.poll(async () => (await loads(page)).length).toBeGreaterThanOrEqual(8);
  const early = await loads(page);
  expect(early.length).toBeLessThan(60);
  expect(early.slice(0, 8)).toEqual(files.slice(0, 8).map(f => `${f.path}:false`));
  await page.locator('.cv-file[data-path="src/f59.ts"]').scrollIntoViewIfNeeded();
  await expect.poll(async () => (await loads(page)).includes('src/f59.ts:false')).toBe(true);
});

const watchEngine = async (page: Page): Promise<string[]> => {
  const started: string[] = [];
  page.on('worker', worker => started.push(`worker ${worker.url()}`));
  // `worker.js?worker` is Vite's dev-only wrapper around the Worker constructor, not the worker.
  page.on('request', request => { if (/\.wasm|wasm-[\w-]+\.js|worker\.js(?!\?worker$)/i.test(request.url())) started.push(request.url()); });
  page.on('console', message => { if (message.text().startsWith('PandaCode diff engine:')) started.push(message.text()); });
  return started;
};

test('the panel draws, refreshes and scrolls diffs without the diff engine until a full viewer opens', async ({ page }) => {
  test.slow();
  const started = await watchEngine(page);
  await mount(page, FILES.filter(f => f.path !== 'README.md'), DIFFS);
  const rows = page.locator('.diff-viewer[data-diff-engine="rows"][data-diff-state="ready"]');
  await expect(rows).toHaveCount(4, { timeout: 15_000 });
  await page.locator('.cv-body').evaluate(body => { body.scrollTop = body.scrollHeight; });
  await page.evaluate(text => { const h = (window as any).harness; h.diffs['src/app/main.ts'] = text; h.view.update({ ...h.status }, undefined, { refetch: true }); }, patch('src/app/main.ts', 6, 1));
  await expect(page.locator('.cv-file[data-path="src/app/main.ts"]')).toContainText('added5');
  await page.waitForTimeout(500);
  expect(started).toEqual([]);
  // The full viewer (a review, a file's own diff, the editor) still brings the engine.
  await page.evaluate(async text => {
    const { mountDiffViewer } = await import(/* @vite-ignore */ '/src/diff-viewer.ts' as string);
    const host = document.createElement('div');
    host.id = 'full';
    document.body.append(host);
    await mountDiffViewer(host, { patch: text, path: 'a.ts' }).ready;
  }, patch('a.ts', 2, 1));
  await expect(page.locator('#full diffs-container')).toHaveCount(1);
  expect(started.some(entry => entry.startsWith('worker '))).toBe(true);
});

test('a file only the engine can color keeps the engine', async ({ page }) => {
  test.slow();
  await mount(page, FILES.filter(f => f.path === 'README.md'), DIFFS);
  await expect(page.locator('.cv-file[data-path="README.md"] diffs-container')).toHaveCount(1, { timeout: 15_000 });
});

const RICH = `diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -9,3 +9,4 @@ class Box\n keep\n-const a = foo(1);\n+const a = bar(1);\n+\n \ttab "שלום"\n`;
test('light rows show numbers, signs, changed words and hunk headers, and copy only code', async ({ page }) => {
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': RICH });
  const rows = page.locator('.cr-row');
  await expect(rows).toHaveCount(6);
  expect(await rows.evaluateAll(els => els.map(el => [(el as HTMLElement).dataset.kind, el.querySelector('.cr-no')!.textContent, el.querySelector('.cr-code')!.textContent, getComputedStyle(el.querySelector('.cr-code')!, '::before').content]))).toEqual([
    ['hunk', '', '@@ -9,3 +9,4 @@ class Box', 'none'], ['context', '9', 'keep', 'none'], ['del', '10', 'const a = foo(1);', '"-"'],
    ['add', '10', 'const a = bar(1);', '"+"'], ['add', '11', '\n', '"+"'], ['context', '12', '\ttab "שלום"', 'none'],
  ]);
  expect(await page.evaluate(() => ['add', 'del'].map(side => [...(CSS as any).highlights.get(`pandacode-diff-word-${side}`)].map(String)))).toEqual([['bar'], ['foo']]);
  const heights = await rows.evaluateAll(els => els.map(el => el.getBoundingClientRect().height));
  expect(heights[0]).toBeCloseTo(20, 0);
  for (const height of heights.slice(1)) expect(height).toBeCloseTo(19.2, 0);
  const tones = await rows.evaluateAll(els => els.map(el => getComputedStyle(el).backgroundColor));
  expect(new Set([tones[1], tones[2], tones[3]]).size).toBe(3);
  const copied = await page.evaluate(() => {
    const selection = getSelection()!;
    selection.selectAllChildren(document.querySelector('.cr')!);
    return selection.toString();
  });
  expect(copied.trim()).toBe('keep\nconst a = foo(1);\nconst a = bar(1);\n\n\ttab "שלום"');
  // One labelled Tab stop per diff.
  const region = page.getByRole('region', { name: 'Read-only diff' });
  await region.focus();
  await expect(region).toBeFocused();
  expect(await page.locator('.cv-file-body [tabindex="0"]').count()).toBe(1);
  // Dropping the diff takes its marks with it.
  await page.evaluate(() => (window as any).harness.view.update({ branch: 'main', isRepo: true, files: [] }));
  expect(await page.evaluate(() => (CSS as any).highlights.has('pandacode-diff-word-add'))).toBe(false);
});

test('light rows show each number before its code to a screen reader, and dragging over the numbers selects whole lines', async ({ page }) => {
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': RICH });
  await expect(page.locator('.cr-row')).toHaveCount(6);
  const read = (await page.locator('.cr').ariaSnapshot()).replace(/\\"/g, '"').replace(/\s+/g, ' ');
  const order = ['@@ -9,3 +9,4 @@ class Box', '9 keep', '10 - const a = foo(1);', '10 + const a = bar(1);', '11 +', '12 tab'].map(text => read.indexOf(text));
  expect(order, read).toEqual([...order].sort((a, b) => a - b));
  expect(order).not.toContain(-1);
  expect(read.match(/class Box/g)).toHaveLength(1);
  expect(read.match(/\b9 keep/g)).toHaveLength(1);
  const box = async (kind: string) => (await page.locator(`.cr-row[data-kind="${kind}"]`).first().boundingBox())!;
  const from = await box('add'), to = await box('del');
  await page.mouse.move(from.x + from.width - 10, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(to.x + 40, to.y + to.height / 2, { steps: 4 });
  await page.mouse.move(to.x + 8, to.y + to.height / 2, { steps: 4 });
  await page.mouse.up();
  expect((await page.evaluate(() => getSelection()!.toString())).trim()).toBe('const a = foo(1);\nconst a = bar(1);');
});

test('light rows take no layer of their own: layers grow with files, not with rows or hunks', async ({ page, browserName }) => {
  const wide = 'wide_'.repeat(30);
  const text = (path: string, hunks: number) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n${Array.from({ length: hunks }, (_, h) => `@@ -${h * 90 + 9},10 +${h * 90 + 9},10 @@ part ${h}\n${[...'-+'].map(sign => `${sign}const a = "${wide}";\n`.repeat(10)).join('')}`).join('')}`;
  const paths = ['a.ts', 'b.ts'];
  const count = async (hunks: number) => {
    await mount(page, paths.map(path => ({ path, index: ' ', working: 'M' })), Object.fromEntries(paths.map(path => [path, text(path, hunks)])));
    await expect(page.locator('.cr-row')).toHaveCount(2 * 21 * hunks);
    const sticky = await page.evaluate(() => [...document.querySelectorAll('.cr *')].filter(el => getComputedStyle(el).position === 'sticky').length);
    if (browserName !== 'webkit') return { sticky, layers: 0 };
    // Playwright has no public layer API: this reads WebKit's inspector protocol through its internals.
    const session = (page as any)._connection.toImpl(page).delegate._session;
    await session.send('LayerTree.enable');
    const { root } = await session.send('DOM.getDocument', {});
    const { layers } = await session.send('LayerTree.layersForNode', { nodeId: root.nodeId });
    expect(layers.length).toBeGreaterThan(0);
    return { sticky, layers: layers.length };
  };
  const few = await count(2), many = await count(20);
  expect(many.layers - few.layers).toBeLessThanOrEqual(4);
  expect([few.sticky, many.sticky]).toEqual([2, 2]);
});

test('light rows take one gutter that lines up with every row and stays put sideways', async ({ page }) => {
  const wide = `const wide = "${'wide_'.repeat(40)}";`, many = (sign: string, n: number) => `${sign}${wide}\n`.repeat(n);
  const text = `diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -9,43 +9,122 @@ class Box\n${many(' ', 3)}${many('-', 40)}${many('+', 119)}\\ No newline at end of file\n@@ -90,1 +170,1 @@ next\n-a\n+b\n`;
  for (const scale of [1, 1.3]) {
    await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': text });
    await page.evaluate(value => document.documentElement.style.setProperty('--ui-scale', String(value)), scale);
    await expect(page.locator('.cr-row')).toHaveCount(167);
    await expect(page.locator('.cr-row[data-kind="add"][data-eof]')).toHaveCount(1);
    // A sign starts where its code column does: its indent undoes the column's own, wide or narrow.
    expect(await page.locator('.cr-row:is([data-kind="add"],[data-kind="del"]) .cr-code').evaluateAll(codes => codes.filter(code => {
      const sign = getComputedStyle(code, '::before'), indent = parseFloat(getComputedStyle(code).paddingLeft);
      return Math.abs(parseFloat(sign.marginLeft) + indent) > 0.1 || Math.abs(parseFloat(sign.width) - indent) > 0.1;
    }).length)).toBe(0);
    for (const left of [0, 200]) {
      const { drawn, rows, edge } = await page.locator('.cr').evaluate((table, left) => {
        table.scrollLeft = left;
        // Every printed text: its line, its color's kind, its middle and its right edge (moved by the sideways scroll).
        const texts = (root: Element, kind: string, shift: number) => {
          const found: { said: string; middle: number; end: number }[] = [], walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
          for (let node = walker.nextNode(); node; node = walker.nextNode()) for (const { index, 0: said } of node.textContent!.matchAll(/[^\n]+/g)) {
            const range = new Range();
            range.setStart(node, index);
            range.setEnd(node, index + said.length);
            const box = range.getBoundingClientRect();
            found.push({ said: `${kind} ${said}`, middle: (box.top + box.bottom) / 2, end: box.right + shift });
          }
          return found;
        };
        return {
          drawn: [...table.querySelectorAll<HTMLElement>('.cr-gutter > *')].flatMap(el => texts(el, el.dataset.kind!, 0)),
          rows: [...table.querySelectorAll<HTMLElement>('.cr-row')].flatMap(el => texts(el.querySelector(el.dataset.kind === 'hunk' ? '.cr-code' : '.cr-no')!, el.dataset.kind!, left)),
          edge: table.querySelector('.cr-gutter')!.getBoundingClientRect().left - table.getBoundingClientRect().left,
        };
      }, left);
      expect(drawn).toHaveLength(166);
      expect(drawn.map(line => line.said)).toEqual(rows.map(row => row.said));
      expect(Math.max(...drawn.map((line, i) => Math.abs(line.middle - rows[i].middle)))).toBeLessThan(0.25);
      expect(Math.max(...drawn.map((line, i) => Math.abs(line.end - rows[i].end)))).toBeLessThan(0.25);
      expect(edge).toBeCloseTo(0, 0);
    }
  }
});

test('light rows compare each changed pair once, also when its rows leave the page and come back', async ({ page }) => {
  await mount(page, [], {});
  const pairs = 300;
  const counts = await page.evaluate(async pairs => {
    const source = await (await fetch('/src/changes-rows.ts')).text();
    const { wordsWithSpaceDiff } = await import(/* @vite-ignore */ /["'](\/[^"']*\/diff\.js[^"']*)["']/.exec(source)![1]);
    const { diffRows, mountDiffRows, parsePatchFiles } = await import(/* @vite-ignore */ '/src/changes-rows.ts' as string);
    let compared = 0;
    const diff = wordsWithSpaceDiff.diff;
    wordsWithSpaceDiff.diff = function (...args: unknown[]) { compared++; return diff.apply(this, args); };
    const lines = (sign: string, word: string) => Array.from({ length: pairs }, (_, i) => `${sign}const ${word} = ${i};\n`).join('');
    const patch = `diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -1,${pairs} +1,${pairs} @@\n${lines('-', 'before')}${lines('+', 'after')}`;
    const host = document.body.appendChild(document.createElement('div'));
    host.style.cssText = 'height:300px;overflow:auto;--diff-line-height:20px';
    const marked: string[] = [];
    const mounted = mountDiffRows(host, diffRows(parsePatchFiles(patch).flatMap((p: any) => p.files)[0]), '', host, { compile: async () => undefined, paint() {}, mark(_: Element, side: string, spans: unknown[]) { if (spans.length) marked.push(side); }, forget() {}, dispose() {} });
    await mounted.ready;
    const seen: number[] = [];
    // Down and up twice: every block is drawn at least twice.
    for (const to of [1, 0, 1, 0]) {
      for (let step = 0; step <= 30; step++) {
        host.scrollTop = (to ? step : 30 - step) / 30 * host.scrollHeight;
        await new Promise(requestAnimationFrame);
        await new Promise(requestAnimationFrame);
      }
      seen.push(compared);
    }
    wordsWithSpaceDiff.diff = diff;
    mounted.dispose();
    return { seen, drawn: marked.length, sides: [...new Set(marked)].sort() };
  }, pairs);
  expect(counts.seen).toEqual([pairs, pairs, pairs, pairs]);
  expect(counts.sides).toEqual(['add', 'del']);
  expect(counts.drawn).toBeGreaterThan(2 * pairs);
});

for (const look of ['forced colours', 'more contrast']) test(`changed lines keep visible + and - signs in ${look}, also scrolled sideways`, async ({ page, browserName }) => {
  test.skip(browserName === 'webkit' && look === 'forced colours', 'Playwright cannot emulate forced colours in WebKit');
  await page.emulateMedia(look === 'forced colours' ? { forcedColors: 'active' } : { contrast: 'more' });
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': RICH.replaceAll('(1)', `(${'1'.repeat(400)})`) });
  await expect(page.locator('.cr-row')).toHaveCount(6);
  // How far the brightest and darkest pixels right of the line number (the gutter's end padding) are apart, 0 to 255.
  const contrast = async (kind: string) => {
    const clip = await page.locator(`.cr-gutter > [data-kind="${kind}"]`).first().evaluate(line => {
      const box = line.getBoundingClientRect(), width = parseFloat(getComputedStyle(line).paddingRight);
      return { x: box.right - width, y: box.top + 2, width, height: box.height - 4 };
    });
    const shot = await page.screenshot({ clip });
    return page.evaluate(async data => {
      const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
      const context = new OffscreenCanvas(bitmap.width, bitmap.height).getContext('2d')!;
      context.drawImage(bitmap, 0, 0);
      const green = context.getImageData(0, 0, bitmap.width, bitmap.height).data.filter((_, i) => i % 4 === 1);
      return Math.max(...green) - Math.min(...green);
    }, shot.toString('base64'));
  };
  for (const left of [0, 200]) {
    expect(await page.locator('.cr').evaluate((table, value) => { table.scrollLeft = value; return table.scrollLeft; }, left)).toBe(left);
    expect(await contrast('context')).toBeLessThan(10);
    expect(await contrast('add')).toBeGreaterThan(100);
    expect(await contrast('del')).toBeGreaterThan(100);
  }
  // The row's own sign is still what a screen reader gets, once, and is not drawn a second time.
  const read = (await page.locator('.cr').ariaSnapshot()).replace(/\s+/g, ' ');
  expect([read.match(/10 - const a/g)?.length, read.match(/10 \+ const a/g)?.length, read.match(/ \+ /g)?.length], read).toEqual([1, 1, 2]);
  expect(await page.locator('.cr-row:is([data-kind="add"],[data-kind="del"]) .cr-code').evaluateAll(codes => codes.map(code => getComputedStyle(code, '::before').color))).toEqual(Array(3).fill('rgba(0, 0, 0, 0)'));
});

/** Registered highlight ranges: changed words, and all of them. */
const ranges = (page: Page) => page.evaluate(() => {
  const groups = [...(CSS as any).highlights] as [string, Set<Range>][];
  const count = (own: typeof groups) => own.reduce((sum, [, group]) => sum + group.size, 0);
  return { words: count(groups.filter(([name]) => name.startsWith('pandacode-diff-word-'))), all: count(groups) };
});

test('light rows of a dense diff all stay, with bounded word marks that leave with the file', async ({ page }) => {
  // 16 changed words a line: about 8,000 marks if every line had its own.
  const pairs = 249, lines = (sign: string, word: string) => `${sign}${`${word}, `.repeat(16)}\n`.repeat(pairs);
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': `diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -1,${pairs} +1,${pairs} @@\n${lines('-', 'a')}${lines('+', 'b')}` });
  await expect(page.locator('.cr-row')).toHaveCount(2 * pairs);
  expect(await page.locator('.cr-row').evaluateAll(rows => rows.map(row => `${(row as HTMLElement).dataset.kind} ${row.querySelector('.cr-no')!.textContent} ${row.querySelector('.cr-code')!.textContent}`)))
    .toEqual([['del', 'a'], ['add', 'b']].flatMap(([kind, word]) => Array.from({ length: pairs }, (_, i) => `${kind} ${i + 1} ${`${word}, `.repeat(16)}`)));
  const { words, all } = await ranges(page);
  expect(words).toBeGreaterThan(2_000);
  expect(words).toBeLessThanOrEqual(4_096);
  expect(all).toBeLessThanOrEqual(8_192);
  await page.evaluate(() => (window as any).harness.view.update({ branch: 'main', isRepo: true, files: [] }));
  await expect.poll(() => ranges(page)).toEqual({ words: 0, all: 0 });
});

for (const left of ['one file', 'none']) test(`light rows of a file removed while its patch loads never mount or keep highlights (${left} left)`, async ({ page }) => {
  const text = (path: string) => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-const a = 1;\n+const a = 2;\n`;
  const [gone, kept] = ['a.ts', 'b.ts'].map(path => ({ path, index: ' ', working: 'M' }));
  await mount(page, [gone, kept], { 'a.ts': text('a.ts'), 'b.ts': text('b.ts') }, { hold: true });
  await expect.poll(() => loads(page)).toEqual(['a.ts:false', 'b.ts:false']);
  // The removed file's reply comes first, so once the kept file has its rows the late one has been handled too.
  await page.evaluate(({ kept, empty }) => {
    const h = (window as any).harness, release = h.pending.get('a.ts');
    if (empty) h.view.update({ branch: 'main', isRepo: true, files: [] }, undefined, { refetch: false });
    h.view.update({ branch: 'main', isRepo: true, files: [kept] }, undefined, { refetch: false });
    release();
    h.pending.get('b.ts')();
  }, { kept, empty: left === 'none' });
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(1, { timeout: 15_000 });
  await expect(page.locator('.cv-file[data-path="b.ts"] .cr-row')).toHaveCount(2);
  expect((await ranges(page)).words).toBe(2);
  const detached = () => page.evaluate(() => [...(CSS as any).highlights].flatMap(([, group]: [string, Set<Range>]) => [...group]).filter(range => !range.startContainer.isConnected).length);
  expect(await detached()).toBe(0);
  await page.evaluate(() => (window as any).harness.view.dispose());
  await expect(page.locator('.cr-row')).toHaveCount(0);
  expect(await ranges(page)).toEqual({ words: 0, all: 0 });
});

test('light rows share one range budget between syntax colors and word marks', async ({ page }) => {
  await mount(page, [], {});
  await page.evaluate(async () => {
    const { createRowHighlights } = await import(/* @vite-ignore */ '/src/diff-highlights.ts' as string);
    const rows = 100, runs = 120, own = createRowHighlights(async () => undefined);
    const host = document.body.appendChild(document.createElement('div'));
    host.style.cssText = 'position:fixed;inset:0;font-size:1px;line-height:2px';
    const spans = Array.from({ length: runs / 2 }, (_, i) => [i * 2, i * 2 + 1]);
    const packed = { lineOffsets: Uint32Array.of(0, runs), runEnds: Uint32Array.from({ length: runs }, (_, i) => i + 1), palette: Uint8Array.from({ length: runs }, (_, i) => 1 + i % 2) };
    for (let i = 0; i < rows; i++) {
      const code = host.appendChild(document.createElement('div'));
      code.textContent = 'x'.repeat(runs);
      own.mark(code, i % 2 ? 'add' : 'del', spans);
      own.paint(code, packed, 0);
    }
    (window as any).own = own;
  });
  await expect.poll(async () => { const { words, all } = await ranges(page); return all - words; }).toBeGreaterThan(2_000);
  const { words, all } = await ranges(page);
  expect(words).toBeGreaterThan(2_000);
  expect(all).toBeLessThanOrEqual(8_192);
  await page.evaluate(() => (window as any).own.dispose());
  expect(await ranges(page)).toEqual({ words: 0, all: 0 });
});

const WIDE = `diff --git a/x.ts b/x.ts\n--- a/x.ts\n+++ b/x.ts\n@@ -9,40 +9,41 @@ part\n${' keep\n'.repeat(39)}-const a = "${'W#'.repeat(150)}";\n+const b = "${'W#'.repeat(150)}";\n+${'W#'.repeat(150)}\n`;

for (const dir of ['ltr', 'rtl']) test(`light rows scroll sideways with the arrow keys, Home and End from their one Tab stop (${dir})`, async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 400 });
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': WIDE });
  await page.evaluate(dir => { document.documentElement.dir = dir; document.getElementById('host')!.style.height = '300px'; }, dir);
  await expect(page.locator('.cr-row')).toHaveCount(43);
  expect(await page.locator('.diff-viewer-content').evaluate(content => [content, ...content.querySelectorAll<HTMLElement>('*')].filter(el => (el as HTMLElement).tabIndex >= 0).length)).toBe(1);
  await page.locator('.diff-viewer-content').focus();
  const table = page.locator('.cr'), left = () => table.evaluate(el => el.scrollLeft), top = () => page.locator('.cv-body').evaluate(el => el.scrollTop);
  const start = await top(), end = await table.evaluate(el => el.scrollWidth - el.clientWidth);
  expect(end).toBeGreaterThan(200);
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowRight');
  // At once, with no glide, so it also suits reduced motion. Code runs left to right in every interface direction.
  expect(await left()).toBe(80);
  await page.keyboard.press('ArrowLeft');
  expect(await left()).toBe(40);
  await page.keyboard.press('Shift+ArrowRight');
  expect(await left()).toBe(40);
  await page.keyboard.press('End');
  expect(Math.abs(await left() - end)).toBeLessThanOrEqual(1);
  await page.keyboard.press('Home');
  expect(await left()).toBe(0);
  expect(await top()).toBe(start);
  // Held as a person would: WebKit's own key scrolling stops as the key comes up.
  await page.keyboard.press('ArrowDown', { delay: 150 });
  await expect.poll(top).toBeGreaterThan(start);
  expect(await left()).toBe(0);
});

test('light rows keep the focus ring over their line numbers', async ({ page }) => {
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': WIDE });
  await expect(page.locator('.cr-row')).toHaveCount(43);
  await page.locator('.cv-toggle').last().focus();
  await page.keyboard.press('Tab');
  while (!await page.evaluate(() => document.activeElement!.matches('.diff-viewer-content'))) await page.keyboard.press('Tab');
  const box = (await page.locator('.cv-file-body').boundingBox())!, y = Math.ceil(box.y) + 60;
  const left = await pixels(page, { x: Math.ceil(box.x), y, width: 1, height: 20 });
  expect(apart(left, await pixels(page, { x: Math.floor(box.x + box.width) - 1, y, width: 1, height: 20 }))).toBeLessThanOrEqual(1);
  expect(apart(left, await pixels(page, { x: Math.ceil(box.x) + 5, y, width: 1, height: 20 }))).toBeGreaterThan(50);
});

/** Every pixel of a clip, as [r, g, b] triples in one array. */
async function pixels(page: Page, clip: { x: number; y: number; width: number; height: number }): Promise<number[]> {
  const shot = (await page.screenshot({ clip })).toString('base64');
  return page.evaluate(async data => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
    const context = new OffscreenCanvas(bitmap.width, bitmap.height).getContext('2d')!;
    context.drawImage(bitmap, 0, 0);
    return [...context.getImageData(0, 0, bitmap.width, bitmap.height).data].filter((_, i) => i % 4 !== 3);
  }, shot);
}
const apart = (a: number[], b: number[]) => a.reduce((most, value, i) => Math.max(most, Math.abs(value - b[i])), a.length === b.length ? 0 : 255);

for (const look of ['dark', 'light', 'imported dark', 'imported light', 'more contrast', 'forced colours']) test(`light rows never show code through their line numbers, whose fill looks as before (${look})`, async ({ page, browserName }) => {
  test.skip(browserName === 'webkit' && look === 'forced colours', 'Playwright cannot emulate forced colours in WebKit');
  if (look === 'more contrast') await page.emulateMedia({ contrast: 'more' });
  if (look === 'forced colours') await page.emulateMedia({ forcedColors: 'active' });
  await mount(page, [{ path: 'x.ts', index: ' ', working: 'M' }], { 'x.ts': WIDE.replace(/( keep\n){39}/, ' keep\n').replace('-9,40 +9,41', '-9,2 +9,3') });
  await page.evaluate(async look => {
    // The harness page has only the base styles; in the app the cards and their colors come from these two.
    await import(/* @vite-ignore */ '/src/design-system.css' as string);
    await import(/* @vite-ignore */ '/src/redesign/inspector.css' as string);
    const root = document.documentElement;
    root.dataset.theme = look.endsWith('light') ? 'light' : 'dark';
    if (look.startsWith('imported')) {
      root.dataset.vsix = '';
      for (const [name, value] of Object.entries(look.endsWith('light') ? { '--bg': '#fdf6e3', '--text': '#586e75' } : { '--bg': '#282a36', '--text': '#f8f8f2' })) root.style.setProperty(name, value);
    }
    // The inspector's own surface.
    const host = document.getElementById('host')!, inspector = document.createElement('div');
    inspector.id = 'inspector';
    inspector.style.cssText = 'width:460px;background:var(--bg)';
    host.style.background = 'none';
    host.replaceWith(inspector);
    inspector.append(host);
  }, look);
  await expect(page.locator('.cr-row')).toHaveCount(5);
  await page.mouse.move(700, 800);
  const box = (await page.locator('.cr-gutter').boundingBox())!;
  // Clear of the card's rounded corners, whose edge pixels blend with whatever is inside.
  const clip = { x: Math.ceil(box.x), y: Math.ceil(box.y) + 12, width: Math.floor(box.width) - 1, height: Math.floor(box.height) - 24 };
  await page.evaluate(() => new Promise(resolve => setTimeout(resolve, 300)));
  const rest = await pixels(page, clip);
  await page.locator('.cr').evaluate(el => { el.scrollLeft = 200; });
  expect(apart(await pixels(page, clip), rest)).toBeLessThanOrEqual(1);
  // The see-through fill it had, over the same rows.
  await page.locator('.cr').evaluate(el => { el.scrollLeft = 0; });
  await page.addStyleTag({ content: '.cr-gutter{background:color-mix(in srgb,var(--text) 5%,transparent)!important}.cr-gutter::before,.cr-gutter::after{content:none!important}.cr-gutter>*{background:none!important}' });
  // Three layers against one: each may round differently, by the way the browser draws.
  expect(apart(await pixels(page, clip), rest)).toBeLessThanOrEqual(3);
});

test('light rows take their colors from the native highlighter', async ({ page }) => {
  // The browser preview's highlighter only colors patches.
  const text = 'diff --git a/x.patch b/x.patch\n--- a/x.patch\n+++ b/x.patch\n@@ -1,2 +1,3 @@\n @@ -1 +1 @@\n++added\n+-removed\n plain\n'.replace('-1,2 +1,3', '-1,2 +1,4');
  await mount(page, [{ path: 'x.patch', index: ' ', working: 'M' }], { 'x.patch': text });
  const colored = () => page.evaluate(() => [...(CSS as any).highlights].filter(([name]: [string]) => /^pandacode-diff-\d+$/.test(name)).flatMap(([, group]: [string, any]) => [...group].map(String)).sort());
  await expect.poll(colored).toEqual(['+added', '-removed', '@@ -1 +1 @@']);
});

test('a long diff keeps few rows mounted, holds its scroll height and reaches any line at every interface size', async ({ page }) => {
  const rows = 4001;
  await mount(page, [{ path: 'large.ts', index: ' ', working: 'M' }], { 'large.ts': patch('large.ts', rows - 1, 0) });
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(1);
  for (const scale of [1, 1.3]) {
    await page.evaluate(value => document.documentElement.style.setProperty('--ui-scale', String(value)), scale);
    const height = 19.2 * scale;
    expect(await page.locator('.cr-list').evaluate(el => el.getBoundingClientRect().height)).toBeCloseTo(rows * height, -2);
    for (const line of [3001, 1, rows]) {
      await page.locator('.cv-body').evaluate((body, top) => { body.scrollTop = top; }, (line - 1) * height - 200);
      const row = page.locator('.cr-row', { has: page.locator('.cr-no', { hasText: new RegExp(`^${line}$`) }) });
      await expect(row).toBeInViewport();
      expect(await page.locator('.cr-row').count()).toBeLessThan(rows / 4);
    }
  }
  // Rows of equal length: mounting other blocks never moves the sideways scroll range.
  expect(await page.locator('.cr').evaluate(el => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(1);
});

test('a long diff keeps its sideways position while its widest rows leave the page', async ({ page }) => {
  // Double-width characters, emoji and one character many columns wide: no count of characters gives their width.
  for (const wide of ['漢'.repeat(120), '👩‍💻🙂'.repeat(40), '﷽'.repeat(30)]) {
    const lines = Array.from({ length: 900 }, (_, i) => `+${i < 50 ? wide : `const value${i} = ${i};`}`);
    await mount(page, [{ path: 'wide.ts', index: ' ', working: 'M' }], { 'wide.ts': `diff --git a/wide.ts b/wide.ts\n--- a/wide.ts\n+++ b/wide.ts\n@@ -0,0 +1,900 @@\n${lines.join('\n')}\n` });
    await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(1);
    const table = page.locator('.cr'), body = page.locator('.cv-body');
    const left = await table.evaluate(el => { el.scrollLeft = el.scrollWidth; return el.scrollLeft; });
    expect(left).toBeGreaterThan(300);
    for (const at of [0.5, 1, 0]) {
      await body.evaluate((el, at) => { el.scrollTop = at * el.scrollHeight; }, at);
      const line = at === 0 ? 1 : at === 1 ? 900 : 450;
      await expect(page.locator('.cr-no', { hasText: new RegExp(`^${line}$`) })).toHaveCount(1);
      expect(Math.abs(await table.evaluate(el => el.scrollLeft) - left)).toBeLessThanOrEqual(1);
    }
    // The held width is only as wide as the rows were, and follows the interface size.
    const range = () => table.evaluate(el => el.scrollWidth / parseFloat(getComputedStyle(el).fontSize));
    const before = await range();
    await body.evaluate(el => { el.scrollTop = el.scrollHeight; });
    await expect(page.locator('.cr-no', { hasText: /^900$/ })).toHaveCount(1);
    await expect(page.locator('.cr-no', { hasText: /^1$/ })).toHaveCount(0);
    expect(Math.abs(await range() - before)).toBeLessThan(0.2);
    await page.evaluate(() => document.documentElement.style.setProperty('--ui-scale', '1.3'));
    expect(Math.abs(await range() - before)).toBeLessThan(0.2);
  }
});

test('disposing a long diff before its rows are first drawn settles ready', async ({ page }) => {
  await mount(page, [], {});
  expect(await page.evaluate(async () => {
    const { mountDiffRows } = await import(/* @vite-ignore */ '/src/changes-rows.ts' as string);
    const host = document.body.appendChild(document.createElement('div'));
    const rows = Array.from({ length: 900 }, (_, i) => ({ kind: 'add', no: i + 1, text: `line ${i}` }));
    const mounted = mountDiffRows(host, rows, '', host, { compile: async () => undefined, paint() {}, mark() {}, forget() {}, dispose() {} });
    mounted.dispose();
    return Promise.race([mounted.ready.then(() => 'ready'), new Promise(resolve => setTimeout(resolve, 2_000, 'pending'))]);
  })).toBe('ready');
});

test('a long diff colors the rows in view, holds few color ranges and drops them with the file', async ({ page }) => {
  // The browser preview's highlighter only colors patches; each row is one added line of a patch, so one range.
  const rows = 2_500;
  const text = `diff --git a/long.patch b/long.patch\n--- a/long.patch\n+++ b/long.patch\n@@ -0,0 +1,${rows} @@\n${Array.from({ length: rows }, (_, i) => `++line ${i + 1}`).join('\n')}\n`;
  await mount(page, [{ path: 'long.patch', index: ' ', working: 'M' }], { 'long.patch': text });
  await expect(page.locator('.diff-viewer[data-diff-engine="rows"][data-diff-state="ready"]')).toHaveCount(1);
  const state = () => page.evaluate(() => {
    const ranges = [...(CSS as any).highlights].filter(([name]: [string]) => /^pandacode-diff-\d+$/.test(name)).flatMap(([, group]: [string, any]) => [...group] as Range[]);
    const colored = new Set(ranges.map(range => range.startContainer.parentElement));
    const view = document.querySelector('.cv-body')!.getBoundingClientRect();
    const visible = [...document.querySelectorAll('.cr-row')].filter(row => { const box = row.getBoundingClientRect(); return box.bottom > view.top && box.top < view.bottom; });
    return {
      ranges: ranges.length, detached: ranges.filter(range => !range.startContainer.isConnected).length,
      lines: visible.map(row => Number(row.querySelector('.cr-no')!.textContent)),
      plain: visible.filter(row => !colored.has(row.querySelector('.cr-code'))).length,
    };
  });
  for (const [at, line] of [[0.5, rows / 2], [1, rows], [0, 1]]) {
    await page.locator('.cv-body').evaluate((el, at) => { el.scrollTop = at * (el.scrollHeight - el.clientHeight); }, at);
    await expect.poll(async () => { const now = await state(); return now.lines.includes(line) && now.lines.length > 10 && now.plain === 0; }).toBe(true);
    const now = await state();
    expect(now.ranges).toBeLessThan(rows / 4);
    expect(now.detached).toBe(0);
  }
  await page.evaluate(() => (window as any).harness.view.update({ branch: 'main', isRepo: true, files: [] }));
  await expect.poll(() => page.evaluate(() => (CSS as any).highlights.size)).toBe(0);
});

test('virtual diff rows and placeholders follow interface size and host CSS', async ({ page }) => {
  test.slow();
  // Go is a language only the engine colors, so these mount its virtualized rows.
  const paths = ['large-a.go', 'large-b.go'];
  const rows = 4001;
  await mount(page, paths.map(path => ({ path, index: ' ', working: 'M' })),
    Object.fromEntries(paths.map(path => [path, patch(path, rows - 1, 0)])));
  const scroller = page.locator('.cv-body');
  const diffs = page.locator('.diff-viewer diffs-container');
  const rowOne = '[data-content] [data-line="1"]';
  const firstRow = diffs.first().locator(rowOne);
  const placeholder = diffs.last().locator('[data-placeholder]');
  await expect(diffs).toHaveCount(2, { timeout: 30_000 });
  // Visit the second file so Pierre has observed it enter and leave the viewport.
  await diffs.last().evaluate(diff => {
    const body = diff.closest('.cv-body')!;
    body.scrollTop += diff.getBoundingClientRect().top - body.getBoundingClientRect().top;
  });
  await expect(diffs.last().locator(rowOne)).toBeVisible();
  await scroller.evaluate(body => { body.scrollTop = 0; });
  await expect(firstRow).toBeVisible();
  await expect(placeholder).toBeAttached();

  const deepLine = 3001;
  const deepRow = diffs.first().locator(`[data-content] [data-line="${deepLine}"]`);
  for (const [scale, rowHeight] of [[1, 19.2], [1.3, 24.96], [1.3, 27.25]]) {
    if (rowHeight === 27.25) {
      await page.addStyleTag({ content: '#host .diff-viewer { --diff-line-height: 27.25px; }' });
    } else {
      await page.evaluate(scale => document.documentElement.style.setProperty('--ui-scale', String(scale)), scale);
    }
    const height = ([row]: Element[]) => row?.getBoundingClientRect().height ?? 0;
    await expect.poll(() => firstRow.evaluateAll(height)).toBeCloseTo(rowHeight, 1);
    // The ResizeObserver rerender briefly detaches row 1, so read both heights in one poll.
    await expect.poll(async () => {
      const [rowPx, placeholderPx] = await Promise.all([firstRow.evaluateAll(height), placeholder.evaluateAll(height)]);
      if (!(rowPx > 0)) return Infinity;
      return Math.max(Math.abs(rowPx - rowHeight), Math.abs(placeholderPx / rows - rowPx));
    }, {
      message: 'Pierre should reserve the measured height for each offscreen row',
    }).toBeLessThan(0.15);
    await expect(firstRow).toBeVisible();

    // A late resize rerender can still detach row 1, so retry the scroll until it lands on a live row.
    await expect.poll(() => firstRow.evaluateAll(([row], line) => {
      if (!row || !row.isConnected) return false;
      const root = row.getRootNode();
      if (!(root instanceof ShadowRoot) || !root.host) return false;
      const body = root.host.closest('.cv-body');
      if (!body) return false;
      const first = row.getBoundingClientRect();
      if (!(first.height > 0)) return false;
      body.scrollTop += first.top - body.getBoundingClientRect().top + (line - 1) * first.height - 100;
      return true;
    }, deepLine)).toBe(true);
    await expect.poll(() => deepRow.evaluateAll(([row]) => {
      if (!row || !row.isConnected) return Infinity;
      const root = row.getRootNode();
      if (!(root instanceof ShadowRoot) || !root.host) return Infinity;
      const body = root.host.closest('.cv-body');
      if (!body) return Infinity;
      return Math.abs(row.getBoundingClientRect().top - body.getBoundingClientRect().top - 100);
    })).toBeLessThan(1);
    expect(await diffs.first().locator('[data-content] [data-line]').count()).toBeLessThan(rows / 4);
    await scroller.evaluate(body => { body.scrollTop = 0; });
    await expect(firstRow).toBeVisible();
  }
});

test('update keeps unchanged diffs mounted and re-mounts only changed patches', async ({ page }) => {
  test.slow();
  await mount(page, FILES, DIFFS);
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(5, { timeout: 15_000 });
  const viewer = (path: string) => `.cv-file[data-path="${path}"] .diff-viewer`;
  const same = (path: string) => page.evaluate(selector => (window as any).kept[selector] === document.querySelector(selector), viewer(path));
  const keep = () => page.evaluate(selectors => { (window as any).kept = Object.fromEntries(selectors.map(s => [s, document.querySelector(s)])); }, FILES.map(f => viewer(f.path)));
  await keep();
  const before = (await loads(page)).length;
  // The identical status object never refetches.
  await page.evaluate(() => { const h = (window as any).harness; h.view.update(h.status); });
  expect((await loads(page)).length).toBe(before);
  // A new status object quietly refetches loaded paths; identical text re-mounts nothing.
  await page.evaluate(files => (window as any).harness.view.update({ branch: 'main', isRepo: true, files }), FILES);
  await expect.poll(async () => (await loads(page)).length).toBe(before + 5);
  for (const file of FILES) expect(await same(file.path)).toBe(true);
  // Same status codes but new text: only that file's viewer is replaced, with the new content.
  await page.evaluate(text => { const h = (window as any).harness; h.diffs['src/app/main.ts'] = text; h.view.update({ ...h.status }, undefined, { refetch: true }); }, patch('src/app/main.ts', 6, 1));
  await expect(page.locator(viewer('src/app/main.ts'))).toHaveCount(1);
  await expect.poll(() => same('src/app/main.ts')).toBe(false);
  await expect(page.locator('.cv-file[data-path="src/app/main.ts"] .cv-stat')).toHaveText('+6-1');
  await expect(page.locator('.cv-adds')).toHaveText('+12');
  await expect.poll(() => page.evaluate(selector => document.querySelector(selector)?.textContent ?? '', viewer('src/app/main.ts'))).toContain('added5');
  for (const file of FILES.filter(f => f.path !== 'src/app/main.ts')) expect(await same(file.path)).toBe(true);
  // A status code change refetches just that path from the other side.
  const mark = (await loads(page)).length;
  const changed = FILES.map(f => f.path === 'src/app/main.ts' ? { ...f, index: 'M', working: ' ' } : f);
  await page.evaluate(files => (window as any).harness.view.update({ branch: 'main', isRepo: true, files }, undefined, { refetch: false }), changed);
  await expect.poll(async () => (await loads(page)).slice(mark)).toEqual(['src/app/main.ts:true']);
  expect(await same('README.md')).toBe(true);
  await page.evaluate(files => (window as any).harness.view.update({ branch: 'main', isRepo: true, files }, undefined, { refetch: false }), changed.filter(f => f.path !== 'README.md'));
  await expect(page.locator('.cv-file')).toHaveCount(4);
  await expect(page.locator('.cv-files')).toHaveText('4 files');
});

test('narrow panels keep trailing folders, keep code unbroken (scrolls) and slim hunk headers', async ({ page }) => {
  const path = 'packages/frontend/src/components/settings/Account.tsx';
  const long = `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,2 +1,2 @@\n keep\n-a\n+            const message = "averyveryverylongunbrokenstringliteralthatmustwrapsomewhereinsideitselfok";\n@@ -40,2 +40,2 @@ second\n keep2\n-b\n+c\n`;
  await page.setViewportSize({ width: 440, height: 600 });
  await mount(page, [{ path, index: ' ', working: 'M' }], { [path]: long });
  await page.addStyleTag({ content: '#host { width: 400px !important; }' });
  const dir = page.locator('.cv-dir');
  await expect(dir).toHaveAttribute('title', 'packages/frontend/src/components/settings');
  await expect.poll(() => dir.textContent()).toMatch(/^…\/(?:[a-z]+\/)*settings$/);
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(1, { timeout: 15_000 });
  const { overflows, wraps, separator } = await page.evaluate(() => {
    const table = document.querySelector<HTMLElement>('.cr')!, line = table.querySelector<HTMLElement>('[data-kind="add"] .cr-code')!;
    return { overflows: table.scrollWidth > table.clientWidth, wraps: getComputedStyle(line).whiteSpace !== 'pre', separator: table.querySelector('[data-kind="hunk"]')!.getBoundingClientRect().height };
  });
  expect(overflows).toBe(true);
  expect(wraps).toBe(false);
  expect(separator).toBeLessThanOrEqual(21);
  await page.screenshot({ path: 'test-results/changes-view-narrow.png', clip: { x: 0, y: 0, width: 410, height: 260 } });
});

test('collapses per file and all at once', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  const main = page.locator('.cv-file[data-path="src/app/main.ts"]');
  await main.locator('.cv-toggle').click();
  await expect(main).toHaveClass(/collapsed/);
  await expect(main.locator('.cv-file-body')).toBeHidden();
  await expect(main.locator('.cv-toggle')).toHaveAttribute('aria-expanded', 'false');
  await page.getByRole('button', { name: 'Collapse all' }).click();
  await expect(page.locator('.cv-file.collapsed')).toHaveCount(5);
  await page.getByRole('button', { name: 'Expand all' }).click();
  await expect(page.locator('.cv-file.collapsed')).toHaveCount(0);
});

test('collapsing a file scrolled past brings its header to the top of an offset list', async ({ page }) => {
  // The list's scroller sits below the window top (as in the inspector): a header just
  // above the scroller is still inside the window, so it must be measured against the scroller.
  const files = ['src/a.ts', 'src/b.ts', 'src/c.ts'].map(path => ({ path, index: ' ', working: 'M' }));
  const diffs = Object.fromEntries(files.map(f => [f.path, patch(f.path, 120, 0)]));
  await page.setViewportSize({ width: 800, height: 900 });
  await mount(page, files, diffs);
  await page.evaluate(() => { const host = document.getElementById('host')!; host.style.marginTop = '240px'; host.style.height = '500px'; });
  const file = page.locator('.cv-file[data-path="src/b.ts"]');
  await expect(file.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(1, { timeout: 15_000 });
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(3, { timeout: 15_000 });
  // Scroll so the file's top is 120px above the scroller's top, but still below the window's top.
  await page.evaluate(() => {
    const body = document.querySelector<HTMLElement>('.cv-body')!;
    const el = document.querySelector<HTMLElement>('.cv-file[data-path="src/b.ts"]')!;
    body.scrollTop += el.getBoundingClientRect().top - body.getBoundingClientRect().top + 120;
  });
  const offset = () => page.evaluate(() => {
    const body = document.querySelector<HTMLElement>('.cv-body')!;
    const el = document.querySelector<HTMLElement>('.cv-file[data-path="src/b.ts"]')!;
    return { above: el.getBoundingClientRect().top - body.getBoundingClientRect().top, inWindow: el.getBoundingClientRect().top };
  });
  const before = await offset();
  expect(Math.round(before.above)).toBe(-120);
  expect(before.inWindow).toBeGreaterThan(0);
  await file.locator('.cv-toggle').click();
  await expect(file).toHaveClass(/collapsed/);
  await expect.poll(async () => Math.abs((await offset()).above)).toBeLessThan(1);
  expect(await page.evaluate(() => window.scrollY)).toBe(0);
});

test('scope menu filters staged and unstaged changes', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.locator('.cv-scope').click();
  await pick(page, 'staged');
  await expect(page.locator('.cv-scope-label')).toHaveText('Staged');
  await expect(page.locator('.cv-file .cv-name')).toHaveText(['both.ts', 'new-file.ts']);
  await expect.poll(async () => (await loads(page)).includes('src/both.ts:true')).toBe(true);
  await page.locator('.cv-scope').click();
  await pick(page, 'unstaged');
  await expect(page.locator('.cv-file .cv-name')).toHaveText(['todo.txt', 'README.md', 'main.ts', 'both.ts']);
});

test('menus stage, unstage, open and copy without reaching the document', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.evaluate(() => document.addEventListener('click', e => { if ((e.target as HTMLElement).closest('#host')) (window as any).leaked = true; }));
  await page.getByRole('button', { name: 'More actions' }).click();
  const menu = await page.evaluate(() => (window as any).harness.lastMenu.items.map((i: any) => i.label));
  expect(menu).toEqual(['Stage all', 'Unstage all', 'Commit…', 'Commit with AI…', 'Refresh']);
  await pick(page, 'stage-all');
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'unstage-all');
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'refresh');
  await page.locator('.cv-file[data-path="src/both.ts"] [data-cv-action="file-menu"]').click();
  expect(await page.evaluate(() => (window as any).harness.lastMenu.items.map((i: any) => i.label))).toEqual(['Stage file', 'Unstage file', 'Open file', 'Copy path']);
  await pick(page, 'open');
  const log = (await calls(page)).filter(c => c[0] !== 'loadDiff' && c[0] !== 'choose');
  expect(log).toEqual([
    ['stage', ['src/app/main.ts', 'README.md', 'notes/todo.txt', 'src/both.ts'], true],
    ['stage', ['src/new-file.ts', 'src/both.ts'], false],
    ['refresh'],
    ['openFile', 'src/both.ts'],
  ]);
  expect(await page.evaluate(() => (window as any).leaked)).toBeUndefined();
});

test('inline commit bar submits with the shortcut and cancels on Escape', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'commit');
  const input = page.getByRole('textbox', { name: 'Commit message' });
  await expect(input).toBeFocused();
  const submit = page.locator('.cv-commit-submit');
  await expect(submit).toBeDisabled();
  await input.fill('Tidy changes view');
  await expect(submit).toBeEnabled();
  await page.screenshot({ path: 'test-results/changes-view-commit.png', clip: { x: 0, y: 0, width: 470, height: 200 } });
  // Enter starts a body line; the shortcut commits.
  await input.press('Enter');
  await input.press('Enter');
  await expect(page.locator('.cv-commit')).toBeVisible();
  await input.pressSequentially('A body line.');
  await input.press('Control+Enter');
  await expect(page.locator('.cv-commit')).toBeHidden();
  expect((await calls(page)).find(c => c[0] === 'commit')).toEqual(['commit', 'Tidy changes view\n\nA body line.']);
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'commit');
  await input.fill('discard');
  await input.press('Escape');
  await expect(page.locator('.cv-commit')).toBeHidden();
  await page.evaluate(files => (window as any).harness.view.update({ branch: 'main', isRepo: true, files }), FILES.filter(f => f.index === ' ' || f.index === '?'));
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'commit');
  await input.fill('nothing staged');
  await expect(submit).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Write a commit message with AI' })).toBeDisabled();
});

test('writes a commit message with AI and commits the edited text', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'ai-commit');
  const input = page.getByRole('textbox', { name: 'Commit message' });
  await expect(input).toHaveValue('feat: a generated message');
  await expect(input).toBeFocused();
  await expect(page.locator('.cv-ai')).not.toHaveAttribute('aria-busy', 'true');
  await input.fill('feat: edited by hand');
  await input.press('Control+Enter');
  expect((await calls(page)).find(c => c[0] === 'commit')).toEqual(['commit', 'feat: edited by hand']);
});

test('the spark asks before replacing words the user typed', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'commit');
  const input = page.getByRole('textbox', { name: 'Commit message' });
  const spark = page.getByRole('button', { name: 'Write a commit message with AI' });
  await input.fill('my own words');
  await spark.click();
  expect(await page.evaluate(() => (window as any).harness.lastMenu.title)).toBe('Replace your message?');
  await expect(input).toHaveValue('my own words');
  await pick(page, 'replace');
  await expect(input).toHaveValue('feat: a generated message');
  // A message the agent wrote is regenerated without asking.
  await spark.click();
  await expect.poll(async () => (await calls(page)).filter(c => c[0] === 'generate').length).toBe(2);
});

test('the shortcut cannot commit a message while a new one is being written', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'ai-commit');
  const input = page.getByRole('textbox', { name: 'Commit message' });
  await expect(input).toHaveValue('feat: a generated message');
  // The next run never finishes, but the box still shows the first message.
  await page.evaluate(() => { (window as any).harness.message = new Promise(() => {}); });
  await page.getByRole('button', { name: 'Write a commit message with AI' }).click();
  await expect(page.locator('.cv-ai')).toHaveAttribute('aria-busy', 'true');
  await input.press('Control+Enter');
  await expect(page.locator('.cv-commit')).toBeVisible();
  expect((await calls(page)).some(c => c[0] === 'commit')).toBe(false);
});

test('a failed run keeps the message and reports it', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.evaluate(() => { (window as any).harness.generateError = 'Claude Code is not installed.'; });
  await page.getByRole('button', { name: 'More actions' }).click();
  await pick(page, 'ai-commit');
  const input = page.getByRole('textbox', { name: 'Commit message' });
  await expect.poll(async () => (await calls(page)).some(c => c[0] === 'notify')).toBe(true);
  await expect(input).toHaveValue('');
  await expect(page.locator('.cv-ai')).not.toHaveAttribute('aria-busy', 'true');
});

test('shows clean, not-a-repo, error and per-file failure states', async ({ page }) => {
  await mount(page, [], {});
  await expect(page.locator('.cv-state')).toHaveText('Working tree clean');
  await page.evaluate(() => (window as any).harness.view.update({ branch: '', isRepo: false, files: [] }));
  await expect(page.locator('.cv-state')).toHaveText('Not a Git repository');
  await page.evaluate(() => (window as any).harness.view.update(null, 'git status failed'));
  await expect(page.locator('.cv-state-error')).toContainText('git status failed');
  await page.locator('.cv-state-error').getByRole('button', { name: 'Retry' }).click();
  expect((await calls(page)).some(c => c[0] === 'refresh')).toBe(true);
  await page.evaluate(() => {
    const h = (window as any).harness;
    h.diffs['bad.ts'] = new Error('diff exploded');
    h.view.update({ branch: 'main', isRepo: true, files: [{ path: 'bad.ts', index: ' ', working: 'M' }] });
  });
  await expect(page.locator('.cv-file .cv-error')).toContainText('diff exploded');
  await page.evaluate(() => { (window as any).harness.diffs['bad.ts'] = 'diff --git a/bad.ts b/bad.ts\n--- a/bad.ts\n+++ b/bad.ts\n@@ -1 +1 @@\n-a\n+b\n'; });
  await page.locator('.cv-file .cv-error').getByRole('button', { name: 'Retry' }).click();
  await expect(page.locator('.cv-file .cv-stat')).toHaveText('+1-1');
});

test('passes truncation to the viewer and strips the marker', async ({ page }) => {
  await mount(page, [{ path: 'big.ts', index: ' ', working: 'M' }], { 'big.ts': `${patch('big.ts', 2, 0)}\n\n[Preview truncated at 256 KiB]\n` });
  await expect(page.locator('.cv-file')).toHaveAttribute('data-truncated', 'true');
  await expect(page.locator('.diff-viewer-status')).toContainText('shortened', { timeout: 15_000 });
  await expect(page.locator('.cv-file .cv-stat')).toHaveText('+2');
});

test('a hidden list gives back its diff viewers and mounts them again when shown', async ({ page }) => {
  test.slow();
  // HIDDEN_RELEASE_MS in src/changes-view.ts.
  const HIDDEN_RELEASE_MS = 10_000;
  await page.clock.install();
  await mount(page, FILES, DIFFS);
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(5, { timeout: 15_000 });
  const before = (await loads(page)).length;
  // The list's own observer is older, so it has seen the hide, and set its timer, once this one is called.
  await page.evaluate(() => new Promise<void>(seen => {
    const host = document.getElementById('host')!;
    host.style.display = 'none';
    const observer = new ResizeObserver(() => { observer.disconnect(); seen(); });
    observer.observe(host);
  }));
  // A brief hide keeps the viewers.
  await page.clock.runFor(HIDDEN_RELEASE_MS / 2);
  await expect(page.locator('.diff-viewer')).toHaveCount(5);
  await page.clock.runFor(HIDDEN_RELEASE_MS);
  await expect(page.locator('.diff-viewer')).toHaveCount(0);
  await expect(page.locator('.cv-file .cv-placeholder')).toHaveCount(5);
  await page.evaluate(() => { document.getElementById('host')!.style.display = ''; });
  // Shown again: every file mounts from its kept patch, without loading it again.
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(5, { timeout: 15_000 });
  expect((await loads(page)).length).toBe(before);
  await expect(page.locator('.cv-file[data-path="src/app/main.ts"] .cv-stat')).toHaveText('+3-1');
});

test('a list that gains a size loads its diffs after the ResizeObserver delivery, not inside it', async ({ page }) => {
  // Loading inside the callback resizes the panel mid-delivery: WebKit then reports
  // "ResizeObserver loop completed with undelivered notifications" (the board's inspector, tests/subagents.spec.ts).
  await page.addInitScript(() => {
    const Native = window.ResizeObserver;
    window.ResizeObserver = class extends Native {
      constructor(callback: ResizeObserverCallback) {
        super((entries, observer) => {
          const calls = (window as any).harness?.calls as unknown[][] | undefined, before = calls?.length ?? 0;
          callback(entries, observer);
          if (calls?.slice(before).some(call => call[0] === 'loadDiff')) (window as any).loadedInResize = true;
        });
      }
    };
  });
  const errors: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto('/tests/fixtures/changes-view.html');
  await page.waitForFunction(() => (window as any).harnessReady);
  await page.evaluate(({ files, diffs }) => {
    const h = (window as any).harness;
    Object.assign(h.diffs, diffs);
    document.getElementById('host')!.style.display = 'none';
    h.mount();
    h.status = { branch: 'main', isRepo: true, files };
    h.view.update(h.status);
  }, { files: FILES, diffs: DIFFS });
  // Hidden: the rows' intersection records arrive with no size, so nothing loads and the list waits for one.
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  expect(await loads(page)).toEqual([]);
  await page.evaluate(() => { document.getElementById('host')!.style.display = ''; });
  await expect.poll(async () => (await loads(page)).length).toBe(FILES.length);
  await expect(page.locator('.diff-viewer[data-diff-state="ready"]')).toHaveCount(FILES.length, { timeout: 15_000 });
  expect(await page.evaluate(() => (window as any).loadedInResize ?? false)).toBe(false);
  expect(errors).toEqual([]);
});

test('Branch vs base keeps the scope menu open and fills in the base and commit choices', async ({ page }) => {
  await mount(page, FILES, DIFFS);
  await page.locator('.cv-scope').click();
  expect(await page.evaluate(() => (window as any).harness.lastMenu.items.map((i: any) => i.id))).toEqual(['all', 'unstaged', 'staged', 'branch']);
  await pick(page, 'branch');
  // The menu is told to stay open for this pick, and receives the loaded branches and commits.
  expect(await page.evaluate(() => (window as any).harness.lastMenu.live.keepOpen('branch'))).toBe(true);
  await expect.poll(async () => (await page.evaluate(() => (window as any).harness.lastMenu.items.map((i: any) => i.id))).join()).toBe('all,unstaged,staged,branch,base:main,base:release,commit:,commit:' + 'a'.repeat(40) + ',commit:' + 'b'.repeat(40));
  await expect(page.locator('.cv-scope-label')).toHaveText('vs main');
  expect((await calls(page)).filter(c => c[0] === 'compareFiles')).toEqual([['compareFiles', 'main', '']]);
  // Choosing a commit narrows the comparison and the button names it.
  await pick(page, 'commit:' + 'a'.repeat(40));
  await expect(page.locator('.cv-scope-label')).toHaveText('main · aaaaaaa');
  await expect(page.locator('.cv-file .cv-name')).toHaveText(['a.ts']);
  expect(await page.evaluate(() => (window as any).harness.lastMenu.live.keepOpen('commit:x'))).toBe(false);
});
