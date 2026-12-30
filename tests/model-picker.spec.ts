import { expect, test, type Page } from '@playwright/test';
import { pickerOf as picker, pickerSearch as search } from './model-picker-helper';

const trigger = (page: Page) => page.locator('#model-picker-trigger');
const task = (page: Page) => page.evaluate(async () => {
  const { invoke } = await import((window as any).__pandacodePreviewUrl);
  const id = document.querySelector<HTMLElement>('#prompt')?.dataset.sessionId;
  return invoke('get_task', { sessionId: id });
});
const activeOption = (page: Page) => picker(page).locator('.model-menu-list .model-menu-active');

const currentOption = (page: Page) => picker(page).locator('.model-menu-list [role=option][aria-selected=true]');
const allModels = (page: Page) => picker(page).getByRole('button', { name: 'All models', exact: true });
const teams = (page: Page) => picker(page).getByRole('button', { name: /^Teams\b/ });
const back = (page: Page) => picker(page).locator('.model-menu-back button');
const effort = (page: Page) => picker(page).locator('.model-menu-setting[data-setting=effort]');
const speed = (page: Page) => picker(page).locator('.model-menu-setting[data-setting=speed]');
const choices = (page: Page) => picker(page).locator('.model-menu-choices[role=listbox]:not([hidden])');
const classic = (page: Page) => page.addInitScript(() => localStorage.setItem('pandacode.teamClassic', 'true'));

