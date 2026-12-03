import { expect, test, type Page } from '@playwright/test';

// Settings → Agents → Local code explorer: off by default. The main switch includes Claude Code,
// and the other harnesses require their own opt-in. The markers are read at each run start.
const settings = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
const harness = (page: Page, name: string) => settings(page).getByRole('checkbox', { name: `Local code explorer for ${name}`, exact: true });
const toggle = (page: Page) => settings(page).getByRole('checkbox', { name: 'Local code explorer (pandacode_explore)', exact: true });

async function openAgents(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Agents', exact: true }).click();
}

test('the local code explorer switch is off by default, explains permission checks, and saves', async ({ page }) => {
  await page.goto('/');
  await openAgents(page);
  await expect(toggle(page)).not.toBeChecked();
  await expect(settings(page).locator(`.info-mark[data-tip="Off by default. Applies next run. OpenCode checks native read, grep, glob and list rules. Claude Code and its relays (such as GLM and MiMo) check applicable read deny/ask rules, PreToolUse hooks, plugins and managed preferences. Restrictions can withhold the explorer."]`)).toHaveCount(1);

  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();

  // Reopened, Settings reads the saved value back.
  await page.keyboard.press('Escape');
  await expect(settings(page)).toBeHidden();
  await openAgents(page);
  await expect(toggle(page)).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(settings(page).locator('.setting-row:has(#explore-claude) .setting-status')).toBeHidden();
  await toggle(page).click();
  await expect(toggle(page)).not.toBeChecked();
});

test('an explorer switch that cannot be read shows no value and cannot be flipped', async ({ page }) => {
  await page.goto('/?explore-fail');
  await openAgents(page);
  await expect(toggle(page)).toBeDisabled();
  await expect(toggle(page)).not.toBeChecked();
  await expect(settings(page).getByText('Couldn’t read this setting.')).toBeVisible();
  const claudeStatus = settings(page).locator('.setting-row:has(#explore-claude) .setting-status');
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');
});

test('the explorer switch lists its harnesses: the main switch includes Claude Code and each other harness opt-in saves', async ({ page }) => {
  await page.goto('/');
  await openAgents(page);
  const claudeStatus = settings(page).locator('.setting-row:has(#explore-claude) .setting-status');
  await expect(toggle(page)).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');

  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeHidden();

  await toggle(page).click();
  await expect(toggle(page)).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');

  for (const name of ['GLM', 'MiMo', 'Alibaba Token Plan', 'Codex', 'Kimi Code', 'OpenCode', 'Pi', 'Oh My Pi', 'Grok Build']) {
    await expect(harness(page, name)).toBeEnabled();
    await expect(harness(page, name)).not.toBeChecked();
  }
  // One line per row: the hint is behind the title's mark.
  const codexRow = settings(page).locator('.setting-row:has(#explore-codex)');
  await expect(codexRow.locator('.info-mark[data-tip="Off by default: not measured. Takes effect while the switch above is on."]')).toHaveCount(1);
  await expect(codexRow.locator('small')).toBeHidden();
  const alibabaRow = settings(page).locator('.setting-row:has(#explore-alibaba)');
  await expect(alibabaRow.locator('.info-mark[data-tip="Off by default: not measured. Takes effect while the switch above is on."]')).toHaveCount(1);

  await harness(page, 'Codex').click();
  await expect(harness(page, 'Codex')).toBeChecked();
  await harness(page, 'Alibaba Token Plan').click();
  await expect(harness(page, 'Alibaba Token Plan')).toBeChecked();
  await page.keyboard.press('Escape');
  await expect(settings(page)).toBeHidden();
  await openAgents(page);
  await expect(harness(page, 'Codex')).toBeChecked();
  await expect(harness(page, 'Alibaba Token Plan')).toBeChecked();
  await expect(harness(page, 'GLM')).not.toBeChecked();
  await harness(page, 'Codex').click();
  await expect(harness(page, 'Codex')).not.toBeChecked();
  await harness(page, 'Alibaba Token Plan').click();
  await expect(harness(page, 'Alibaba Token Plan')).not.toBeChecked();
});

test('an unreadable harness’s explorer switch stays disabled and a refused save snaps back with the reason', async ({ page }) => {
  await page.goto('/?explore-harness-fail');
  await openAgents(page);
  await expect(harness(page, 'Codex')).toBeDisabled();
  await expect(harness(page, 'Codex')).not.toBeChecked();
  await expect(settings(page).locator('.setting-row:has(#explore-codex)').getByText('Couldn’t read this setting.')).toBeVisible();

  await harness(page, 'Kimi Code').click();
  await expect(harness(page, 'Kimi Code')).not.toBeChecked();
  await expect(settings(page).getByRole('alert').filter({ hasText: 'Could not save the setting: read-only file system' })).toBeVisible();
  await expect(harness(page, 'OpenCode')).toBeEnabled();
});
