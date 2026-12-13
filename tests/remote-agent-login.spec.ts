import { expect, test } from '@playwright/test';
import { agentLinks, calls, openAgentLogin, poll, read } from './remote-agent-login-helpers';

/* Settings → Connections → Remote access → Agent sign-in on the preview's sample account (src/preview-agent-login.ts,
 * paced like the real host: links and codes arrive at the next status read): one click signs Codex (device code) or
 * Claude Code (pasted code) in on another computer. The page clock is paused once the section shows, so every 2 s poll
 * (4 s after a failure) runs only when a test moves the clock with `poll`. */

test('lists each computer with remote control on; an offline one shows Offline without buttons', async ({ page }) => {
  const panel = await openAgentLogin(page);
  const nas = panel.locator('[data-agent-row="dev-nas:codex"]');
  await expect(nas).toContainText('Codex on Home NAS');
  await expect(nas).toContainText('Not signed in');
  await expect(panel.locator('[data-agent-row="dev-studio:claude"]')).toContainText('Claude Code on Studio iMac');
  const laptop = panel.locator('[data-agent-device="dev-laptop"]');
  await expect(laptop).toContainText('Old laptop');
  await expect(laptop).toContainText('Offline');
  await expect(laptop.getByRole('button')).toHaveCount(0);
  // Remote control off: not listed.
  await expect(panel.locator('[data-agent-row^="dev-mini:"], [data-agent-device="dev-mini"]')).toHaveCount(0);
  expect((await read(page, '__agentSignInCalls')).map((c: any) => c.deviceId).sort()).toEqual(['dev-nas', 'dev-studio']);
});

test('Codex: focus goes to the status, then Copy code (Enter there never cancels); the page opens after the code shows', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  const status = panel.locator('[data-key="dev-nas:codex:status"]');
  await expect(status).toHaveText('Starting the sign-in on Home NAS…');
  await expect(status).toBeFocused();
  await page.keyboard.press('Enter');
  await page.evaluate(() => { (window as any).__statusNode = document.querySelector('[data-key="dev-nas:codex:status"]'); });
  expect(await agentLinks(page)).toEqual([]);

  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  const copy = panel.getByRole('button', { name: 'Copy code' });
  await expect(copy).toBeFocused();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  expect(await calls(page, 'cancel')).toEqual([]);
  await expect(panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' })).toBeVisible();
  await expect.poll(() => agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  // The code is in the status region too, so a screen reader announces it.
  // Codex's code went to the clipboard before its page opened.
  await expect(status).toHaveText('Code copied. Enter code K7QD-3MZPX on the sign-in page, then come back here.');
  // Once before the page opened, then once for each Enter on Copy code above.
  expect(await read(page, '__clipboardWrites')).toEqual(['K7QD-3MZPX', 'K7QD-3MZPX', 'K7QD-3MZPX']);
  // One status region per agent, kept across polls.
  expect(await page.evaluate(() => (window as any).__statusNode === document.querySelector('[data-key="dev-nas:codex:status"]'))).toBe(true);

  await page.evaluate(() => { (window as any).__codexApproved = true; });
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-nas:codex"]')).toContainText('Signed in');
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Sign in again on Home NAS (Codex)' })).toBeFocused();
  expect(await agentLinks(page)).toHaveLength(1);
});

test('Claude Code: the code field takes focus, Submit shows Checking code, a code that fails the sign-in says why', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  await expect(code).toBeFocused();
  await code.fill('wrong');
  await code.press('Enter');
  const status = panel.locator('[data-key="dev-studio:claude:status"]');
  await expect(status).toHaveText('Checking code…');
  await expect(status).toBeFocused();
  await expect(code).toHaveCount(0);
  await poll(page);
  await expect(panel.getByRole('alert').filter({ hasText: 'Claude Code on Studio iMac: Claude didn’t accept that code. Start again and paste the new code.' })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' })).toBeFocused();

  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  await expect(code).toBeFocused();
  await code.fill('good-code');
  await panel.getByRole('button', { name: 'Submit' }).click();
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:claude"]')).toContainText('Signed in');
  expect((await calls(page, 'code')).map((c: any) => c.code)).toEqual(['wrong', 'good-code']);
});

test('Claude Code: a code its CLI refuses brings the field back with the reason, and the alert region stays put', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => {
    const w = window as any;
    w.__alertMoves = 0;
    new MutationObserver(records => { for (const r of records) for (const n of r.removedNodes) if (n instanceof HTMLElement && n.dataset.agentAlert) w.__alertMoves++; })
      .observe(document.body, { childList: true, subtree: true });
  });
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  await code.fill('bad-format');
  await code.press('Enter');
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Checking code…');
  await page.evaluate(() => { (window as any).__alertNode = document.querySelector('[data-agent-alert="dev-studio:claude"]'); });
  await poll(page);
  await expect(code).toBeFocused();
  await expect(code).toHaveValue('');
  await expect(panel.getByRole('alert').filter({ hasText: 'Claude Code on Studio iMac: Claude didn’t accept that code. Paste the code again.' })).toBeVisible();
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Paste the code the sign-in page shows.');

  await code.fill('good-code');
  await code.press('Enter');
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Checking code…');
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('');
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:claude"]')).toContainText('Signed in');
  expect((await calls(page, 'code')).map((c: any) => c.code)).toEqual(['bad-format', 'good-code']);
  expect(await page.evaluate(() => (window as any).__alertNode === document.querySelector('[data-agent-alert="dev-studio:claude"]'))).toBe(true);
  expect(await read(page, '__alertMoves')).toBe(0);
});

