import { expect, test, type Page } from '@playwright/test';
import { calls, openAgentLogin, poll, read } from './remote-agent-login-helpers';

/* Settings → Connections → Remote access → Agent sign-in's GitHub row (gh's device flow on the other computer, src/preview-agent-login.ts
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

/** A New task on Studio iMac that fails with `detail`; `reason` marks it as gh not signed in there (null: a host or
 * failure that sends none). `github`: whether that computer lists a GitHub row. */
async function failOnGh(page: Page, detail: string, { github = true, reason = 'gh_signed_out' }: { github?: boolean; reason?: string | null } = {}) {
  test.slow();
  await page.addInitScript(github => { const w = window as any; w.__remoteStartManual = true; w.__agentGithub = github; }, github);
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
    if (step === 6) await page.evaluate(([text, why]) => { const w = window as any; w.__remoteStartFail = text; w.__remoteStartFailReason = why ?? undefined; }, [detail, reason]);
    await page.evaluate(() => { const w = window as any, next = w.__remoteStartNext; w.__remoteStartNext = undefined; next(); });
  }
  return page.locator('#composer-area .remote-start-strip');
}

const RAW = 'To get started with GitHub CLI, please run:  gh auth login\nAlternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.';
const KNOWN = "GitHub isn't signed in on Studio iMac for the user PandaCode runs as (agent). Sign in from Settings → Connections → Remote access → Agent sign-in, or run: sudo -u agent -i gh auth login";
const UNKNOWN = "GitHub isn't signed in on Studio iMac for the user PandaCode runs as. Sign in from Settings → Connections → Remote access → Agent sign-in, or run `gh auth login` on Studio iMac as that user.";

/** What native code makes of an older host's raw gh error. */
const OLDER = "Studio iMac runs an older PandaCode that can't sign GitHub in from here. Update PandaCode on Studio iMac, or run `gh auth login` on Studio iMac as the user PandaCode runs as.";

test('a start that failed on gh’s sign-in offers Sign in to GitHub, which opens that computer’s GitHub row', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN);
  await expect(strip.getByRole('alert')).toHaveText(KNOWN);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' })).toBeFocused();
});

test('other start failures offer no GitHub sign-in and keep to one line', async ({ page }) => {
  const strip = await failOnGh(page, 'Could not fetch from GitHub: timed out', { reason: null });
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac · Could not start: Could not fetch from GitHub: timed out');
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
  expect(await strip.locator('.remote-start-text').evaluate(el => getComputedStyle(el).whiteSpace)).toBe('nowrap');
});

test('a failure without the signed-out reason never offers GitHub sign-in, whatever its text says', async ({ page }) => {
  const strip = await failOnGh(page, RAW, { reason: null });
  await expect(strip.getByRole('alert')).toHaveText(`Studio iMac · Could not start: ${RAW.replace(/\s+/g, ' ')}`);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('the gh failed-start strip wraps its whole reason, names the computer once and uses straight apostrophes', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 800 });
  const strip = await failOnGh(page, KNOWN);
  const text = strip.locator('.remote-start-text');
  await expect(text).toHaveText(KNOWN);
  await expect(text).toHaveAttribute('title', KNOWN);
  await expect(strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' })).toBeVisible();
  expect(await strip.evaluate(el => (el.textContent ?? '').split('Studio iMac').length - 1)).toBe(2);
  expect(await strip.evaluate(el => el.textContent ?? '')).not.toContain('’');
  // Not cut: its whole text fits its box (it wraps onto more lines).
  expect(await text.evaluate(el => el.scrollWidth <= el.clientWidth && getComputedStyle(el).whiteSpace !== 'nowrap')).toBe(true);
});

test('a host that doesn’t know its run user: its text shows as is', async ({ page }) => {
  const strip = await failOnGh(page, UNKNOWN);
  await expect(strip.getByRole('alert')).toHaveText(UNKNOWN);
  await expect(strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' })).toBeVisible();
});

test('Sign in to GitHub on a host waiting for approval focuses its Refresh; a later Settings visit doesn’t jump to GitHub', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__agentPending = ['dev-studio']; });
  const strip = await failOnGh(page, KNOWN);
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

