import { expect, test } from '@playwright/test';
import { PROVIDERS_DELAY, type BootWindow, slowProviders, answered, paintedBeforeProviders, release, threadPainted } from './helpers';

test('the first thread shows before list_providers answers, with no install note and Send usable', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent', exact: true })).toBeEnabled();
  await expect(page.locator('#composer button[type="submit"].send-button')).toBeEnabled();
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  // Once it answers the agent's name is the harness's own.
  await expect(page.locator('#transcript .agent-message .message-meta strong').first()).toHaveText('Claude Code');
  await expect(page.locator('#composer button[type="submit"].send-button')).toBeEnabled();
  expect(await page.evaluate(() => (window as BootWindow).__installNotes)).toEqual([]);
});

test('names and labels paint from the last launch\'s list, then follow list_providers', async ({ page }) => {
  test.setTimeout(30_000);
  const lastLaunch = [
    { id: 'claude', name: 'Claude (last launch)', installed: true, models: [{ id: 'sonnet', name: 'Sonnet (last launch)', description: '' }] },
    { id: 'codex', name: 'Codex', installed: true, models: [] },
  ];
  await slowProviders(page, lastLaunch, true);
  await page.goto('/');
  const author = page.locator('#transcript .agent-message .message-meta strong').first();
  const label = page.locator('#model-picker-trigger [data-model-label]');
  await paintedBeforeProviders(page);
  await expect(author).toHaveText('Claude (last launch)');
  await expect(label).toHaveText('Sonnet (last launch)');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();
  await page.evaluate(() => (window as BootWindow & { __releaseProviders?: () => void }).__releaseProviders?.());
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  await expect(author).toHaveText('Claude Code');
  await expect(label).not.toContainText('last launch');
  // The answer is kept for the next launch.
  const kept = await page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]') as { id: string; name: string }[]);
  expect(kept.find(entry => entry.id === 'claude')?.name).toBe('Claude Code');
  expect(await page.evaluate(() => (window as BootWindow).__installNotes)).toEqual([]);
});

test('a last-launch list with nothing installed still shows no install note before the answer', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, [{ id: 'claude', name: 'Claude Code', installed: false, models: [] }]);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await expect(page.locator('#composer button[type="submit"].send-button')).toBeEnabled();
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  expect(await page.evaluate(() => (window as BootWindow).__installNotes)).toEqual([]);
});

test('the model picker opened before list_providers answers shows Loading, then the real harnesses', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  // With no last-launch list, messages are signed with the harness's built-in name, never 'Agent'.
  await expect(page.locator('#transcript .agent-message .message-meta strong').first()).toHaveText('Claude');
  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });
  await expect(menu.locator('.model-menu-list')).toHaveText(/Loading…/);
  await expect(menu.locator('.model-menu-rail [role="tab"][data-view^="h:"]')).toHaveCount(0);
  // Nothing to count yet: the search field says so instead of "Search 0 models, 0 harnesses…".
  const search = menu.locator('input').first();
  await expect(search).toHaveAttribute('placeholder', 'Loading models…');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();
  await release(page);
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  // The same picker fills in: the real harnesses, no Loading row, and it stayed open.
  await expect(menu).toBeVisible();
  await expect(menu.locator('.model-menu-rail [data-view="h:claude"]')).toBeVisible();
  await expect(menu.locator('.model-menu-list')).not.toHaveText(/^Loading…$/);
  await expect(menu.locator('.model-menu-list [role="option"]:not([disabled])').first()).toBeVisible();
  await expect(search).toHaveAttribute('placeholder', /^Search [1-9]\d* models, [1-9]\d* harnesses…$/);
  await expect(page.locator('#transcript .agent-message .message-meta strong').first()).toHaveText('Claude Code');
});

test('New task twice while list_providers is out makes one draft', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.locator('#prompt').click();
  await page.keyboard.press('ControlOrMeta+n');
  await page.keyboard.press('ControlOrMeta+n');
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0), 'nothing is created before the list answers').toBe(0);
  await release(page);
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__drafts ?? 0)).toBe(1);
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  // Settled: no late second draft.
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0)).toBe(1);
});

