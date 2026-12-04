import { expect, test, type Page } from '@playwright/test';

const trigger = (page: Page) => page.locator('#model-picker-trigger');
const picker = (page: Page) => page.getByRole('dialog', { name: 'Harness and model', exact: true });
const search = (page: Page) => picker(page).getByRole('combobox', { name: 'Search harnesses and models', exact: true });
const task = (page: Page) => page.evaluate(async () => {
  const { invoke } = await import((window as any).__pandacodePreviewUrl);
  const id = document.querySelector<HTMLElement>('#prompt')?.dataset.sessionId;
  return invoke('get_task', { sessionId: id });
});
const activeOption = (page: Page) => picker(page).locator('[role="option"][aria-selected="true"]');

async function open(page: Page, url = '/?teams', patch = (source: string) => source): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: `${patch((await response.text()).replace('async function invoke(command, args) {', `async function invoke(command, args) {
      if (command === 'list_opencode_models' && window.__pickerOpenCode) return structuredClone(window.__pickerOpenCode);
      if (command === 'configure_session') window.__pickerSelection = structuredClone(args);
    `))}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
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

test('opens on the current harness with one-line rows, a scrollable rail and a focused search', async ({ page }) => {
  await open(page);
  await expect(search(page)).toBeFocused();
  await expect(search(page)).toHaveAttribute('placeholder', /^Search \d+ models, \d+ harnesses…$/);
  // The popover's entrance spring scales it, so wait for it to settle.
  await expect.poll(async () => (await picker(page).boundingBox())!.width).toBeCloseTo(520, 0);
  expect((await picker(page).boundingBox())!.height).toBeLessThanOrEqual(440);
  const rail = picker(page).getByRole('tablist', { name: 'Harnesses' });
  await expect(rail.getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(rail.getByRole('tab', { name: 'Teams, 2' })).toBeVisible();
  // Every harness is reachable: the last one scrolls into view.
  await rail.getByRole('tab').last().scrollIntoViewIfNeeded();
  await expect(rail.getByRole('tab').last()).toBeInViewport();
  const list = picker(page).getByRole('listbox');
  await expect(list.getByRole('option').first()).toHaveAccessibleName('Claude Code · Default');
  await expect(list.locator('[aria-current="true"]')).toHaveCount(1);
  await expect(activeOption(page)).toHaveAttribute('aria-current', 'true');
  await expect(search(page)).toHaveAttribute('aria-activedescendant', (await activeOption(page).getAttribute('id'))!);
  for (const height of await list.getByRole('option').evaluateAll(rows => rows.map(row => row.getBoundingClientRect().height))) expect(height).toBe(28);
  // The harness logo shows once, in the heading.
  await expect(list.locator('.model-menu-option .provider-logo')).toHaveCount(0);
  // Instant: no transitions or running animations in the panel, apart from the effort control's sliding thumb.
  expect(await picker(page).evaluate(panel => [panel, ...panel.querySelectorAll('*:not(.segment-thumb)')].filter(node => getComputedStyle(node).transitionDuration.split(',').some(value => parseFloat(value) > 0)).length)).toBe(0);
});

test('the picker is a small inset shell: a bare rail beside one inset list panel', async ({ page }) => {
  await open(page);
  const look = await picker(page).evaluate(panel => {
    // Resolve a token the way the browser paints it, so the comparison holds in any theme.
    const resolved = (property: 'color' | 'backgroundColor', token: string) => {
      const probe = document.createElement('span');
      probe.style[property] = `var(${token})`;
      panel.append(probe);
      const value = getComputedStyle(probe)[property];
      probe.remove();
      return value;
    };
    const list = getComputedStyle(panel.querySelector('.model-menu-list')!);
    const thumb = getComputedStyle(panel.querySelector('.model-menu-effort>.segment-thumb')!);
    const box = (selector: string) => panel.querySelector(selector)!.getBoundingClientRect();
    return {
      rail: getComputedStyle(panel.querySelector('.model-menu-rail')!).backgroundColor,
      listBorder: [list.borderTopWidth, list.borderTopColor], border: resolved('color', '--ds-border'),
      listFill: list.backgroundColor, inner: resolved('backgroundColor', '--ds-card-inner'),
      listRadius: list.borderTopLeftRadius, radius: getComputedStyle(document.documentElement).getPropertyValue('--radius-inner').trim(),
      thumb: thumb.backgroundColor, thumbToken: resolved('backgroundColor', '--ds-thumb'),
      listEdges: [box('.model-menu-list').left, box('.model-menu-list').right], trackEdges: [box('.model-menu-effort').left, box('.model-menu-effort').right],
    };
  });
  expect(look.rail).toBe('rgba(0, 0, 0, 0)');
  expect(look.listBorder).toEqual(['1px', look.border]);
  expect(look.listFill).toBe(look.inner);
  expect(look.listRadius).toBe(look.radius);
  expect(look.thumb).toBe(look.thumbToken);
  // The effort track lines up under the panel.
  expect(look.trackEdges).toEqual(look.listEdges);
});

test('a team row keeps its name readable; the detail gives way first', async ({ page }) => {
  await open(page);
  await picker(page).getByRole('tab', { name: 'Teams, 2' }).click();
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' }).locator('.model-menu-count')).toHaveCSS('font-weight', '400');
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
  await open(page);
  await picker(page).getByRole('tab', { name: 'Teams, 2' }).click();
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
  await open(page);
  await page.keyboard.type('sonne');
  await expect(search(page)).toHaveValue('sonne');
  const rail = picker(page).getByRole('tablist');
  await expect(rail.getByRole('tab', { name: 'Codex', exact: true })).toHaveClass(/is-dim/);
  await expect(rail.getByRole('tab', { name: 'Claude Code', exact: true }).locator('.model-menu-count')).toHaveText('1');
  await expect(activeOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  // One custom row, for the viewed harness, after the real hits.
  await expect(picker(page).getByRole('option', { name: /^Use "/ })).toHaveCount(1);
  await expect(picker(page).getByRole('option').last()).toHaveAccessibleName('Use "sonne" with Claude Code');
  await expect(picker(page).locator('.model-menu-empty')).toHaveCount(0);
  // A query that names a harness offers no custom row.
  await search(page).fill('codex');
  await expect(picker(page).getByRole('option', { name: /^Use "/ })).toHaveCount(0);
  await search(page).fill('no-such-thing-at-all');
  await expect(picker(page).locator('.model-menu-empty')).toHaveText('No matching models.');
  await expect(picker(page).getByRole('option')).toHaveCount(1);
  await expect(picker(page).getByRole('option').first()).toHaveAccessibleName('Use "no-such-thing-at-all" with Claude Code');
  await search(page).fill('Ship');
  await expect(picker(page).getByRole('option').first()).toHaveAccessibleName('Agent team · Ship crew');
});

test('keyboard: arrows move rows, left/right change harness, Enter picks, Tab cycles without closing', async ({ page }) => {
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
  // Tab: search → rail → effort → search, never closing.
  await page.keyboard.press('Tab');
  await expect(picker(page).getByRole('tab', { name: 'Codex', exact: true })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(picker(page).getByRole('radio', { name: 'Default', exact: true })).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(search(page)).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  await expect(picker(page).getByRole('radio', { name: 'Default', exact: true })).toBeFocused();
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

test('effort is a segmented radiogroup that saves on choice', async ({ page }) => {
  await open(page);
  const group = picker(page).getByRole('radiogroup', { name: 'Effort' });
  await expect(group.getByRole('radio', { name: 'Default', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect(group.locator('[data-model-default]')).toHaveText('Medium');
  await expect(group.locator('.segment-thumb')).toHaveCount(1);
  await group.getByRole('radio', { name: 'High', exact: true }).click();
  await expect(group.getByRole('radio', { name: 'High', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBe('high');
  await expect(picker(page).locator('.model-menu-effort-hint')).toHaveText('Sample high effort.');
  await expect(trigger(page).locator('.model-effort')).toHaveText('High');
  // Arrow keys step and save.
  await group.getByRole('radio', { name: 'High', exact: true }).focus();
  await page.keyboard.press('ArrowLeft');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBe('medium');
  await page.keyboard.press('Home');
  await expect.poll(async () => (await task(page)).reasoningEffort).toBeNull();
  await expect(trigger(page).locator('.model-effort')).toBeHidden();
  await expect(picker(page)).toBeVisible();
});

test('Vibe offers each selected model’s own thinking levels', async ({ page }) => {
  test.slow(); // The picker opens and saves an effort for each model.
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
    const effort = picker(page).getByRole('radiogroup', { name: 'Effort' });
    await expect(effort.getByRole('radio')).toHaveText(levels);
    await effort.getByRole('radio', { name: selected, exact: true }).click();
    await expect.poll(async () => (await task(page)).reasoningEffort).toBe(selected.toLowerCase());
    await page.keyboard.press('Escape');
    await expect(picker(page)).toHaveCount(0);
  }
});

test('effort is a segmented radiogroup with full labels at --ui-scale 1.6 in the minimum window', async ({ page }) => {
  // open() may retry a startup redraw for up to 15s; triple the budget so that fits under load.
  test.slow();
  await page.setViewportSize({ width: 860, height: 940 });
  await page.addInitScript(() => localStorage.setItem('pandacode.uiScale', '1.6'));
  await open(page);
  const segments = picker(page).getByRole('radiogroup', { name: 'Effort' }).getByRole('radio');
  await expect(segments).toHaveCount(4);
  expect(await segments.evaluateAll(buttons => buttons.every(button => {
    const style = getComputedStyle(button);
    const insets = parseFloat(style.paddingLeft) + parseFloat(style.paddingRight)
      + parseFloat(style.borderLeftWidth) + parseFloat(style.borderRightWidth);
    const contentWidth = button.getBoundingClientRect().width - insets;
    const range = document.createRange();
    range.selectNodeContents(button);
    // clientWidth rounds to an integer. Allow for subpixel grid rounding when measuring the label.
    return button.scrollWidth <= button.clientWidth && style.textOverflow !== 'ellipsis'
      && range.getBoundingClientRect().width <= contentWidth + 0.1;
  }))).toBe(true);
});

test('teams: picking one sets the team, a plain model clears it', async ({ page }) => {
  await open(page);
  await picker(page).getByRole('tab', { name: 'Teams, 2' }).click();
  const ship = picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true });
  await expect(ship).toContainText('3 workers');
  await expect(ship.locator('.provider-logo')).toHaveCount(3);
  await ship.click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).toContainText('Ship crew');
  await expect(trigger(page).locator('.model-menu-stack .provider-logo')).toHaveCount(3);
  await trigger(page).click();
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toHaveAttribute('aria-current', 'true');
  await expect(picker(page).locator('.model-menu-settings')).toContainText('Set per worker');
  await expect(picker(page).getByRole('radiogroup')).toHaveCount(0);
  await picker(page).getByRole('tab', { name: 'Claude Code', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Claude Code · Claude Opus 5', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).not.toContainText('Ship crew');
  await expect(trigger(page)).toContainText('Claude Opus 5');
  await expect(trigger(page).locator('.model-menu-stack')).toHaveCount(0);
});

test('a ZCode model joins an automatic team instead of leaving it', async ({ page }) => {
  test.slow(); // Startup can redraw the composer before the team picker settles.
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

test('narrow windows collapse the rail to logos', async ({ page }) => {
  await page.setViewportSize({ width: 480, height: 800 });
  await open(page);
  const tab = picker(page).getByRole('tab', { name: 'Claude Code', exact: true });
  expect((await tab.boundingBox())!.width).toBeLessThan(50);
  await expect(tab.locator('.model-menu-tab-label')).toBeHidden();
});

/** Holds these preview commands back, so the app reaches the given moment with them still unanswered. */
async function delayCommands(page: Page, commands: string[], ms = 500): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const marker = /switch\s*\(command\)\s*\{/;
    await route.fulfill({ response, body: `${(await response.text()).replace(marker, `if (${JSON.stringify(commands)}.includes(command)) await new Promise(done => setTimeout(done, ${ms}));\nswitch (command) {`)}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
  });
}

