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

test('virtual diff rows and placeholders follow interface size and host CSS', async ({ page }) => {
  test.slow();
  const paths = ['large-a.ts', 'large-b.ts'];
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
  await expect.poll(() => page.evaluate(selector => document.querySelector(selector)?.querySelector('diffs-container')?.shadowRoot?.textContent ?? '', viewer('src/app/main.ts'))).toContain('added5');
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
  const metrics = () => page.evaluate(() => {
    const root = document.querySelector('diffs-container')!.shadowRoot!;
    const line = root.querySelector<HTMLElement>('[data-content] [data-line-type="change-addition"]')!;
    const separator = root.querySelector<HTMLElement>('[data-content] [data-separator="metadata"]')!;
    return { wordBreak: getComputedStyle(line).wordBreak, firstRow: line.getClientRects()[0] && line.querySelector('span')!.getClientRects()[0].top - line.getBoundingClientRect().top, separator: separator.getBoundingClientRect().height };
  });
  await expect.poll(async () => (await metrics()).wordBreak).not.toBe('break-all');
  const { separator } = await metrics();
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
  await page.evaluate(() => { document.getElementById('host')!.style.display = 'none'; });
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
