import { expect, test, type Page } from '@playwright/test';
import { BOOT_TIMEOUT } from './computer-use-helpers';

const menu = (page: Page) => page.locator('.file-mention-menu:not([aria-hidden="true"])');
const draft = (page: Page) => page.locator('#app-mention-fixture');

// The real picker and app-mentions module over the preview's computer_status/computer_apps mocks; only file search is synthetic.
type Setup = { accessibility?: boolean; files?: number; apps?: boolean; filesFail?: boolean };
async function setup(page: Page, enabled: boolean, { accessibility = true, files = 1, apps = true, filesFail = false }: Setup = {}): Promise<void> {
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await page.evaluate(async ({ enabled, accessibility, files, apps, filesFail }) => {
    (window as any).__previewComputerStatus({ enabled, accessibility });
    (window as any).__computerCalls = [];
    const host = document.createElement('div');
    host.className = 'composer';
    host.style.cssText = 'position:fixed;bottom:45px;left:310px;width:650px;z-index:70;margin:0';
    host.innerHTML = '<textarea id="app-mention-fixture" aria-label="App reference draft"></textarea>';
    document.body.append(host);
    const textarea = host.querySelector('textarea')!;
    const moduleUrl = '/src/file-mentions.ts';
    const { mountFileMentions } = await import(moduleUrl);
    mountFileMentions(textarea, {
      contextKey: () => 'fixture',
      search: async (query: string) => { if (filesFail) throw new Error('File search failed.'); return [{ name: 'notes.md', path: 'docs/notes.md', isDir: false }, ...Array.from({ length: files - 1 }, (_, i) => ({ name: `code${i}.ts`, path: `src/code${i}.ts`, isDir: false }))]
        .filter(file => file.path.includes(query.toLowerCase())); },
      apps: () => apps,
    });
    textarea.focus();
  }, { enabled, accessibility, files, apps, filesFail });
}
const appCalls = (page: Page) => page.evaluate(() => (window as any).__computerCalls.filter((call: { command: string }) => call.command === 'computer_apps').length);

test('offers running apps in an Apps group and inserts a plain @AppName', async ({ page }) => {
  await setup(page, true);
  await draft(page).pressSequentially('Open @No');
  await expect(menu(page).locator('.file-mention-group')).toHaveText(['Apps', 'Files']);
  const app = menu(page).locator('.file-mention-app');
  await expect(app).toHaveCount(1);
  await expect(app).toContainText('Notes');
  // The native tooltip is the app's name, never the internal `app:` path.
  await expect(app).toHaveAttribute('title', 'Notes');
  // "No" starts an app's name, so the app leads and the file follows.
  await expect(menu(page).locator('.file-mention-option').first()).toContainText('Notes');
  await expect(menu(page).locator('.file-mention-option').nth(1)).toContainText('notes.md');
  await expect(menu(page).locator('.file-mention-status')).toHaveText('1 file · 1 app');
  // Group labels reach assistive tech through the options they head.
  await expect(menu(page).locator('.file-mention-option').first()).toHaveAccessibleDescription('Apps');
  await expect(menu(page).locator('.file-mention-option').nth(1)).toHaveAccessibleDescription('Files');
  // Apps lead, so neither the title nor the listbox's name says only "Project files".
  await expect(menu(page).locator('header strong')).toHaveText('Apps and files');
  await expect(menu(page).getByRole('listbox')).toHaveAccessibleName('Apps and files');
  await app.click();
  await expect(draft(page)).toHaveValue('Open @Notes ');
  await expect(menu(page)).toHaveCount(0);
  // Word prefixes match too, and the app list is cached between queries.
  await draft(page).pressSequentially('and @code');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Visual Studio Code/]);
  expect(await appCalls(page)).toBe(1);
});

