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
const KNOWN = "GitHub isn't signed in on Studio iMac for the user PandaCode runs as (agent). Sign in from Settings → Connections → Remote access → Agent sign-in, or run this on Studio iMac: sudo -u agent -i gh auth login";
const UNKNOWN = "GitHub isn't signed in on Studio iMac for the user PandaCode runs as. Sign in from Settings → Connections → Remote access → Agent sign-in, or run this on Studio iMac as that user: gh auth login";

/** What native code makes of an older host's raw gh error. */
const OLDER = "Studio iMac runs an older PandaCode that can't sign GitHub in from here. Update PandaCode on Studio iMac, or run this on Studio iMac as the user PandaCode runs as: gh auth login";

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
  // Where it isn't signed in, where to run the command, and the button; no device label before them.
  expect(await strip.evaluate(el => (el.textContent ?? '').split('Studio iMac').length - 1)).toBe(3);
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

test('an older host’s failed start says to update it and offers no Sign in to GitHub', async ({ page }) => {
  const strip = await failOnGh(page, OLDER, { github: false, reason: 'gh_host_outdated' });
  await expect(strip.getByRole('alert')).toContainText(OLDER);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('Sign in to GitHub on a computer without a GitHub row focuses a note saying what to do there', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN, { github: false });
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

test('the failed start itself says GitHub is signed in now, for that computer only', async ({ page }) => {
  const strip = page.locator('#composer-area .remote-start-strip');
  const panel = await signInFromStrip(page);
  await expect(panel.locator('[data-agent-row="dev-studio:github"]')).toContainText('Signed in');
  await page.getByRole('button', { name: /^back/i }).click();
  await expect(strip.getByRole('alert')).toHaveText('GitHub is now signed in on Studio iMac. Press Retry to start the task.');
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('GitHub signed in outside PandaCode: the next status changes the failed start', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN);
  await expect(strip.getByRole('alert')).toHaveText(KNOWN);
  // `gh auth login` in a terminal on that computer.
  await page.evaluate(() => { (window as any).__agentSignedIn = ['dev-studio:github']; });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  await expect(page.locator('[data-agent-row="dev-studio:github"]')).toContainText('Signed in');
  await page.getByRole('button', { name: /^back/i }).click();
  await expect(strip.getByRole('alert')).toHaveText('GitHub is now signed in on Studio iMac. Press Retry to start the task.');
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('a GitHub sign-in on another computer leaves the failed start’s alert alone', async ({ page }) => {
  const strip = await failOnGh(page, KNOWN);
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' }).click();
  await poll(page);
  await page.evaluate(() => { (window as any).__githubApproved = true; });
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-nas:github"]')).toContainText('Signed in');
  await page.getByRole('button', { name: /^back/i }).click();
  await expect(strip.getByRole('alert')).toHaveText(KNOWN);
  await expect(strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' })).toBeVisible();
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

test('a token set on the computer that GitHub refuses: shows and focuses Refresh so status re-checks in place', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__agentEnvironmentRejected = ['dev-studio:github']; });
  const strip = await failOnGh(page, KNOWN);
  await strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  const row = panel.locator('[data-agent-row="dev-studio:github"]');
  const text = row.locator('[data-key="dev-studio:github:text"]');
  const refresh = row.getByRole('button', { name: 'Refresh Studio iMac (GitHub)' });
  await expect(text).toHaveText('The GH_TOKEN or GITHUB_TOKEN set on Studio iMac isn’t accepted. Replace or remove it there. The GitHub CLI also reports this when it can’t reach GitHub.');
  await expect(row).not.toContainText('Signed in');
  await expect(row.getByRole('button', { name: /Sign (in|out)/ })).toHaveCount(0);
  await expect(refresh).toBeVisible();
  await expect(refresh).toBeFocused();
  // Once the token is replaced on the host, Refresh re-checks in place without reopening Settings.
  await page.evaluate(() => { const w = window as any; w.__agentEnvironmentRejected = []; w.__agentEnvironment = ['dev-studio:github']; });
  await refresh.click();
  await expect(text).toHaveText('Signed in with a GH_TOKEN or GITHUB_TOKEN set on Studio iMac. Remove it there to sign in from here.');
  await expect(row.getByRole('button')).toHaveCount(0);
  await expect(text).toBeFocused();
});

test('GitHub: a saved account gh couldn’t check is not called signed out, and can be signed out', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentUnverified = ['dev-nas:github']; });
  const row = panel.locator('[data-agent-row="dev-nas:github"]');
  await expect(row).toContainText('The saved sign-in for octocat couldn’t be checked');
  await expect(row).not.toContainText('Not signed in');
  await panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' }).click();
  await expect(panel.getByText('PandaCode can’t tell whether GitHub is signed in on Home NAS. If it is, the account you sign in with becomes the active one.')).toBeVisible();
  await panel.getByRole('button', { name: 'Don’t sign in' }).click();
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await panel.locator('[data-agent-sign-out-confirm="dev-nas:github"]').click();
  await expect(row).toContainText('Not signed in');
});

test('GitHub: signing in again adds an active account; signing out says it doesn’t revoke the login', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentSignedIn = ['dev-nas:github']; });
  await panel.getByRole('button', { name: 'Sign in again on Home NAS (GitHub)' }).click();
  await expect(panel.getByRole('group', { name: 'The account you sign in with becomes the active GitHub account on Home NAS.' })).toBeVisible();
  await expect(panel.getByText('This replaces the account')).toHaveCount(0);
  await panel.getByRole('button', { name: 'Keep the current account' }).click();
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await expect(panel.getByText('This removes the login from Home NAS but doesn’t revoke it on GitHub. To revoke it, open GitHub’s settings, then Applications.')).toBeVisible();
});

