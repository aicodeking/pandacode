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
const patch = (path = 'docs/plan.md') => `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -0,0 +1 @@\n+# planned\n`;
const plan = '# Plan\n\nA document worth reading.\n\n## Steps\n\n- write the plan\n- ship it\n';

async function install(page: Page, config: { messages?: any[]; details?: Record<string, any> } = {}): Promise<void> {
  const runtimeErrors: string[] = []; errors.set(page, runtimeErrors);
  page.on('pageerror', error => { if (!error.message.startsWith('ResizeObserver loop')) runtimeErrors.push(error.message); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /async function invoke\(command, args\) \{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `async function invoke(command, args) {
      window.__deliverablesTest ??= { calls: [], messages: ${JSON.stringify(config.messages ?? null)}, details: ${JSON.stringify(config.details ?? {})}, invoke, emit: event => agent(event) };
      const fixture = window.__deliverablesTest;
      fixture.calls.push({ command, args: structuredClone(args) });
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

  test('a turn that only edited markdown draws no strip', async ({ page }) => {
    await install(page, { messages: history({ attributed: true, id: 'fixture-change', files: [
      { path: 'docs/notes.md', status: 'modified', additions: 500, deletions: 2 },
      { path: 'docs/deleted.md', status: 'deleted', additions: 0, deletions: 300 },
    ], additions: 500, deletions: 302, truncated: false, concurrent: false }) });
    await selectFixture(page);
    await expect(transcript(page).locator('.turn-card-foot')).toBeVisible();
    await expect(strip(page)).toHaveCount(0);
  });
});
