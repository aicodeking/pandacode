import { expect, test, type Page } from '@playwright/test';
import { PROVIDERS_DELAY, type SavedHarness, type BootWindow, slowProviders, answered, paintedBeforeProviders, release, heldCorrection } from './helpers';

test('an open model picker marks the saved correction without losing keyboard focus', async ({ page }) => {
  test.setTimeout(60_000);
  await heldCorrection(page);
  const trigger = page.locator('#model-picker-trigger');
  const menu = page.locator('.model-menu');
  const claude = menu.locator('[role="tab"][data-view="h:claude"]');
  const sonnet = menu.getByRole('option', { name: 'Claude Code · Claude Sonnet 5', exact: true });
  await claude.click();
  await expect(claude).toHaveAttribute('aria-selected', 'true');
  await expect(sonnet).toBeVisible();
  await expect(sonnet).not.toHaveAttribute('aria-current', 'true');
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'antigravity');
  await page.keyboard.press('Tab');
  await expect(claude).toBeFocused();

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect(trigger.locator('[data-model-label]')).toHaveText('Claude Sonnet 5');
  await expect(sonnet).toHaveAttribute('aria-current', 'true');
  await expect(menu.locator('[role="option"][aria-current="true"]')).toHaveCount(1);
  await expect(claude).toHaveAttribute('aria-selected', 'true');
  await expect(claude).toBeFocused();
});

test('an open model picker enables speed tiers after a live correction switches to a supporting model', async ({ page }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => { localStorage.setItem('pandacode.model.claude', 'opus'); });
  const draft = await heldCorrection(page);
  const menu = page.locator('.model-menu');
  const speed = menu.locator('.model-menu-setting[data-setting="speed"]');
  await expect(speed).toHaveCount(0);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect(page.locator('#model-picker-trigger [data-model-label]')).toHaveText('Claude Opus 5');
  await expect(speed).toBeVisible();

  await speed.click();
  await menu.getByRole('option', { name: 'Fast', exact: true }).click();
  await expect(speed).toHaveAccessibleName('Speed for Claude Opus 5, Fast');
  await expect(speed).toBeEnabled();
  const savedTier = await page.evaluate(async id => {
    const preview = await import('/src/preview.ts');
    const task = await preview.invoke('get_task', { sessionId: id }) as { codexSettings?: { serviceTier?: string | null } };
    return task.codexSettings?.serviceTier ?? null;
  }, draft);
  expect(savedTier).toBe('fast');
});

test('an explicit picker choice during a held correction wins in memory and storage', async ({ page }) => {
  test.setTimeout(45_000);
  const draft = await heldCorrection(page);
  const menu = page.locator('.model-menu');
  await menu.locator('[role="tab"][data-view="h:codex"]').click();
  await menu.locator('[role="option"]:not([disabled])').first().click();
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'codex');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__configured ?? [])).toEqual([
    { sessionId: draft, provider: 'claude' }, { sessionId: draft, provider: 'codex' },
  ]);
  const saved = await page.evaluate(async id => {
    const preview = await import('/src/preview.ts');
    const task = await preview.invoke('get_task', { sessionId: id }) as { provider: string };
    return task.provider;
  }, draft);
  expect(saved).toBe('codex');
});

/** Opens the picker on a provisional draft where correction #1 (to claude/opus) has completed and enabled the
 *  picker's effort/speed controls while correction #2 (to `secondProviders[0]`) is still held in flight. */
async function heldSecondCorrection(page: Page, secondProviders: string[]): Promise<string> {
  await page.addInitScript(ids => {
    localStorage.setItem('pandacode.model.claude', 'opus');
    localStorage.setItem('pandacode.model.codex', 'gpt-6-astra');
    const w = window as BootWindow;
    w.__holdRefresh = true;
    w.__refreshedHarnesses = ids;
  }, secondProviders);
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);

  // Start a Settings refresh (higher catalog generation) and keep it held until boot's catalog fills the picker.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseRefresh), { timeout: 10_000 }).toBe('function');
  await settings.getByRole('button', { name: 'Back to the workspace' }).click();

  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  const draft = (await page.locator('#prompt').getAttribute('data-session-id'))!;
  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });

  await page.evaluate(() => { (window as BootWindow).__holdConfigure = true; });
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');

  // Release the newer Settings refresh so correction #1 loops into a held correction #2.
  await page.evaluate(() => (window as BootWindow).__releaseRefresh!());
  await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]')
    .filter((provider: { installed: boolean }) => provider.installed).map((provider: { id: string }) => provider.id)), { timeout: 10_000 })
    .toEqual(secondProviders);

  await page.evaluate(() => {
    const w = window as BootWindow;
    const done = w.__releaseConfigure!;
    w.__releaseConfigure = undefined;
    w.__holdConfigure = true;
    done();
  });
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__configured ?? [])).toEqual([
    { sessionId: draft, provider: 'claude' }, { sessionId: draft, provider: secondProviders[0] },
  ]);
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect(menu.locator('.model-menu-setting[data-setting="effort"]')).toBeVisible();
  await expect(menu.locator('.model-menu-setting[data-setting="speed"]')).toBeVisible();
  return draft;
}

