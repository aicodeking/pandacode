import { expect, test, type Page } from '@playwright/test';
import { previewBody, slowProviders, answered, paintedBeforeProviders, release, threadPainted } from './helpers';

/* Versions: list_providers answers with '' for any version not cached and `provider-versions` fills them in. The preview
 * mock follows that contract; `__previewHoldVersions` keeps each report until the test releases it. */
type VersionsWindow = Window & { __previewHoldVersions?: boolean; __previewReleaseVersions?: () => void; __previewEmit?: (name: string, event: unknown) => void; __modelCalls?: Record<string, number> };

async function heldVersions(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /case ["']list_provider_models["']\s*:/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `$& { const counts = (window.__modelCalls ??= {}); counts[args.provider] = (counts[args.provider] ?? 0) + 1; }`);
    await route.fulfill({ response, body: previewBody(body) });
  });
  await page.addInitScript(() => { (window as VersionsWindow).__previewHoldVersions = true; });
}
/** Delivers the held `provider-versions` report (the mock's probe finishing). */
async function releaseVersions(page: Page): Promise<void> {
  await expect.poll(() => page.evaluate(() => typeof (window as VersionsWindow).__previewReleaseVersions), { timeout: 10_000 }).toBe('function');
  await page.evaluate(() => { const w = window as VersionsWindow; const report = w.__previewReleaseVersions!; w.__previewReleaseVersions = undefined; report(); });
}
const modelCalls = (page: Page, id: string) => page.evaluate(name => (window as VersionsWindow).__modelCalls?.[name] ?? 0, id);

test('versions fill in after provider-versions without closing an open menu or redrawing', async ({ page }) => {
  test.setTimeout(45_000);
  await heldVersions(page);
  await page.goto('/');
  await threadPainted(page);
  const message = page.locator('#transcript .agent-message').first();
  await message.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  await page.locator('#mode-picker-trigger').click();
  const menu = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(menu.getByRole('menuitemradio')).toHaveCount(5, { timeout: 10_000 });
  await releaseVersions(page);
  await page.waitForTimeout(300);
  await expect(menu).toBeVisible();
  expect(await message.evaluate(el => Boolean((el as HTMLElement & { __kept?: boolean }).__kept))).toBe(true);
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();

  // Settings → Agents refreshes the list (its versions come back blank and are probed again), but a harness at the same
  // path keeps the version shown through the refresh: no blank, no Checking…, then the new report fills in place.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  const row = settings.locator('.provider-diagnostic[data-provider="claude"]');
  const version = row.locator('.settings-provider-version');
  await expect(version).toHaveText('Sample provider', { timeout: 10_000 });
  await row.evaluate(el => {
    const seen = new Set<string>(); (el as HTMLElement & { __seen?: Set<string> }).__seen = seen;
    new MutationObserver(() => seen.add(el.querySelector('.settings-provider-version')!.textContent ?? '')).observe(el, { subtree: true, childList: true, characterData: true });
  });
  await expect.poll(() => page.evaluate(() => typeof (window as VersionsWindow).__previewReleaseVersions), { timeout: 10_000, message: 'the refresh started a new probe' }).toBe('function');
  await expect(version).toHaveText('Sample provider');
  await row.locator('summary').click();
  await row.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  await releaseVersions(page);
  await page.waitForTimeout(300);
  await expect(version).toHaveText('Sample provider');
  await expect(row).toHaveAttribute('open', '');
  expect(await row.evaluate(el => Boolean((el as HTMLElement & { __kept?: boolean }).__kept))).toBe(true);
  const seen = await row.evaluate(el => [...(el as HTMLElement & { __seen?: Set<string> }).__seen!]);
  expect(seen, 'the version never blanked or said Checking… through the refresh').not.toContain('Checking…');
  expect(seen).not.toContain('');
  // A harness that is not installed reports no version, not Checking….
  await expect(settings.locator('.provider-diagnostic[data-provider="antigravity"] .settings-provider-version')).toHaveText('Not reported');
});

test('Settings says Checking… per harness until its version is reported, and done ends the round', async ({ page }) => {
  test.setTimeout(45_000);
  await heldVersions(page);
  await page.goto('/');
  await threadPainted(page);
  // The boot probe is still out: no installed harness has a version yet.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  const versionOf = (id: string) => settings.locator(`.provider-diagnostic[data-provider="${id}"] .settings-provider-version`);
  await expect(versionOf('claude')).toHaveText('Checking…', { timeout: 10_000 });
  await expect(versionOf('codex')).toHaveText('Checking…');
  await expect(versionOf('cursor')).toHaveText('Checking…');
  await expect(versionOf('antigravity')).toHaveText('Not reported');
  const row = settings.locator('.provider-diagnostic[data-provider="claude"]');
  await row.locator('summary').click();
  await row.evaluate(el => { (el as HTMLElement & { __kept?: boolean }).__kept = true; });
  const emit = (event: unknown) => page.evaluate(payload => (window as VersionsWindow).__previewEmit!('provider-versions', payload), event);
  // One harness reported: only its row fills; the others are still being probed.
  await emit({ versions: { claude: 'Claude Code 1.2.3 (sample)' } });
  await expect(versionOf('claude')).toHaveText('Claude Code 1.2.3 (sample)');
  await expect(versionOf('codex')).toHaveText('Checking…');
  // A failed or timed-out probe is reported as '': that row stops checking.
  await emit({ versions: { codex: '' } });
  await expect(versionOf('codex')).toHaveText('Not reported');
  await expect(versionOf('cursor')).toHaveText('Checking…');
  // done: nothing is pending any more, so a harness never reported stops checking too.
  await emit({ versions: {}, done: true });
  await expect(versionOf('cursor')).toHaveText('Not reported');
  await expect(row).toHaveAttribute('open', '');
  expect(await row.evaluate(el => Boolean((el as HTMLElement & { __kept?: boolean }).__kept))).toBe(true);
});