async function open(page: Page, url = '/?teams'): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: `${(await response.text()).replace('async function invoke(command, args) {', `async function invoke(command, args) {
      if (command === 'list_opencode_models') {
        (window.__pickerCatalogCalls ??= []).push('opencode');
        if (window.__pickerOpenCode) return structuredClone(window.__pickerOpenCode);
      }
      if (command === 'list_provider_models') {
        (window.__pickerCatalogCalls ??= []).push(args.provider);
        if (window.__pickerFailCatalogs?.includes(args.provider)) throw new Error('Catalog is offline.');
      }
      if (command === 'set_reasoning_effort' && window.__failEffort) throw new Error('Cannot save effort.');
      if (command === 'configure_session') window.__pickerSelection = structuredClone(args);
    `)}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
  });
  await page.goto(url);
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1', { timeout: 15_000 });
  await expect(trigger(page)).toBeVisible({ timeout: 15_000 });
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await picker(page).isVisible()) await trigger(page).click();
    await expect(picker(page)).toBeVisible({ timeout: 2_000 });
  }).toPass({ timeout: 15_000 });
}

// Issue #123: the picker lists only installed harnesses. The preview marks
// Antigravity and Oh My Pi as not installed.
test('the harness picker hides harnesses that are not installed', async ({ page }) => {
  await page.goto('/');
  await page.locator('.new-task-button').click();
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await picker(page).isVisible()) await page.getByRole('button', { name: /^Model: / }).click();
    await expect(picker(page).getByRole('tab', { name: 'Grok Build' })).toBeVisible({ timeout: 1000 });
  }).toPass();
  await expect(picker(page).locator('[data-provider="antigravity"], [data-provider="omp"]')).toHaveCount(0);
  await expect(picker(page)).not.toContainText('Antigravity');
  await expect(picker(page)).not.toContainText('Oh My Pi');
});

async function expectAnchor(page: Page) {
  await expect.poll(() => picker(page).evaluate(panel => {
    const rect = panel.getBoundingClientRect();
    const top = document.querySelector('#model-picker-trigger')!.getBoundingClientRect().top;
    return [Math.round(rect.width), Math.round(top - rect.bottom), rect.left >= 11.5 && rect.right <= innerWidth - 11.5 && rect.top >= 11.5];
  })).toEqual([336, 8, true]);
}

test('opens on the current harness with a horizontal strip and focused search', async ({ page }) => {
  await open(page);
  await expect(search(page)).toBeFocused();
  await expect(search(page)).toHaveAttribute('placeholder', 'Search all models…');
  await expectAnchor(page);
  expect((await picker(page).boundingBox())!.height).toBeLessThanOrEqual(440);
  const rail = picker(page).getByRole('tablist', { name: 'Harnesses' });
  await expect(rail).toHaveAttribute('aria-orientation', 'horizontal');
  const claude = rail.getByRole('tab', { name: 'Claude Code', exact: true });
  await expect(claude).toHaveAttribute('aria-selected', 'true');
  await expect(claude.locator('.model-menu-tab-label')).toBeVisible();
  expect(await rail.evaluate(node => node.scrollWidth > node.clientWidth && node.scrollHeight <= node.clientHeight)).toBe(true);
  expect(await rail.getByRole('tab').evaluateAll(tabs => tabs.every(tab => getComputedStyle(tab).fontWeight === '400'))).toBe(true);
  const list = picker(page).locator('.model-menu-list');
  await expect(list.getByRole('option').first()).toHaveAccessibleName('Claude Code · Default');
  await expect(list.locator('[aria-current="true"]')).toHaveCount(1);
  await expect(currentOption(page)).toHaveAttribute('aria-current', 'true');
  await expect(search(page)).toHaveAttribute('aria-activedescendant', (await currentOption(page).getAttribute('id'))!);
  for (const height of await list.getByRole('option').evaluateAll(rows => rows.map(row => row.getBoundingClientRect().height))) {
    expect(height).toBeGreaterThanOrEqual(28);
    expect(height).toBeLessThanOrEqual(32);
  }
  await expect(list.locator('.model-menu-option .provider-logo')).toHaveCount(0);
  await expect(claude.locator('.provider-logo')).toBeVisible();
  expect(await picker(page).evaluate(panel => [panel, ...panel.querySelectorAll('*')].every(node => {
    const style = getComputedStyle(node);
    return style.transitionDuration.split(',').every(value => parseFloat(value) === 0)
      || style.transitionProperty.split(',').every(property => /^(color|background-color|opacity|box-shadow)$/.test(property.trim()));
  }))).toBe(true);
});

// Issue #645: a harness lists every model it offers, not just the five the Recent list holds.
test('a harness lists its whole catalog while Recent stops at five', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.recent-models.devin', JSON.stringify([
      'gpt-6-sol-medium', 'claude-opus-5-5-medium', 'swe-2-high', 'glm-5-2', 'adaptive', 'fusion-claude-opus-5-5-medium-sidekick-swe-2-medium',
    ]));
  });
  await open(page, '/');
  const catalog = await page.evaluate(async () => {
    const { invoke } = await import((window as any).__pandacodePreviewUrl);
    return ((await invoke('list_provider_models', { provider: 'devin' })) as { id: string }[]).map(model => model.id);
  });
  await picker(page).getByRole('tab', { name: 'Devin CLI', exact: true }).click();
  const rows = picker(page).locator('.model-menu-option[data-provider="devin"]');
  await expect(rows).toHaveCount(catalog.length + 1);
  // Default, then the recent models, then the rest of the catalog; nothing is cut.
  await expect(rows.first()).toHaveAccessibleName('Devin CLI · Default');
  await expect(rows.nth(1)).toHaveAccessibleName('Devin CLI · GPT-6 Sol');
  expect((await rows.evaluateAll(nodes => nodes.map(node => node.getAttribute('data-model')))).sort()).toEqual(['default', ...catalog].sort());
  await picker(page).getByRole('tab', { name: 'Recent' }).click();
  await expect(picker(page).getByRole('tab', { selected: true })).toHaveAccessibleName(/Recent/);
  const recent = picker(page).getByRole('option');
  await expect(recent).toHaveCount(5);
  await expect(recent.locator('.provider-logo')).toHaveCount(5);
  expect(new Set(await recent.evaluateAll(nodes => nodes.map(node => node.getAttribute('aria-label')))).size).toBe(5);
  await expect(currentOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  await page.keyboard.press('ArrowDown');
  await expect(activeOption(page)).toHaveAccessibleName('Devin CLI · GPT-6 Sol');
  await expect(search(page)).toHaveAttribute('aria-activedescendant', (await activeOption(page).getAttribute('id'))!);
  await expect(currentOption(page).locator('.model-menu-check')).toBeVisible();
});

for (const withClassic of [false, true]) test(`Teams absent from actions, search and Tab with ${withClassic ? 'no eligible profiles' : 'Classic off'}`, async ({ page }) => {
  if (withClassic) await classic(page);
  await open(page, withClassic ? '/' : '/?teams');
  await expect(search(page)).toHaveAccessibleName('Search models and harnesses');
  await expect(teams(page)).toHaveCount(0);
  await expect(picker(page).locator('[data-view=teams]')).toHaveCount(0);
  await expect(allModels(page)).toBeVisible();
  expect(await allModels(page).evaluate(button => Math.abs(button.getBoundingClientRect().width - button.parentElement!.clientWidth))).toBeLessThanOrEqual(1);
  await page.keyboard.press('Tab');
  await expect(picker(page).getByRole('tab', { selected: true })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(allModels(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(effort(page)).toBeFocused();
  await picker(page).locator('[data-view="h:local"]').click();
  await search(page).fill('Ship crew');
  await expect(picker(page).getByRole('option')).toHaveCount(0);
  await expect(search(page)).not.toHaveAttribute('aria-activedescendant', /.+/);
  await expect(picker(page).locator('.model-menu-empty')).toBeVisible();
});

test('a team row keeps its name readable; the detail gives way first', async ({ page }) => {
  await classic(page);
  await open(page);
  await teams(page).click();
  await expect(back(page)).toBeVisible();
  const names = picker(page).locator('.model-menu-team .model-menu-name');
  await expect(names).toHaveCount(2);
  expect(await names.evaluateAll(nodes => nodes.every(node => node.scrollWidth <= Math.ceil(node.getBoundingClientRect().width)))).toBe(true);
});

// True when the element's own text fits, and nothing of it is cut by its row.
const notClipped = (node: Element) => {
  const row = node.closest('.model-menu-option')!.getBoundingClientRect(), box = node.getBoundingClientRect();
  return node.scrollWidth <= Math.ceil(box.width) && box.width > 0 && box.right <= row.right;
};

test('a long custom ID truncates its quoted text and keeps the harness name whole', async ({ page }) => {
  await open(page);
  await page.keyboard.type('no-such-thing-at-all-and-then-a-great-deal-more-text-than-any-row-can-hold');
  const row = picker(page).getByRole('option', { name: /^Use "/ });
  await expect(row.locator('.model-menu-meta')).toHaveText('Claude Code');
  expect(await row.locator('.model-menu-meta').evaluate(notClipped)).toBe(true);
  expect(await row.locator('.model-menu-name').evaluate(node => node.scrollWidth > node.clientWidth)).toBe(true);
  await expect(row).toHaveAccessibleName('Use "no-such-thing-at-all-and-then-a-great-deal-more-text-than-any-row-can-hold" with Claude Code');
});

test('a team row keeps the worker count when its lead cannot fit', async ({ page }) => {
  await classic(page);
  await open(page);
  await teams(page).click();
  const rows = picker(page).locator('.model-menu-team');
  await expect(rows).toHaveCount(2);
  for (const count of await rows.locator('.model-menu-meta-count').all()) {
    await expect(count).toContainText(/\d+ workers?$/);
    expect(await count.evaluate(notClipped)).toBe(true);
  }
  await expect(rows.first().locator('.model-menu-meta')).toHaveText('Claude Opus 5 · 3 workers');
  // In a narrow window the lead gives way and the count still shows whole.
  await page.setViewportSize({ width: 480, height: 800 });
  await expect.poll(() => rows.first().locator('.model-menu-meta-count').evaluate(notClipped)).toBe(true);
});

test('search flattens matches across harnesses and the rail becomes a hit map', async ({ page }) => {
  await classic(page);
  await open(page);
  await expect(search(page)).toHaveAccessibleName('Search models, harnesses and teams');
  await page.keyboard.type('sonne');
  await expect(search(page)).toHaveValue('sonne');
  const rail = picker(page).getByRole('tablist');
  await expect(rail.getByRole('tab', { name: 'Codex', exact: true })).toHaveClass(/is-dim/);
  await expect(picker(page).getByRole('option', { name: /^Claude Code ·/ })).toHaveCount(1);
  await expect(activeOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  // One custom row, for the viewed harness, after the real hits.
  await expect(picker(page).getByRole('option', { name: /^Use "/ })).toHaveCount(1);
  await expect(picker(page).getByRole('option').last()).toHaveAccessibleName('Use "sonne" with Claude Code');
  await expect(picker(page).locator('.model-menu-empty')).toHaveCount(0);
  // A query that names a harness offers no custom row.
  await search(page).fill('codex');
  await expect(picker(page).getByRole('option', { name: /^Use "/ })).toHaveCount(0);
  await search(page).fill('no-such-thing-at-all');
  await expect(picker(page).locator('.model-menu-empty')).toHaveCount(0);
  await expect(picker(page).getByRole('option')).toHaveCount(1);
  await expect(picker(page).getByRole('option').first()).toHaveAccessibleName('Use "no-such-thing-at-all" with Claude Code');
  await search(page).fill('Ship');
  await expect(picker(page).getByRole('option').first()).toHaveAccessibleName('Agent team · Ship crew');
});

test('keyboard: arrows move rows, left/right change harness, Enter picks, Tab cycles without closing', async ({ page }) => {
  await classic(page);
  await open(page);
  await page.keyboard.press('ArrowRight');
  await expect(picker(page).getByRole('tab', { name: 'Codex', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(activeOption(page)).toHaveAccessibleName('Codex · Default');
  await page.keyboard.press('ArrowUp');
  const last = await activeOption(page).getAttribute('aria-label');
  await page.keyboard.press('ArrowDown');
  await expect(activeOption(page)).toHaveAccessibleName('Codex · Default');
  expect(last).not.toBe('Codex · Default');
  await page.keyboard.press('End');
  await expect(activeOption(page)).toHaveAccessibleName(last!);
  await page.keyboard.press('Home');
  await expect(activeOption(page)).toHaveAccessibleName('Codex · Default');
  // Tab through both destinations and the committed model’s only setting.
  await page.keyboard.press('Tab');
  await expect(picker(page).getByRole('tab', { name: 'Codex', exact: true })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(allModels(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(teams(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(effort(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(search(page)).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(effort(page)).toBeFocused();
  await expect(picker(page)).toBeVisible();
  // Typing anywhere goes to search.
  await page.keyboard.type('astra');
  await expect(search(page)).toHaveValue('astra');
  await expect(activeOption(page)).toHaveAccessibleName('Codex · GPT-6-Astra');
  await page.keyboard.press('Enter');
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).toContainText('GPT-6-Astra');
  expect(await task(page)).toMatchObject({ provider: 'codex', model: 'gpt-6-astra' });
});

test('Effort disclosure previews choices and saves only on commit, including null', async ({ page }) => {
  await open(page);
  const button = effort(page);
  await expect(button).toHaveAccessibleName('Effort for Claude Sonnet 5, Default');
  await expect(button).toHaveAttribute('aria-haspopup', 'listbox');
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect(speed(page)).toHaveCount(0);
  await button.click();
  const group = choices(page);
  await expect(button).toHaveAttribute('aria-expanded', 'true');
  await expect(button).toHaveAttribute('aria-controls', (await group.getAttribute('id'))!);
  await expect(group.getByRole('option', { selected: true })).toHaveText('Default');
  await expect(group.locator('[data-model-default]')).toHaveText('Medium');
  const high = group.getByRole('option', { name: 'High', exact: true });
  await expect(high).toHaveAccessibleDescription('Sample high effort.');
  await expect(group.getByRole('option', { name: 'Default', exact: true })).toHaveAccessibleDescription("Use the harness's saved setting. The harness reports Medium.");
  await high.click();
  await expect(button).toHaveAttribute('aria-expanded', 'false');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBe('high');
  await expect(trigger(page).locator('.model-effort')).toHaveText('High');
  await expect(button).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(high).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(group.getByRole('option', { name: 'Medium' })).toBeFocused();
  await expect(high).toHaveAttribute('aria-selected', 'true');
  expect((await task(page)).reasoningEffort).toBe('high');
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBe('medium');
  await button.click();
  await page.keyboard.press('Home');
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBeNull();
  // With no override the word carries the harness's reported level, so the pill stays in the tray.
  await expect(trigger(page).locator('.model-effort')).toHaveText('Medium · Claude');
  await expect(trigger(page).locator('.model-effort')).not.toHaveAttribute('hidden', '');
  await expect(button).toHaveAccessibleName('Effort for Claude Sonnet 5, Default');
});

test('failed Effort save restores the committed value and disclosure focus', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__failEffort = true; });
  await open(page);
  await effort(page).click();
  await choices(page).getByRole('option', { name: 'High' }).click();
  await expect(picker(page).getByRole('alert')).toContainText('Cannot save effort.');
  await expect(effort(page)).toBeFocused();
  await expect(effort(page)).toHaveAccessibleName('Effort for Claude Sonnet 5, Default');
  expect((await task(page)).reasoningEffort).toBeUndefined();
  await effort(page).click();
  await expect(choices(page).getByRole('option', { selected: true })).toHaveText('Default');
  await page.keyboard.press('Escape');
  await expect(effort(page)).toBeFocused();
  await expect(effort(page)).toHaveAttribute('aria-expanded', 'false');
});

test('Vibe offers each selected model’s own thinking levels', async ({ page }) => {
  await open(page);
  await picker(page).getByRole('tab', { name: 'Mistral Vibe', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Mistral Vibe · Default', exact: true }).click();
  for (const [model, levels, selected] of [
    ['Default', ['Default', 'Low', 'High', 'Max'], 'Max'],
    ['Mistral Large 4', ['Default', 'Low', 'Medium', 'High'], 'Medium'],
    ['DeepSeek V4.1 Flash', ['Default', 'Off', 'Low', 'High', 'Max'], 'Off'],
    ['GLM 5.3', ['Default', 'Low', 'High', 'Max'], 'Max'],
  ] as [string, string[], string][]) {
    await trigger(page).click();
    if (model !== 'Default') {
      await picker(page).getByRole('option', { name: `Mistral Vibe · ${model}`, exact: true }).click();
      await trigger(page).click();
    }
    await effort(page).click();
    await expect(choices(page).getByRole('option')).toHaveText(levels);
    await choices(page).getByRole('option', { name: selected, exact: true }).click();
    await expect.poll(async () => (await task(page)).reasoningEffort).toBe(selected.toLowerCase());
    await page.keyboard.press('Escape');
    await expect(picker(page)).toHaveCount(0);
  }
});

for (const width of [360, 860]) test(`full Effort labels and model names at 1.6 scale in a ${width}px window`, async ({ page }) => {
  await page.setViewportSize({ width, height: 940 });
  await page.addInitScript(() => localStorage.setItem('pandacode.uiScale', '1.6'));
  await open(page);
  await expectAnchor(page);
  await expect(currentOption(page).locator('.model-menu-name')).toHaveCSS('font-size', '22.4px');
  expect(await effort(page).locator('span').evaluate(node => parseFloat(getComputedStyle(node).fontSize))).toBeCloseTo(19.2, 1);
  await effort(page).click();
  await expectAnchor(page);
  const options = choices(page).getByRole('option');
  await expect(options).toHaveText(['Default', 'Low', 'Medium', 'High']);
  expect(await options.evaluateAll(buttons => buttons.every(button => {
    const style = getComputedStyle(button);
    const range = document.createRange();
    range.selectNodeContents(button);
    return button.scrollWidth <= button.clientWidth && style.textOverflow !== 'ellipsis'
      && range.getBoundingClientRect().width <= button.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  }))).toBe(true);
  expect(await picker(page).evaluate(panel => panel.scrollWidth <= panel.clientWidth)).toBe(true);
});

test('teams: picking one sets the team, a plain model clears it', async ({ page }) => {
  await classic(page);
  await open(page);
  await teams(page).click();
  const ship = picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true });
  await expect(ship).toContainText('3 workers');
  await expect(ship.locator('.provider-logo')).toHaveCount(3);
  await ship.click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).toContainText('Ship crew');
  await expect(trigger(page).locator('.model-menu-stack .provider-logo')).toHaveCount(3);
  await trigger(page).click();
  await expect(picker(page).locator('.model-menu-back strong')).toHaveText('Teams');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toHaveAttribute('aria-current', 'true');
  await expect(picker(page).locator('.model-menu-settings')).toContainText('Set per worker');
  await expect(picker(page).locator('.model-menu-setting')).toHaveCount(0);
  await back(page).click();
  await picker(page).getByRole('tab', { name: 'Claude Code', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Claude Code · Claude Opus 5', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).not.toContainText('Ship crew');
  await expect(trigger(page)).toContainText('Claude Opus 5');
  await expect(trigger(page).locator('.model-menu-stack')).toHaveCount(0);
});

test('a ZCode model joins an automatic team instead of leaving it', async ({ page }) => {
  await page.addInitScript(() => {
    const worker = { id: 'codex-default', name: 'Codex', provider: 'codex', model: 'default', reasoningEffort: null };
    localStorage.setItem('pandacode.preview.architect-configs', JSON.stringify({ 'session-1': {
      auto: true, workers: [worker], catalog: [worker], maxParallel: 0, maxRounds: 8, maxAssignments: 24, workspace: 'shared', summaryLimit: 3072,
    } }));
  });
  await open(page, '/');
  await expect(page.locator('#team-trigger')).toHaveAttribute('data-on', '');
  // A redraw while the team loads can close a freshly opened menu, so try again until one stays.
  await expect(async () => {
    await trigger(page).click();
    await expect(picker(page).getByRole('tab', { name: 'ZCode', exact: true })).toBeVisible();
  }).toPass();
  // ZCode carries the team tools now, so its model keeps the automatic team.
  await picker(page).getByRole('tab', { name: 'ZCode', exact: true }).click();
  await picker(page).getByRole('option', { name: 'ZCode · zcproxy/GLM-5.3', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  expect(await task(page)).toMatchObject({ provider: 'zcode', model: 'zcproxy/GLM-5.3' });
  await expect(page.locator('#team-trigger')).toHaveAttribute('data-on', '');
  const team = await page.evaluate(async () => {
    const { invoke } = await import((window as any).__pandacodePreviewUrl);
    return invoke('architect_get', { sessionId: 'session-1' });
  });
  expect(team.config.auto).toBe(true);
});

test('Esc clears the query first, then closes and returns focus to the trigger', async ({ page }) => {
  await open(page);
  await page.keyboard.type('opus');
  await page.keyboard.press('Escape');
  await expect(search(page)).toHaveValue('');
  await expect(picker(page)).toBeVisible();
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).toBeFocused();
});

test('360px strip reveals the selected tab without moving the anchor or committing on hover', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await open(page);
  await expectAnchor(page);
  const rail = picker(page).getByRole('tablist');
  const tab = rail.getByRole('tab', { selected: true });
  const codex = rail.getByRole('tab', { name: 'Codex', exact: true });
  await expect(codex.locator('.model-menu-tab-label')).toBeHidden();
  await expect(codex).toHaveAttribute('data-tip', /Codex/);
  const box = await picker(page).boundingBox();
  await codex.hover();
  await expect(tab).toHaveAccessibleName('Claude Code');
  expect(await picker(page).boundingBox()).toEqual(box);
  await expect(currentOption(page).locator('.model-menu-name')).toHaveCSS('font-size', '14px');
  await page.keyboard.press('Tab');
  await page.keyboard.press('End');
  await expect(rail.getByRole('tab').last()).toBeFocused();
  await expect(tab).toBeInViewport({ ratio: 0.99 });
  await expect(tab.locator('.model-menu-tab-label')).toBeVisible();
  expect(await rail.evaluate(node => node.scrollLeft)).toBeGreaterThan(0);
  await page.keyboard.press('Home');
  await expect(rail.getByRole('tab').first()).toBeFocused();
  await expect(tab).toBeInViewport({ ratio: 0.99 });
  await expectAnchor(page);
  await expect(trigger(page)).toContainText('Claude Sonnet 5');
});

test('All models scrolls independently, keeps the check separate from focus and returns to the provider', async ({ page }) => {
  await open(page);
  await expectAnchor(page);
  await allModels(page).click();
  await expect(back(page)).toHaveAccessibleName('Back to Claude Code');
  await expect(search(page)).toBeFocused();
  await expectAnchor(page);
  const list = picker(page).locator('.model-menu-list');
  const footer = await effort(page).boundingBox();
  await page.keyboard.press('End');
  // WebKit rounds fractional scroll positions. Check both edges within half a CSS pixel.
  await expect.poll(() => activeOption(page).evaluate(option => {
    const list = option.closest('.model-menu-list')!.getBoundingClientRect();
    const row = option.getBoundingClientRect();
    return Math.max(list.top - row.top, row.bottom - list.bottom);
  })).toBeLessThanOrEqual(0.5);
  expect(await list.evaluate(node => node.scrollTop)).toBeGreaterThan(0);
  expect(await effort(page).boundingBox()).toEqual(footer);
  await expect(currentOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  await expect(currentOption(page).locator('.model-menu-check')).toHaveCount(1);
  await expect(activeOption(page)).toHaveAttribute('aria-selected', 'false');
  await expect(search(page)).toHaveAttribute('aria-activedescendant', (await activeOption(page).getAttribute('id'))!);
  await expect(effort(page)).toHaveAccessibleName('Effort for Claude Sonnet 5, Default');
  await back(page).click();
  await expect(picker(page).getByRole('tab', { selected: true })).toHaveAccessibleName('Claude Code');
  await expectAnchor(page);
});

test('IME composition and committing keyCode 229 leave search and selection alone', async ({ page }) => {
  await open(page);
  await search(page).fill('astra');
  await expect(activeOption(page)).toHaveAccessibleName('Codex · GPT-6-Astra');
  for (const init of [{ isComposing: true }, { keyCode: 229 }]) {
    for (const key of ['Enter', 'Escape']) {
      await search(page).dispatchEvent('keydown', { ...init, key, bubbles: true });
      await expect(search(page)).toHaveValue('astra');
      await expect(trigger(page)).toContainText('Claude Sonnet 5');
    }
  }
});

test('a harness list that answers late still fills the picker', async ({ page }) => {
  await holdCommand(page, 'list_providers');
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await expect(trigger(page)).toBeVisible();
  await page.locator('.new-task-button').click();
  await trigger(page).click();
  // New task can itself be waiting for providers. Release only after the click.
  await page.evaluate(() => (window as any).__releaseCommand());
  await expect(picker(page).locator('[role="tab"][data-view="h:grok"]')).toBeVisible();
  // Typing keeps its place in the same picker.
  await page.keyboard.type('sonne');
  await expect(search(page)).toHaveValue('sonne');
  await expect(picker(page).getByRole('tab', { name: 'Grok Build', exact: true })).toBeVisible();
});

/** Release a pending preview command explicitly after exercising the loading state. */
async function holdCommand(page: Page, command: 'list_providers' | 'create_session'): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const marker = /switch\s*\(command\)\s*\{/;
    const gate = `const __commandGate = new Promise(done => { window.__releaseCommand = done; });\n`;
    const body = (await response.text()).replace(marker, `if (command === ${JSON.stringify(command)}) { const result = await __commandGate; if (result !== undefined) return result; }\nswitch (command) {`);
    await route.fulfill({ response, body: `${gate}${body}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
  });
}

