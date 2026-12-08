import { expect, test, type Page } from '@playwright/test';
import { type BootWindow, slowProviders, answered, paintedBeforeProviders, release, sent, sentHarnesses, deployToVercel, heldCorrection } from './helpers';

/* Deploy (and a GitHub task) acts on the draft its New task press opens. While a press waits for the harness list, the
 * same press again settles with it, and a press dropped for a later one settles without a draft: neither writes its
 * brief into, or sends from, the thread that happens to be open. A last-launch list with nothing installed keeps every
 * press waiting for the real list, however long it takes. */
const NOTHING_INSTALLED = [{ id: 'claude', name: 'Claude Code', installed: false, models: [] }];
async function heldWithCloud(page: Page): Promise<void> {
  await slowProviders(page, NOTHING_INSTALLED, true);
  await page.addInitScript(() => { (window as BootWindow).__cloudConnected = true; });
  await page.goto('/');
  await paintedBeforeProviders(page);
}

test('Deploy pressed while a New task waits for the list writes its brief only into the new draft', async ({ page }) => {
  test.setTimeout(30_000);
  await heldWithCloud(page);
  const prompt = page.locator('#prompt');
  const before = await prompt.getAttribute('data-session-id'), typed = await prompt.inputValue();
  const button = page.locator('.sidebar-actions .new-task-button');
  await button.click();
  await expect(button).toHaveAttribute('aria-busy', 'true');
  await deployToVercel(page);
  // Both presses wait for the list: the open thread keeps its text and nothing is sent from it.
  await page.waitForTimeout(400);
  await expect(prompt).toHaveAttribute('data-session-id', before!);
  await expect(prompt).toHaveValue(typed);
  expect(await sent(page)).toEqual([]);
  await release(page);
  await expect.poll(async () => (await sent(page)).length, { timeout: 10_000 }).toBe(1);
  const [deploy] = await sent(page);
  expect(deploy.sessionId).not.toBe(before);
  expect(deploy.text).toMatch(/^Deploy this project to Vercel\./);
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0), 'one draft for both presses').toBe(1);
  await page.waitForTimeout(300);
  expect(await sent(page)).toHaveLength(1);
});

test('a Deploy press dropped for a later New task writes nothing anywhere', async ({ page }) => {
  test.setTimeout(30_000);
  await heldWithCloud(page);
  const prompt = page.locator('#prompt');
  const before = await prompt.getAttribute('data-session-id');
  // New chat waits for the list; Deploy (a New task in this project) queues behind it.
  await page.locator('.sidebar-actions .new-chat-button').click();
  await deployToVercel(page);
  // From a thread in another project, its New task replaces the queued Deploy press.
  await page.locator('#navigation').getByRole('button', { name: /^pandacode .*Explore the project/ }).click();
  await expect(prompt).not.toHaveAttribute('data-session-id', before!);
  const elsewhere = await prompt.getAttribute('data-session-id'), typed = await prompt.inputValue();
  await page.locator('.sidebar-actions .new-task-button').click();
  await release(page);
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__drafts ?? 0), { timeout: 10_000, message: "project-2's draft" }).toBe(1);
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  await expect(prompt).not.toHaveAttribute('data-session-id', elsewhere!);
  await page.waitForTimeout(500);
  await expect(prompt).toHaveValue('');
  expect(await sent(page)).toEqual([]);
  // The thread that was open keeps its text.
  await page.locator('#navigation').getByRole('button', { name: /^pandacode .*Explore the project/ }).click();
  await expect(prompt).toHaveAttribute('data-session-id', elsewhere!);
  await expect(prompt).toHaveValue(typed);
});