test('a code that does not get through keeps the sign-in, puts the code back, and polling recovers', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  await code.fill('good-code');
  await page.evaluate(() => { (window as any).__agentSignInError = 'Not connected to the relay.'; });
  await code.press('Enter');
  const warning = panel.locator('[data-agent-warning="dev-studio"]');
  await expect(warning).toHaveText('The code didn’t reach Studio iMac (Not connected to the relay). Submit it again.');
  await expect(code).toHaveValue('good-code');
  await expect(code).toBeFocused();
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('');
  await expect(panel.getByRole('button', { name: 'Cancel signing Claude Code in on Studio iMac' })).toBeVisible();
  // Backed off to 4 s: no read at 2 s, one at 4 s.
  const reads = (await calls(page, 'status')).length;
  await poll(page);
  expect(await calls(page, 'status')).toHaveLength(reads);
  await poll(page);
  await expect(warning).toBeEmpty();
  expect(await calls(page, 'status')).toHaveLength(reads + 1);
  await code.press('Enter');
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:claude"]')).toContainText('Signed in');
});

test('Cancel says so in the status region (not an alert) and puts focus back on Sign in', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await panel.getByRole('button', { name: 'Cancel signing Claude Code in on Home NAS' }).click();
  await expect(panel.locator('[data-key="dev-nas:claude:status"]')).toHaveText('Sign-in cancelled.');
  await expect(panel.locator('[data-key="dev-nas:claude:status"]')).toHaveAttribute('role', 'status');
  await expect(panel.locator('[data-agent-alert="dev-nas:claude"]')).toHaveText('');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' })).toBeFocused();
});

test('after Cancel, a sign-in another device starts there never opens a page here by itself', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await panel.getByRole('button', { name: 'Cancel signing Claude Code in on Studio iMac' }).click();
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Sign-in cancelled.');
  await page.evaluate(() => { const w = window as any; w.__agentHostStart = ['dev-studio:claude']; w.__remoteOnline('dev-studio', false); });
  await expect(panel.locator('[data-agent-device="dev-studio"][data-offline]')).toBeVisible();
  await page.evaluate(() => (window as any).__remoteOnline('dev-studio', true));
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Starting the sign-in on Studio iMac…');
  await poll(page);
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  await poll(page);
  expect(await agentLinks(page)).toEqual([]);
});

test('without Full access the computer says what sign-in needs, with only Refresh', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentRefused = ['dev-nas']; });
  const nas = panel.locator('[data-agent-device="dev-nas"]');
  await expect(nas).toContainText('Signing agents in on Home NAS needs Full access.');
  await expect(nas).toContainText('sudo panda-connect grant dev-this full');
  expect((await nas.textContent())!.toLowerCase()).not.toContain('task');
  await expect(nas.getByRole('button')).toHaveText(['Refresh']);
  await expect(panel.locator('[data-agent-row^="dev-nas:"]')).toHaveCount(0);
  await expect(panel.locator('[data-agent-row="dev-studio:codex"]')).toBeVisible();
  await page.evaluate(() => { (window as any).__agentRefused = []; });
  await nas.getByRole('button', { name: 'Refresh Home NAS' }).click();
  await expect(panel.locator('[data-agent-row^="dev-nas:"]')).toHaveCount(2);
});

