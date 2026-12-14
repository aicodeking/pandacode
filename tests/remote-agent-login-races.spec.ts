import { expect, test } from '@playwright/test';
import { agentLinks, calls, openAgentLogin, poll, read } from './remote-agent-login-helpers';

/* Agent sign-in (see remote-agent-login.spec.ts) where answers cross: a Cancel and the sign-in finishing, a status
 * that arrives after a newer one, and a section mounted again while Settings stays open. */

const codexReply = (reply: any) => reply.reply.agents.find((agent: any) => agent.provider === 'codex').signIn;

test('a Cancel that crosses the sign-in finishing ends Signed in, not cancelled', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  // The CLI finishes there as the Cancel arrives.
  await page.evaluate(() => { (window as any).__agentCancelCrosses = ['dev-nas:codex']; });
  await panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' }).click();
  const status = panel.locator('[data-key="dev-nas:codex:status"]');
  await expect(status).toHaveText('Sign-in cancelled.');
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-nas:codex"]')).toContainText('Signed in');
  await expect(status).toHaveText('');
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText('');
  await expect(page.locator('#toast')).toContainText('Codex is signed in on Home NAS');
  // The Cancel's reply said failed (cancelled) for run N, not settled; the next status said done for run N.
  const replies = (await read(page, '__agentSignInReplies')).filter((reply: any) => reply.deviceId === 'dev-nas');
  const at = replies.findIndex((reply: any) => reply.action === 'cancel');
  const [cancelled, next] = [codexReply(replies[at]), codexReply(replies[at + 1])];
  expect(replies[at + 1].action).toBe('status');
  expect(cancelled).toMatchObject({ state: 'failed', message: 'Sign-in cancelled.', settled: false });
  expect(next).toMatchObject({ state: 'done', run: cancelled.run });
  // Settled: polling stops.
  const reads = (await calls(page, 'status')).length;
  await poll(page, 60_000);
  expect(await calls(page, 'status')).toHaveLength(reads);
});

test('a status that arrives after a newer one, holding the replaced run, is dropped', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  const code = panel.getByLabel('One-time code for Codex on Home NAS');
  await expect(code).toHaveText('K7QD-3MZPX');
  // The next poll reads run N but its answer is slow.
  await page.evaluate(() => { (window as any).__agentStatusDelay = 1000; });
  await poll(page);
  // Another device replaces the run; the computer comes back online and a newer read shows run M at once.
  await page.evaluate(() => { const w = window as any; w.__agentHostReplace = ['dev-nas:codex']; w.__remoteOnline('dev-nas', false); });
  await expect(panel.locator('[data-agent-device="dev-nas"][data-offline]')).toBeVisible();
  await page.evaluate(() => (window as any).__remoteOnline('dev-nas', true));
  await expect(code).toHaveText('R2R2-R2R2');
  // The slow answer (run N) arrives now, before the next poll: it must not bring run N back.
  await page.clock.runFor(1000);
  await expect(code).toHaveText('R2R2-R2R2');
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Enter code R2R2-R2R2 on the sign-in page, then come back here.');
});

test('signing out of Connect and in again leaves one set of listeners: one click, one start', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await panel.getByRole('button', { name: 'Sign out' }).click();
  await expect(panel.getByRole('button', { name: 'Sign in with GitHub' })).toBeVisible();
  await panel.getByRole('button', { name: 'Sign in with GitHub' }).click();
  // The preview's sign-in finishes after 400 ms (the page clock is paused).
  await page.clock.runFor(400);
  await expect(panel.locator('[data-agent-row="dev-nas:codex"]')).toContainText('Not signed in');
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
  expect(await calls(page, 'start')).toHaveLength(1);
  await expect.poll(() => agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
  await panel.getByRole('button', { name: 'Copy code' }).click();
  await expect(page.locator('#toast')).toContainText('Code copied');
  // One copy before the page opened, one for the click: a second set of listeners would add another.
  expect(await read(page, '__clipboardWrites')).toEqual(['K7QD-3MZPX', 'K7QD-3MZPX']);
  expect(await agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
});

test('a sign-in page that can’t open by itself says so and leaves its link to use', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__openFails = true; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await poll(page);
  const status = panel.locator('[data-key="dev-nas:claude:status"]');
  await expect(status).toHaveText('Couldn’t open the sign-in page. Use Open the sign-in page. Paste the code the sign-in page shows.');
  await expect(status).toHaveAttribute('role', 'status');
  const link = panel.getByRole('link', { name: 'Open the sign-in page' });
  await expect(link).toBeVisible();
  await expect(link).toBeFocused();
  expect(await agentLinks(page)).toEqual([]);
});

test('Codex’s page opens even when its code can’t be copied', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { (window as any).__clipboardFails = true; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect.poll(() => agentLinks(page)).toEqual(['https://auth.openai.com/codex/device']);
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Enter code K7QD-3MZPX on the sign-in page, then come back here.');
});

test('Codex with device code sign-in off says how to turn it on', async ({ page }) => {
  const panel = await openAgentLogin(page);
  const reason = 'Device code sign-in is off for this ChatGPT account or workspace. Turn it on in ChatGPT’s security settings, then try again.';
  await page.evaluate(text => { (window as any).__agentHostFail = { 'dev-nas:codex': text }; }, reason);
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText(`Codex on Home NAS: ${reason}`);
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveAttribute('role', 'alert');
  await expect(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).toBeFocused();
});

test('each computer is its own labelled group, and a code or cancel names the run it is for', async ({ page }) => {
  const panel = await openAgentLogin(page);
  const nas = panel.getByRole('group', { name: 'Home NAS' });
  await expect(nas).toHaveAttribute('data-agent-device', 'dev-nas');
  await expect(nas.locator('[data-agent-row="dev-nas:codex"]')).toBeVisible();
  await expect(panel.getByRole('group', { name: 'Studio iMac' }).locator('[data-agent-row="dev-studio:claude"]')).toBeVisible();
  await expect(panel.getByRole('group', { name: 'Old laptop' })).toContainText('Offline');
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await poll(page);
  await panel.getByLabel('Code from the Claude Code sign-in page').fill('good-code');
  await panel.getByRole('button', { name: 'Submit' }).click();
  await poll(page);
  await panel.getByRole('button', { name: 'Sign in again on Home NAS (Codex)' }).or(panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' })).click();
  await panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' }).click();
  const [code] = await calls(page, 'code'), [cancel] = await calls(page, 'cancel');
  const runs = (await read(page, '__agentSignInReplies')).filter((reply: any) => reply.action === 'start').map((reply: any) => reply.reply.startedRun);
  expect(runs).toHaveLength(2);
  expect([code.run, cancel.run]).toEqual(runs);
});