test('opening the picker on a single-agent task with saved teams while harnesses load stays off Teams', async ({ page }) => {
  await classic(page);
  await holdCommand(page, 'list_providers');
  await page.goto('/?teams');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await trigger(page).click();
  await expect(picker(page)).toBeVisible();
  // While harnesses are still loading, saved teams must not hijack the view or Enter selection.
  await expect(search(page)).toHaveAttribute('placeholder', 'Loading models…');
  await expect(teams(page)).toBeVisible();
  await expect(picker(page).locator('.model-menu-list')).toHaveText(/Loading…/);
  await expect(picker(page).locator('.model-menu-team')).toHaveCount(0);
  await expect(activeOption(page)).toHaveCount(0);
  await page.keyboard.press('Enter');
  await expect(picker(page)).toBeVisible();
  await expect(trigger(page)).not.toContainText('Ship crew');
  const teamBefore = await page.evaluate(async () => {
    const { invoke } = await import((window as any).__pandacodePreviewUrl);
    return invoke('architect_get', { sessionId: 'session-1' });
  });
  expect(teamBefore).toBeNull();
  // Once harnesses resolve, the picker lands on the task's harness and current model, not Teams.
  await page.evaluate(() => (window as any).__releaseCommand());
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(teams(page)).toBeVisible();
  await expect(activeOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  await expect(activeOption(page)).toHaveAttribute('aria-current', 'true');
  await expect(picker(page).locator('.model-menu-team')).toHaveCount(0);
});

test('explicitly clicking Teams while harnesses load shows saved teams and stays there', async ({ page }) => {
  await classic(page);
  await holdCommand(page, 'list_providers');
  await page.goto('/?teams');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await trigger(page).click();
  await expect(picker(page).locator('.model-menu-list')).toHaveText(/Loading…/);
  await teams(page).click();
  await expect(picker(page).locator('.model-menu-back strong')).toHaveText('Teams');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toBeVisible();
  await page.evaluate(() => (window as any).__releaseCommand());
  await expect(search(page)).not.toHaveAttribute('placeholder', 'Loading models…');
  await expect(back(page)).toHaveAccessibleName('Back to Claude Code');
  await expect(picker(page).locator('.model-menu-back strong')).toHaveText('Teams');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toBeVisible();
});

test('switching threads cancels Model while New task waits for harnesses without a placeholder', async ({ page }) => {
  await holdCommand(page, 'list_providers');
  await page.goto('/');
  const create = page.locator('.new-task-button');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await create.click();
  await expect(create).toHaveAttribute('aria-busy', 'true');
  await trigger(page).click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
  await page.evaluate(() => (window as any).__releaseCommand());
  await expect(create).not.toHaveAttribute('aria-busy', 'true');
  expect(await trigger(page).getAttribute('aria-busy')).not.toBe('true');
  await expect(picker(page)).toHaveCount(0);
});

test('Model stays on the unchanged thread when New task finds no harness', async ({ page }) => {
  await holdCommand(page, 'list_providers');
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await page.locator('.new-task-button').click();
  await trigger(page).click();
  await page.evaluate(() => (window as any).__releaseCommand([]));
  await expect(picker(page)).toBeVisible();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
});

test('the Model button pressed while New task is on its way opens on the new task and stays open', async ({ page }) => {
  await holdCommand(page, 'create_session');
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  const before = (await page.evaluate(async () => { const { invoke } = await import((window as any).__pandacodePreviewUrl); return invoke('get_task', { sessionId: 'session-1' }); }) as any);
  await page.locator('.new-task-button').click();
  await trigger(page).click();
  await page.evaluate(() => (window as any).__releaseCommand());
  await expect(picker(page)).toBeVisible();
  await expect(page.locator('#prompt')).not.toHaveAttribute('data-session-id', 'session-1');
  await picker(page).getByRole('tab', { name: 'Codex', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Codex · GPT-6-Astra', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  // The pick landed on the new task, not on the one the button belonged to when it was pressed.
  expect(await task(page)).toMatchObject({ provider: 'codex', model: 'gpt-6-astra' });
  const after = await page.evaluate(async () => { const { invoke } = await import((window as any).__pandacodePreviewUrl); return invoke('get_task', { sessionId: 'session-1' }); }) as any;
  expect([after.provider, after.model]).toEqual([before.provider, before.model]);
});

test('the picker shows provider logos for Cline, Kilo Code and Oh My Pi', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(); const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `if (command === 'list_providers') return structuredClone(providers.map(p => ({ ...p, installed: true })));\nswitch (command) {`) });
  });
  await page.goto('/');
  await page.locator('.new-task-button').click();
  await trigger(page).click();
  const rail = picker(page).getByRole('tablist', { name: 'Harnesses' });
  for (const [name, id] of [['Cline', 'cline'], ['Kilo Code', 'kilo'], ['Oh My Pi', 'omp']]) {
    const tab = rail.getByRole('tab', { name, exact: true });
    await expect(tab.locator(`.provider-logo[data-provider="${id}"]:not(.provider-logo-tile)`)).toHaveCount(1);
    await tab.click();
    await expect(picker(page).locator(`.provider-logo[data-provider="${id}"]:not(.provider-logo-tile)`).first()).toBeVisible();
  }
});