test('an older host’s task-worded refusal reads as the sign-in Full-access message, with Refresh', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentRefusedOld = ['dev-nas']; });
  const nas = panel.locator('[data-agent-device="dev-nas"]');
  await expect(nas).toContainText('Signing agents in on Home NAS needs Full access. Next: give this device (ID dev-this) full access there');
  expect((await nas.textContent())!.toLowerCase()).not.toContain('task');
  await expect(nas.getByRole('button')).toHaveText(['Refresh']);
});

test('a failed poll keeps the sign-in on screen, warns, and polling picks up again', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Codex)' }).click();
  await poll(page);
  const shown = panel.getByLabel('One-time code for Codex on Studio iMac');
  await expect(shown).toHaveText('K7QD-3MZPX');
  await page.evaluate(() => { (window as any).__agentStatusFailures = 1; });
  await poll(page);
  const warning = panel.locator('[data-agent-warning="dev-studio"]');
  await expect(warning).toHaveText('Couldn’t reach Studio iMac (That computer did not answer in time). Trying again…');
  await expect(shown).toHaveText('K7QD-3MZPX');
  await expect(panel.getByRole('button', { name: 'Cancel signing Codex in on Studio iMac' })).toBeVisible();
  await poll(page, 4000);
  await expect(warning).toBeEmpty();
  await page.evaluate(() => { (window as any).__codexApproved = true; });
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:codex"]')).toContainText('Signed in');
});

test('a host without the methods asks for an update, with Refresh', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentSignInError = 'Unknown method.'; });
  const failed = panel.locator('[data-agent-device][data-stuck]');
  await expect(failed).toHaveCount(1);
  await expect(failed).toContainText(/Update PandaCode on (Studio iMac|Home NAS) to sign its agents in from here\./);
  await failed.getByRole('button', { name: /Refresh/ }).click();
  await expect(panel.locator('[data-agent-device][data-stuck]')).toHaveCount(0);
  await expect(panel.locator('[data-agent-row]')).toHaveCount(4);
});

for (const card of [{ name: 'Claude Code', open: '#claude-connection' }, { name: 'Codex', open: 'details.connection-card:has(> summary h3:text-is("Codex"))' }]) {
  test(`the ${card.name} provider card goes to Agent sign-in and focuses its heading`, async ({ page }) => {
    await openAgentLogin(page);
    await page.getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('tab', { name: 'Providers', exact: true }).click();
    const details = page.locator(card.open);
    await details.locator('> summary').click();
    await details.getByRole('button', { name: 'Remote access › Agent sign-in' }).click();
    await expect(page.getByRole('tab', { name: 'Remote access' })).toHaveAttribute('aria-selected', 'true');
    const heading = page.getByRole('tabpanel', { name: 'Remote access' }).getByRole('heading', { name: /Agent sign-in/ });
    await expect(heading).toBeFocused();
    await expect(heading).toBeInViewport();
  });
}

test('Sign in again asks before replacing the signed-in account, and a second Codex run opens its page again', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect.poll(() => agentLinks(page)).toHaveLength(1);
  await page.evaluate(() => { (window as any).__codexApproved = true; });
  await poll(page);
  const again = panel.getByRole('button', { name: 'Sign in again on Home NAS (Codex)' });
  await expect(again).toHaveText('Sign in again on Home NAS');
  await page.evaluate(() => { (window as any).__codexApproved = false; });
  await again.click();
  await expect(panel.getByRole('group', { name: 'This replaces the account Codex is signed in with on Home NAS.' })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Keep the current account' })).toBeFocused();
  expect(await calls(page, 'start')).toHaveLength(1);
  await page.keyboard.press('Escape');
  await expect(again).toBeFocused();
  expect(await calls(page, 'start')).toHaveLength(1);
  await again.click();
  await panel.getByRole('button', { name: 'Replace and sign in' }).click();
  expect(await calls(page, 'start')).toHaveLength(2);
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  await expect.poll(() => agentLinks(page)).toEqual(['https://auth.openai.com/codex/device', 'https://auth.openai.com/codex/device']);
});

test('a start that another device beat to it (startedNow false) never opens the page by itself', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__agentHostStart = ['dev-nas:codex']; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  await poll(page);
  expect(await agentLinks(page)).toEqual([]);
});