test('with computer use off, offers no apps, only the file and one hint to turn computer use on', async ({ page }) => {
  await setup(page, false);
  await draft(page).pressSequentially('Open @No');
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(2);
  await expect(menu(page).locator('.file-mention-hint')).toHaveCount(1);
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
  await expect(menu(page).locator('.file-mention-group')).toHaveCount(0);
  await expect(menu(page).locator('header strong')).toHaveText('Project files');
  await expect(menu(page).getByRole('listbox')).toHaveAccessibleName('Project files');
  // A file beside the hint is still a mention.
  await expect(menu(page).locator('footer')).toContainText('Tab or ↵ mention');
  // The hint needs the running apps' names: one read for this off period.
  expect(await appCalls(page)).toBe(1);
  await expect(draft(page)).toHaveValue('Open @No');
});

test('Tab on a lone Turn on computer use hint does nothing; Enter and a click open Settings', async ({ page }) => {
  await setup(page, false);
  await draft(page).pressSequentially('Open @Saf');
  const hint = menu(page).locator('.file-mention-hint');
  await expect(hint).toHaveCount(1);
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(1);
  // Alone, the hint is no mention: Tab closes and Enter opens Settings, and the footer says so.
  await expect(menu(page).locator('.file-mention-status')).toHaveText('No matching files in this project.');
  await expect(menu(page).locator('footer')).toHaveText('↑ ↓ navigate↵ open Settings');
  await draft(page).press('Tab');
  await expect(page.locator('#computer-permissions-heading')).toHaveCount(0);
  await expect(draft(page)).toHaveValue('Open @Saf');
  await draft(page).focus();
  await draft(page).pressSequentially('a');
  await expect(hint).toBeVisible();
  // Enter waits out the search like any pick: once it settles, it opens the hint.
  await expect(menu(page).locator('.file-mention-status')).toHaveText('No matching files in this project.');
  await draft(page).press('Enter');
  await expect(page.locator('#computer-permissions-heading')).toBeVisible();
  await expect(draft(page)).toHaveValue('Open @Safa');
});

test('a click on a lone Turn on computer use hint opens Settings', async ({ page }) => {
  await setup(page, false);
  await draft(page).pressSequentially('Open @Saf');
  const hint = menu(page).locator('.file-mention-hint');
  await expect(hint).toBeVisible();
  await hint.click();
  await expect(page.locator('#computer-permissions-heading')).toBeVisible();
});

test('a lone hint row says no files match and follows a status change while it stays shown', async ({ page }) => {
  await setup(page, false);
  await draft(page).pressSequentially('Open @Saf');
  const hint = menu(page).locator('.file-mention-hint');
  await expect(hint).toContainText('Turn on computer use');
  await expect(menu(page).locator('.file-mention-status')).toHaveText('No matching files in this project.');
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, accessibility: false }));
  await draft(page).pressSequentially('a');
  await expect(hint).toContainText('Grant Accessibility');
  await expect(hint).toHaveAttribute('title', /^Grant Accessibility/);
});

test('a refused computer_status is not retried on every composer render', async ({ page }) => {
  // Web mode: native refuses computer_status as desktop-only, every time.
  await page.addInitScript(() => Object.defineProperty(window, '__computerFail', { get: () => 'computer_status', set: () => {}, configurable: true }));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: BOOT_TIMEOUT });
  // Computer use's lazy UI reads the status once as it installs (the busy chip is its last installer).
  await page.locator('.computer-busy-live').waitFor({ state: 'attached' });
  await page.waitForTimeout(300);
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  for (let i = 0; i < 5; i++) {
    await page.evaluate(() => window.dispatchEvent(new Event('pandacode-github-change')));
    await page.waitForTimeout(50);
  }
  const reads = await page.evaluate(() => (window as any).__computerCalls.filter((call: { command: string }) => call.command === 'computer_status').length);
  expect(reads).toBeLessThanOrEqual(1);
});