test('a menu open when list_providers answers stays open while the names update in place', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, [{ id: 'claude', name: 'Claude (last launch)', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  const author = page.locator('#transcript .agent-message .message-meta strong').first();
  await expect(author).toHaveText('Claude (last launch)');
  const message = page.locator('#transcript .agent-message').first();
  await message.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  await page.locator('#mode-picker-trigger').click();
  const menu = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(menu.getByRole('menuitemradio')).toHaveCount(5, { timeout: 10_000 });
  await release(page);
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  await expect(author).toHaveText('Claude Code');
  await expect(menu).toBeVisible();
  // The row was renamed, not redrawn.
  expect(await message.evaluate(el => Boolean((el as HTMLElement & { __kept?: boolean }).__kept))).toBe(true);
});

test('a click on the model trigger survives a composer re-render while the picker loads', async ({ page }) => {
  test.setTimeout(45_000);
  let releasePicker: () => void = () => {};
  const pickerHeld = new Promise<void>(resolve => { releasePicker = resolve; });
  let pickerAsked = false;
  await page.route(/\/src\/model-picker\.ts(\?|$)/, async route => { pickerAsked = true; await pickerHeld; await route.continue(); });
  await page.goto('/');
  await threadPainted(page);
  await page.locator('#model-picker-trigger').click();
  await expect.poll(() => pickerAsked, { timeout: 10_000 }).toBe(true);
  // A boot re-render replaces the trigger while the module is still loading.
  await page.evaluate(() => { const old = document.querySelector('#model-picker-trigger')!; old.replaceWith(old.cloneNode(true)); });
  releasePicker();
  await expect(page.locator('.model-menu')).toBeVisible({ timeout: 10_000 });
});

test('a New task press while the list is out shows busy and makes exactly one draft', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  const button = page.locator('.sidebar-actions .new-task-button');
  await button.click();
  await expect(button).toHaveAttribute('aria-busy', 'true');
  await button.click();
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0), 'nothing is created before the list answers').toBe(0);
  await release(page);
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__drafts ?? 0), { timeout: 10_000 }).toBe(1);
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(button).not.toHaveAttribute('aria-busy', 'true');
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0)).toBe(1);
});

test('a ⌘N press while the list is out shows the same busy state as the button, pulsing its icon', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  const button = page.locator('.sidebar-actions .new-task-button');
  await page.locator('#prompt').click();
  await page.keyboard.press('ControlOrMeta+n');
  await expect(button).toHaveAttribute('aria-busy', 'true');
  await expect(button.locator('.icon').first()).toHaveCSS('animation-name', 'state-pulse');
  await release(page);
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  await expect(button).not.toHaveAttribute('aria-busy', 'true');
  await expect(button.locator('.icon').first()).toHaveCSS('animation-name', 'none');
});

test('reduced motion: a busy New task button holds its icon dimmed instead of pulsing', async ({ page }) => {
  test.setTimeout(30_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  const button = page.locator('.sidebar-actions .new-task-button');
  await button.click();
  await expect(button).toHaveAttribute('aria-busy', 'true');
  await expect(button.locator('.icon').first()).toHaveCSS('animation-name', 'none');
  await expect(button.locator('.icon').first()).toHaveCSS('opacity', '0.45');
  await release(page);
});

test('Settings Default model opened before list_providers answers shows Loading, then real harnesses', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(settings.locator('#default-model')).toBeVisible({ timeout: 10_000 });
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await settings.locator('#default-model').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });
  await expect(menu.locator('.model-menu-list')).toHaveText(/Loading…/);
  await expect(menu.locator('.model-menu-rail [role="tab"][data-view^="h:"]')).toHaveCount(0);
  const search = menu.locator('input').first();
  await expect(search).toHaveAttribute('placeholder', 'Loading models…');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await release(page);
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  await expect(menu).toBeVisible();
  await expect(menu.locator('.model-menu-rail [data-view="h:claude"]')).toBeVisible();
  await expect(menu.locator('.model-menu-list')).not.toHaveText(/^Loading…$/);
  await expect(menu.locator('.model-menu-list [role="option"]:not([disabled])').first()).toBeVisible();
  await expect(search).toHaveAttribute('placeholder', /^Search [1-9]\d* models, [1-9]\d* harnesses…$/);
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  await expect(settings.locator('#default-provider')).toContainText('Claude Code');
});

test('Settings Recommended, Agents, and Model routing update live when list_providers settles', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  const installState = settings.locator('[data-recommendation="agent"] .recommended-state');
  await expect(installState).toHaveText('Not set', { timeout: 10_000 });

  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Model routing', exact: true }).click();
  const routing = settings.locator('#model-routing-settings');
  await expect(routing).toHaveText(/Loading…/);
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await release(page);
  await expect.poll(() => answered(page), { timeout: PROVIDERS_DELAY + 5_000 }).not.toBeNull();
  await expect(routing.locator('.model-routing')).toBeVisible({ timeout: 10_000 });
  await expect(routing.locator('.routing-pool-harness[data-provider="claude"]')).toBeVisible();
  // Recommended refreshed live on providersChanged without waiting to switch back to the tab.
  await expect(installState).toHaveText('Set');
  await settings.getByRole('tab', { name: 'Harnesses', exact: true }).click();
  await expect(settings.locator('.provider-diagnostic[data-provider="claude"] code')).toHaveText('/sample/bin/claude');
});

test('providerCatalog retains discovered models after loadModels and across subsequent providersLanded', async ({ page }) => {
  test.setTimeout(45_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();

  await expect.poll(() => page.evaluate(() => {
    const saved = JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]') as { id: string; models: { id: string }[] }[];
    return saved.find(entry => entry.id === 'claude')?.models.map(m => m.id) ?? [];
  }), { timeout: 10_000 }).toContain('sonnet');

  // Opening Settings → Agents triggers list_providers({ force: true }) -> providersLanded(..., true).
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(settings.locator('.provider-diagnostic[data-provider="claude"] code')).toHaveText('/sample/bin/claude', { timeout: 10_000 });

  const afterRefresh = await page.evaluate(() => {
    const saved = JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]') as { id: string; models: { id: string }[] }[];
    return saved.find(entry => entry.id === 'claude')?.models.map(m => m.id) ?? [];
  });
  expect(afterRefresh).toContain('sonnet');
});