test('Sign in and Cancel show progress at once and hide or disable their button until the reply', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__agentDelay = 1000; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  const status = panel.locator('[data-key="dev-nas:claude:status"]');
  await expect(status).toHaveText('Starting the sign-in on Home NAS…');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' })).toHaveCount(0);
  await page.clock.runFor(1000);
  const cancel = panel.getByRole('button', { name: 'Cancel signing Claude Code in on Home NAS' });
  await expect(cancel).toBeVisible();
  await page.evaluate(() => { (window as any).__agentDelay = 1000; });
  await cancel.click();
  await expect(status).toHaveText('Cancelling…');
  await expect(cancel).toBeDisabled();
  await page.clock.runFor(1000);
  await expect(panel.locator('[data-key="dev-nas:claude:status"]')).toHaveText('Sign-in cancelled.');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' })).toBeFocused();
});

test('a status read sent before Cancel and answered after it is dropped', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  await page.evaluate(() => { (window as any).__agentStatusDelay = 1500; });
  await poll(page);
  await panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' }).click();
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Sign-in cancelled.');
  const reads = (await calls(page, 'status')).length;
  // The late reply (still waiting) arrives now; it must not bring the sign-in back or restart polling.
  await page.clock.runFor(1500);
  await poll(page, 4000);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveCount(0);
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Sign-in cancelled.');
  // One read settles the cancelled run there; then polling stops.
  expect(await calls(page, 'status')).toHaveLength(reads + 1);
  await poll(page, 60_000);
  expect(await calls(page, 'status')).toHaveLength(reads + 1);
});

test('a reason the host answers a start with stays in the agent’s alert through later polls', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await poll(page);
  await page.evaluate(() => { (window as any).__agentSignInError = 'Codex is still ending its last sign-in on that computer. Try again in a moment.'; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  const alert = panel.locator('[data-agent-alert="dev-nas:codex"]');
  await expect(alert).toHaveText('Codex on Home NAS: Codex is still ending its last sign-in on that computer. Try again in a moment.');
  await expect(panel.locator('[data-agent-warning="dev-nas"]')).toBeEmpty();
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
  const reads = (await calls(page, 'status')).length;
  await poll(page);
  expect(await calls(page, 'status')).toHaveLength(reads + 1);
  await expect(alert).toHaveText('Codex on Home NAS: Codex is still ending its last sign-in on that computer. Try again in a moment.');
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await expect(alert).toHaveText('');
});

test('a first status read that fails keeps trying, backing off, without waiting for Retry', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentStatusFailures = 1000; });
  const nas = panel.locator('[data-agent-device="dev-nas"]');
  await expect(nas).toContainText('Couldn’t reach Home NAS (That computer did not answer in time). Trying again…');
  await expect(nas.getByRole('button', { name: 'Retry Home NAS' })).toBeVisible();
  await page.evaluate(() => { (window as any).__agentStatusFailures = 0; });
  await poll(page, 30_000);
  await expect(panel.locator('[data-agent-row^="dev-nas:"]')).toHaveCount(2);
});

test('an agent that isn’t installed says how to fix it, with Refresh', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentNotInstalled = ['dev-nas:codex']; });
  const row = panel.locator('[data-agent-row="dev-nas:codex"]');
  await expect(row).toContainText('Not installed. Install Codex on Home NAS (on PandaOS: sudo panda-agents-install codex; on T3 boxes, add it to /etc/pandaos/agents.nix instead, see the PandaOS guide), then press Refresh.');
  await expect(row.locator('small code')).toHaveText(['sudo panda-agents-install codex', '/etc/pandaos/agents.nix']);
  await expect(row).not.toContainText('`');
  await expect(row.getByRole('button')).toHaveText(['Refresh']);
  await page.evaluate(() => { (window as any).__agentNotInstalled = []; });
  await row.getByRole('button', { name: 'Refresh Home NAS (Codex)' }).click();
  await expect(panel.locator('[data-agent-row="dev-nas:codex"]')).toContainText('Not signed in');
});

