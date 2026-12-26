import { expect, test, type Page } from '@playwright/test';

// The diff engine (@pierre/diffs worker pool and Shiki) starts only on real intent: a diff target hovered or focused,
// or a diff or code view mounting. It never starts on a timer, and it retires (its worker terminated) once no diff or
// code view has been mounted for a while; the next intent starts it again.

const LONG_IDLE = 60_000;
// RETIRE_AFTER_MS in src/diff-viewer.ts and HIDDEN_RELEASE_MS in src/changes-view.ts.
const RETIRE_AFTER_MS = 30_000;
const HIDDEN_RELEASE_MS = 10_000;

// At 920px or narrower a thread opens with the inspector closed, as when the user has closed it.
async function boot(page: Page, width = 900): Promise<void> {
  await page.setViewportSize({ width, height: 900 });
  await page.clock.install();
  await page.addInitScript(() => {
    const urls: string[] = [];
    (window as any).__workers = urls;
    (window as any).__terminated = 0;
    const Native = window.Worker;
    (window as any).Worker = class extends Native {
      constructor(url: string | URL, options?: WorkerOptions) { super(url, options); urls.push(String(url)); }
      terminate() { (window as any).__terminated++; super.terminate(); }
    };
  });
  await page.goto('/');
  await page.waitForSelector('html[data-ready]');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
}

const diffWorkers = (page: Page) => page.evaluate(() => ((window as any).__workers as string[]).filter(url => /diffs|worker\.js|worker-/i.test(url)).length);
const terminated = (page: Page) => page.evaluate(() => (window as any).__terminated as number);
/** Points at a change card, as hovering a turn's changes does. */
const hoverChanges = (page: Page) => page.evaluate(() => {
  const card = document.createElement('section');
  card.className = 'turn-changes';
  document.body.append(card);
  card.dispatchEvent(new PointerEvent('pointerover', { bubbles: true }));
  card.remove();
});

test('with the inspector closed, no diff worker starts however long the app idles', async ({ page }) => {
  await boot(page);
  await expect(page.locator('#inspector')).toBeHidden();
  // Let git_status land (the preview checkout has changes), then idle for a long while.
  await page.clock.runFor(2_000);
  await page.clock.runFor(LONG_IDLE);
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await page.waitForTimeout(500);
  expect(await diffWorkers(page)).toBe(0);
});

test('hovering a change starts one worker, which retires when no diff mounts and restarts on the next hover', async ({ page }) => {
  test.slow();
  const engines: string[] = [];
  page.on('console', message => { if (message.text().startsWith('PandaCode diff engine:')) engines.push(message.text()); });
  await boot(page);
  await page.clock.runFor(2_000);
  expect(await diffWorkers(page)).toBe(0);
  await hoverChanges(page);
  await expect.poll(() => engines.length, { timeout: 15_000 }).toBe(1);
  // One worker in the pool, not one per core.
  expect(await diffWorkers(page)).toBe(1);
  expect(await terminated(page)).toBe(0);
  await page.clock.runFor(RETIRE_AFTER_MS + 1_000);
  await expect.poll(() => terminated(page)).toBe(1);
  await hoverChanges(page);
  await expect.poll(() => engines.length, { timeout: 15_000 }).toBe(2);
  expect(await diffWorkers(page)).toBe(2);
});

test('opening, pointing at and focusing the Changes panel never starts a diff worker; closing it gives back its rows', async ({ page }) => {
  test.slow();
  await boot(page);
  await page.clock.runFor(LONG_IDLE);
  await page.locator('#inspector-toggle').click();
  await expect(page.locator('#inspector')).toBeVisible();
  const ready = page.locator('#inspector-content .diff-viewer[data-diff-state="ready"]');
  await expect(ready.first()).toBeVisible({ timeout: 15_000 });
  await page.locator('#inspector-content .cv-file').first().hover();
  await page.locator('#inspector-content .diff-viewer-content').first().focus();
  await page.clock.runFor(LONG_IDLE);
  await page.waitForTimeout(500);
  expect(await diffWorkers(page)).toBe(0);
  // Off the thread first: its changed-files card, which closing uncovers, does prefetch the engine. The toggle can sit
  // under this narrow window's floating inspector, so it is pressed from the page.
  await page.mouse.move(5, 5);
  const toggle = () => page.locator('#inspector-toggle').evaluate(button => (button as HTMLElement).click());
  await toggle();
  await expect(page.locator('#inspector')).toBeHidden();
  await page.clock.runFor(HIDDEN_RELEASE_MS + 1_000);
  await expect(page.locator('#inspector-content .diff-viewer')).toHaveCount(0);
  await toggle();
  await expect(ready.first()).toBeVisible({ timeout: 15_000 });
  expect(await diffWorkers(page)).toBe(0);
});

test('a clean repo with Changes visible starts no diff workers after idle', async ({ page }) => {
  test.setTimeout(45_000);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace(/case ["']git_status["']\s*:/, '$& result = { ...checkoutGit(args.sessionId), files: [] }; break;');
    await route.fulfill({ response, body });
  });
  const viewerRequests: string[] = [];
  page.on('request', request => { if (request.url().includes('/src/diff-viewer.ts')) viewerRequests.push(request.url()); });
  await boot(page, 1440);
  await expect(page.locator('#inspector')).toBeVisible();
  await expect(page.locator('#inspector [role="tab"][aria-selected="true"]')).toHaveText('Changes');
  await expect(page.locator('#inspector-content')).toContainText('Working tree clean');
  await page.clock.runFor(LONG_IDLE);
  await page.waitForTimeout(500);
  expect(await diffWorkers(page)).toBe(0);
  expect(viewerRequests).toHaveLength(0);
});