/** Signs GitHub out on Home NAS with the call's reply lost, as `how` (see src/preview-agent-login.ts). */
async function signOutLost(page: Page, how: string) {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentSignedIn = ['dev-nas:github']; });
  await panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' }).click();
  await page.evaluate(value => { (window as any).__agentSignOutDropped = value; }, how);
  await panel.locator('[data-agent-sign-out-confirm="dev-nas:github"]').click();
  return panel;
}

test('GitHub: a sign-out whose reply was lost but got there says so and focuses Sign in', async ({ page }) => {
  const panel = await signOutLost(page, 'done');
  await expect(page.getByText('GitHub is signed out on Home NAS', { exact: true })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' })).toBeFocused();
});

test('GitHub: a lost sign-out still running there is read again, with focus kept on its status', async ({ page }) => {
  const panel = await signOutLost(page, 'late');
  const status = panel.locator('[data-key="dev-nas:github:status"]');
  await expect(status).toHaveText('Checking whether GitHub is signed out on Home NAS…');
  await expect(status).toBeFocused();
  await expect(panel.locator('[data-agent-alert="dev-nas:github"]')).toHaveText('');
  await poll(page);
  await expect(page.getByText('GitHub is signed out on Home NAS', { exact: true })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' })).toBeFocused();
});

test('GitHub: a sign-out that never got there says it is still signed in and focuses Sign out', async ({ page }) => {
  const panel = await signOutLost(page, 'lost');
  await expect(panel.locator('[data-key="dev-nas:github:status"]')).toBeFocused();
  for (let at = 0; at < 11; at++) await poll(page);
  await expect(panel.locator('[data-agent-alert="dev-nas:github"]')).toHaveText('GitHub is still signed in on Home NAS. Press Sign out to try again.');
  await expect(panel.getByRole('button', { name: 'Sign out on Home NAS (GitHub)' })).toBeFocused();
});

test('a failed GitHub sign-in’s reason names the computer', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentGithub = true; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (GitHub)' }).click();
  await poll(page);
  await page.evaluate(() => { (window as any).__agentHostFail = { 'dev-nas:github': 'That computer signed out of PandaCode Connect, so the sign-in was stopped.' }; });
  await poll(page);
  await expect(panel.locator('[data-agent-alert="dev-nas:github"]')).toHaveText('GitHub on Home NAS: Home NAS signed out of PandaCode Connect, so the sign-in was stopped.');
});

for (const width of [360, 540, 900]) test(`GitHub’s Sign in again and Sign out stay inside the row at ${width}px with a long computer name`, async ({ page }) => {
  // The preview's Home NAS, renamed as its module loads.
  await page.route('**/src/preview-remote.ts*', async route => { const reply = await route.fetch(); await route.fulfill({ response: reply, body: (await reply.text()).replaceAll('Home NAS', 'Build-server-in-the-basement-rack-02.internal.example') }); });
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentGithub = true; w.__agentSignedIn = ['dev-nas:github']; });
  await expect(panel.locator('[data-agent-row="dev-nas:github"]')).toContainText('GitHub on Build-server-in-the-basement-rack-02.internal.example');
  await page.setViewportSize({ width, height: 900 });
  const row = panel.locator('[data-agent-row="dev-nas:github"]');
  await row.scrollIntoViewIfNeeded();
  // Every button inside its row and wide enough for its text, and none over the row's text.
  const bad = await panel.locator('[data-agent-device="dev-nas"]').evaluate(block => [...block.querySelectorAll('[data-agent-row]')].flatMap(el => {
    const box = el.getBoundingClientRect(), text = el.firstElementChild!.getBoundingClientRect();
    return [...el.querySelectorAll('button')].filter(button => {
      const b = button.getBoundingClientRect();
      return b.left < box.left - 1 || b.right > box.right + 1 || b.right > innerWidth || button.scrollWidth > button.clientWidth + 1 || (b.left < text.right - 1 && b.top < text.bottom - 1 && b.bottom > text.top + 1);
    }).map(button => button.getAttribute('aria-label'));
  }).concat([...block.querySelectorAll<HTMLElement>('strong, small')].filter(el => {
    // The text itself, which may run past its box or be cut.
    const range = document.createRange(); range.selectNodeContents(el);
    return range.getBoundingClientRect().right > el.parentElement!.getBoundingClientRect().right + 1;
  }).map(el => el.textContent!)));
  expect(bad).toEqual([]);
});