test('before Connect is signed in, the provider card shortcut lands on a note saying what to do', async ({ page }) => {
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('tab', { name: 'Providers', exact: true }).click();
  await page.locator('#claude-connection > summary').click();
  await page.locator('#claude-connection').getByRole('button', { name: 'Remote access › Agent sign-in' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await expect(panel.getByRole('heading', { name: 'Agent sign-in' })).toBeFocused();
  await expect(panel.getByText('Sign in to PandaCode Connect above, then sign Claude Code and Codex in on your other computers from here.')).toBeVisible();
});

test('Claude Code: a code that gets no answer gives the field back after 15 s, and Cancel still works', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  await code.fill('silent');
  await code.press('Enter');
  const status = panel.locator('[data-key="dev-studio:claude:status"]');
  await expect(status).toHaveText('Checking code…');
  await poll(page, 10_000);
  await expect(status).toHaveText('Checking code…');
  await expect(code).toHaveCount(0);
  await poll(page, 6000);
  await expect(code).toBeFocused();
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('Claude Code on Studio iMac: No answer from Claude yet. Paste the code again, or Cancel.');
  await panel.getByRole('button', { name: 'Cancel signing Claude Code in on Studio iMac' }).click();
  // A Cancel pressed here is said in the polite status region, not as an alert.
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Sign-in cancelled.');
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('');
});

test('submitting an empty code says to paste it first', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  await panel.getByRole('button', { name: 'Submit' }).click();
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('Claude Code on Studio iMac: Paste the code first.');
  await expect(panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' })).toBeFocused();
  expect(await calls(page, 'code')).toEqual([]);
});

test('Refresh keeps keyboard focus in the section, refused again or not', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentRefused = ['dev-nas']; });
  const refresh = panel.getByRole('button', { name: 'Refresh Home NAS' });
  await refresh.focus();
  await page.keyboard.press('Enter');
  await expect(refresh).toBeFocused();
  await page.evaluate(() => { (window as any).__agentRefused = []; });
  await page.keyboard.press('Enter');
  await expect(panel.locator('[data-agent-row^="dev-nas:"]')).toHaveCount(2);
  await expect(page.locator('body')).not.toBeFocused();
  expect(await page.evaluate(() => (document.activeElement as HTMLElement | null)?.dataset.key)).toBe('dev-nas:claude:start');
});

test('refusals are announced, and a refused start moves focus to Refresh', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__agentRefused = ['dev-nas']; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  const nas = panel.locator('[data-agent-device="dev-nas"]');
  await expect(nas.getByRole('alert')).toContainText('Signing agents in on Home NAS needs Full access.');
  await expect(nas.getByRole('button', { name: 'Refresh Home NAS' })).toBeFocused();
});

test('a computer still waiting to approve this device names Full, offers only Refresh and is not polled', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentPending = ['dev-nas']; });
  const nas = panel.locator('[data-agent-device="dev-nas"]');
  await expect(nas.getByRole('alert')).toContainText('Waiting for approval on Home NAS.');
  await expect(nas).toContainText('sudo panda-connect grant dev-this full');
  await expect(nas.getByRole('button')).toHaveText(['Refresh']);
  const reads = async () => (await calls(page, 'status')).filter((c: any) => c.deviceId === 'dev-nas').length;
  const before = await reads();
  await poll(page, 60_000);
  expect(await reads()).toBe(before);
});

test('a computer that leaves the list takes its alerts with it', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__agentHostFail = { 'dev-studio:claude': 'The sign-in didn’t finish. Start it again.' }; });
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText('Claude Code on Studio iMac: The sign-in didn’t finish. Start it again.');
  await page.evaluate(() => (window as any).__remoteRevoke('dev-studio'));
  await expect(panel.locator('[data-agent-row^="dev-studio:"]')).toHaveCount(0);
  await expect(panel.locator('[data-agent-alert^="dev-studio:"]')).toHaveCount(0);
  await expect(panel.locator('[data-key^="dev-studio:"]')).toHaveCount(0);
});

test('an unknown or environment-only login asks before signing in, in its own words', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__agentUnknown = ['dev-nas:codex']; w.__agentEnvironment = ['dev-nas:claude']; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await expect(panel.getByRole('group', { name: 'PandaCode can’t tell whether Codex is signed in on Home NAS. If it is, signing in replaces that account.' })).toBeVisible();
  expect(await calls(page, 'start')).toEqual([]);
  await panel.getByRole('button', { name: 'Don’t sign in' }).click();
  await panel.getByRole('button', { name: 'Sign in again on Home NAS (Claude Code)' }).click();
  await expect(panel.getByRole('group', { name: /Claude Code on Home NAS is signed in with an API key or token from its environment, which its connection mode uses\./ })).toBeVisible();
  await panel.getByRole('button', { name: 'Sign in anyway' }).click();
  expect((await calls(page, 'start')).map((c: any) => c.provider)).toEqual(['claude']);
});

test('with no other computer, the empty state names this computer’s device ID', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { const w = window as any; for (const id of ['dev-studio', 'dev-nas', 'dev-laptop']) w.__remoteRevoke(id); });
  await expect(panel.getByText(/None of your other computers has remote control on/)).toContainText('give this computer Full there with sudo panda-connect grant dev-this full.');
  await expect(panel.getByText(/None of your other computers/).locator('code')).toHaveText(['sudo panda-connect grant dev-this full']);
});

