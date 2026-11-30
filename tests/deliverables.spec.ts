import { expect, test, type Page } from '@playwright/test';

const transcript = (page: Page) => page.getByRole('log', { name: 'Conversation', exact: true });
const review = (page: Page) => page.locator('.change-review-dialog');
const strip = (page: Page) => transcript(page).locator('.turn-deliverables');
const errors = new WeakMap<Page, string[]>();
/** A turn that wrote a substantial new document (docs/plan.md) beside a plain code edit. */
const deliverable = (id = 'fixture-change') => ({ attributed: true, id, files: [
  { path: 'docs/plan.md', status: 'added', additions: 40, deletions: 0 },
  { path: 'src/feature.ts', status: 'modified', additions: 1, deletions: 1 },
], additions: 41, deletions: 1, truncated: false, concurrent: false });
/** A turn that extended an existing document well past the edit bar. */
const edited = (id = 'fixture-change') => ({ attributed: true, id, files: [
  { path: 'docs/notes.md', status: 'modified', additions: 70, deletions: 5 },
], additions: 70, deletions: 5, truncated: false, concurrent: false });
const patch = (path = 'docs/plan.md') => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -0,0 +1 @@\n+# planned\n`;
const plan = '# Plan\n\nA document worth reading.\n\n## Steps\n\n- write the plan\n- ship it\n';

async function install(page: Page, config: { messages?: any[]; details?: Record<string, any>; failReads?: string[] } = {}): Promise<void> {
  const runtimeErrors: string[] = []; errors.set(page, runtimeErrors);
  page.on('pageerror', error => { if (!error.message.startsWith('ResizeObserver loop')) runtimeErrors.push(error.message); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /async function invoke\(command, args\) \{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `async function invoke(command, args) {
      window.__deliverablesTest ??= { calls: [], messages: ${JSON.stringify(config.messages ?? null)}, details: ${JSON.stringify(config.details ?? {})}, failReads: ${JSON.stringify(config.failReads ?? [])}, invoke, emit: event => agent(event) };
      const fixture = window.__deliverablesTest;
      fixture.calls.push({ command, args: structuredClone(args) });
      // A path in failReads no longer reads (deleted since the turn); the app must show a note, not crash.
      if (command === 'read_file' && fixture.failReads.includes(args.path)) throw new Error('No such file');
      // The fixture turn's document exists on this computer, rendered first when it is read.
      if ((command === 'workspace_file_stamp' || command === 'read_file') && args.path === 'docs/plan.md') {
        return command === 'workspace_file_stamp' ? 'plan-stamp-1' : ${JSON.stringify(plan)};
      }
      if (command === 'get_messages' && args.sessionId === 'session-2' && fixture.messages) return { messages: structuredClone(fixture.messages), hasOlder: false };
      if (command === 'turn_change_diff' && Object.hasOwn(fixture.details, args.changeId + ':' + args.path)) return structuredClone(fixture.details[args.changeId + ':' + args.path]);
    `) });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await expect.poll(() => page.evaluate(() => Boolean((window as any).__deliverablesTest))).toBe(true);
}
const history = (changes: any) => [
  { id: 201, sessionId: 'session-2', role: 'user', content: 'Write up the plan.', createdAt: 100, turnDurationMs: 1000, turnChanges: changes },
  { id: 202, sessionId: 'session-2', role: 'assistant', content: 'The plan is written.', createdAt: 1100 },
];
async function selectFixture(page: Page): Promise<void> {
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
}
/** Puts the strip mid-viewport: minimal scrolling parks it under the header, where the action dock floats. */
const centerStrip = (page: Page) => strip(page).evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }));

test.afterEach(async ({ page }) => { expect(errors.get(page) ?? []).toEqual([]); });

