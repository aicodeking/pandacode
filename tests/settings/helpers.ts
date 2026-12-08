import { expect, type Page } from '@playwright/test';

// Settings is a full page (a region over the workspace) with a vertical list of groups.
export const dialog = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
export const tab = (page: Page, name: string) => dialog(page).getByRole('tab', { name, exact: true });
export const panel = (page: Page, name: string) => dialog(page).getByRole('tabpanel', { name, exact: true });
export const back = (page: Page) => dialog(page).getByRole('button', { name: 'Back to the workspace', exact: true });
export const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });

export async function open(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      window.__settingsProviders ??= { calls: 0, hold: false, pending: false };
      window.__settingsSupport ??= { calls: 0, fail: false };
      if (command === 'configure_window_appearance') {
        (window.__windowAppearance ??= []).push(args);
        return { platform: 'macos', material: args.translucent ? 'liquidGlass' : 'solid' };
      }
      if (command === 'support_details') {
        window.__settingsSupport.calls++;
        if (window.__settingsSupport.fail) throw new Error('Support details unavailable');
      }
      if (command === 'list_providers') {
        const request = window.__settingsProviders;
        request.calls++;
        if (request.hold) {
          request.pending = true;
          await new Promise(resolve => request.release = resolve);
          request.pending = false;
        }
      }
      switch (command) {
    `) });
  });
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page.locator('html[data-ready]')).toHaveCount(1, { timeout: 15_000 });
  await expect(prompt(page)).toBeEnabled();
  await expect(page.locator('.task-item.selected')).toHaveCount(1);
}

export async function settings(page: Page): Promise<void> {
  // Under load the first shortcut can land before the keymap is wired: retry until the page opens.
  await expect(async () => {
    if (!(await dialog(page).isVisible())) await page.keyboard.press('Meta+,');
    await expect(dialog(page)).toBeVisible({ timeout: 2_000 });
  }).toPass({ timeout: 15_000 });
  await expect(dialog(page).getByRole('heading', { name: 'Settings', exact: true })).toBeVisible();
  await expect(tab(page, 'Recommended')).toHaveAttribute('aria-selected', 'true');
  await expect(tab(page, 'Recommended')).toBeFocused();
}
