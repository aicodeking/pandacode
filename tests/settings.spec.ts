import { expect, test, type Locator, type Page } from '@playwright/test';

// Settings is a full page (a region over the workspace) with a vertical list of groups.
// Existing settings tests were split into tests/settings/*.spec.ts; this file keeps the
// additional Settings tests added on main (Solid surfaces, Reduce animations, Tool health).
const dialog = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
const tab = (page: Page, name: string) => dialog(page).getByRole('tab', { name, exact: true });
const panel = (page: Page, name: string) => dialog(page).getByRole('tabpanel', { name, exact: true });
const back = (page: Page) => dialog(page).getByRole('button', { name: 'Back to the workspace', exact: true });
const tokenColor = (target: Locator, token: string) => target.evaluate((node, token) => {
  const probe = document.createElement('span');
  probe.style.color = `var(${token})`;
  node.append(probe);
  const color = getComputedStyle(probe).color;
  probe.remove();
  return color;
}, token);

test('open Settings paints nothing of the workspace underneath and takes it out of the tab order', async ({ page }) => {
  await page.goto('/?sections');
  await expect(page.locator('#navigation .task-item.selected')).toHaveCount(1);
  await page.evaluate(() => document.querySelector('.sidebar')!.insertAdjacentHTML('beforeend', '<div class="folder-row"><button type="button" class="folder-heading" aria-expanded="false">Orbit<span class="folder-count">3</span></button></div>'));
  const shown = (selector: string) => page.evaluate(selector => [...document.querySelectorAll(selector)].filter(el => el.checkVisibility({ opacityProperty: true, visibilityProperty: true })).length, selector);
  const panes = '.workspace>:is(.sidebar,.main-pane,.inspector,.sidebar-resize-handle)';
  const painted = () => page.evaluate(panes => [...document.querySelectorAll(panes)].flatMap(pane => [pane, ...pane.querySelectorAll('*')])
    .filter(el => el.checkVisibility({ opacityProperty: true, visibilityProperty: true })).map(el => `${el.tagName.toLowerCase()}.${[...el.classList].join('.')}`), panes);
  const inert = () => page.evaluate(panes => [...document.querySelectorAll<HTMLElement>(`${panes},.sidebar-resize-handle`)].map(pane => pane.closest('[inert]') !== null), panes);
  expect(await shown('.sidebar .task-age')).toBeGreaterThan(0);
  expect(await shown('.folder-count')).toBe(1);
  expect(await inert()).toEqual([false, false, false, false]);

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(dialog(page)).toBeVisible();
  await expect.poll(painted).toEqual([]);
  expect(await inert()).toEqual([true, true, true, true]);

  await back(page).click();
  await expect(dialog(page)).toBeHidden();
  expect(await inert()).toEqual([false, false, false, false]);
  await expect.poll(() => shown('.sidebar .task-age')).toBeGreaterThan(0);
  expect(await shown('.folder-count')).toBe(1);
  await expect(page.locator('.sidebar')).toBeVisible();
});

test('solid surfaces stops the sky, removes menu glass, and persists across reloads', async ({ page }, testInfo) => {
  await page.goto('/');
  const workspace = page.locator('.workspace');
  const sky = page.locator('.main-pane > .thread-sky');
  await expect(workspace).toHaveAttribute('data-scene', 'sky');
  await expect(sky).toBeVisible();

  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async ({ reducedTransparency }) => ({
      platform: 'macos', material: reducedTransparency ? 'solid' : 'liquidGlass',
    }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'liquidGlass');
  const openAppearance = async () => {
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await tab(page, 'Appearance').click();
  };
  await openAppearance();
  const solid = panel(page, 'Appearance').getByRole('checkbox', { name: 'Solid surfaces', exact: true });
  await expect(solid).not.toBeChecked();
  await solid.focus();
  await page.keyboard.press('Space');
  await expect(solid).toBeChecked();
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
  await expect(workspace).not.toHaveAttribute('data-scene', /.+/);
  await expect(sky).toBeHidden();
  await page.screenshot({ path: testInfo.outputPath('solid-surfaces.png'), animations: 'disabled' });
  await back(page).click();

  await page.getByRole('button', { name: 'Filter projects', exact: true }).click();
  const menu = page.getByRole('dialog', { name: 'Filter projects', exact: true });
  await expect(menu).toHaveCSS('backdrop-filter', 'none');
  await expect(menu).toHaveCSS('background-color', await tokenColor(menu, '--panel'));
  await page.keyboard.press('Escape');
  await page.setViewportSize({ width: 640, height: 900 });
  const dock = page.locator('#action-dock');
  await expect(dock).toBeVisible();
  await expect(dock).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
  await page.emulateMedia({ contrast: 'more' });
  await expect(dock).toHaveCSS('background-color', await tokenColor(dock, '--bg'));
  await page.emulateMedia({ contrast: null });
  await page.setViewportSize({ width: 1440, height: 940 });
  await page.reload();
  await expect(sky).toBeHidden();
  await expect(workspace).not.toHaveAttribute('data-scene', /.+/);
  await openAppearance();
  await expect(solid).toBeChecked();
  await solid.uncheck();
  await expect(workspace).toHaveAttribute('data-scene', 'sky');
});