test.describe('deliverables strip', () => {
  test('lists the turn\'s new document with Read and Diff beside the changes foot', async ({ page }) => {
    await install(page, { messages: history(deliverable()), details: { 'fixture-change:docs/plan.md': { path: 'docs/plan.md', patch: patch(), binary: false, truncated: false } } });
    await selectFixture(page);
    const row = strip(page).locator('.turn-deliverable');
    await expect(row).toHaveCount(1);
    await expect(row).toContainText('plan.md');
    await expect(row).toContainText('+40');
    await expect(row.locator('.change-path')).toHaveAttribute('title', 'docs/plan.md');
    await expect(transcript(page).locator('.turn-card-foot')).toContainText('2 changed files');
    // Read opens the document rendered, like opening it from the Files tab.
    await centerStrip(page);
    await row.getByRole('button', { name: 'Read docs/plan.md' }).click();
    const viewer = page.locator('.document-viewer');
    await expect(viewer.locator('.doc-reader h1')).toHaveText('Plan');
    await expect(page.locator('#file-panel').getByRole('button', { name: 'Edit', exact: true })).toBeVisible();
    await page.locator('#file-panel').getByRole('button', { name: 'Hide editor' }).click();
    // Diff opens the turn's saved diff straight on the document.
    await centerStrip(page);
    await strip(page).getByRole('button', { name: 'View the diff for docs/plan.md' }).click();
    await expect(review(page)).toBeVisible();
    await expect(review(page).locator('.change-review-filename')).toHaveText('docs/plan.md');
    await expect(review(page).locator('.change-review-viewer')).toContainText('# planned');
  });

  test('dismissal hides the strip and keeps it hidden across redraws and thread switches', async ({ page }) => {
    await install(page, { messages: history(deliverable()), details: { 'fixture-change:docs/plan.md': { path: 'docs/plan.md', patch: patch(), binary: false, truncated: false } } });
    await selectFixture(page);
    await expect(strip(page)).toBeVisible();
    await centerStrip(page);
    await strip(page).getByRole('button', { name: 'Dismiss documents from this turn' }).click();
    await expect(strip(page)).toHaveCount(0);
    // The changes foot stays; only the documents went.
    await expect(transcript(page).locator('.turn-card-foot')).toBeVisible();
    // A redraw (another task's rows, then back) keeps the strip dismissed.
    await page.locator('.task-item:not(.selected)').first().click();
    await selectFixture(page);
    await expect(transcript(page).locator('.turn-card-foot')).toBeVisible();
    await expect(strip(page)).toHaveCount(0);
  });

  test('a code-only turn draws no strip', async ({ page }) => {
    await install(page, { messages: history({ attributed: true, id: 'fixture-change', files: [
      { path: 'src/feature.ts', status: 'modified', additions: 400, deletions: 2 },
    ], additions: 400, deletions: 2, truncated: false, concurrent: false }) });
    await selectFixture(page);
    await expect(transcript(page).locator('.turn-card-foot')).toBeVisible();
    await expect(strip(page)).toHaveCount(0);
  });

  test('a turn that edited markdown under the edit bar draws no strip', async ({ page }) => {
    await install(page, { messages: history({ attributed: true, id: 'fixture-change', files: [
      { path: 'docs/notes.md', status: 'modified', additions: 40, deletions: 2 },
      { path: 'docs/deleted.md', status: 'deleted', additions: 0, deletions: 300 },
    ], additions: 40, deletions: 302, truncated: false, concurrent: false }) });
    await selectFixture(page);
    await expect(transcript(page).locator('.turn-card-foot')).toBeVisible();
    await expect(strip(page)).toHaveCount(0);
  });

  test('an edited document over the edit bar joins the strip captioned Updated', async ({ page }) => {
    await install(page, { messages: history(edited()) });
    await selectFixture(page);
    const row = strip(page).locator('.turn-deliverable');
    await expect(row).toHaveCount(1);
    await expect(row).toContainText('notes.md');
    await expect(row).toContainText('+70');
    await expect(row).toContainText('Updated');
    await expect(row.locator('.turn-deliverable-updated')).toHaveText('Updated');
  });

  test('Preview expands a rendered excerpt inline; collapse and redraws keep it without re-reading', async ({ page }) => {
    await install(page, { messages: history(deliverable()), details: { 'fixture-change:docs/plan.md': { path: 'docs/plan.md', patch: patch(), binary: false, truncated: false } } });
    await selectFixture(page);
    const row = strip(page).locator('.turn-deliverable');
    const preview = row.getByRole('button', { name: 'Preview docs/plan.md' });
    const excerpt = () => strip(page).locator('.turn-deliverable-excerpt');
    const reads = () => page.evaluate(() => (window as any).__deliverablesTest.calls.filter((call: any) => call.command === 'read_file').length);
    const before = await reads();
    await centerStrip(page);
    await preview.click();
    await expect(excerpt()).toBeVisible();
    await expect(preview).toHaveAttribute('aria-expanded', 'true');
    await expect(excerpt().locator('h1')).toHaveText('Plan');
    await expect(excerpt()).toContainText('A document worth reading.');
    const loaded = await reads();
    expect(loaded).toBeGreaterThan(before);
    // Collapse hides without re-reading; expanding again reuses the rendered excerpt.
    await centerStrip(page);
    await preview.click();
    await expect(excerpt()).toBeHidden();
    await expect(preview).toHaveAttribute('aria-expanded', 'false');
    await centerStrip(page);
    await preview.click();
    await expect(excerpt().locator('h1')).toHaveText('Plan');
    expect(await reads()).toBe(loaded);
    // A redraw (another task's rows, then back) keeps the preview open and filled, still without re-reading.
    await page.locator('.task-item:not(.selected)').first().click();
    await selectFixture(page);
    await expect(excerpt()).toBeVisible();
    await expect(excerpt().locator('h1')).toHaveText('Plan');
    await expect(strip(page).getByRole('button', { name: 'Preview docs/plan.md' })).toHaveAttribute('aria-expanded', 'true');
    expect(await reads()).toBe(loaded);
  });

  test('a preview whose file no longer reads shows an error note, not a crash', async ({ page }) => {
    await install(page, { messages: history({ attributed: true, id: 'fixture-change', files: [
      { path: 'docs/gone.md', status: 'added', additions: 60, deletions: 0 },
    ], additions: 60, deletions: 0, truncated: false, concurrent: false }), failReads: ['docs/gone.md'] });
    await selectFixture(page);
    await centerStrip(page);
    await strip(page).getByRole('button', { name: 'Preview docs/gone.md' }).click();
    await expect(strip(page).locator('.turn-deliverable-excerpt-note')).toHaveText('Could not load preview');
    // The strip and its buttons stay usable; the failed read is reported in the region only.
    await expect(strip(page).getByRole('button', { name: 'Read docs/gone.md' })).toBeVisible();
    await expect(strip(page).locator('.turn-deliverable-excerpt')).toBeVisible();
  });
});

