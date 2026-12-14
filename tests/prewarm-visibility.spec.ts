import { expect, test, type Page } from '@playwright/test';
import { PREWARM_DWELL_MS, PREWARM_STREAM_END_MS } from '../src/prewarm-policy';

const warmRequests = (page: Page) => page.evaluate(() => {
  const hints = (window as Window & { __previewHints: { prewarmRequests?: { reason: string }[] } }).__previewHints;
  return (hints.prewarmRequests ?? []).map(request => request.reason);
});

async function pauseClock(page: Page): Promise<void> {
  const start = Date.parse('2026-11-08T12:00:00Z');
  await page.clock.install({ time: start });
  await page.clock.pauseAt(start + 1_000);
  await page.addInitScript(() => localStorage.setItem('pandacode.prewarmClaude', '1'));
}

test('warm-up waits for a fresh dwell after Settings uncovers the conversation', async ({ page }) => {
  await pauseClock(page);
  await page.goto('/');
  const pane = page.locator('.conversation-pane');
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled();
  await expect(pane).toBeVisible();

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await expect(settings).toBeVisible();
  await expect(pane).toBeHidden();
  await page.clock.runFor(1_500);
  expect(await warmRequests(page)).toEqual([]);

  await settings.getByRole('button', { name: 'Back to the workspace' }).click();
  await expect(pane).toBeVisible();
  await page.clock.runFor(800);
  expect(await warmRequests(page)).toEqual([]);
  await page.clock.runFor(400);
  await expect.poll(() => warmRequests(page)).toEqual(['dwell']);
});

for (const covered of [false, true]) {
  test(`re-enabling warm-up starts a fresh dwell ${covered ? 'after the dialog closes' : 'when the conversation is visible'}`, async ({ page }) => {
    await pauseClock(page);
    await page.goto('/');
    await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled();

    // Settings is inline in the preview. Exercise the same setter with and without a native dialog.
    await page.evaluate(async ({ modulePath, covered }) => {
      const { setPrewarmEnabled } = await import(modulePath);
      if (covered) {
        const dialog = document.createElement('dialog');
        dialog.textContent = 'Settings';
        document.body.append(dialog);
        dialog.showModal();
      }
      setPrewarmEnabled(false);
      setPrewarmEnabled(true);
    }, { modulePath: '/src/prewarm.ts', covered });

    if (covered) {
      const dialog = page.locator('dialog[open]');
      await expect(dialog).toBeVisible();
      await page.clock.runFor(PREWARM_DWELL_MS + 500);
      expect(await warmRequests(page)).toEqual([]);
      await dialog.evaluate((element: HTMLDialogElement) => element.close());
    }

    await page.clock.runFor(PREWARM_DWELL_MS - 200);
    expect(await warmRequests(page)).toEqual([]);
    await page.clock.runFor(500);
    await expect.poll(() => warmRequests(page)).toEqual(['dwell']);
  });
}

for (const covered of [false, true]) {
  test(`run-end warm-up ${covered ? 'skips a conversation covered by a modal' : 'runs with the conversation visible'}`, async ({ page }) => {
    await pauseClock(page);
    await page.goto('/?shortreply');
    const field = page.getByRole('textbox', { name: 'Message your coding agent' });
    await expect(field).toBeEnabled();
    await field.fill('Run the tests');
    await field.press('Enter');
    const stop = page.getByRole('button', { name: 'Stop task', exact: true });
    await expect(stop).toBeVisible();
    await page.clock.runFor(3_000);
    await expect(stop).toBeHidden();
    expect(await warmRequests(page)).toEqual(['typing']);

    if (covered) {
      await page.evaluate(() => {
        const modal = document.createElement('dialog');
        modal.textContent = 'Covering the conversation';
        document.body.append(modal);
        modal.showModal();
      });
      await expect(page.locator('dialog[open]')).toBeVisible();
      await expect(page.locator('.conversation-pane')).toBeVisible();
    }
    await page.clock.runFor(PREWARM_STREAM_END_MS + 500);
    expect(await warmRequests(page)).toEqual(covered ? ['typing'] : ['typing', 'stream-end']);
  });
}

test('an unsaved warm-up opt-out keeps its Settings warning until a save succeeds', async ({ page }) => {
  await pauseClock(page);
  // Expose the desktop-only switch while keeping the preview's simulated agent and IPC.
  await page.route('**/src/settings.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const desktopGuard = /nativeDesktop\s*\?\s*switchRow\(["']prewarm-claude["']/;
    expect(source).toMatch(desktopGuard);
    await route.fulfill({ response, body: source.replace(desktopGuard, match => match.replace('nativeDesktop', '!webMode')) });
  });
  await page.goto('/');
  const field = page.getByRole('textbox', { name: 'Message your coding agent' });
  await expect(field).toBeEnabled();
  await page.evaluate(() => {
    const setItem = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === 'pandacode.prewarmClaude' && value === '0') throw new DOMException('Storage unavailable', 'QuotaExceededError');
      setItem.call(this, key, value);
    };
  });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  const toggle = settings.locator('#prewarm-claude');
  await expect(toggle).toBeChecked();
  await toggle.uncheck();
  const warning = settings.getByRole('alert').filter({ hasText: /applies for this session/ });
  await expect(warning).toBeVisible();
  await expect(warning).toContainText('couldn’t be saved');
  await settings.getByRole('button', { name: 'Back to the workspace' }).click();
  await field.fill('Keep warm-up off');
  await page.clock.runFor(1_500);
  expect(await warmRequests(page)).toEqual([]);

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(toggle).not.toBeChecked();
  await expect(warning).toBeVisible();
  await toggle.check();
  await expect(warning).toBeHidden();
  await page.clock.runFor(PREWARM_DWELL_MS + 500);
  expect(await warmRequests(page)).toEqual([]);
  await settings.getByRole('button', { name: 'Back to the workspace' }).click();
  await page.clock.runFor(PREWARM_DWELL_MS + 500);
  await expect.poll(() => warmRequests(page)).toEqual(['dwell']);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(toggle).toBeChecked();
  await expect(warning).toBeHidden();
});
