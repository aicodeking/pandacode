import { expect, test } from '@playwright/test';
import { agentLinks, calls, openAgentLogin, poll } from './remote-agent-login-helpers';
import { pauseClock } from './page-clock-helper';

/* Agent sign-in (see remote-agent-login.spec.ts) when things don't go the usual way: a Cancel reply that arrives
 * late or not at all, a Claude prompt that is never seen, a Codex code that can't be read, an unknown device ID, and
 * a shortcut whose target never shows. */

async function codexWaiting(page: import('@playwright/test').Page, panel: import('@playwright/test').Locator) {
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveText('K7QD-3MZPX');
}

test('a Cancel reply that arrives after a newer status saying done leaves the row Signed in', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await codexWaiting(page, panel);
  // The Cancel's reply is held; the sign-in finishes as it lands, and the next poll says done.
  await page.evaluate(() => { const w = window as any; w.__agentDelay = 3000; w.__agentCancelCrosses = ['dev-nas:codex']; });
  await panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' }).click();
  await poll(page);
  const row = panel.locator('[data-agent-row="dev-nas:codex"]');
  await expect(row.locator('small')).toHaveText('Signed in');
  // The held reply (cancelled, not signed in) comes now: it must not take the row back.
  await poll(page, 1000);
  await expect(row.locator('small')).toHaveText('Signed in');
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('');
  await expect(panel.locator('[data-agent-alert="dev-nas:codex"]')).toHaveText('');
});

test('a Cancel whose call dropped says it may not have got there, then reads the state at once', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await codexWaiting(page, panel);
  await page.evaluate(() => { const w = window as any; w.__agentCancelDropped = true; w.__agentStatusDelay = 1000; });
  const reads = (await calls(page, 'status')).length;
  await panel.getByRole('button', { name: 'Cancel signing Codex in on Home NAS' }).click();
  await expect(panel.locator('[data-agent-warning="dev-nas"]')).toHaveText('Cancel may not have reached Home NAS. Checking…');
  await expect.poll(async () => (await calls(page, 'status')).length).toBe(reads + 1);
  await poll(page, 1000);
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Sign-in cancelled.');
  await expect(panel.locator('[data-agent-warning="dev-nas"]')).toHaveText('');
});

test('Claude Code: once its link shows, the code field is there even before its prompt is seen', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentClaudeWaits = ['dev-nas:claude']; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Claude Code)' }).click();
  await poll(page);
  await expect(panel.locator('[data-key="dev-nas:claude:status"]')).toHaveText('Sign in on the page, then paste the code it shows.');
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toBeVisible();
  const field = panel.getByLabel('Code from the Claude Code sign-in page');
  await expect(field).toBeVisible();
  await expect(field).toBeFocused();
  await field.fill('good-code');
  await panel.getByRole('button', { name: 'Submit' }).click();
  await expect(panel.locator('[data-key="dev-nas:claude:status"]')).toHaveText('Checking code…');
  expect((await calls(page, 'code')).map((c: any) => c.code)).toEqual(['good-code']);
  await poll(page);
  await expect(panel.locator('[data-agent-row="dev-nas:claude"] small')).toHaveText('Signed in');
});

test('Codex: a link with no code PandaCode could read says where the code is, and the page doesn’t open by itself', async ({ page }) => {
  const panel = await openAgentLogin(page, () => { (window as any).__agentCodexNoCode = ['dev-nas:codex']; });
  await panel.getByRole('button', { name: 'Sign in on Home NAS (Codex)' }).click();
  await poll(page);
  await expect(panel.locator('[data-key="dev-nas:codex:status"]')).toHaveText('Open the page and enter the code Codex shows on Home NAS’s terminal.');
  await expect(panel.getByRole('link', { name: 'Open the sign-in page' })).toHaveAttribute('href', 'https://auth.openai.com/codex/device');
  await expect(panel.getByLabel('One-time code for Codex on Home NAS')).toHaveCount(0);
  expect(await agentLinks(page)).toEqual([]);
});

test('with this computer’s ID unknown, the empty state says where to find it, with the command as code', async ({ page }) => {
  const panel = await openAgentLogin(page);
  await page.evaluate(() => { const w = window as any; for (const id of ['dev-this', 'dev-studio', 'dev-nas', 'dev-laptop']) w.__remoteRevoke(id); });
  const note = panel.getByText(/None of your other computers has remote control on/);
  await expect(note).toContainText('give this computer Full there with sudo panda-connect grant, followed by this computer’s ID (shown under Remote access) and full.');
  await expect(note.locator('code')).toHaveText(['sudo panda-connect grant', 'full']);
  await expect(note).not.toContainText('<device-id>');
  await expect(note).not.toContainText('`');
});

test('a provider card shortcut whose section never shows says so politely after 10 s and focuses the page heading', async ({ page }) => {
  await page.clock.install({ time: Date.parse('2026-12-09T12:00:00.000Z') });
  // Remote access can't load its state, so Agent sign-in never draws.
  await page.addInitScript(() => { (window as any).__remoteStatusFailures = 1e6; });
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('tab', { name: 'Providers', exact: true }).click();
  await page.locator('#claude-connection > summary').click();
  await pauseClock(page, Date.parse('2026-12-09T12:10:00.000Z'));
  await page.locator('#claude-connection').getByRole('button', { name: 'Remote access › Agent sign-in' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  const note = panel.locator('[data-reveal-note]');
  await page.clock.runFor(9_000);
  await expect(note).toHaveCount(0);
  await page.clock.runFor(1_100);
  await expect(panel.getByRole('heading', { name: 'Remote access', level: 2 })).toBeFocused();
  await expect(note).toHaveText('Couldn’t find the agent sign-in section. Open Settings → Remote access.');
  await expect(note).toHaveAttribute('aria-live', 'polite');
});