test.describe('deliverable auto-open', () => {
  const preRun = [{ id: 201, sessionId: 'session-2', role: 'user', content: 'Write up the plan.', createdAt: 100 }];
  const setAutoOpen = (page: Page, on: boolean) => page.evaluate(on => localStorage.setItem('pandacode.autoOpenDeliverables', on ? 'true' : 'false'), on);
  const openTabs = (page: Page) => page.locator('#file-tabs [role="tab"]');
  const readsOf = (page: Page, path: string) => page.evaluate(path => ((window as any).__deliverablesTest.calls as { command: string; args: { path?: string } }[])
    .filter(call => call.command === 'read_file' && call.args.path === path).length, path);
  /** A live turn on the visible fixture task: a reply streams, the change set lands, the run finishes.
   * The saved history is what the host would have persisted, so the swap draws the strip from it. */
  async function runTurn(page: Page, changes: any, savedMessages: any[]): Promise<void> {
    await page.evaluate(({ changes, savedMessages }) => {
      const fixture = (window as any).__deliverablesTest;
      fixture.messages = savedMessages;
      fixture.emit({ sessionId: 'session-2', kind: 'text', text: 'Writing it up now.' });
      fixture.emit({ sessionId: 'session-2', kind: 'turn_changes', text: '', data: { messageId: 203, turnChanges: changes } });
      fixture.emit({ sessionId: 'session-2', kind: 'done', text: '' });
    }, { changes, savedMessages });
  }

  test('with the setting on, a run whose turn created one document opens it rendered', async ({ page }) => {
    await install(page, { messages: preRun });
    await setAutoOpen(page, true);
    await selectFixture(page);
    await runTurn(page, deliverable(), history(deliverable()));
    await expect(page.locator('.document-viewer .doc-reader h1')).toHaveText('Plan');
    await expect(openTabs(page).filter({ hasText: 'plan.md' })).toHaveCount(1);
    // The strip still draws beside the changes foot; the open is on top of it, not instead of it.
    await expect(strip(page).locator('.turn-deliverable')).toHaveCount(1);
  });

  test('with the setting off (the default), the same finish keeps every document closed', async ({ page }) => {
    await install(page, { messages: preRun });
    await selectFixture(page);
    await runTurn(page, deliverable(), history(deliverable()));
    await expect(strip(page).locator('.turn-deliverable')).toHaveCount(1);
    await expect(openTabs(page)).toHaveCount(0);
    await expect(page.locator('.document-viewer')).toHaveCount(0);
    expect(await readsOf(page, 'docs/plan.md')).toBe(0);
  });

  test('a turn that produced two documents opens neither', async ({ page }) => {
    await install(page, { messages: preRun });
    await setAutoOpen(page, true);
    await selectFixture(page);
    const two = { attributed: true, id: 'fixture-change', files: [
      { path: 'docs/plan.md', status: 'added', additions: 40, deletions: 0 },
      { path: 'docs/other.md', status: 'added', additions: 50, deletions: 0 },
    ], additions: 90, deletions: 0, truncated: false, concurrent: false };
    await runTurn(page, two, history(two));
    await expect(strip(page).locator('.turn-deliverable')).toHaveCount(2);
    await expect(openTabs(page)).toHaveCount(0);
    await expect(page.locator('.document-viewer')).toHaveCount(0);
    expect(await readsOf(page, 'docs/plan.md')).toBe(0);
    expect(await readsOf(page, 'docs/other.md')).toBe(0);
  });

  test('one change set auto-opens at most once, even when its snapshot arrives again', async ({ page }) => {
    await install(page, { messages: preRun });
    await setAutoOpen(page, true);
    await selectFixture(page);
    const changes = deliverable();
    await runTurn(page, changes, history(changes));
    await expect(page.locator('.document-viewer .doc-reader h1')).toHaveText('Plan');
    // The reader closes the document; a re-sent snapshot and a second done must not shove it back.
    await page.getByRole('button', { name: 'Close plan.md' }).click();
    await expect(openTabs(page)).toHaveCount(0);
    await runTurn(page, changes, history(changes));
    await expect(strip(page).locator('.turn-deliverable')).toHaveCount(1);
    await expect(openTabs(page)).toHaveCount(0);
    await expect(page.locator('.document-viewer')).toHaveCount(0);
  });
});