test('reasoning effort waits for an in-flight provisional correction instead of racing it', async ({ page }) => {
  test.setTimeout(60_000);
  const draft = await heldSecondCorrection(page, ['codex']);
  const menu = page.locator('.model-menu');
  await menu.locator('.model-menu-setting[data-setting="effort"]').click();
  const high = menu.getByRole('option', { name: 'High', exact: true });
  await expect(high).toBeEnabled();
  await high.click();
  await expect(menu).toHaveAttribute('aria-busy', 'true');
  expect(await page.evaluate(() => (window as BootWindow).__effortCalls ?? [])).toEqual([]);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(menu).toHaveAttribute('aria-busy', 'false');
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'codex');
  await expect(menu.locator('.model-menu-setting[data-setting="effort"]')).toHaveAccessibleName('Effort for GPT-6-Astra, High');
  expect(await page.evaluate(() => (window as BootWindow).__effortCalls ?? [])).toEqual([{ sessionId: draft, reasoningEffort: 'high' }]);
  const saved = await page.evaluate(async id => {
    const task = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { provider: string; model: string; reasoningEffort: string | null };
    return { provider: task.provider, model: task.model, reasoningEffort: task.reasoningEffort };
  }, draft);
  expect(saved).toEqual({ provider: 'codex', model: 'gpt-6-astra', reasoningEffort: 'high' });
});

test('speed tier waits for an in-flight provisional correction and re-checks the saved provider', async ({ page }) => {
  test.setTimeout(60_000);
  const draft = await heldSecondCorrection(page, ['cursor']);
  const menu = page.locator('.model-menu');
  await menu.locator('.model-menu-setting[data-setting="speed"]').click();
  const fast = menu.getByRole('option', { name: 'Fast', exact: true });
  await expect(fast).toBeEnabled();
  await fast.click();
  await expect(menu).toHaveAttribute('aria-busy', 'true');
  expect(await page.evaluate(() => (window as BootWindow).__speedCalls ?? [])).toEqual([]);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(menu.getByRole('alert')).toHaveText('This agent does not support speed tiers.');
  await expect(menu).toHaveAttribute('aria-busy', 'false');
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'cursor');
  expect(await page.evaluate(() => (window as BootWindow).__speedCalls ?? [])).toEqual([]);
  const saved = await page.evaluate(async id => {
    const task = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { provider: string; codexSettings?: { serviceTier?: string | null } };
    return { provider: task.provider, serviceTier: task.codexSettings?.serviceTier ?? null };
  }, draft);
  expect(saved).toEqual({ provider: 'cursor', serviceTier: null });
});

test('selecting another model on the corrected harness keeps its connection and skips transcript reload', async ({ page }) => {
  test.setTimeout(60_000);
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);
  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  const draft = (await page.locator('#prompt').getAttribute('data-session-id'))!;

  // Assign a named connection before the picker opens (and reads connections_list).
  const connectionId = await page.evaluate(async id => {
    const preview = await import('/src/preview.ts');
    const saved = await preview.invoke('connection_save', { connection: { provider: 'claude', name: 'Work Claude' } }) as { connections: { id: string }[] };
    const connection = saved.connections[0].id;
    await preview.invoke('connection_assign', { sessionId: id, connectionId: connection });
    return connection;
  }, draft);

  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });

  await page.evaluate(() => { (window as BootWindow).__holdConfigure = true; });
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());

  const trigger = page.locator('#model-picker-trigger');
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect(trigger.locator('[data-model-label]')).toHaveText('Claude Sonnet 5');

  // Clear call logs right before choosing another Claude model from the same picker.
  await page.evaluate(() => {
    const w = window as BootWindow;
    w.__connectionAssigns = [];
    w.__getMessagesCalls = [];
  });
  await menu.locator('[role="tab"][data-view="h:claude"]').click();
  await menu.getByRole('option', { name: 'Claude Code · Claude Opus 5', exact: true }).click();
  await expect(menu).toBeHidden();
  await expect(trigger.locator('[data-model-label]')).toHaveText('Claude Opus 5');

  expect(await page.evaluate(() => (window as BootWindow).__connectionAssigns ?? [])).toEqual([]);
  expect(await page.evaluate(() => (window as BootWindow).__getMessagesCalls ?? [])).toEqual([]);
  const state = await page.evaluate(async id => {
    const preview = await import('/src/preview.ts');
    const task = await preview.invoke('get_task', { sessionId: id }) as SavedHarness;
    const connections = await preview.invoke('connections_list', {}) as { tasks: Record<string, string> };
    return { provider: task.provider, model: task.model, connection: connections.tasks[id] ?? null };
  }, draft);
  expect(state).toEqual({ provider: 'claude', model: 'opus', connection: connectionId });
});