test('apps follow the first eight files when the query does not start an app name', async ({ page }) => {
  await setup(page, true, { files: 20 });
  await draft(page).pressSequentially('Open @code');
  const options = menu(page).locator('.file-mention-option');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Visual Studio Code/]);
  await expect(options.nth(8)).toHaveClass(/file-mention-app/);
  await expect(options.nth(7)).not.toHaveClass(/file-mention-app/);
  await expect(menu(page).locator('.file-mention-group')).toHaveText(['Apps', 'More files']);
});

test('offers no apps without Accessibility or for a task that is not local', async ({ page }) => {
  await setup(page, true, { accessibility: false });
  await draft(page).pressSequentially('Open @No');
  // Computer use is on but can't read apps: one hint, opening the Computer use page (Permissions is at its top).
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(2);
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
  const hint = menu(page).locator('.file-mention-hint');
  await expect(hint).toContainText('Grant Accessibility');
  await hint.click();
  await expect(page.locator('#computer-permissions-heading')).toBeVisible();
  await expect(page.getByRole('button', { name: 'Grant Accessibility' })).toBeVisible();

  // A cloud or remote-device task: the picker never asks (the live composer may still refresh its hint).
  await setup(page, true, { apps: false });
  await draft(page).pressSequentially('Open @No');
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(1);
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
});

test('the composer hint names apps only while computer use is on', async ({ page }) => {
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await expect(prompt).toHaveAttribute('aria-description', /Type @ to mention a project file(, issue, or pull request)?\.$/);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await expect(prompt).toHaveAttribute('aria-description', /, or a running app\.$/);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: false }));
  await expect(prompt).not.toHaveAttribute('aria-description', /running app/);
});

test('the picker is titled Apps when only apps match', async ({ page }) => {
  await setup(page, true);
  await draft(page).pressSequentially('Open @Saf');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Safari/]);
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(1);
  await expect(menu(page).locator('header strong')).toHaveText('Apps');
  await expect(menu(page).getByRole('listbox')).toHaveAccessibleName('Apps');
  await expect(menu(page).locator('.file-mention-option')).toHaveAccessibleDescription('Apps');
});

test('composer renders read the status only; apps load when the @ picker opens', async ({ page }) => {
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await page.evaluate(() => { (window as any).__computerCalls = []; (window as any).__previewComputerStatus({ enabled: true }); });
  await expect(prompt).toHaveAttribute('aria-description', /, or a running app\.$/);
  await prompt.pressSequentially('hello there');
  await page.waitForTimeout(300);
  expect(await appCalls(page)).toBe(0);
});

test('apps appear once Accessibility is granted, though native sends no computer-changed for it', async ({ page }) => {
  await setup(page, true, { accessibility: false });
  await draft(page).pressSequentially('Open @No');
  await expect(menu(page).locator('.file-mention-status')).toHaveText('1 file');
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
  const reads = () => page.evaluate(() => (window as any).__computerCalls.filter((call: { command: string }) => /^computer_(status|apps)$/.test(call.command)).length);
  const before = await reads();
  await page.evaluate(() => (window as any).__previewComputerStatus({ accessibility: true }, { silent: true }));
  // Within the 5 s cache, keystrokes reuse the "no Accessibility" answer: no status or app read per key.
  await draft(page).pressSequentially('t', { delay: 250 });
  await page.waitForTimeout(300);
  expect(await reads()).toBe(before);
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
  // Past the cache, the next search sees the grant.
  await page.waitForTimeout(5000);
  await draft(page).pressSequentially('e');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Notes/]);
});

test('with computer use off, @ searches reuse the off status and app list until computer-changed', async ({ page }) => {
  await setup(page, false);
  const statusCalls = () => page.evaluate(() => (window as any).__computerCalls.filter((call: { command: string }) => call.command === 'computer_status').length);
  await draft(page).pressSequentially('Open @N');
  await expect(menu(page).locator('.file-mention-status')).toHaveText('1 file');
  await expect.poll(statusCalls).toBeGreaterThan(0);
  const before = await statusCalls();
  // Two new queries (each past the picker's 110 ms debounce and its per-query cache), so each runs a search.
  await draft(page).pressSequentially('ot', { delay: 250 });
  await page.waitForTimeout(300);
  expect(await statusCalls()).toBe(before);
  // One app read per off period (for the hint), never again until computer-changed; no app is offered.
  expect(await appCalls(page)).toBe(1);
  await expect(menu(page).locator('.file-mention-app')).toHaveCount(0);
  // Turning it on announces computer-changed: the next search offers apps.
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await draft(page).pressSequentially('e');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Notes/]);
});