test('a link opens by itself only for this window’s own run, not one another device replaced it with', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentStartLink = true; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  await expect.poll(() => agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
  await page.evaluate(() => { (window as any).__agentHostReplace = ['dev-nas:codex']; });
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('R2R2-R2R2');
  await poll(page);
  expect(await agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
});

test('a sign-in the computer lost (restart or update) says so instead of an empty panel', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toBeVisible();
  await page.evaluate(() => { (window as any).__agentHostRestart = ['dev-nas']; });
  await poll(page);
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText('Codex on Home NAS: The sign-in on Home NAS ended (the computer restarted or PandaCode was updated). Start it again.');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
});

test('a computer’s warning and error regions stay put while another computer’s sign-in moves on', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentRefused = ['dev-nas']; });
  await expect(panel.locator('[data-agent-error="dev-nas"]')).toContainText('Signing agents in on Home NAS needs Full access.');
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Codex)' }).click();
  await poll(page);
  await page.evaluate(() => {
    const w = window as any;
    w.__errorNode = document.querySelector('[data-agent-error="dev-nas"]');
    w.__warningNode = document.querySelector('[data-agent-warning="dev-studio"]');
    w.__nasRow = document.querySelector('[data-agent-device="dev-nas"]');
    w.__agentStatusFailures = 1;
  });
  await poll(page);
  await expect(panel.locator('[data-agent-warning="dev-studio"]')).toContainText('Couldn’t reach Studio iMac');
  await poll(page, 4000);
  await expect(panel.locator('[data-agent-warning="dev-studio"]')).toBeEmpty();
  await page.evaluate(() => { (window as any).__codexApproved = true; });
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-studio:codex"]')).toContainText('Signed in');
  expect(await page.evaluate(() => {
    const w = window as any;
    return [w.__errorNode === document.querySelector('[data-agent-error="dev-nas"]'), w.__nasRow === document.querySelector('[data-agent-device="dev-nas"]'), w.__warningNode === document.querySelector('[data-agent-warning="dev-studio"]')];
  })).toEqual([true, true, true]);
});

test('Refresh on an agent that isn’t installed brings focus back to that agent', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentNotInstalled = ['dev-nas:codex']; });
  const refresh = panel.getByRole('button', { name: 'Refresh Home NAS (Codex)' });
  await refresh.focus();
  await page.evaluate(() => { (window as any).__agentNotInstalled = []; });
  await page.keyboard.press('Enter');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
});

test('a code whose call dropped is read back at once instead of being assumed lost', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  await code.fill('good-code');
  const reads = (await calls(page, 'status')).length;
  // The code gets there but its answer is lost; the status read sent at once answers only when the clock moves.
  await page.evaluate(() => { const w = window as any; w.__agentCodeDropped = true; w.__agentStatusDelay = 1000; });
  await code.press('Enter');
  const warning = panel.locator('[data-agent-warning="dev-studio"]');
  await expect(warning).toHaveText('The connection dropped while sending the code to Studio iMac. Wait a moment; if the sign-in doesn’t finish, enter the code again.');
  await expect.poll(async () => (await calls(page, 'status')).length).toBe(reads + 1);
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Checking code…');
  await expect(code).toHaveCount(0);
  await expect(panel.getByText(/didn’t reach/)).toHaveCount(0);
  await poll(page, 1000);
  await expect(panel.locator('[data-agent-row="dev-studio:claude"]')).toContainText('Signed in');
  await expect(warning).toBeEmpty();
  expect((await calls(page, 'code')).map((c: any) => c.code)).toEqual(['good-code']);
});

test('text the computer answers that this window does not know is shown after the agent or computer it came from', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__agentSignInError = 'Something odd happened there.'; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText('Codex on Home NAS: Something odd happened there.');
  await expect(panel.locator('[data-agent-warning="dev-nas"]')).toBeEmpty();
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toBeVisible();
  await page.evaluate(() => { (window as any).__agentSignInError = 'Odd status.'; });
  await poll(page);
  await expect(panel.locator('[data-agent-warning="dev-nas"]')).toHaveText('Home NAS: Odd status.');
});