test('a deliberate Send retries a rejected automatic harness save', async ({ page }) => {
  test.setTimeout(60_000);
  const draft = await heldCorrection(page, { openPicker: false });
  const prompt = page.locator('#prompt');
  const toast = page.locator('#toast');
  const text = 'Keep this prompt until an installed harness is saved';
  await prompt.fill(text);

  const configured = { sessionId: draft, provider: 'claude' };
  for (const [index, error] of ['Automatic harness save failed', 'Automatic harness retry failed'].entries()) {
    await prompt.press('Enter');
    await expect.poll(() => page.evaluate(() => {
      const w = window as BootWindow;
      return { held: Boolean(w.__releaseConfigure), configured: w.__configured, sent: w.__sent ?? [] };
    })).toEqual({ held: true, configured: Array(index + 1).fill(configured), sent: [] });
    await page.evaluate(error => {
      const w = window as BootWindow;
      const release = w.__releaseConfigure!;
      w.__releaseConfigure = undefined;
      w.__holdConfigure = true;
      release(error);
    }, error);
    await expect(toast).toContainText(error);
    await expect(toast).toBeVisible();
    await expect(prompt).toHaveValue(text);
    expect(await sent(page)).toEqual([]);
  }

  await prompt.press('Enter');
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure)).toBe('function');
  expect(await sent(page)).toEqual([]);
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(prompt).toHaveValue('');
  expect(await sent(page)).toEqual([{ sessionId: draft, text }]);
  expect(await sentHarnesses(page)).toEqual([{ provider: 'claude', model: 'sonnet' }]);
});

test('Deploy during a held correction sends its brief exactly once after the correction', async ({ page }) => {
  test.setTimeout(45_000);
  const draft = await heldCorrection(page, { deploy: true });
  await expect(page.locator('#prompt')).toHaveValue(/^Deploy this project to Vercel\./);
  expect(await sent(page)).toEqual([]);
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(async () => (await sent(page)).length, { timeout: 10_000 }).toBe(1);
  expect((await sent(page))[0]).toMatchObject({ sessionId: draft, text: expect.stringMatching(/^Deploy this project to Vercel\./) });
  await page.waitForTimeout(600);
  expect(await sent(page)).toHaveLength(1);
});


test('Send pressed twice during a held correction sends the user draft exactly once', async ({ page }) => {
  test.setTimeout(45_000);
  const draft = await heldCorrection(page);
  await page.keyboard.press('Escape');
  await page.locator('#prompt').fill('Keep this send while the harness is corrected');
  await page.locator('#prompt').press('Enter');
  await page.locator('#prompt').press('Enter');
  expect(await sent(page)).toEqual([]);
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(async () => (await sent(page)).length, { timeout: 10_000 }).toBe(1);
  expect((await sent(page))[0]).toEqual({ sessionId: draft, text: 'Keep this send while the harness is corrected' });
  await page.waitForTimeout(600);
  expect(await sent(page)).toHaveLength(1);
});

async function refreshHarnesses(page: Page, ids: string[]): Promise<void> {
  await page.evaluate(ids => { (window as BootWindow).__refreshedHarnesses = ids; }, ids);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]')
    .filter((provider: { installed: boolean }) => provider.installed).map((provider: { id: string }) => provider.id))).toEqual(ids);
  await settings.getByRole('button', { name: 'Back to the workspace' }).click();
}