/** Saved/native account assignments are metadata, never extra picker choices. */
async function accountFixture(page: Page, pooled: boolean) {
  const connections = ['claude', 'codex', 'kimi'].flatMap(provider => Array.from({ length: 6 }, (_, i) => ({
    id: `${provider}-${i}`, provider, name: `${provider} account ${i}`, args: [], env: {}, secretEnv: [], configDir: `/tmp/pandacode-fixture/${provider}-${i}`, revision: 1,
  })));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const body = source.replace(/switch\s*\(command\)\s*\{/, `(window.__accountCalls ??= []).push({ command, args: structuredClone(args) }); switch (command) {`);
    await route.fulfill({ response, body: `${body}\npreviewConnections = ${JSON.stringify({ connections, tasks: { 'session-1': 'claude-0' }, pools: pooled ? ['claude', 'codex'] : [], poolExcluded: [] })};\nwindow.__pandacodePreviewUrl = import.meta.url;\nwindow.__accountSnapshot = () => structuredClone(previewConnections);\n` });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
}
const accountCalls = (page: Page, command: string) => page.evaluate(name => (window as any).__accountCalls.filter((c: any) => c.command === name), command);

for (const pooled of [false, true]) test(`accounts never duplicate harness tabs, models or search hits with pooling ${pooled ? 'on' : 'off'}`, async ({ page }) => {
  await accountFixture(page, pooled);
  await trigger(page).click();
  const tabs = picker(page).getByRole('tablist', { name: 'Harnesses' }).getByRole('tab');
  const labels = await tabs.evaluateAll(nodes => nodes.map(node => node.textContent));
  expect(labels.filter(label => label?.includes('account'))).toEqual([]);
  expect(new Set(labels).size).toBe(labels.length);
  for (const name of ['Claude Code', 'Codex', 'Kimi Code']) await expect(picker(page).getByRole('tab', { name, exact: true })).toHaveCount(1);
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).locator('[aria-current="true"]')).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  const options = await picker(page).getByRole('option').evaluateAll(nodes => nodes.map(node => node.getAttribute('aria-label')));
  expect(new Set(options).size).toBe(options.length);
  await search(page).fill('sonne');
  await expect(picker(page).getByRole('option', { name: 'Claude Code · Claude Sonnet 5', exact: true })).toHaveCount(1);
  const hits = await picker(page).getByRole('option').evaluateAll(nodes => nodes.map(node => node.getAttribute('aria-label')));
  expect(new Set(hits).size).toBe(hits.length);
  expect(hits.some(label => label?.includes('account'))).toBe(false);
  await expect(picker(page).getByRole('option', { name: /^Claude Code ·/ })).toHaveCount(1);
  expect(await accountCalls(page, 'connection_pool_set')).toEqual([]);
});