test('Settings before the list answers shows the last launch\'s installed harness as pending, not missing', async ({ page }) => {
  test.setTimeout(30_000);
  await slowProviders(page, [{ id: 'claude', name: 'Claude Code', installed: true, models: [] }, { id: 'codex', name: 'Codex', installed: false, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  const claude = settings.locator('.provider-diagnostic[data-provider="claude"]');
  await expect(claude.locator('code')).toHaveText('Checking…', { timeout: 10_000 });
  await expect(claude.locator('.settings-provider-version')).toHaveText('Checking…');
  // The last launch knew this one as missing, so it may say so.
  await expect(settings.locator('.provider-diagnostic[data-provider="codex"] code')).toHaveText('Install the agent, then refresh.');
  expect(await answered(page), 'still waiting for list_providers').toBeNull();
  await release(page);
  await expect(claude.locator('code')).toHaveText('/sample/bin/claude', { timeout: 10_000 });
});

for (const refresh of ['fails', 'wins'] as const) {
  test(`startup keeps the newest successful catalog when Settings refresh ${refresh}`, async ({ page }) => {
    test.setTimeout(45_000);
    const boot = { id: 'claude', name: 'Boot Claude', installed: true, path: '/sample/bin/claude', version: '1.2.3', models: [] };
    const fresh = { id: 'codex', name: 'Refreshed Codex', installed: true, path: '/sample/bin/codex', version: '4.5.6', models: [] };
    type Answer = typeof boot[] | null;
    type CatalogWindow = Window & { __answerBoot?: (answer: Answer) => void; __answerRefresh?: (answer: Answer) => void };
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const body = (await response.text()).replace(/case ["']list_providers["']\s*:/, `$&
        if (!args.deviceId) {
          result = await new Promise(resolve => { window[args.force ? '__answerRefresh' : '__answerBoot'] = resolve; });
          if (result === null) throw new Error('Agent discovery failed');
          break;
        }`);
      await route.fulfill({ response, body: previewBody(body) });
    });
    await page.goto('/');
    await expect.poll(() => page.evaluate(() => typeof (window as CatalogWindow).__answerBoot)).toBe('function');
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('region', { name: 'Settings', exact: true });
    await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
    await expect.poll(() => page.evaluate(() => typeof (window as CatalogWindow).__answerRefresh)).toBe('function');

    const answer = (key: '__answerBoot' | '__answerRefresh', value: Answer) => page.evaluate(async ({ key, value }) => {
      (window as CatalogWindow)[key]!(value);
      // Let the IPC reply reach the app before advancing to the next action.
      await new Promise(requestAnimationFrame);
    }, { key, value });
    const expected = refresh === 'fails' ? boot : fresh;
    const version = settings.locator(`.provider-diagnostic[data-provider="${expected.id}"] .settings-provider-version`);
    if (refresh === 'fails') {
      await answer('__answerBoot', [boot]);
      await answer('__answerRefresh', null);
      await expect(settings.getByText('Couldn’t check agents. Try refreshing again.')).toBeVisible();
    } else {
      await answer('__answerRefresh', [fresh]);
      await expect(version).toHaveText(fresh.version);
      await answer('__answerBoot', [boot]);
      await expect(version).toHaveText(fresh.version);
    }
    await settings.getByRole('button', { name: 'Back to the workspace' }).click();
    await page.locator('.sidebar-actions .new-task-button').click();
    await expect(page.locator('.new-task-welcome')).toBeVisible();
    const prompt = page.locator('#prompt');
    await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    const chosen = await page.evaluate(async id => {
      const task = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { provider: string };
      return task.provider;
    }, await prompt.getAttribute('data-session-id'));
    expect(chosen).toBe(expected.id);
    await page.locator('#model-picker-trigger').click();
    const harnesses = page.locator('.model-menu-rail [data-view^="h:"]');
    await expect(harnesses).toHaveCount(1);
    await expect(harnesses.first()).toHaveAttribute('data-view', `h:${expected.id}`);

    const kept = await page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.providerCatalog') ?? '[]') as { id: string; name: string; installed: boolean; models: { id: string }[] }[]);
    expect(kept).toEqual([{ id: expected.id, name: expected.name, installed: true, models: expect.any(Array) }]);
    expect(kept[0].models.length).toBeGreaterThan(0);
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
    await expect(version).toHaveText(expected.version);
  });
}

test('a version filling in keeps cached models; a real version change drops them', async ({ page }) => {
  test.setTimeout(45_000);
  await heldVersions(page);
  await page.goto('/');
  await threadPainted(page);
  // The open thread's harness loads its models once the list lands.
  await expect.poll(() => modelCalls(page, 'claude'), { timeout: 10_000 }).toBe(1);
  await releaseVersions(page);
  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });
  await expect(menu.locator('.model-menu-list [role="option"]:not([disabled])').first()).toBeVisible();
  await page.waitForTimeout(300);
  expect(await modelCalls(page, 'claude'), "'' to a real version is not a new CLI").toBe(1);
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  await page.evaluate(() => (window as VersionsWindow).__previewEmit!('provider-versions', { versions: { claude: 'Claude Code 99.0.0 (sample)' } }));
  await expect.poll(() => modelCalls(page, 'claude'), { timeout: 10_000 }).toBe(2);
});