test('Classic Architect Setup waits for provisional correction, stays open when it settles, and saves cleanly', async ({ page }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => { localStorage.setItem('pandacode.teamClassic', 'true'); });
  const draft = await heldCorrection(page, { openPicker: false });
  const trigger = page.locator('#architect-setup-trigger');
  await expect(trigger).toBeVisible();
  await trigger.click();

  const popover = page.getByRole('dialog', { name: 'Architect & workers', exact: true });
  await expect(popover).toBeVisible({ timeout: 10_000 });
  await expect(popover.getByRole('status')).toHaveText(/Loading team setup/);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(popover).toBeVisible();
  const leadButton = popover.getByRole('button', { name: 'Choose architect model', exact: true });
  await expect(leadButton).toBeVisible({ timeout: 10_000 });
  await expect(leadButton).toContainText(/Claude/);
  await expect(leadButton).not.toContainText(/Antigravity/);

  await popover.getByRole('button', { name: 'Save setup', exact: true }).click();
  await expect(popover).toBeHidden({ timeout: 10_000 });
  await expect(trigger).toHaveAttribute('aria-pressed', 'true');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([
    { sessionId: draft, lead: 'claude', auto: false },
  ]);
});

test('composer triggers open during an in-flight provisional correction, menus stay anchored, and mode selection succeeds', async ({ page }) => {
  test.setTimeout(60_000);
  const draft = await heldCorrection(page, { openPicker: false });

  // #model-picker-trigger opens while correction is in flight.
  await page.locator('#model-picker-trigger').click();
  await expect(page.locator('.model-menu')).toBeVisible({ timeout: 10_000 });
  await page.keyboard.press('Escape');
  await expect(page.locator('.model-menu')).toBeHidden();

  // #welcome-project opens while correction is in flight.
  await page.locator('#welcome-project').click();
  await expect(page.getByRole('option', { name: /No project/ })).toBeVisible({ timeout: 10_000 });
  await page.keyboard.press('Escape');
  await expect(page.getByRole('option', { name: /No project/ })).toBeHidden();

  // #mode-picker-trigger opens while correction is in flight and stays anchored as correction settles.
  await page.locator('#mode-picker-trigger').click();
  const permissions = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(permissions).toBeVisible({ timeout: 10_000 });
  await permissions.getByRole('menuitemradio', { name: /^Plan mode/ }).click();
  await page.waitForTimeout(200);
  expect(await page.evaluate(() => (window as BootWindow).__modeUpdates ?? [])).toEqual([]);
  await expect(permissions).not.toContainText('Select the task again');

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__modeUpdates ?? []), { timeout: 10_000 })
    .toEqual([{ sessionId: draft, mode: 'plan' }]);
  await expect(permissions).toBeHidden();
  await expect(page.locator('#mode-picker-trigger')).toHaveAttribute('data-mode', 'plan');
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');

  const saved = await page.evaluate(async id => {
    const task = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { provider: string; mode: string };
    return { provider: task.provider, mode: task.mode };
  }, draft);
  expect(saved).toEqual({ provider: 'claude', mode: 'plan' });
});

test('open Permissions menu stays open when provisional correction completes', async ({ page }) => {
  test.setTimeout(60_000);
  await heldCorrection(page, { openPicker: false });
  await page.locator('#mode-picker-trigger').click();
  const permissions = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(permissions).toBeVisible({ timeout: 10_000 });

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect(permissions).toBeVisible();
});