test('changing model within a harness keeps its native account binding and resumable conversation', async ({ page }) => {
  await accountFixture(page, true);
  const before = await task(page);
  await trigger(page).click();
  await picker(page).getByRole('tab', { name: 'Claude Code', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Claude Code · Claude Opus 5', exact: true }).click();
  await expect.poll(async () => (await task(page)).model).toBe('opus');
  const after = await task(page);
  expect(after.resumeId).toBe(before.resumeId);
  expect(await accountCalls(page, 'connection_assign')).toEqual([]);
  expect(await page.evaluate(() => (window as any).__accountSnapshot().tasks['session-1'])).toBe('claude-0');
  await trigger(page).click();
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).locator('[aria-current="true"]')).toHaveAccessibleName('Claude Code · Claude Opus 5');
});


test('a true harness switch clears a stale account binding after configuring the new harness', async ({ page }) => {
  await accountFixture(page, true);
  await trigger(page).click();
  await picker(page).getByRole('tab', { name: 'Codex', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Codex · GPT-6-Astra', exact: true }).click();
  await expect.poll(async () => (await task(page)).provider).toBe('codex');
  await expect.poll(() => accountCalls(page, 'connection_assign')).toEqual([{ command: 'connection_assign', args: { sessionId: 'session-1', connectionId: null } }]);
  const calls = await page.evaluate(() => (window as any).__accountCalls.filter((c: any) => ['configure_session', 'connection_assign'].includes(c.command)).map((c: any) => c.command));
  expect(calls).toEqual(['configure_session', 'connection_assign']);
  expect(await page.evaluate(() => (window as any).__accountSnapshot().tasks['session-1'])).toBeUndefined();
  expect(await accountCalls(page, 'connection_pool_set')).toEqual([]);
});


async function pick(page: Page, query: string, name: string): Promise<void> {
  await trigger(page).click();
  await search(page).fill(query);
  await picker(page).getByRole('option', { name, exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
}

test('the Speed row lists a model\'s tiers and saves the choice', async ({ page }) => {
  // Claude Sonnet reports no fast mode.
  await open(page, '/');
  await expect(effort(page)).toBeVisible();
  await expect(speed(page)).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);

  await pick(page, 'astra', 'Codex · GPT-6-Astra');
  await trigger(page).click();
  await expect(speed(page)).toHaveAccessibleName('Speed for GPT-6-Astra, Standard');
  await speed(page).click();
  const group = choices(page);
  await expect(group.getByRole('option')).toHaveText(['Standard', 'Fast', 'Ultra Fast']);
  await expect(group.getByRole('option', { selected: true })).toHaveText('Standard');
  await group.getByRole('option', { name: 'Ultra Fast', exact: true }).click();
  await expect.poll(async () => (await task(page)).codexSettings?.serviceTier).toBe('ultrafast');
  await expect(trigger(page).locator('.model-effort')).toHaveText('Medium · Codex · Ultra Fast');
  await speed(page).click();
  await expect(group.getByRole('option', { selected: true })).toHaveText('Ultra Fast');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Enter');
  await expect.poll(async () => (await task(page)).codexSettings?.serviceTier).toBe('priority');
  await speed(page).click();
  await group.getByRole('option', { name: 'Standard' }).click();
  await expect.poll(async () => (await task(page)).codexSettings?.serviceTier).toBeNull();
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);

  // A Codex model without tiers has no Speed row.
  await pick(page, 'sol', 'Codex · GPT-5.6-Sol');
  await trigger(page).click();
  await expect(effort(page)).toBeVisible();
  await expect(speed(page)).toHaveCount(0);
});

test('OpenCode picker identifies and searches endpoints while selecting the exact model ID', async ({ page }) => {
  await page.addInitScript(() => {
    (window as any).__pickerOpenCode = {
      models: ['opencode-go', 'opencode', 'custom-endpoint'].map(endpoint => ({
        id: `${endpoint}/gemini-4-argon`, name: 'Gemini 4 Argon', description: '',
      })),
      selectedModelIds: [], error: null,
    };
  });
  await open(page);
  const results = picker(page).locator('[role="option"][data-provider="opencode"]:not(.model-menu-custom)');
  await search(page).fill('Gemini 4 Argon');
  await expect(results.locator('.model-menu-meta')).toHaveText(['OpenCode Go', 'OpenCode Zen', 'custom-endpoint']);
  await expect(results.nth(0)).toHaveAccessibleName('OpenCode Go · Gemini 4 Argon');
  await expect(results.nth(1)).toHaveAccessibleName('OpenCode Zen · Gemini 4 Argon');
  await expect(results.nth(2)).toHaveAccessibleName('custom-endpoint · Gemini 4 Argon');
  const go = picker(page).getByRole('option', { name: 'OpenCode Go · Gemini 4 Argon', exact: true });
  await search(page).fill('go');
  await expect(go).toBeVisible();
  await search(page).fill('opencode zen');
  await expect(results).toHaveCount(1);
  await expect(results.first()).toHaveAccessibleName('OpenCode Zen · Gemini 4 Argon');
  await search(page).fill('opencode go');
  await expect(results).toHaveCount(1);
  await go.click();
  await expect.poll(() => page.evaluate(() => (window as any).__pickerSelection)).toEqual(expect.objectContaining({
    provider: 'opencode', model: 'opencode-go/gemini-4-argon',
  }));
});

test('hidden harnesses stay out of the rail, search, Recent and catalog requests', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.model-picker.hidden.claude', '1');
    localStorage.setItem('pandacode.model-picker.hidden.codex', '1');
    localStorage.setItem('pandacode.recent-models.codex', '["gpt-6-astra"]');
  });
  await open(page, '/');
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveCount(0);
  await expect(picker(page).getByRole('tab', { name: 'Codex', exact: true })).toHaveCount(0);
  await expect(picker(page).getByRole('tab', { name: 'Recent' })).toHaveCount(0);
  await search(page).fill('astra');
  await expect(picker(page).locator('[data-provider="codex"],[data-provider="claude"]')).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => (window as any).__pickerCatalogCalls ?? [])).toContain('opencode');
  expect(await page.evaluate(() => (window as any).__pickerCatalogCalls)).not.toContain('codex');
  expect((await task(page)).provider).toBe('claude');
});