test('after the computer restarts, another device’s new run never opens a page here', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  await expect.poll(async () => (await agentLinks(page)).length).toBe(1);
  const [own] = await agentLinks(page);
  // Restarted, then another device started its own run (the run ids start again at a new random point).
  await page.evaluate(() => { (window as any).__agentHostRestart = ['dev-studio']; });
  await poll(page);
  const restarted = 'Claude Code on Studio iMac: The sign-in on Studio iMac ended (the computer restarted or PandaCode was updated). Start it again.';
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText(restarted);
  // Nothing of this window's runs there: no polling. The computer reconnecting reads it again.
  await page.evaluate(() => { const w = window as any; w.__agentHostStart = ['dev-studio:claude']; w.__remoteOnline('dev-studio', false); });
  await expect(panel.locator('[data-agent-device="dev-studio"][data-offline]')).toBeVisible();
  await page.evaluate(() => (window as any).__remoteOnline('dev-studio', true));
  await expect(panel.locator('[data-key="dev-studio:claude:status"]')).toHaveText('Starting the sign-in on Studio iMac…');
  await poll(page);
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).not.toHaveAttribute('href', own);
  await poll(page);
  expect(await agentLinks(page)).toEqual([own]);
  await expect(panel.locator('[data-agent-alert="dev-studio:claude"]')).toHaveText(restarted);
});

test('a restart and another device’s start between two reads: the new run’s link never opens here', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  await expect.poll(async () => (await agentLinks(page)).length).toBe(1);
  const [own] = await agentLinks(page);
  await page.evaluate(() => { const w = window as any; w.__agentHostRestart = ['dev-studio']; w.__agentHostStart = ['dev-studio:claude']; });
  await poll(page);
  await poll(page);
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).not.toHaveAttribute('href', own);
  await poll(page);
  expect(await agentLinks(page)).toEqual([own]);
});

test('a computer’s error region is there, empty, from the first render, and its Refresh is described by it', async ({ page }) => {
  const panel = await openAgentLogin(page);
  const error = panel.locator('[data-agent-error="dev-nas"]');
  await expect(error).toHaveCount(1);
  await expect(error).toBeEmpty();
  await expect(error).toHaveAttribute('role', 'alert');
  await page.evaluate(() => { (window as any).__errorNode = document.querySelector('[data-agent-error="dev-nas"]'); });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await page.evaluate(() => { (window as any).__agentRefused = ['dev-nas']; });
  await poll(page);
  await expect(error).toContainText('Signing agents in on Home NAS needs Full access.');
  expect(await page.evaluate(() => (window as any).__errorNode === document.querySelector('[data-agent-error="dev-nas"]'))).toBe(true);
  const refresh = panel.getByRole('button', { name: 'Refresh Home NAS' });
  await expect(refresh).toHaveAttribute('aria-describedby', 'agent-error-dev-nas');
  await expect(refresh).toHaveAccessibleDescription(/Signing agents in on Home NAS needs Full access\./);
});