test('automatic Team while list_providers is pending blocks Send, Model picker, and queue dispatch until Team finishes', async ({ page }) => {
  test.setTimeout(60_000);
  await slowProviders(page, undefined, true);
  await page.goto('/');
  await paintedBeforeProviders(page);

  const prompt = page.locator('#prompt');
  const team = page.locator('#team-trigger');
  const sendButton = page.locator('#composer button[type="submit"].send-button');
  const modelTrigger = page.locator('#model-picker-trigger');
  const modeTrigger = page.locator('#mode-picker-trigger');

  await prompt.fill('Run this with the team');
  await team.click();
  await page.getByRole('dialog', { name: 'Team', exact: true }).getByRole('menuitemradio', { name: 'Balanced team', exact: true }).click();
  await expect(team).toHaveAttribute('aria-busy', 'true', { timeout: 10_000 });
  await page.keyboard.press('Escape');

  // While setTeam is awaiting list_providers, Send, Model picker, Permissions, and queue dispatch must stay locked.
  await expect(sendButton).toBeDisabled();
  await expect(modelTrigger).toBeDisabled();
  await expect(modeTrigger).toBeDisabled();
  await prompt.press('Enter');
  await modelTrigger.click({ force: true });
  await page.evaluate(async () => {
    const preview = await import('/src/preview.ts');
    await preview.invoke('queue_add', { sessionId: 'session-1', text: 'Queued during team setup', attachments: [] });
    (window as BootWindow).__bootEmit?.('queue-changed', { sessionId: 'session-1' });
  });
  await page.waitForTimeout(250);
  await expect(prompt).toHaveValue('Run this with the team');
  await expect(page.locator('.model-menu')).toHaveCount(0);
  expect(await answered(page), 'still waiting for list_providers').toBeNull();
  expect(await page.evaluate(() => (window as BootWindow).__sent ?? [])).toEqual([]);
  expect(await page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([]);
  expect(await page.evaluate(() => (window as BootWindow).__teamStarted ?? [])).toEqual([]);

  // Releasing list_providers finishes Team setup and delivers the queued follow-up through the Team (never plain send_message).
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__teamConfigured ?? []), { timeout: 10_000 })
    .toEqual([{ sessionId: 'session-1', lead: 'claude', auto: true }]);
  await expect(team).toHaveAttribute('aria-busy', 'false');
  await expect(team).toHaveAttribute('data-on', '');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__teamStarted ?? []), { timeout: 10_000 })
    .toEqual([{ sessionId: 'session-1', text: 'Queued during team setup' }]);
  expect(await page.evaluate(() => (window as BootWindow).__sent ?? [])).toEqual([]);
  await expect(prompt).toHaveValue('Run this with the team');
});

test('Classic Architect Setup still opens when provisional correction settles while ./architect is still loading', async ({ page }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => { localStorage.setItem('pandacode.teamClassic', 'true'); });
  let architectRequested!: () => void;
  const askedArchitect = new Promise<void>(resolve => { architectRequested = resolve; });
  let releaseArchitect!: () => void;
  const architectGate = new Promise<void>(resolve => { releaseArchitect = resolve; });
  await page.route('**/src/architect.ts*', async route => {
    architectRequested();
    await architectGate;
    await route.continue();
  });

  const draft = await heldCorrection(page, { openPicker: false });
  const trigger = page.locator('#architect-setup-trigger');
  await expect(trigger).toBeVisible();
  await trigger.click();
  await askedArchitect;
  await expect(trigger).toHaveAttribute('aria-busy', 'true');

  // Settle provisional correction while import('./architect') is still in flight.
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude', { timeout: 10_000 });
  releaseArchitect();

  const popover = page.getByRole('dialog', { name: 'Architect & workers', exact: true });
  await expect(popover).toBeVisible({ timeout: 10_000 });
  const leadButton = popover.getByRole('button', { name: 'Choose architect model', exact: true });
  await expect(leadButton).toBeVisible({ timeout: 10_000 });
  await expect(leadButton).toContainText(/Claude/);
  await expect(leadButton).not.toContainText(/Antigravity/);
  await popover.getByRole('button', { name: 'Save setup', exact: true }).click();
  await expect(popover).toBeHidden({ timeout: 10_000 });
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([
    { sessionId: draft, lead: 'claude', auto: false },
  ]);
});

test('the effort picked for a harness is remembered and new tasks start with it', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 10_000 });
  await page.evaluate(() => localStorage.setItem('pandacode.effort.claude', 'high'));
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  const draft = await page.locator('#prompt').getAttribute('data-session-id');
  const saved = await page.evaluate(async id => (await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { reasoningEffort: string | null }).reasoningEffort, draft);
  expect(saved).toBe('high');
  await expect(page.locator('#prompt')).toBeFocused();
  await expect(page.locator('#prompt')).toHaveAttribute('placeholder', "What's the task?");
});