test('a single visible harness with only Effort keeps the entire action and setting usable', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await open(page, '/');
  await page.keyboard.press('Escape');
  await page.evaluate(async () => {
    const { invoke } = await import((window as any).__pandacodePreviewUrl);
    for (const { id } of await invoke('list_providers', {})) {
      if (id !== 'claude') localStorage.setItem('pandacode.model-picker.hidden.' + id, '1');
    }
  });
  await trigger(page).click();
  await expect(picker(page).locator('.model-menu-tab[data-view^="h:"]')).toHaveCount(1);
  await expect(picker(page).getByRole('tab', { selected: true })).toHaveAccessibleName('Claude Code');
  await expect(speed(page)).toHaveCount(0);
  await expect(effort(page)).toHaveAccessibleName('Effort for Claude Sonnet 5, Default');
  await expectAnchor(page);
  await allModels(page).click();
  await expect(back(page)).toHaveAccessibleName('Back to Claude Code');
  await effort(page).click();
  await expect(choices(page).getByRole('option')).toHaveCount(4);
  await expectAnchor(page);
});

test('the empty picker links to Provider Settings when every harness is hidden', async ({ page }) => {
  await open(page, '/');
  await page.keyboard.press('Escape');
  await page.evaluate(async () => {
    const { invoke } = await import((window as any).__pandacodePreviewUrl);
    const providers = await invoke('list_providers', {});
    for (const { id } of providers) localStorage.setItem('pandacode.model-picker.hidden.' + id, '1');
  });
  await trigger(page).click();
  await expect(picker(page).getByText('No harnesses are shown.')).toBeVisible();
  await picker(page).getByRole('button', { name: 'Open Provider Settings' }).click();
  await expect(page.getByRole('tabpanel', { name: 'Providers' })).toBeVisible();
});