test('a harness list that answers late still fills the picker', async ({ page }) => {
  await delayCommands(page, ['list_providers']);
  await page.goto('/');
  await page.locator('.new-task-button').click();
  await trigger(page).click();
  await expect(picker(page).locator('[role="tab"][data-view="h:grok"]')).toBeVisible();
  // Typing keeps its place in the same picker.
  await page.keyboard.type('sonne');
  await expect(search(page)).toHaveValue('sonne');
  await expect(picker(page).getByRole('tab', { name: 'Grok Build', exact: true })).toBeVisible();
});

/** Holds `list_providers` until the test releases it, exposing `window.__releaseProviders`. */
async function holdProviders(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const marker = /switch\s*\(command\)\s*\{/;
    const gate = `const __providersGate = new Promise(done => { window.__releaseProviders = done; });\n`;
    const body = (await response.text()).replace(marker, `if (command === 'list_providers') await __providersGate;\nswitch (command) {`);
    await route.fulfill({ response, body: `${gate}${body}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
  });
}

test('opening the picker on a single-agent task with saved teams while harnesses load stays off Teams', async ({ page }) => {
  await holdProviders(page);
  await page.goto('/?teams');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1', { timeout: 15_000 });
  await trigger(page).click();
  await expect(picker(page)).toBeVisible();
  // While harnesses are still loading, saved teams must not hijack the view or Enter selection.
  await expect(search(page)).toHaveAttribute('placeholder', 'Loading models…');
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' })).toHaveAttribute('aria-selected', 'false');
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
  await page.evaluate(() => (window as any).__releaseProviders());
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' })).toHaveAttribute('aria-selected', 'false');
  await expect(activeOption(page)).toHaveAccessibleName('Claude Code · Claude Sonnet 5');
  await expect(activeOption(page)).toHaveAttribute('aria-current', 'true');
  await expect(picker(page).locator('.model-menu-team')).toHaveCount(0);
});

test('explicitly clicking Teams while harnesses load shows saved teams and stays there', async ({ page }) => {
  await holdProviders(page);
  await page.goto('/?teams');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1', { timeout: 15_000 });
  await trigger(page).click();
  await expect(picker(page).locator('.model-menu-list')).toHaveText(/Loading…/);
  await picker(page).getByRole('tab', { name: 'Teams, 2' }).click();
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toBeVisible();
  await page.evaluate(() => (window as any).__releaseProviders());
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true })).toBeVisible();
  await expect(picker(page).getByRole('tab', { name: 'Teams, 2' })).toHaveAttribute('aria-selected', 'true');
  await expect(picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true })).toBeVisible();
});

test('the Model button pressed while New task is on its way opens on the new task and stays open', async ({ page }) => {
  await delayCommands(page, ['create_session']);
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1', { timeout: 15_000 });
  const before = (await page.evaluate(async () => { const { invoke } = await import((window as any).__pandacodePreviewUrl); return invoke('get_task', { sessionId: 'session-1' }); }) as any);
  await page.locator('.new-task-button').click();
  await trigger(page).click();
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
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1', { timeout: 15_000 });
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
  await expect(picker(page).getByRole('tab', { name: 'Claude Code', exact: true }).locator('.model-menu-count')).toHaveText('1');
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

test('re-picking the task\'s current model still remembers it as the last-used choice', async ({ page }) => {
  // The last pick was another harness on another task.
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.provider', 'codex');
    localStorage.setItem('pandacode.model.codex', 'gpt-5');
  });
  await open(page);
  const stored = () => page.evaluate(() => ({ provider: localStorage.getItem('pandacode.provider'), model: localStorage.getItem('pandacode.model.claude') }));
  expect(await stored()).toEqual({ provider: 'codex', model: null });
  const before = await task(page);
  expect(before).toMatchObject({ provider: 'claude', model: 'sonnet' });
  const current = picker(page).locator('[role="option"][aria-current="true"]');
  const label = (await current.getAttribute('aria-label'))!;
  await current.click();
  await expect(picker(page)).toHaveCount(0);
  await expect.poll(stored).toEqual({ provider: 'claude', model: 'sonnet' });
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  expect(await task(page)).toMatchObject({ provider: 'claude', model: 'sonnet', resumeId: before.resumeId });
  await trigger(page).click();
  await expect(picker(page).locator('[aria-current="true"]')).toHaveAccessibleName(label);
});

test('re-picking the current model never calls configure_session, so a managed worker task is not refused', async ({ page }) => {
  // Every configure_session is refused, as the architect refuses changes to a managed worker task.
  const refused = 'This worker is managed by its architect. Use the team controls.';
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'codex'));
  await open(page, '/?teams', source => {
    const patched = source.replace(/switch\s*\(command\)\s*\{/, `(window.__pickerCalls ??= []).push(command); if (command === 'configure_session') throw new Error(${JSON.stringify(refused)}); switch (command) {`);
    if (patched === source) throw new Error('preview command switch not found');
    return patched;
  });
  const configures = () => page.evaluate(() => ((window as any).__pickerCalls ?? []).filter((c: string) => c === 'configure_session').length);
  const stored = () => page.evaluate(() => ({ provider: localStorage.getItem('pandacode.provider'), model: localStorage.getItem('pandacode.model.claude') }));
  const current = picker(page).locator('[role="option"][aria-current="true"]');
  await current.click();
  await expect(picker(page)).toHaveCount(0);
  await expect.poll(stored).toEqual({ provider: 'claude', model: 'sonnet' });
  expect(await configures()).toBe(0);
  await expect(page.getByText(refused)).toHaveCount(0);
  expect(await task(page)).toMatchObject({ provider: 'claude', model: 'sonnet' });
  await expect(page.locator('#prompt')).toBeFocused();

  // A real change still configures the task (and here is refused), which proves the patch is live.
  await trigger(page).click();
  await picker(page).getByRole('tab', { name: 'Codex', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Codex · GPT-6-Astra', exact: true }).click();
  await expect.poll(configures).toBe(1);
  expect(await task(page)).toMatchObject({ provider: 'claude', model: 'sonnet' });
});

test('re-picking the current model while on a named team leaves the team without configure_session', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'codex'));
  await open(page, '/?teams', source => {
    const patched = source.replace(/switch\s*\(command\)\s*\{/, '(window.__pickerCalls ??= []).push({ command, args }); switch (command) {');
    if (patched === source) throw new Error('preview command switch not found');
    return patched;
  });
  const calls = (name: string) => page.evaluate(n => ((window as any).__pickerCalls ?? []).filter((c: any) => c.command === n).map((c: any) => c.args), name);
  await picker(page).getByRole('tab', { name: 'Teams, 2' }).click();
  await picker(page).getByRole('option', { name: 'Agent team · Ship crew', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).toContainText('Ship crew');
  // Ship crew's architect is Claude Code · Claude Opus 5, which the task now runs on.
  await expect.poll(async () => (await task(page)).model).toBe('opus');
  expect(await task(page)).toMatchObject({ provider: 'claude', model: 'opus' });
  const configuresBefore = (await calls('configure_session')).length;
  const leavesBefore = (await calls('architect_configure')).filter((a: any) => a.config === null).length;

  await trigger(page).click();
  await picker(page).getByRole('tab', { name: 'Claude Code', exact: true }).click();
  await picker(page).getByRole('option', { name: 'Claude Code · Claude Opus 5', exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
  await expect(trigger(page)).not.toContainText('Ship crew');
  await expect.poll(async () => (await calls('architect_configure')).filter((a: any) => a.config === null).length).toBe(leavesBefore + 1);
  expect((await calls('architect_configure')).at(-1)).toMatchObject({ sessionId: 'session-1', config: null });
  expect((await calls('configure_session')).length).toBe(configuresBefore);
  await expect.poll(() => page.evaluate(() => ({ provider: localStorage.getItem('pandacode.provider'), model: localStorage.getItem('pandacode.model.claude') })))
    .toEqual({ provider: 'claude', model: 'opus' });
  expect(await task(page)).toMatchObject({ provider: 'claude', model: 'opus' });
});

const recordCommands = (source: string) => {
  const patched = source.replace(/switch\s*\(command\)\s*\{/, '(window.__pickerCalls ??= []).push(command); switch (command) {');
  if (patched === source) throw new Error('preview command switch not found');
  return patched;
};
const commandCount = (page: Page, name: string) => page.evaluate(n => ((window as any).__pickerCalls ?? []).filter((c: string) => c === n).length, name);

test('re-picking the current reasoning effort skips set_reasoning_effort', async ({ page }) => {
  await open(page, '/?teams', recordCommands);
  const group = picker(page).getByRole('radiogroup', { name: 'Effort' });
  const radio = (name: string) => group.getByRole('radio', { name, exact: true });
  const efforts = () => commandCount(page, 'set_reasoning_effort');
  await expect(radio('Default')).toHaveAttribute('aria-checked', 'true');
  // Re-picking the saved Default changes nothing. The picker's saveChoice and main.ts's onEffortSelect
  // both skip an unchanged effort; this pins the end-to-end result that no IPC is sent.
  await radio('Default').click();
  await expect(radio('Default')).toHaveAttribute('aria-checked', 'true');
  expect(await efforts()).toBe(0);
  expect((await task(page)).reasoningEffort ?? null).toBeNull();

  // A real change saves, which proves the spy is live.
  await radio('High').click();
  await expect.poll(efforts).toBe(1);
  await expect.poll(async () => (await task(page)).reasoningEffort).toBe('high');
  await expect(radio('High')).toHaveAttribute('aria-checked', 'true');

  // Re-picking the now-saved High changes nothing either.
  await radio('High').click();
  await expect(radio('High')).toHaveAttribute('aria-checked', 'true');
  await expect(trigger(page).locator('.model-effort')).toHaveText('High');
  expect(await efforts()).toBe(1);
  expect((await task(page)).reasoningEffort).toBe('high');
});

test('re-picking the current permission mode skips update_session', async ({ page }) => {
  await open(page, '/?teams', recordCommands);
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);
  const mode = page.locator('#mode-picker-trigger');
  const menu = page.getByRole('dialog', { name: 'Permissions', exact: true });
  const updates = () => commandCount(page, 'update_session');
  const before = (await task(page)).mode as string;
  const startUpdates = await updates();

  await mode.click();
  const current = menu.locator('[role="menuitemradio"][aria-checked="true"]');
  await expect(current).toHaveCount(1);
  const currentName = (await current.getAttribute('aria-label')) ?? (await current.innerText()).split('\n')[0].trim();
  await current.click();
  await expect(menu).toHaveCount(0);
  await expect(mode).toHaveAttribute('data-mode', before);
  expect(await updates()).toBe(startUpdates);
  expect((await task(page)).mode).toBe(before);

  // A different mode saves, which proves the spy is live.
  await mode.click();
  await expect(menu.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(1);
  const other = menu.locator('[role="menuitemradio"][aria-checked="false"]:not([disabled]):not([aria-disabled="true"])').first();
  await expect(other).not.toHaveAccessibleName(currentName);
  await other.click();
  await expect(menu).toHaveCount(0);
  await expect.poll(updates).toBe(startUpdates + 1);
  await expect.poll(async () => (await task(page)).mode).not.toBe(before);
  await expect(mode).not.toHaveAttribute('data-mode', before);
});

const speed = (page: Page) => picker(page).getByRole('radiogroup', { name: 'Speed' });

async function pick(page: Page, query: string, name: string): Promise<void> {
  await trigger(page).click();
  await picker(page).getByRole('combobox', { name: 'Search harnesses and models', exact: true }).fill(query);
  await picker(page).getByRole('option', { name, exact: true }).click();
  await expect(picker(page)).toHaveCount(0);
}

test('the Speed row lists a model\'s tiers and saves the choice', async ({ page }) => {
  // Claude Sonnet reports no fast mode.
  await open(page, '/');
  await expect(picker(page).getByRole('radiogroup', { name: 'Effort' })).toBeVisible();
  await expect(speed(page)).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);

  await pick(page, 'astra', 'Codex · GPT-6-Astra');
  await trigger(page).click();
  await expect(speed(page).getByRole('radio')).toHaveText(['Standard', 'Fast', 'Ultra Fast']);
  await expect(speed(page).getByRole('radio', { name: 'Standard', exact: true })).toHaveAttribute('aria-checked', 'true');
  await speed(page).getByRole('radio', { name: 'Ultra Fast', exact: true }).click();
  await expect(speed(page).getByRole('radio', { name: 'Ultra Fast', exact: true })).toHaveAttribute('aria-checked', 'true');
  await expect.poll(async () => (await task(page)).codexSettings?.serviceTier).toBe('ultrafast');
  await expect(trigger(page).locator('.model-effort')).toHaveText('Ultra Fast');
  // Arrow keys stay inside the Speed group and save.
  await page.keyboard.press('ArrowLeft');
  await expect.poll(async () => (await task(page)).codexSettings?.serviceTier).toBe('priority');
  await page.keyboard.press('Escape');
  await expect(picker(page)).toHaveCount(0);

  // A Codex model without tiers has no Speed row.
  await pick(page, 'sol', 'Codex · GPT-5.6-Sol');
  await trigger(page).click();
  await expect(picker(page).getByRole('radiogroup', { name: 'Effort' })).toBeVisible();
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
