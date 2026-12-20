import { expect, test, type Page } from '@playwright/test';
import { calls, openAgentLogin, poll, read } from './remote-agent-login-helpers';

/* Settings → Remote access → Agent sign-in's GitHub row (gh's device flow on the other computer, src/preview-agent-login.ts
 * with `__agentGithub`), and the "Sign in to GitHub on …" action a start that failed on gh's sign-in shows
 * (src/remote-progress.ts). */

test('GitHub: the row shows its account; a sign-in shows gh’s code and GitHub’s device page; Sign out signs it out', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentGithub = true; });
  const row = panel.locator('[data-agent-row="dev-nas:github"]');
  await expect(row).toContainText('GitHub on Home NAS');
  await expect(row).toContainText('Not signed in');
  await expect(panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' })).toHaveCount(0);

  await panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' }).click();
  const status = panel.locator('[data-key="dev-nas:github:status"]');
  await expect(status).toHaveText('Starting the sign-in on Home NAS…');
  await poll(page);
  await expect(panel.getByLabel('One-time code for GitHub on Home NAS')).toHaveText('1A2B-C3D4');
  await expect(panel.getByRole('button', { name: 'Copy code' })).toBeFocused();
  // The code goes to the clipboard, then GitHub's device page opens in this computer's browser.
  await expect.poll(() => read(page, '__opened')).toContain('https://github.com/login/device');
  expect(await read(page, '__clipboardWrites')).toEqual(['1A2B-C3D4']);
  await expect(status).toHaveText('Code copied. Enter code 1A2B-C3D4 on the sign-in page, then come back here.');
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toHaveAttribute('href', 'https://github.com/login/device');
  // No code field: GitHub's code is entered on its page.
  await expect(panel.locator('[data-agent-code="dev-nas:github"]')).toHaveCount(0);

  await page.evaluate(() => { (window as any).__githubApproved = true; });
  await poll(page);
  await expect(row).toContainText('Signed in as octocat');
  await expect(panel.getByLabel('One-time code for GitHub on Home NAS')).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Sign in again on Home NAS (GitHub)' })).toBeFocused();

  // Sign out asks first; Stay signed in keeps it.
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await expect(panel.getByText('Sign GitHub out on Home NAS? Remote tasks on Home NAS won’t be able to clone private repos until GitHub is signed in again.')).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Stay signed in' })).toBeFocused();
  await panel.getByRole('button', { name: 'Stay signed in' }).click();
  await expect(row).toContainText('Signed in as octocat');
  await expect(panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' })).toBeFocused();
  expect(await calls(page, 'signOut')).toEqual([]);
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await panel.locator('[data-agent-sign-out-confirm="dev-nas:github"]').click();
  await expect(row).toContainText('Not signed in');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' })).toBeFocused();
  expect((await calls(page, 'signOut')).map((call: any) => [call.deviceId, call.provider])).toEqual([['dev-nas', 'github']]);
  // Claude Code and Codex rows have no Sign out.
  await expect(panel.locator('[data-agent-sign-out]')).toHaveCount(0);
});

test('GitHub: a cancelled sign-in says so and offers Sign in again', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentGithub = true; });
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for GitHub on Studio iMac')).toHaveText('1A2B-C3D4');
  await panel.getByRole('button', { name: 'Cancel signing GitHub in on Studio iMac' }).click();
  await expect(panel.locator('[data-key="dev-studio:github:status"]')).toHaveText('Sign-in cancelled.');
  await expect(panel.getByLabel('One-time code for GitHub on Studio iMac')).toHaveCount(0);
  expect((await calls(page, 'cancel')).map((call: any) => call.provider)).toEqual(['github']);
});

async function failOnGh(page: Page, detail: string) {
  test.slow();
  await page.addInitScript(() => { const w = window as any; w.__remoteStartManual = true; w.__agentGithub = true; });
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await panel.getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(panel.getByRole('button', { name: 'Sign out' }).first()).toBeVisible();
  await page.getByRole('button', { name: /^back/i }).click();
  await page.locator('.new-task-button').click();
  await page.locator('#composer-computer').click();
  await page.getByRole('menuitemradio', { name: 'Studio iMac' }).click();
  await page.getByRole('textbox', { name: 'Message your coding agent' }).fill('Fix the login bug');
  await page.getByRole('button', { name: 'Send message' }).click();
  // Six stages as tests/remote-progress.spec.ts steps them, then the host's error.
  for (let step = 0; step < 7; step++) {
    await page.waitForFunction(() => typeof (window as any).__remoteStartNext === 'function');
    if (step === 6) await page.evaluate(text => { (window as any).__remoteStartFail = text; }, detail);
    await page.evaluate(() => { const w = window as any, next = w.__remoteStartNext; w.__remoteStartNext = undefined; next(); });
  }
  return page.locator('#composer-area .remote-start-strip');
}

test('a start that failed on gh’s sign-in offers Sign in to GitHub, which opens that computer’s GitHub row', async ({ page }) => {
  const explained = 'Sign in to GitHub on Studio iMac as the user PandaCode runs as: sudo -u agent -i gh auth login';
  const strip = await failOnGh(page, explained);
  // The message (with its command, for a host too old to sign gh in from here) stays.
  await expect(strip.getByRole('alert')).toHaveText(`Studio iMac · GitHub isn’t signed in on Studio iMac for the user PandaCode runs as. ${explained}`);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' })).toBeFocused();
});

test('other start failures offer no GitHub sign-in', async ({ page }) => {
  const strip = await failOnGh(page, 'Could not fetch from GitHub: timed out');
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac · Could not start: Could not fetch from GitHub: timed out');
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('the failed-start strip wraps its whole reason and leads with what is wrong, for each host wording', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 800 });
  const detail = "GitHub isn't signed in on Studio iMac for the user PandaCode runs as (agent). Sign in from Settings → Remote access → Agent sign-in, or run: sudo -u agent -i gh auth login";
  const strip = await failOnGh(page, detail);
  const text = strip.locator('.remote-start-text');
  await expect(text).toHaveText(`Studio iMac · ${detail}`);
  await expect(text).toHaveAttribute('title', `Studio iMac · ${detail}`);
  await expect(strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' })).toBeVisible();
  // Not cut: its whole text fits its box (it wraps onto more lines).
  expect(await text.evaluate(el => el.scrollWidth <= el.clientWidth && getComputedStyle(el).whiteSpace !== 'nowrap')).toBe(true);
});

test('an older viewer’s placeholder never shows', async ({ page }) => {
  const strip = await failOnGh(page, 'Sign in to GitHub on Studio iMac as the user PandaCode runs as: sudo -u <that user> -i gh auth login');
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac · GitHub isn’t signed in on Studio iMac for the user PandaCode runs as (run gh auth login as that user).');
});

test('Sign in to GitHub on a host waiting for approval focuses its Refresh; a later Settings visit doesn’t jump to GitHub', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__agentPending = ['dev-studio']; });
  const strip = await failOnGh(page, 'Sign in to GitHub on Studio iMac as the user PandaCode runs as: sudo -u agent -i gh auth login');
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.locator('[data-key="dev-studio:retry"]')).toBeFocused();
  await page.evaluate(() => { (window as any).__agentPending = []; });
  await page.getByRole('button', { name: /^back/i }).click();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toBeVisible();
  await expect(panel.locator('[data-key="dev-studio:github:start"]')).not.toBeFocused();
});