test('catalog failures keep manual IDs available only for harnesses that accept them', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__pickerFailCatalogs = ['claude', 'devin']; });
  await open(page, '/');
  const menu = picker(page);
  const devin = menu.getByRole('tab', { name: 'Devin CLI' });
  await devin.click();
  await expect(menu.getByText('Unavailable', { exact: true })).toBeVisible();
  await expect(search(page)).not.toHaveAttribute('placeholder', /enter a model ID/);
  await search(page).fill('unknown-model-id');
  await expect(menu.getByRole('option', { name: /^Use "/ })).toHaveCount(0);

  await menu.getByRole('tab', { name: 'Claude Code', exact: true }).click();
  await expect(menu.getByText('Unavailable', { exact: true })).toBeVisible();
  await expect(search(page)).toHaveAttribute('placeholder', 'Search models or enter a model ID…');
  await search(page).fill('custom-model-id');
  await menu.getByRole('option', { name: 'Use "custom-model-id" with Claude Code' }).click();
  await expect.poll(async () => (await task(page)).model).toBe('custom-model-id');
});

test('OpenCode Settings and team models share the picker’s endpoint labels', async ({ page }) => {
  const models = [
    { id: 'opencode-go/sample', name: 'Example', description: '' },
    { id: 'opencode/sample', name: 'Example', description: '' },
    { id: 'my-endpoint/sample', name: 'Example', description: '' },
    { id: 'sample-native', name: 'Example', description: '' },
  ];
  await page.addInitScript(models => { (window as any).__pickerOpenCode = { models, selectedModelIds: [], error: null }; }, models);
  await open(page, '/');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Agents', exact: true }).click();
  const harnesses = page.getByRole('tabpanel', { name: 'Harnesses' });
  await harnesses.getByText('Advanced', { exact: true }).click();
  const catalog = harnesses.getByRole('group', { name: 'Available OpenCode models' });
  for (const endpoint of ['OpenCode Go', 'OpenCode Zen', 'my-endpoint', 'Native']) {
    await expect(catalog.getByText(new RegExp('^' + endpoint + ' · '))).toBeVisible();
  }

  await page.evaluate(async ({ path, models }) => {
    const { openAddTeamModels } = await import(path);
    await openAddTeamModels({ provider: 'opencode', name: 'OpenCode', loadModels: async () => models, trigger: () => null });
  }, { path: '/src/team-model-add.ts', models });
  const team = page.getByRole('dialog', { name: 'Models for teams: OpenCode' });
  await expect(team.locator('.team-model-id')).toHaveText(['OpenCode Go', 'OpenCode Zen', 'my-endpoint', 'Native']);
  await team.getByRole('searchbox').fill('OpenCode Zen');
  await expect(team.locator('.team-model-id')).toHaveText(['OpenCode Zen']);
});

test('360px Classic destinations keep whole headings and settings at 1.6 scale', async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 940 });
  await classic(page);
  await page.addInitScript(() => localStorage.setItem('pandacode.uiScale', '1.6'));
  await open(page);
  await expect(search(page)).toHaveAccessibleName('Search models, harnesses and teams');
  for (const title of ['Teams', 'All models']) {
    await picker(page).getByRole('button', { name: title, exact: true }).click();
    const heading = picker(page).locator('.model-menu-back strong');
    await expect(heading).toHaveText(title);
    await expectAnchor(page);
    expect(await heading.evaluate(node => {
      const range = document.createRange();
      range.selectNodeContents(node);
      const rect = range.getBoundingClientRect();
      const container = node.parentElement!.getBoundingClientRect();
      return range.getClientRects().length === 1 && rect.left >= container.left && rect.right <= container.right
        && node.scrollWidth <= node.clientWidth;
    })).toBe(true);
    await expect(effort(page)).toBeInViewport({ ratio: 0.99 });
    expect(await effort(page).evaluate(button => button.scrollWidth <= button.clientWidth)).toBe(true);
    expect(await picker(page).evaluate(panel => panel.scrollWidth <= panel.clientWidth)).toBe(true);
    await back(page).click();
  }
});

async function controlledPicker(page: Page, scenario: 'pointer' | 'catalog' | 'locked' | 'local' | 'save') {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await expect(trigger(page)).toBeVisible();
  await page.evaluate(async scenario => {
    const { openModelPicker } = await import('/src/model-picker.ts');
    const state = { picks: [] as string[][], saves: [] as string[], release: () => {} };
    (window as any).__controlledPicker = state;
    const model = (id: string) => ({ id, name: id, description: '' });
    const claude = [{ ...model('sonnet'), reasoningEfforts: [model('low'), model('high')] }, model('opus')];
    const codex = Array.from({ length: 24 }, (_, i) => model('gpt-' + i));
    const providers = [
      { id: 'claude', name: 'Claude Code', installed: true, models: claude },
      { id: 'codex', name: 'Codex', installed: true, models: codex },
      { id: 'kimi', name: 'Kimi Code', installed: true, models: [model('kimi')] },
    ];
    if (scenario === 'local') providers.push({ id: 'local', name: 'Local', installed: true, models: [] });
    const delayed = scenario === 'catalog' ? 'claude' : scenario === 'local' ? 'local' : null;
    openModelPicker({
      anchor: document.querySelector('#model-picker-trigger'),
      providers,
      current: scenario === 'locked' ? { provider: 'codex', model: 'gpt-0' } : { provider: 'claude', model: 'sonnet' },
      canSwitchProvider: scenario !== 'locked',
      onSelect: async (provider: string, id: string) => { state.picks.push([provider, id]); },
      onEffortSelect: (id: string) => new Promise<void>(resolve => {
        state.saves.push(id);
        state.release = resolve;
      }),
      loadModels: !delayed ? undefined : (provider: string) => {
        if (provider !== delayed) return Promise.resolve(providers.find(item => item.id === provider)!.models);
        return new Promise(resolve => {
          state.release = () => resolve(provider === 'local' ? [] : [...claude, ...Array.from({ length: 40 }, (_, i) => model('extra-' + i))]);
        });
      },
    });
  }, scenario);
  await expect(search(page)).toBeFocused();
}