for (const action of ['Send', 'Deploy', 'Send with no installed harness'] as const) {
  test(`${action} waiting on a held correction uses the latest Settings catalog`, async ({ page }) => {
    test.setTimeout(45_000);
    const draft = await heldCorrection(page, { deploy: action === 'Deploy' });
    if (action !== 'Deploy') await page.keyboard.press('Escape');
    const noHarness = action === 'Send with no installed harness';
    await refreshHarnesses(page, noHarness ? [] : ['codex']);

    const prompt = page.locator('#prompt');
    const text = 'Keep this message through the harness refresh';
    if (action === 'Deploy') {
      await expect(prompt).toHaveValue(/^Deploy this project to Vercel\./);
    } else {
      await prompt.fill(text);
      await prompt.press('Enter');
      await prompt.press('Enter');
    }
    expect(await sent(page)).toEqual([]);
    await page.evaluate(holdNext => {
      const w = window as BootWindow;
      const release = w.__releaseConfigure!;
      w.__releaseConfigure = undefined;
      w.__holdConfigure = holdNext;
      release();
    }, !noHarness);

    if (noHarness) {
      await expect(page.locator('.composer-inline-note')).toHaveText(/This agent is not installed/);
      await expect(prompt).toHaveValue(text);
      expect(await sent(page)).toEqual([]);
      await prompt.press('Enter');
      await expect(page.locator('.composer-inline-note')).toHaveText(/This agent is not installed/);
      await expect(prompt).toHaveValue(text);
      expect(await sent(page)).toEqual([]);
      expect(await page.evaluate(() => (window as BootWindow).__configured)).toEqual([{ sessionId: draft, provider: 'claude' }]);
      return;
    }
    await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure)).toBe('function');
    expect(await sent(page)).toEqual([]);
    await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
    await expect.poll(() => sent(page)).toEqual([{
      sessionId: draft, text: action === 'Deploy' ? expect.stringMatching(/^Deploy this project to Vercel\./) : text,
    }]);
    expect(await sentHarnesses(page)).toEqual([{ provider: 'codex', model: 'default' }]);
    expect(await page.evaluate(() => (window as BootWindow).__configured)).toEqual([
      { sessionId: draft, provider: 'claude' }, { sessionId: draft, provider: 'codex' },
    ]);
    await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'codex');
  });
}

/* Enter submits the text in the composer at that moment. When the send has to wait (a harness save, a correction), an
 * edit meanwhile cancels that submit and the edited draft stays put; Enter again sends the edit, once. */
async function editWhileSaving(page: Page, draft: string): Promise<void> {
  const prompt = page.locator('#prompt');
  const later = 'A later revision I have not submitted';
  await prompt.fill(later);
  await page.evaluate(() => (window as BootWindow).__releaseExplicit!());
  await page.waitForTimeout(600);
  expect(await sent(page)).toEqual([]);
  await expect(prompt).toHaveValue(later);
  await expect(prompt).toHaveAttribute('data-session-id', draft);
  await prompt.press('Enter');
  await expect.poll(async () => (await sent(page)).length).toBe(1);
  expect((await sent(page))[0]).toEqual({ sessionId: draft, text: later });
  await page.waitForTimeout(500);
  expect(await sent(page)).toHaveLength(1);
}

test('an edit during the explicit harness save after correction cancels that Send and keeps the edit', async ({ page }) => {
  test.setTimeout(45_000);
  const draft = await heldCorrection(page);
  await page.evaluate(() => { (window as BootWindow).__holdExplicit = true; });
  const menu = page.locator('.model-menu');
  await menu.locator('[role="tab"][data-view="h:codex"]').click();
  await menu.locator('[role="option"]:not([disabled])').first().click();
  await page.locator('#prompt').fill('Message submitted by Enter');
  await page.locator('#prompt').press('Enter');
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseExplicit)).toBe('function');
  await editWhileSaving(page, draft);
});

test('an edit during an ordinary harness save cancels that Send and keeps the edit', async ({ page }) => {
  test.setTimeout(45_000);
  await slowProviders(page);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeVisible({ timeout: 15_000 });
  await expect.poll(() => answered(page), { timeout: 20_000 }).not.toBeNull();
  const thread = (await prompt.getAttribute('data-session-id'))!;
  await page.evaluate(() => { (window as BootWindow).__holdExplicit = true; });
  await prompt.fill('The text I pressed Enter for');
  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await menu.locator('[role="tab"][data-view="h:codex"]').click();
  await menu.locator('[role="option"]:not([disabled])').first().click();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseExplicit)).toBe('function');
  await prompt.press('Enter');
  await page.waitForTimeout(100);
  expect(await sent(page)).toEqual([]);
  await editWhileSaving(page, thread);
});