test('each agent’s alert sits right under that agent’s row', async ({ page }) => {
  const panel = await openAgentLogin(page);
  for (const k of ['dev-studio:claude', 'dev-studio:codex', 'dev-nas:claude', 'dev-nas:codex']) {
    const below = await page.evaluate(key => {
      const alert = document.querySelector(`[data-agent-alert="${key}"]`);
      return !!alert?.previousElementSibling?.querySelector(`[data-agent-row="${key}"]`);
    }, k);
    expect(below, k).toBe(true);
  }
  await page.evaluate(() => { (window as any).__agentHostFail = { 'dev-nas:claude': 'The sign-in didn’t finish. Start it again.' }; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await poll(page);
  const alert = panel.locator('[data-agent-alert="dev-nas:claude"]');
  await expect(alert).toHaveText('Claude Code on Home NAS: The sign-in didn’t finish. Start it again.');
  const box = async (selector: string) => (await panel.locator(selector).boundingBox())!;
  const [row, shown, next] = [await box('[data-agent-row="dev-nas:claude"]'), await box('[data-agent-alert="dev-nas:claude"]'), await box('[data-agent-row="dev-nas:codex"]')];
  expect(shown.y).toBeGreaterThanOrEqual(row.y + row.height - 1);
  expect(shown.y + shown.height).toBeLessThanOrEqual(next.y + 1);
});

test('a computer that goes offline mid-sign-in is not polled, and its outcome shows once it is back', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toBeVisible();
  await page.evaluate(() => (window as any).__remoteOnline('dev-nas', false));
  const nas = panel.locator('[data-agent-device="dev-nas"][data-offline]');
  await expect(nas).toContainText('Offline');
  await expect(panel.locator('[data-agent-row="dev-nas:codex"]')).toBeHidden();
  const reads = (await calls(page, 'status')).filter((c: any) => c.deviceId === 'dev-nas').length;
  await poll(page);
  await poll(page, 30_000);
  expect((await calls(page, 'status')).filter((c: any) => c.deviceId === 'dev-nas')).toHaveLength(reads);
  await page.evaluate(() => { const w = window as any; w.__agentHostFail = { 'dev-nas:codex': 'Sign-in timed out after 10 minutes. Start it again.' }; w.__remoteOnline('dev-nas', true); });
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText('Codex on Home NAS: Sign-in timed out after 10 minutes. Start it again.');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
});

test('a start whose call dropped says it may have started and reads the state at once', async ({ page }) => {
  const panel = await openAgentLogin(page);
  const reads = (await calls(page, 'status')).length;
  await page.evaluate(() => { const w = window as any; w.__agentStartDropped = true; w.__agentStatusDelay = 1000; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  const warning = panel.locator('[data-agent-warning="dev-nas"]');
  await expect(warning).toHaveText('The sign-in may have started on Home NAS; checking…');
  await expect(panel.getByText(/Press Sign in again|didn’t reach/)).toHaveCount(0);
  await expect.poll(async () => (await calls(page, 'status')).length).toBe(reads + 1);
  await poll(page, 1000);
  await expect(warning).toBeEmpty();
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText(/Starting the sign-in on Home NAS…|Enter code/);
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  expect(await calls(page, 'start')).toHaveLength(1);
});

test('a new run another device starts while a code is checked asks for its own code', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await poll(page);
  const code = panel.getByRole('textbox', { name: 'Code from the Claude Code sign-in page' });
  // Claude says nothing about this code; meanwhile another device replaces the run with its own.
  await code.fill('silent');
  await code.press('Enter');
  const status = panel.locator('[data-key="dev-studio:claude:status"]');
  await expect(status).toHaveText('Checking code…');
  await page.evaluate(() => { (window as any).__agentHostReplace = ['dev-studio:claude']; });
  await poll(page);
  await expect(status).toHaveText('Paste the code the sign-in page shows.');
  await expect(code).toBeVisible();
});

test('a refusal naming this computer’s full 36-character device id shows the whole grant command', async ({ page }) => {
  const id = '3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d';
  const panel = await openAgentLogin(page, () => { const w = window as any; w.__thisDeviceId = '3f2a9c1e-7b4d-4e8a-9c21-5d6f7a8b9c0d'; w.__agentRefused = ['dev-nas']; });
  await expect(panel.locator('[data-agent-error="dev-nas"]')).toContainText(`sudo panda-connect grant ${id} full.`);
  await expect(panel.locator('[data-agent-error="dev-nas"] code')).toHaveText(`sudo panda-connect grant ${id} full`);
  await expect(panel.locator('[data-agent-error="dev-nas"]')).not.toContainText('`');
});

test('adding or removing a computer leaves the other computers’ regions in place', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Studio iMac (Claude Code)' }).click();
  await page.evaluate(() => {
    const w = window as any;
    w.__keptSelectors = ['[data-agent-device="dev-studio"]', '[data-agent-warning="dev-studio"]', '[data-agent-error="dev-studio"]', '[data-agent-alert="dev-studio:claude"]', '[data-agent-alert="dev-studio:codex"]'];
    w.__kept = w.__keptSelectors.map((selector: string) => document.querySelector(selector));
    w.__studioMoves = 0;
    new MutationObserver(records => { for (const r of records) for (const n of r.removedNodes) if (n instanceof HTMLElement && (n.dataset.agentDevice === 'dev-studio' || n.querySelector('[data-agent-device="dev-studio"]'))) w.__studioMoves++; })
      .observe(document.body, { childList: true, subtree: true });
  });
  // Added: ProMini turns remote control on. Removed: Home NAS's pairing is revoked.
  await page.evaluate(() => (window as any).__machineHost('dev-mini', true));
  await expect(panel.locator('[data-agent-device="dev-mini"]')).toBeVisible();
  await page.evaluate(() => (window as any).__remoteRevoke('dev-nas'));
  await expect(panel.locator('[data-agent-device="dev-nas"]')).toHaveCount(0);
  const same = await page.evaluate(() => {
    const w = window as any;
    return w.__keptSelectors.map((selector: string, i: number) => !!w.__kept[i] && document.querySelector(selector) === w.__kept[i]);
  });
  expect(same).toEqual([true, true, true, true, true]);
  expect(await read(page, '__studioMoves')).toBe(0);
});