test('a slow app lookup shows files first, adds apps when they land, and never lands on a newer query', async ({ page }) => {
  await setup(page, true);
  await page.evaluate(() => { (window as any).__computerDelay = { computer_status: 1500 }; }); // The app lookup reads the status first.
  await draft(page).pressSequentially('Open @Saf');
  // Files do not wait more than ~300 ms for the app lookup.
  await expect(menu(page).locator('.file-mention-status')).not.toHaveText('Searching…', { timeout: 1000 });
  // Watches for Safari from now on: the "Saf" lookup must be dropped once the query moved on.
  await page.evaluate(() => {
    (window as any).__sawSafari = false;
    new MutationObserver(() => { if (document.querySelector('.file-mention-app[data-file-path="app:com.apple.Safari"]')) (window as any).__sawSafari = true; })
      .observe(document.body, { childList: true, subtree: true });
  });
  await draft(page).press('Backspace'); await draft(page).press('Backspace'); await draft(page).press('Backspace');
  await draft(page).pressSequentially('notes');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Notes/], { timeout: 5000 });
  await expect(menu(page).locator('.file-mention-option')).toHaveCount(2);
  await expect(menu(page).locator('.file-mention-option').filter({ hasText: 'notes.md' })).toHaveCount(1);
  expect(await page.evaluate(() => (window as any).__sawSafari)).toBe(false);
});

test('a failed file search still lists running apps, with the error', async ({ page }) => {
  await setup(page, true, { filesFail: true });
  await draft(page).pressSequentially('Open @No');
  await expect(menu(page).locator('.file-mention-app')).toHaveText([/Notes/]);
  await expect(menu(page).locator('.file-mention-status')).toHaveText('File search failed.');
});

test('apps and files appear together, so no row moves under the pointer', async ({ page }) => {
  await setup(page, true);
  // Every render of the list: the first full one already holds the app, and later ones keep the order.
  await page.evaluate(() => {
    const seen: string[][] = [];
    (window as any).__mentionRenders = seen;
    new MutationObserver(() => {
      const rows = [...document.querySelectorAll('.file-mention-menu .file-mention-option')].map(row => row.textContent ?? '');
      if (rows.length) seen.push(rows);
    }).observe(document.body, { childList: true, subtree: true });
  });
  await draft(page).pressSequentially('@No');
  await expect(menu(page).locator('.file-mention-app')).not.toHaveCount(0);
  const renders: string[][] = await page.evaluate(() => (window as any).__mentionRenders);
  expect(renders.length).toBeGreaterThan(0);
  expect(renders.every(rows => rows.some(row => /Notes/.test(row)))).toBe(true);
});

test('in a web-access tab @ searches never ask native for computer_status', async ({ page }) => {
  // Web mode, where computer use has no host: the gate main.ts reads is false.
  await page.route('**/src/app-mentions.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const gate = /export const computerUseHost = [^;]+;/;
    expect(source).toMatch(gate);
    await route.fulfill({ response, body: source.replace(gate, 'export const computerUseHost = false;') });
  });
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  for (let i = 0; i < 2; i++) {
    await prompt.fill('');
    await prompt.pressSequentially('@ma');
    await expect(menu(page)).toBeVisible();
    await page.keyboard.press('Escape');
  }
  const reads = await page.evaluate(() => ((window as any).__computerCalls ?? []).filter((call: { command: string }) => call.command === 'computer_status').length);
  expect(reads).toBe(0);
});
