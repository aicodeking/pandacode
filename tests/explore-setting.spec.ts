import { expect, test, type Locator, type Page } from '@playwright/test';

// Settings → Agents → Local code explorer: off by default. The main switch includes Claude Code,
// and the other harnesses require their own opt-in. The markers are read at each run start.
test.describe.configure({ timeout: 45_000 });
const settings = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
const harness = (page: Page, name: string) => settings(page).getByRole('checkbox', { name: `Local code explorer for ${name}`, exact: true });
const toggle = (page: Page) => settings(page).getByRole('checkbox', { name: 'Local code explorer (pandacode_explore)', exact: true });

async function boot(page: Page, url = '/'): Promise<void> {
  await page.goto(url, { waitUntil: 'domcontentloaded' });
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled({ timeout: 10_000 });
}

async function openAgents(page: Page): Promise<void> {
  const heading = settings(page).getByRole('heading', { name: 'Settings', exact: true });
  const button = page.getByRole('button', { name: 'Settings', exact: true });
  await expect(async () => {
    if (!await heading.isVisible()) await button.click({ timeout: 3_000 });
    await expect(heading).toBeVisible({ timeout: 3_000 });
  }).toPass({ intervals: [0, 250, 500], timeout: 20_000 });
  const agentsTab = settings(page).getByRole('tab', { name: 'Agents', exact: true });
  await agentsTab.click();
  await expect(agentsTab).toHaveAttribute('aria-selected', 'true');
  await expect(toggle(page)).toBeVisible();
}

/** Clicks a native switch and waits until its async save settles (checked state + re-enabled + not busy). */
async function flip(control: Locator, checked: boolean): Promise<void> {
  await expect(control).toBeEnabled();
  await expect(control).not.toHaveAttribute('aria-busy', 'true');
  await control.click();
  if (checked) await expect(control).toBeChecked();
  else await expect(control).not.toBeChecked();
  await expect(control).toBeEnabled();
  await expect(control).not.toHaveAttribute('aria-busy', 'true');
}

test('the local code explorer switch is off by default, explains permission checks, and saves', async ({ page }) => {
  await boot(page);
  await openAgents(page);
  await expect(toggle(page)).toBeEnabled();
  await expect(toggle(page)).not.toHaveAttribute('aria-busy', 'true');
  await expect(toggle(page)).not.toBeChecked();
  await expect(settings(page).locator(`.info-mark[data-tip="Off by default. Applies next run. OpenCode checks native read, grep, glob and list rules. Claude Code and its relays (such as GLM and MiMo) check applicable read deny/ask rules, PreToolUse hooks, plugins and managed preferences. Restrictions can withhold the explorer."]`)).toHaveCount(1);

  await flip(toggle(page), true);

  // Reopened, Settings reads the saved value back.
  await page.keyboard.press('Escape');
  await expect(settings(page)).toBeHidden();
  await openAgents(page);
  await expect(toggle(page)).toBeEnabled();
  await expect(toggle(page)).toBeChecked();
  await expect(harness(page, 'Claude Code')).not.toHaveAttribute('aria-busy', 'true');
  await expect(harness(page, 'Claude Code')).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(settings(page).locator('.setting-row:has(#explore-claude) .setting-status')).toBeHidden();
  await flip(toggle(page), false);
});

test('an explorer switch that cannot be read shows no value and cannot be flipped', async ({ page }) => {
  await boot(page, '/?explore-fail');
  await openAgents(page);
  await expect(toggle(page)).not.toHaveAttribute('aria-busy', 'true');
  await expect(toggle(page)).toBeDisabled();
  await expect(toggle(page)).not.toBeChecked();
  await expect(settings(page).getByText('Couldn’t read this setting.')).toBeVisible();
  const claudeStatus = settings(page).locator('.setting-row:has(#explore-claude) .setting-status');
  await expect(harness(page, 'Claude Code')).not.toHaveAttribute('aria-busy', 'true');
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');
});

test('the explorer switch lists its harnesses: the main switch includes Claude Code and each other harness opt-in saves', async ({ page }) => {
  await boot(page);
  await openAgents(page);
  const claudeStatus = settings(page).locator('.setting-row:has(#explore-claude) .setting-status');
  await expect(toggle(page)).toBeEnabled();
  await expect(toggle(page)).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).not.toHaveAttribute('aria-busy', 'true');
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');

  await flip(toggle(page), true);
  await expect(harness(page, 'Claude Code')).toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeHidden();

  await flip(toggle(page), false);
  await expect(harness(page, 'Claude Code')).not.toBeChecked();
  await expect(harness(page, 'Claude Code')).toBeDisabled();
  await expect(claudeStatus).toBeVisible();
  await expect(claudeStatus).toHaveText('Included when Local code explorer is on.');
  await expect(claudeStatus).not.toHaveAttribute('role', 'alert');

  await Promise.all(['GLM', 'MiMo', 'Alibaba Token Plan', 'Codex', 'Kimi Code', 'OpenCode', 'Pi', 'Oh My Pi', 'Grok Build'].map(async name => {
    const control = harness(page, name);
    await expect(control).toBeEnabled();
    await expect(control).not.toHaveAttribute('aria-busy', 'true');
    await expect(control).not.toBeChecked();
  }));
  // One line per row: the hint is behind the title's mark.
  const codexRow = settings(page).locator('.setting-row:has(#explore-codex)');
  await expect(codexRow.locator('.info-mark[data-tip="Off by default: not measured. Takes effect while the switch above is on."]')).toHaveCount(1);
  await expect(codexRow.locator('small')).toBeHidden();
  const alibabaRow = settings(page).locator('.setting-row:has(#explore-alibaba)');
  await expect(alibabaRow.locator('.info-mark[data-tip="Off by default: not measured. Takes effect while the switch above is on."]')).toHaveCount(1);

  await flip(harness(page, 'Codex'), true);
  await flip(harness(page, 'Alibaba Token Plan'), true);
  await page.keyboard.press('Escape');
  await expect(settings(page)).toBeHidden();
  await openAgents(page);
  await expect(harness(page, 'Codex')).toBeEnabled();
  await expect(harness(page, 'Codex')).toBeChecked();
  await expect(harness(page, 'Alibaba Token Plan')).toBeEnabled();
  await expect(harness(page, 'Alibaba Token Plan')).toBeChecked();
  await expect(harness(page, 'GLM')).toBeEnabled();
  await expect(harness(page, 'GLM')).not.toBeChecked();
  await flip(harness(page, 'Codex'), false);
  await flip(harness(page, 'Alibaba Token Plan'), false);
});

test('an unreadable harness’s explorer switch stays disabled and a refused save snaps back with the reason', async ({ page }) => {
  await boot(page, '/?explore-harness-fail');
  await openAgents(page);
  await expect(harness(page, 'Codex')).not.toHaveAttribute('aria-busy', 'true');
  await expect(harness(page, 'Codex')).toBeDisabled();
  await expect(harness(page, 'Codex')).not.toBeChecked();
  await expect(settings(page).locator('.setting-row:has(#explore-codex)').getByText('Couldn’t read this setting.')).toBeVisible();

  await flip(harness(page, 'Kimi Code'), false);
  await expect(settings(page).getByRole('alert').filter({ hasText: 'Could not save the setting: read-only file system' })).toBeVisible();
  await expect(harness(page, 'OpenCode')).toBeEnabled();
});