test('Agent updates dialog opened before list_providers resolves updates live when list_providers lands', async ({ page }) => {
  test.setTimeout(45_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('button', { name: 'Check updates', exact: true }).click();

  const dialog = page.getByRole('dialog', { name: 'Agent updates', exact: true });
  await expect(dialog).toBeVisible({ timeout: 10_000 });
  await expect(dialog).toContainText('No installed agents found.');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect(dialog.locator('.agent-update-row[data-provider="claude"]')).toBeVisible({ timeout: 10_000 });
  await expect(dialog).not.toContainText('No installed agents found.');
});

test('showProviderConnections awaits knownProviders before mounting', async ({ page }) => {
  test.setTimeout(45_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  // Trigger the real [data-action="provider-connections"] click handler before list_providers resolves.
  await page.evaluate(() => {
    const trigger = document.createElement('button');
    trigger.type = 'button';
    trigger.dataset.action = 'provider-connections';
    document.body.append(trigger);
    trigger.click();
    trigger.remove();
  });

  const dialog = page.getByRole('dialog', { name: 'Provider connections', exact: true });
  await expect(dialog).toBeVisible({ timeout: 10_000 });
  await expect(dialog.locator('.dialog-loading')).toHaveText('Loading connections…');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect(dialog.locator('.dialog-loading')).toHaveCount(0, { timeout: 10_000 });
  await expect(dialog.locator('.connection-card, #named-connections')).not.toHaveCount(0);
});

test('open composer menu stays open when list_providers lands on a thread with queued messages and updates queue agent name in place', async ({ page }) => {
  test.setTimeout(45_000);
  await page.setViewportSize({ width: 420, height: 760 });
  await slowProviders(page, [{ id: 'claude', name: 'Claude (last launch)', installed: true, models: [] }], true);
  await page.addInitScript(() => { (window as BootWindow).__holdAgent = true; });
  await page.goto('/');
  await paintedBeforeProviders(page);

  await page.locator('#prompt').fill('Start a run before list_providers');
  await page.locator('#prompt').press('Enter');
  await expect(page.locator('#composer .stop-button')).toBeVisible({ timeout: 10_000 });
  await page.locator('#prompt').fill('Queued before list_providers');
  await page.locator('#prompt').press('Enter');

  const queuePanel = page.locator('#composer > .queue-panel');
  const queueNext = queuePanel.locator('.queue-next');
  await expect(queueNext).toHaveText('Waiting – Claude (last launch) is working', { timeout: 10_000 });
  await queuePanel.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  await queueNext.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  // A narrow queue shows only “Waiting”; the agent's name stays in the text for assistive tech.
  const compact = () => queuePanel.evaluate(panel => {
    const rect = (selector: string) => panel.querySelector(selector)!.getBoundingClientRect();
    return { panel: panel.getBoundingClientRect().width, agent: rect('.queue-agent').width, heading: rect('.queue-heading').height, firstRow: rect('.queue-row').top - rect('.queue-heading').top };
  });
  const before = await compact();
  expect(before.panel, 'the queue is narrow enough for the compact status').toBeLessThanOrEqual(352);
  expect(before.agent, 'only “Waiting” shows').toBeLessThanOrEqual(1);
  expect(before.heading).toBeLessThanOrEqual(36);

  await page.locator('#team-trigger').click();
  const teamMenu = page.getByRole('dialog', { name: 'Team', exact: true });
  await expect(teamMenu).toBeVisible({ timeout: 10_000 });
  expect(await answered(page), 'still waiting for list_providers').toBeNull();

  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect(queueNext).toHaveText('Waiting – Claude Code is working', { timeout: 10_000 });
  await expect(teamMenu).toBeVisible();
  expect(await queuePanel.evaluate(el => (el as HTMLElement & { __kept?: boolean }).__kept)).toBe(true);
  expect(await queueNext.evaluate(el => (el as HTMLElement & { __kept?: boolean }).__kept), 'the status was patched in place').toBe(true);
  // Still compact after the rename: the header did not grow over the queued rows.
  expect(await compact()).toEqual(before);
  await expect(queueNext.locator('.queue-agent')).toHaveCount(1);
  // A desktop-width queue shows the full status.
  await page.setViewportSize({ width: 1280, height: 800 });
  await expect.poll(async () => (await compact()).agent).toBeGreaterThan(1);
  await expect(queueNext).toHaveText('Waiting – Claude Code is working');
});

test('⌘N does not wait for list_providers when the last launch\'s list has the default harness installed', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, [{ id: 'claude', name: 'Claude Code', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 5_000 });
  expect(await answered(page), 'list_providers is still out').toBeNull();
  expect(await page.evaluate(() => (window as BootWindow).__drafts ?? 0)).toBe(1);
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
});