const picks = (page: Page) => page.evaluate(() => (window as any).__controlledPicker.picks);
const release = (page: Page) => page.evaluate(() => (window as any).__controlledPicker.release());

for (const kind of ['model', 'provider']) test(`one press selects the intended ${kind} with Effort expanded`, async ({ page }) => {
  await controlledPicker(page, 'pointer');
  await effort(page).click();
  await expect(choices(page)).toBeVisible();
  const tab = picker(page).getByRole('tab', { name: 'Codex' });
  const target = kind === 'model' ? picker(page).locator('[data-model="opus"]') : tab;
  await target.hover();
  const box = (await target.boundingBox())!;
  const x = box.x + box.width / 2, y = box.y + box.height / 2;
  await page.mouse.move(x, y);
  await target.evaluate(node => {
    (window as any).__targetClicks = 0;
    node.addEventListener('click', () => (window as any).__targetClicks++);
  });
  await page.mouse.down();
  const stillUnderPointer = await target.evaluate((node, point) => node.contains(document.elementFromPoint(point.x, point.y)), { x, y });
  await page.mouse.up();
  expect(stillUnderPointer).toBe(true);
  expect(await page.evaluate(() => (window as any).__targetClicks)).toBe(1);
  if (kind === 'model') {
    await expect(picker(page)).toBeHidden();
    expect(await picks(page)).toEqual([['claude', 'opus']]);
  } else {
    await expect(tab).toHaveAttribute('aria-selected', 'true');
    await expect(choices(page)).toBeHidden();
    await expect(search(page)).toBeFocused();
    expect(await picks(page)).toEqual([]);
  }
});

for (const visible of [true, false]) test(`an earlier catalog preserves a ${visible ? 'visible' : 'scrolled-away'} All models target`, async ({ page }) => {
  await controlledPicker(page, 'catalog');
  await allModels(page).click();
  // Leave the pointer still over the former All models button as rows scroll under it.
  await page.keyboard.press('End');
  for (let i = 0; i < 4; i++) await page.keyboard.press('ArrowUp');
  const active = activeOption(page);
  await expect(active).toHaveAttribute('data-provider', 'codex');
  const id = await active.getAttribute('data-model');
  const list = picker(page).locator('.model-menu-list');
  if (!visible) await list.evaluate(node => { node.scrollTop = 0; });
  const offset = () => active.evaluate(node => node.getBoundingClientRect().top - node.closest('.model-menu-list')!.getBoundingClientRect().top);
  const before = await offset();
  if (visible) await expect(active).toBeInViewport({ ratio: 0.98 });
  else await expect(active).not.toBeInViewport();
  await release(page);
  await expect(list.locator('[data-model^="extra-"]')).toHaveCount(40);
  await expect(active).toHaveAttribute('data-provider', 'codex');
  await expect(active).toHaveAttribute('data-model', id!);
  await expect(active).toHaveAttribute('aria-selected', 'false');
  await expect(search(page)).toHaveAttribute('aria-activedescendant', (await active.getAttribute('id'))!);
  await expect(currentOption(page)).toHaveAttribute('data-model', 'sonnet');
  await expect(currentOption(page).locator('.model-menu-check')).toHaveCount(1);
  if (!visible) {
    expect(await list.evaluate(node => node.scrollTop)).toBe(0);
    await expect(active).not.toBeInViewport();
    return;
  }
  expect(Math.abs(await offset() - before)).toBeLessThanOrEqual(1);
  await expect(active).toBeInViewport({ ratio: 0.98 });
  await expect(search(page)).toBeFocused();
  await page.keyboard.press('Enter');
  expect(await picks(page)).toEqual([['codex', id]]);
});

test('keyboard skips locked providers while their reasons remain discoverable', async ({ page }) => {
  await controlledPicker(page, 'locked');
  const selected = picker(page).getByRole('tab', { selected: true });
  for (const name of ['Claude Code', 'Kimi Code']) {
    await expect(picker(page).getByRole('tab', { name })).toHaveAttribute('data-tip', /New task required/);
  }
  await page.keyboard.press('ArrowRight');
  await expect(selected).toHaveAccessibleName('Recent');
  await page.keyboard.press('ArrowLeft');
  await expect(selected).toHaveAccessibleName('Codex');
  await page.keyboard.press('Tab');
  await expect(selected).toBeFocused();
  for (const [key, name] of [['Home', 'Recent'], ['End', 'Codex'], ['ArrowLeft', 'Recent'], ['ArrowRight', 'Codex']]) {
    await page.keyboard.press(key);
    await expect(selected).toHaveAccessibleName(name);
    await expect(selected).toBeFocused();
  }
  await page.keyboard.press('Enter');
  // A full harness name excludes the current provider's custom ID fallback.
  await search(page).fill('Claude Code');
  const locked = picker(page).locator('[data-provider="claude"][data-model="sonnet"]');
  await expect(locked).toBeDisabled();
  await expect(locked).toHaveAttribute('title', /New task required/);
  await page.keyboard.press('Enter');
  expect(await picks(page)).toEqual([]);
});

test('keyboard still reaches a loading or empty Local catalog', async ({ page }) => {
  await controlledPicker(page, 'local');
  await page.keyboard.press('Tab');
  await page.keyboard.press('End');
  const local = picker(page).getByRole('tab', { name: 'Local', selected: true });
  await expect(local).toBeFocused();
  await expect(picker(page).getByText('Loading…', { exact: true })).toBeVisible();
  await release(page);
  await expect(picker(page).getByText(/Install a model in Settings/)).toBeVisible();
  await page.keyboard.press('Home');
  await expect(picker(page).getByRole('tab', { name: 'Recent' })).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  await expect(local).toBeFocused();
});

test('a held preference save keeps keyboard focus inside the picker without resubmitting', async ({ page }) => {
  await controlledPicker(page, 'save');
  await effort(page).click();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await expect(picker(page)).toHaveAttribute('aria-busy', 'true');
  await expect(effort(page)).toBeDisabled();
  const focusedPicker = picker(page).and(page.locator(':focus-within'));
  await expect(focusedPicker).toBeVisible();
  for (const key of ['ArrowDown', 'Enter', 'Space']) {
    await page.keyboard.press(key);
    await expect(choices(page)).toBeHidden();
    await expect(focusedPicker).toBeVisible();
  }
  const box = (await effort(page).boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(choices(page)).toBeHidden();
  await expect(focusedPicker).toBeVisible();
  for (let i = 0; i < 3 && !await search(page).evaluate(node => node.matches(':focus')); i++) {
    await page.keyboard.press('Tab');
    await expect(focusedPicker).toBeVisible();
  }
  await expect(search(page)).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(allModels(page)).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(search(page)).toBeFocused();
  await page.keyboard.press('Tab');
  const selected = picker(page).getByRole('tab', { selected: true });
  await expect(selected).toBeFocused();
  await release(page);
  await expect(picker(page)).toHaveAttribute('aria-busy', 'false');
  await expect(selected).toBeFocused();
  await expect(effort(page)).toBeEnabled();
  expect(await page.evaluate(() => (window as any).__controlledPicker.saves)).toEqual(['high']);
  expect(await picks(page)).toEqual([]);
});
