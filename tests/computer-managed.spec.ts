import { expect, test, type Page } from '@playwright/test';

/** The organization's lock on computer use (native `computer::managed`, mock `__previewComputerManaged`). */
const settings = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });
const approval = (page: Page) => page.getByRole('dialog', { name: /wants to (use|read)/ });
const REFUSED = 'Refused: Computer use is turned off by your organization.';
const BOOT_TIMEOUT = 20_000;
/** Calls a computer command the way the window does (same module instance as the app under Vite). */
const invoke = (page: Page, command: string, args: Record<string, unknown> = {}) =>
  page.evaluate(([name, payload]) => import('/src/preview-computer.ts').then(m => m.invokeComputer(name as string, payload as Record<string, unknown>)).then(value => ({ value }), (error: Error) => ({ error: error.message })), [command, args] as const);

async function openApp(page: Page): Promise<void> {
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled({ timeout: BOOT_TIMEOUT });
}

test('the managed lock disables the switch, refuses changes and lifts cleanly', async ({ page }) => {
  await openApp(page);
  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await expect(enable).toBeEnabled();
  await expect(panel).not.toContainText(REFUSED.replace('Refused: ', ''));
  await enable.click();
  await expect(enable).toBeChecked();

  // Native reads the lock on the next computer_status (here: the window regaining focus).
  await page.evaluate(() => { (window as any).__previewComputerStatus({ accessibility: false, allowedApps: [{ bundleId: 'com.apple.Notes', name: 'Notes' }] }, { silent: true }); (window as any).__previewComputerManaged(true); window.dispatchEvent(new Event('focus')); });
  await expect(enable).toBeDisabled();
  await expect(enable).not.toBeChecked();
  await expect(panel.locator('.setting-row').first()).toContainText('Computer use is turned off by your organization.');

  // Native refuses every change, so every control is locked, and no agent-facing "Refused:" reaches the page.
  for (const name of ['Allow terminal apps', 'Allow screenshots']) await expect(panel.getByRole('switch', { name })).toBeDisabled();
  await expect(panel.getByRole('button', { name: 'Grant Accessibility' })).toBeDisabled();
  await expect(panel.getByRole('button', { name: 'Remove Notes' })).toBeDisabled();
  await expect(panel.getByText(/^Refused:/)).toHaveCount(0);

  // The lock lifted: the saved setting (on) shows again, with Always allow paused by the stop the lock made.
  await page.evaluate(() => { (window as any).__previewComputerManaged(false); window.dispatchEvent(new Event('focus')); });
  await expect(enable).toBeEnabled();
  await expect(enable).toBeChecked();
  await expect(panel.locator('.computer-apps-paused')).toBeVisible();
});

test('the lock coming on ends open prompts and answers like native', async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }, { silent: true }));
  expect((await invoke(page, 'computer_status')).value).toMatchObject({ managed: false, enabled: true, stoppedSince: false });
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' }));
  await expect(approval(page)).toBeVisible();

  // The hook alone sends nothing: native has no watcher, it reads on computer_status.
  await page.evaluate(() => (window as any).__previewComputerManaged(true));
  await expect(approval(page)).toBeVisible();

  const status = (await invoke(page, 'computer_status')).value;
  expect(status).toMatchObject({ managed: true, enabled: false, stoppedSince: true, hotkey: { registered: false } });
  await expect(approval(page)).toBeHidden();
  expect(await invoke(page, 'computer_set_settings', { settings: { enabled: true } })).toEqual({ error: REFUSED });
  expect(await invoke(page, 'computer_request_permission', { kind: 'accessibility' })).toEqual({ error: REFUSED });
  // Stop and reads stay available.
  expect((await invoke(page, 'computer_stop')).error).toBeUndefined();
  expect((await invoke(page, 'computer_activity')).error).toBeUndefined();
});

test('under the managed lock, Settings → Computer use does not promise forced isolation', async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => { (window as any).__previewComputerManaged(true); window.dispatchEvent(new Event('focus')); });
  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('switch', { name: 'Enable computer use' })).toBeDisabled();
  await expect(panel.locator('.computer-forced-isolation')).toHaveCount(0);
});