test('a computer still checking when Sign in to GitHub opens it: focus that moved on stays put', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN);
  await page.evaluate(() => { (window as any).__agentStatusDelay = 1500; });
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.locator('[data-key="heading"]')).toBeFocused();
  const tab = page.getByRole('tab', { name: 'Remote access' });
  await tab.focus();
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toBeVisible();
  await page.waitForTimeout(500);
  await expect(tab).toBeFocused();
});

test('GitHub signed in by a token set on the computer: no Sign in again or Sign out, and why', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentEnvironment = ['dev-nas:github']; });
  const row = panel.locator('[data-agent-row="dev-nas:github"]');
  await expect(row).toContainText('Signed in with a GH_TOKEN or GITHUB_TOKEN set on Home NAS. Remove it there to sign in from here.');
  await expect(row).not.toContainText('Claude');
  await expect(panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' })).toHaveCount(0);
  await expect(panel.getByRole('button', { name: /^Sign in( again)? on Home NAS \(GitHub\)$/ })).toHaveCount(0);
});

test('GitHub: a sign-out that leaves another account says so once, and focus goes back to Sign out', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentSignedIn = ['dev-nas:github']; });
  const reason = 'GitHub on Home NAS is now signed in as hubot. Press Sign out again to remove it too.';
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await page.evaluate(text => { (window as any).__agentSignInError = text; }, reason);
  await panel.locator('[data-agent-sign-out-confirm="dev-nas:github"]').click();
  await expect(panel.locator('[data-agent-alert="dev-nas:github"]')).toHaveText(reason);
  await expect(panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' })).toBeFocused();
});

test('an older host’s failed start says to update it; Sign in to GitHub there, without a GitHub row, focuses a note saying what to do there', async ({ page }) => {
  const strip = await failOnGh(page, OLDER, { github: false });
  await expect(strip.getByRole('alert')).toHaveText(OLDER);
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const note = page.getByRole('tabpanel', { name: 'Remote access' }).locator('[data-key="dev-studio:no-github"]');
  await expect(note).toBeFocused();
  await expect(note).toHaveText('Studio iMac runs an older PandaCode without GitHub sign-in here. Update PandaCode on Studio iMac, or run gh auth login there as the user PandaCode runs as.');
});

/** From a failed start's strip to Studio iMac's GitHub sign-in, done; returns the Remote access panel. */
async function signInFromStrip(page: Page) {
  const strip = await failOnGh(page, KNOWN);
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' }).click();
  await poll(page);
  await page.evaluate(() => { (window as any).__githubApproved = true; });
  await poll(page);
  return panel;
}

test('a GitHub sign-in reached from a failed start says to press Retry, until GitHub is signed out', async ({ page }) => {
  const panel = await signInFromStrip(page);
  const status = panel.locator('[data-key="dev-studio:github:status"]');
  await expect(status).toHaveText('Signed in. Go back to the task and press Retry.');
  await panel.getByRole('button', { name: 'Sign out on Studio iMac (GitHub)' }).click();
  await panel.locator('[data-agent-sign-out-confirm="dev-studio:github"]').click();
  await expect(panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' })).toBeVisible();
  await expect(status).not.toContainText('Signed in');
});

test('a sign-in after Settings closed and opened again says nothing of Retry', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN);
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' })).toBeFocused();
  await page.getByRole('button', { name: /^back/i }).click();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (GitHub)' }).click();
  await poll(page);
  await page.evaluate(() => { (window as any).__githubApproved = true; });
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toContainText('Signed in');
  await expect(panel.locator('[data-key="dev-studio:github:status"]')).not.toContainText('Retry');
});

test('the host’s GitHub texts name the computer and are not prefixed twice', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentSignedIn = ['dev-nas:github']; });
  const alert = panel.locator('[data-agent-alert="dev-nas:github"]');
  for (const [reason, shown] of [
    ['GitHub on that computer is now signed in as other-user. Press Sign out again to remove it too.', 'GitHub on Home NAS is now signed in as other-user. Press Sign out again to remove it too.'],
    ['Could not sign GitHub out on that computer.', 'Could not sign GitHub out on Home NAS.'],
  ]) {
    await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
    await page.evaluate(text => { (window as any).__agentSignInError = text; }, reason);
    await panel.locator('[data-agent-sign-out-confirm="dev-nas:github"]').click();
    await expect(alert).toHaveText(shown);
  }
});