test('reduce animations stops CSS motion, persists across reloads, and turns back off', async ({ page }) => {
  await page.goto('/');
  // Its own animation and transition: the switch's rules are !important, so they have to win.
  const probe = () => page.evaluate(() => {
    if (!document.querySelector('#motion-probe')) {
      const style = document.createElement('style');
      style.textContent = '@keyframes motion-probe{to{transform:rotate(360deg)}}#motion-probe{animation:motion-probe 1s linear infinite;transition:opacity 200ms}';
      document.head.append(style);
      const node = document.createElement('div');
      node.id = 'motion-probe';
      document.body.append(node);
    }
    const computed = getComputedStyle(document.querySelector('#motion-probe')!);
    return [computed.animationName, computed.transitionDuration];
  });
  expect(await probe()).toEqual(['motion-probe', '0.2s']);

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await tab(page, 'Appearance').click();
  const reduce = panel(page, 'Appearance').getByRole('checkbox', { name: 'Reduce animations', exact: true });
  await expect(reduce).not.toBeChecked();
  await reduce.check();
  await expect(page.locator('html')).toHaveAttribute('data-reduce-motion', '');
  expect(await page.evaluate(() => localStorage.getItem('pandacode.reduceMotion'))).toBe('1');
  expect(await probe()).toEqual(['none', '0s']);

  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-reduce-motion', '');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await tab(page, 'Appearance').click();
  const saved = panel(page, 'Appearance').getByRole('checkbox', { name: 'Reduce animations', exact: true });
  await expect(saved).toBeChecked();
  await saved.uncheck();
  await expect(page.locator('html')).not.toHaveAttribute('data-reduce-motion');
  expect(await page.evaluate(() => localStorage.getItem('pandacode.reduceMotion'))).toBeNull();
  expect(await probe()).toEqual(['motion-probe', '0.2s']);
});

test('solid surfaces: the app menu checkbox turns it off, clears the saved key, and tells the native window', async ({ page }) => {
  await page.addInitScript(() => { if (!sessionStorage.getItem('seeded')) { localStorage.setItem('pandacode.solidSurfaces', '1'); sessionStorage.setItem('seeded', '1'); } });
  await page.goto('/');
  const html = page.locator('html'), sky = page.locator('.main-pane > .thread-sky');
  await expect(html).toHaveAttribute('data-solid-surfaces', '');
  await expect(sky).toBeHidden();
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    const w = window as any;
    w.__nativeSolid = [];
    initializeNativeAppearance(async ({ reducedTransparency, solidSurfaces }) => {
      w.__nativeSolid.push(solidSurfaces);
      return { platform: 'macos', material: reducedTransparency ? 'solid' : 'liquidGlass' };
    });
  });
  await expect.poll(() => page.evaluate(() => (window as any).__nativeSolid.at(-1))).toBe(true);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await tab(page, 'Appearance').click();
  const solid = panel(page, 'Appearance').getByRole('checkbox', { name: 'Solid surfaces', exact: true });
  await expect(solid).toBeChecked();
  await expect(panel(page, 'Appearance')).toContainText('Faster on slower computers');

  // app_menu.rs emits this when the checkbox is clicked, even while the page cannot be read (#556).
  await page.evaluate(() => (window as any).__previewEmit('app-menu://solid-surfaces', { enabled: false }));
  await expect(html).not.toHaveAttribute('data-solid-surfaces');
  expect(await page.evaluate(() => localStorage.getItem('pandacode.solidSurfaces'))).toBeNull();
  await expect(solid).not.toBeChecked();
  await expect(html).toHaveAttribute('data-native-material', 'liquidGlass');
  await expect.poll(() => page.evaluate(() => (window as any).__nativeSolid.at(-1))).toBe(false);
  await page.reload();
  await expect(html).not.toHaveAttribute('data-solid-surfaces');
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
});

test('Tool health presents lifetime counts and a normalized last error', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.tool-failure-stats.v1', JSON.stringify([{
      key: 'git', label: 'Shell · git', kind: 'shell', runs: 4, failures: 1, blocked: 1,
      lastError: 'Exit code 7', lastErrorAt: Date.now(), lastRunAt: Date.now(), days: [],
    }]));
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Tools', exact: true }).click();
  await page.getByRole('tab', { name: 'Tool health', exact: true }).click();
  const health = page.getByRole('tabpanel', { name: 'Tool health' });
  await expect(health.getByText(/Totals cover all recorded runs since the last reset/)).toBeVisible();
  await expect(health.getByText(/Daily history is retained for 30 days/)).toBeVisible();
  await expect(health.getByRole('columnheader', { name: 'Last error' })).toHaveCSS('font-weight', '500');
  await expect(health.getByRole('row', { name: /Shell · git/ })).toContainText('Exit code 7');
  await expect(health.getByRole('cell', { name: '25%' })).toBeVisible();
});
