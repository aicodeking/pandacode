import { expect, test } from '@playwright/test';
import { settings, openApp, openComputerSettings } from './computer-use-helpers';

test('recent activity that fails to load offers Retry', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__computerFail = 'computer_activity'; });
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const list = panel.locator('.computer-activity-list');
  await expect(list.getByRole('alert')).toBeVisible();
  await list.getByRole('button', { name: 'Retry' }).click();
  await expect(panel.locator('.computer-activity-row')).toHaveCount(3);
  await expect(list.getByRole('alert')).toHaveCount(0);
});

test('a failed activity load keeps its heading on the card and a content-width Retry', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__computerFail = 'computer_activity'; });
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const list = panel.locator('.computer-activity-list');
  await expect(list.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  const retry = list.locator('.computer-activity-retry');
  const [retryBox, listBox] = [await retry.boundingBox(), await list.boundingBox()];
  expect(retryBox!.width).toBeLessThan(listBox!.width / 2);
  // Joined to its card like Permissions: the hidden log error sits below the card, not between.
  expect(await page.evaluate(() => {
    const style = (selector: string) => getComputedStyle(document.querySelector(selector)!);
    const heading = style('.computer-activity .settings-heading'), reference = style('#computer-permissions-heading');
    return [heading.minHeight, heading.borderTopWidth, reference.borderTopWidth !== '0px'];
  })).toEqual(await page.evaluate(() => {
    const reference = getComputedStyle(document.querySelector('#computer-permissions-heading')!);
    return [reference.minHeight, reference.borderTopWidth, true];
  }));
  await retry.click();
  await expect(panel.locator('.computer-activity-row')).toHaveCount(3);
});

test('a live entry during a failed load keeps the error and Retry up, then joins the list after Retry', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__computerFail = 'computer_activity'; });
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const list = panel.locator('.computer-activity-list');
  await expect(list.getByRole('alert')).toBeVisible();
  await page.evaluate(() => (window as any).__previewEmit('computer-activity', { at: Date.now(), sessionId: 's', agent: 'Codex', app: 'Notes', summary: 'Live while failed', ok: true }));
  await expect(list.getByRole('alert')).toBeVisible();
  await expect(list.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(panel.locator('.computer-activity-row')).toHaveCount(0);
  await list.getByRole('button', { name: 'Retry' }).click();
  await expect(panel.locator('.computer-activity-row')).toHaveCount(4);
  await expect(panel.locator('.computer-activity-row').first()).toContainText('Live while failed');
});

test('a computer row off a Mac host (web tab, other desktop) still reads as a computer row', async ({ page }) => {
  // Not a Mac host: the computer use UI (settings, prompts) never loads, but the trace rows do.
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { get: () => 'Linux x86_64' }));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    await route.fulfill({ response, body: `${source}
messages['session-1'].push({ id: 99001, sessionId: 'session-1', role: 'tool', createdAt: Date.now(), content: encodeTool({ id: 'web-act', name: 'pandacode_computer_act', status: 'completed', input: JSON.stringify({ app: 'Figma', actions: [{ type: 'click', ref: 'e5' }] }), output: '{"ok":true}' }) });
` });
  });
  let uiLoaded = false;
  page.on('request', request => { if (request.url().includes('/src/computer-ui.ts')) uiLoaded = true; });
  await openApp(page);
  const card = page.locator('[data-tool-name="pandacode_computer_act"]'), row = card.locator('> summary');
  await expect(card).toHaveAttribute('data-tool-family', 'computer');
  await expect(row.locator('.tool-trace-verb')).toHaveText('Clicked');
  await expect(row.locator('.tool-trace-object')).toHaveText('element e5 in Figma');
  expect(uiLoaded).toBe(false);
});
