import { expect, test, type Page } from '@playwright/test';
import { openInspectorTab } from './inspector-tab-helper';
import { scrollTopUntil, settled } from './transcript-fixtures';

const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });
const separator = (page: Page) => page.getByRole('separator', { name: 'Resize sidebar', exact: true });
const sidebarWidth = (page: Page) => page.locator('.sidebar').evaluate(node => node.getBoundingClientRect().width);
const storedWidth = (page: Page) => page.evaluate(() => localStorage.getItem('pandacode.sidebarWidth'));
const storedScale = (page: Page) => page.evaluate(() => localStorage.getItem('pandacode.uiScale'));
const rootSize = (page: Page) => page.locator('html').evaluate(node => parseFloat(getComputedStyle(node).fontSize));
const inspectorSeparator = (page: Page) => page.getByRole('separator', { name: 'Resize right sidebar', exact: true });
/** The inspector's grid track: the inset panel plus its margins (an overlay inspector is just its box). */
const inspectorWidth = (page: Page) => page.locator('#inspector').evaluate(node => { const style = getComputedStyle(node), box = (node as HTMLElement).offsetWidth; return style.position === 'absolute' ? box : box + parseFloat(style.marginLeft) + parseFloat(style.marginRight); });
const storedInspectorWidth = (page: Page) => page.evaluate(() => localStorage.getItem('pandacode.inspectorWidth'));

async function open(page: Page): Promise<void> {
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await expect(page.locator('.task-item.selected')).toBeVisible();
}

for (const [platform, modifier, key] of [['MacIntel', '⌘', 'Meta'], ['Win32', 'Ctrl', 'Control'], ['Linux x86_64', 'Ctrl', 'Control']]) {
  test(`layout preferences use platform shortcuts for ${platform}`, async ({ page }) => {
    await page.addInitScript(platform => Object.defineProperty(navigator, 'platform', {get: () => platform}), platform);
    await open(page);
    await expect(page.locator('.new-task-button kbd')).toHaveText(`${modifier} N`);
    await expect(page.locator('.search-trigger kbd')).toHaveText(`${modifier} K`);
    // The shortcut is in the tip and aria-keyshortcuts, never the name.
    await expect(page.locator('[data-action="terminal"]').first()).toHaveAttribute('aria-label', 'Toggle terminal');
    await expect(page.locator('[data-action="terminal"]').first()).toHaveAttribute('data-dock-tip', `Toggle terminal (${modifier} J)`);
    await expect(page.locator('[data-action="terminal"]').first()).toHaveAttribute('aria-keyshortcuts', 'Meta+J Control+J');
    await expect(page.locator('.send-button')).toHaveAttribute('title', `Send message (${modifier} Enter)`);
    await page.keyboard.press(`${key}+b`);
    await expect(page.locator('.workspace')).toHaveClass(/sidebar-collapsed/);
    if (platform !== 'MacIntel') {
      await expect(page.locator('html')).not.toHaveAttribute('data-native-platform', 'macos');
      expect(await page.locator('.workspace-header').evaluate(node => parseFloat(getComputedStyle(node).paddingLeft))).toBeLessThan(80);
    }
    await page.keyboard.press(`${key}+b`);
    await expect(page.locator('.workspace')).not.toHaveClass(/sidebar-collapsed/);
    const previous = await prompt(page).getAttribute('data-session-id');
    await page.keyboard.press(`${key}+n`);
    await expect(prompt(page)).not.toHaveAttribute('data-session-id', previous!);
    await expect(prompt(page)).toBeEnabled();
    await page.keyboard.press(`${key}+,`);
    const settings = page.getByRole('region', {name:'Settings', exact:true});
    await expect(settings).toBeVisible();
    await expect(page.locator('.text-size-setting')).toContainText(`${modifier} + / −`);
    await settings.getByRole('tab', {name:'About', exact:true}).click();
    await expect(page.locator('.settings-about')).toContainText('Releases');
  });
}

async function dragSidebar(page: Page, targetWidth: number): Promise<void> {
  const handle = await separator(page).boundingBox();
  const sidebar = await page.locator('.sidebar').boundingBox();
  expect(handle).not.toBeNull();
  expect(sidebar).not.toBeNull();
  await page.mouse.move(handle!.x + handle!.width / 2, handle!.y + handle!.height / 2);
  await page.mouse.down();
  await page.mouse.move(handle!.x + handle!.width / 2 + targetWidth - sidebar!.width, handle!.y + handle!.height / 2, { steps: 6 });
  await page.mouse.up();
}

async function openInspector(page: Page): Promise<void> {
  if (!await page.locator('#inspector').isVisible()) await page.locator('#inspector-toggle').click();
  await expect(inspectorSeparator(page)).toBeVisible();
}

async function dragInspector(page: Page, targetWidth: number): Promise<void> {
  const handle = (await inspectorSeparator(page).boundingBox())!;
  const width = await inspectorWidth(page);
  await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await page.mouse.down();
  await page.mouse.move(handle.x + handle.width / 2 + width - targetWidth, handle.y + handle.height / 2, { steps: 6 });
  await page.mouse.up();
}

async function recordTerminalCalls(page: Page): Promise<void> {
  await page.addInitScript(() => { (window as any).__layoutTerminalCalls = []; });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      if (['start_terminal', 'resize_terminal', 'write_terminal', 'close_terminal'].includes(command)) {
        window.__layoutTerminalCalls.push({ command, args });
      }
      switch (command) {
    `) });
  });
}

test('layout preferences resize the sidebar while dragging and retain the draft and thread nodes', async ({ page }) => {
  await open(page);
  await prompt(page).fill('Keep this draft while I resize the sidebar.');
  const originalPrompt = await prompt(page).elementHandle();
  const originalTranscript = await page.locator('#transcript').elementHandle();
  const originalWidth = await sidebarWidth(page);
  const handle = await separator(page).boundingBox();
  expect(handle).not.toBeNull();
  await page.mouse.move(handle!.x + handle!.width / 2, handle!.y + handle!.height / 2);
  await page.mouse.down();
  await page.mouse.move(handle!.x + 55, handle!.y + handle!.height / 2, { steps: 5 });
  await expect.poll(() => sidebarWidth(page)).toBeGreaterThan(originalWidth + 40);
  await page.mouse.move(handle!.x + 100, handle!.y + handle!.height / 2, { steps: 5 });
  await expect.poll(() => sidebarWidth(page)).toBeGreaterThan(originalWidth + 85);
  await page.mouse.up();
  await expect(prompt(page)).toHaveValue('Keep this draft while I resize the sidebar.');
  expect(await originalPrompt!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
  expect(await originalTranscript!.evaluate(node => node === document.querySelector('#transcript'))).toBe(true);
  const width = await sidebarWidth(page);
  expect(Number(await storedWidth(page))).toBeCloseTo(width, 0);
  await page.reload();
  await expect(prompt(page)).toBeEnabled();
  await expect.poll(() => sidebarWidth(page)).toBeCloseTo(width, 0);
});

test('layout preferences sidebar resizing supports keyboard limits and double-click reset', async ({ page }) => {
  await open(page);
  const initial = await sidebarWidth(page);
  await separator(page).focus();
  await page.keyboard.press('ArrowRight');
  const oneStep = await sidebarWidth(page);
  expect(oneStep).toBeGreaterThan(initial);
  await page.keyboard.press('Shift+ArrowRight');
  expect(await sidebarWidth(page) - oneStep).toBeGreaterThan(oneStep - initial);
  await page.keyboard.press('Home');
  await expect.poll(() => sidebarWidth(page)).toBe(190);
  await expect(separator(page)).toHaveAttribute('aria-valuenow', '190');
  await page.keyboard.press('ArrowLeft');
  await expect.poll(() => sidebarWidth(page)).toBe(190);
  await page.keyboard.press('End');
  await expect.poll(() => sidebarWidth(page)).toBe(440);
  await expect(separator(page)).toHaveAttribute('aria-valuenow', '440');
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => sidebarWidth(page)).toBe(440);
  await separator(page).dblclick();
  await expect.poll(() => sidebarWidth(page)).toBe(initial);
  expect(await storedWidth(page)).toBeNull();
});

test('layout preferences retain the chosen width through narrow windows and the board view', async ({ page }) => {
  await open(page);
  await dragSidebar(page, 420);
  await expect.poll(() => sidebarWidth(page)).toBeCloseTo(420, 0);
  const stored = await storedWidth(page);
  await page.setViewportSize({ width: 700, height: 900 });
  await expect.poll(() => sidebarWidth(page)).toBeLessThan(420);
  expect(await sidebarWidth(page)).toBeGreaterThanOrEqual(190);
  expect(await storedWidth(page)).toBe(stored);
  await page.setViewportSize({ width: 620, height: 900 });
  await expect(separator(page)).toBeHidden();
  expect(await storedWidth(page)).toBe(stored);
  await page.setViewportSize({ width: 1440, height: 940 });
  await expect.poll(() => sidebarWidth(page)).toBeCloseTo(420, 0);
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  await expect(separator(page)).toBeHidden();
  await expect(page.locator('.sidebar')).toBeHidden();
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Conversation', exact: true }).click();
  await expect(separator(page)).toBeVisible();
  await expect.poll(() => sidebarWidth(page)).toBeCloseTo(420, 0);
  expect(await storedWidth(page)).toBe(stored);
});

test('layout preferences support Mac and Control text shortcuts without consuming typed punctuation', async ({ page }) => {
  await open(page);
  await prompt(page).fill('Draft');
  await prompt(page).press('End');
  await page.keyboard.type(' +=-0');
  await expect(prompt(page)).toHaveValue('Draft +=-0');
  await expect.poll(() => rootSize(page)).toBe(14);
  const node = await prompt(page).elementHandle();
  await page.keyboard.press('Meta+=');
  await expect.poll(() => rootSize(page)).toBeCloseTo(15.4, 2);
  await page.keyboard.press('Control+Shift+=');
  await expect.poll(() => rootSize(page)).toBeCloseTo(16.8, 2);
  await page.keyboard.press('Meta+-');
  await expect.poll(() => rootSize(page)).toBeCloseTo(15.4, 2);
  await page.keyboard.press('Control+0');
  await expect.poll(() => rootSize(page)).toBe(14);
  await expect(prompt(page)).toBeFocused();
  await expect(prompt(page)).toHaveValue('Draft +=-0');
  expect(await node!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
});

test('layout preferences clamp text scaling and restore the saved size after reload', async ({ page }) => {
  await open(page);
  await prompt(page).focus();
  for (let step = 0; step < 9; step++) await page.keyboard.press('Control+=');
  await expect.poll(() => rootSize(page)).toBeCloseTo(22.4, 2);
  expect(Number(await storedScale(page))).toBe(1.6);
  await page.reload();
  await expect(prompt(page)).toBeEnabled();
  await expect.poll(() => rootSize(page)).toBeCloseTo(22.4, 2);
  for (let step = 0; step < 12; step++) await page.keyboard.press('Meta+-');
  await expect.poll(() => rootSize(page)).toBeCloseTo(11.2, 2);
  expect(Number(await storedScale(page))).toBe(.8);
  await page.keyboard.press('Meta+0');
  await expect.poll(() => rootSize(page)).toBe(14);
});

test('layout preferences offer text size controls in Settings without replacing the page', async ({ page }) => {
  await open(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'General', exact: true }).click();
  const row = settings.locator('.setting-row').filter({ hasText: 'Interface size' });
  await expect(row).toBeVisible();
  const node = await row.elementHandle();
  await expect(row.getByText('100%', { exact: true })).toBeVisible();
  await settings.getByRole('button', { name: 'Increase interface size', exact: true }).click();
  await expect(row.getByText('110%', { exact: true })).toBeVisible();
  await expect.poll(() => rootSize(page)).toBeCloseTo(15.4, 2);
  await settings.getByRole('button', { name: 'Decrease interface size', exact: true }).click();
  await expect(row.getByText('100%', { exact: true })).toBeVisible();
  await settings.getByRole('button', { name: 'Increase interface size', exact: true }).click();
  await settings.getByRole('button', { name: 'Reset interface size', exact: true }).click();
  await expect(row.getByText('100%', { exact: true })).toBeVisible();
  expect(await node!.evaluate(node => node.isConnected)).toBe(true);
  await page.keyboard.press('Meta+=');
  await expect(row.getByText('110%', { exact: true })).toBeVisible();
});

test('layout preferences leave an open model menu and its search focus stable when text grows', async ({ page }) => {
  await open(page);
  await prompt(page).fill('Do not lose this draft.');
  await page.getByRole('button', { name: /^Model: / }).click();
  const menu = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  const search = menu.locator('.model-menu-search input');
  await search.fill('Claude');
  const menuNode = await menu.elementHandle();
  const promptNode = await prompt(page).elementHandle();
  const before = await search.evaluate(node => parseFloat(getComputedStyle(node).fontSize));
  await page.keyboard.press('Meta+=');
  await expect.poll(() => search.evaluate(node => parseFloat(getComputedStyle(node).fontSize))).toBeCloseTo(before * 1.1, 2);
  await expect(menu).toBeVisible();
  await expect(search).toBeFocused();
  await expect(search).toHaveValue('Claude');
  await expect(prompt(page)).toHaveValue('Do not lose this draft.');
  expect(await menuNode!.evaluate(node => node.isConnected)).toBe(true);
  expect(await promptNode!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
  const bounds = await menu.boundingBox();
  expect(bounds).not.toBeNull();
  expect(bounds!.x).toBeGreaterThanOrEqual(0);
  expect(bounds!.y).toBeGreaterThanOrEqual(0);
  expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(1440);
  expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(940);
});

test('layout preferences ignore corrupt stored dimensions and still accept new choices', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.sidebarWidth', 'not-a-width');
    localStorage.setItem('pandacode.uiScale', 'not-a-scale');
  });
  await open(page);
  await expect.poll(() => rootSize(page)).toBe(14);
  expect(await sidebarWidth(page)).toBeGreaterThanOrEqual(190);
  expect(await sidebarWidth(page)).toBeLessThanOrEqual(440);
  await separator(page).focus();
  await page.keyboard.press('Home');
  await expect.poll(() => sidebarWidth(page)).toBe(190);
  expect(Number(await storedWidth(page))).toBe(190);
  await page.keyboard.press('Meta+=');
  await expect.poll(() => rootSize(page)).toBeCloseTo(15.4, 2);
  expect(Number(await storedScale(page))).toBe(1.1);
});

test('layout preferences resize focused terminal text without restarting the PTY or sending shortcut input', async ({ page }) => {
  await recordTerminalCalls(page);
  await open(page);
  await prompt(page).fill('Keep the agent draft while resizing terminal text.');
  await page.getByRole('button', { name: 'Toggle terminal', exact: true }).click();
  const screen = page.locator('#terminal-host .xterm-screen');
  const row = screen.locator('.xterm-rows > div').first();
  const input = page.locator('#terminal-host .xterm-helper-textarea');
  await expect(screen).toBeVisible();
  await expect(input).toBeFocused();
  await expect(row).toBeVisible();
  const node = await screen.elementHandle();
  const before = await row.evaluate(node => ({
    height: node.getBoundingClientRect().height,
    fontSize: parseFloat(getComputedStyle(node).fontSize),
  }));
  expect(before.fontSize).toBe(12);
  const initialColumns = await page.evaluate(() => (window as any).__layoutTerminalCalls.find((call: any) => call.command === 'start_terminal').args.cols);
  await page.keyboard.press('Control+=');
  await page.keyboard.press('Meta+=');
  await expect.poll(() => rootSize(page)).toBeCloseTo(16.8, 2);
  expect(Number(await storedScale(page))).toBe(1.2);
  await expect.poll(() => row.evaluate(node => parseFloat(getComputedStyle(node).fontSize))).toBeCloseTo(14.4, 2);
  await expect.poll(() => row.evaluate(node => node.getBoundingClientRect().height)).toBeGreaterThan(before.height);
  await expect.poll(() => page.evaluate(() => (window as any).__layoutTerminalCalls.filter((call: any) => call.command === 'resize_terminal').at(-1)?.args.cols)).toBeLessThan(initialColumns);
  const calls = await page.evaluate(() => (window as any).__layoutTerminalCalls);
  expect(calls.filter((call: any) => call.command === 'start_terminal')).toHaveLength(1);
  expect(calls.filter((call: any) => call.command === 'close_terminal' || call.command === 'write_terminal')).toEqual([]);
  expect(await node!.evaluate(node => node === document.querySelector('#terminal-host .xterm-screen'))).toBe(true);
  await expect(input).toBeFocused();
  await expect(prompt(page)).toHaveValue('Keep the agent draft while resizing terminal text.');
  await page.keyboard.type('+-0');
  await expect.poll(() => page.evaluate(() => (window as any).__layoutTerminalCalls.filter((call: any) => call.command === 'write_terminal').map((call: any) => call.args.data).join(''))).toBe('+-0');
  await expect.poll(() => rootSize(page)).toBeCloseTo(16.8, 2);
});

test('layout preferences keep controls readable at 160 percent in wide and narrow windows', async ({ page }, testInfo) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.uiScale', '1.6');
    localStorage.setItem('pandacode.sidebarWidth', '190');
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /name:\s*["']orbit["']/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, 'name: "A project with a deliberately long name for narrow windows"') });
  });
  await open(page);
  for (const width of [1440, 760]) {
    await page.setViewportSize({ width, height: 940 });
    const inspector = page.getByRole('complementary', { name: 'Project inspector', exact: true });
    // The narrow-window media callback closes the inspector asynchronously in WebKit.
    if (width <= 920) await expect(inspector).toBeHidden();
    if (!await inspector.isVisible()) await page.getByRole('button', { name: 'Toggle inspector', exact: true }).click();
    await expect(inspector).toBeVisible();
    await expect.poll(() => rootSize(page)).toBeCloseTo(22.4, 2);
    await expect.poll(() => sidebarWidth(page)).toBe(190);
    const actions = await page.locator('#action-dock').boundingBox();
    const header = await page.locator('.workspace-header').boundingBox();
    expect(actions).not.toBeNull();
    expect(header).not.toBeNull();
    // The project name no longer shows at the top; the dock floats below the header or sits in its row.
    await expect(page.locator('.breadcrumb')).toBeHidden();
    expect(actions!.x + actions!.width).toBeLessThanOrEqual(header!.x + header!.width + .5);
    expect(actions!.x + actions!.width).toBeLessThanOrEqual(width + .5);
    const projectLabel = page.locator('.breadcrumb > button');
    await expect(projectLabel).toHaveCSS('overflow', 'hidden');
    await expect(projectLabel).toHaveCSS('text-overflow', 'ellipsis');

    const inspectorBounds = (await inspector.boundingBox())!;
    for (const button of await inspector.locator('.inspector-strip button:visible').all()) {
      const bounds = (await button.boundingBox())!;
      expect(bounds.x).toBeGreaterThanOrEqual(inspectorBounds.x - .5);
      expect(bounds.x + bounds.width).toBeLessThanOrEqual(inspectorBounds.x + inspectorBounds.width + .5);
      expect(await button.evaluate(node => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
    }
    for (const button of await page.locator('.sidebar-actions button').all()) {
      await expect(button.locator('kbd')).toBeHidden();
      const bounds = (await button.boundingBox())!;
      const label = (await button.locator(':scope > span').boundingBox())!;
      expect(label.x).toBeGreaterThanOrEqual(bounds.x);
      expect(label.x + label.width).toBeLessThanOrEqual(bounds.x + bounds.width + .5);
      expect(await button.evaluate(node => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
    }

    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const settings = page.getByRole('region', { name: 'Settings', exact: true });
    await settings.getByRole('tab', { name: 'General', exact: true }).click();
    const controls = settings.getByRole('group', { name: 'Interface size', exact: true });
    await controls.scrollIntoViewIfNeeded();
    await expect(controls.getByRole('button', { name: 'Increase interface size', exact: true })).toBeDisabled();
    const items = await controls.locator(':scope > *').all();
    const bounds = await Promise.all(items.map(item => item.boundingBox()));
    const centers = bounds.map(rect => rect!.y + rect!.height / 2);
    expect(Math.max(...centers) - Math.min(...centers)).toBeLessThan(2);
    for (let index = 1; index < bounds.length; index++) {
      expect(bounds[index]!.x).toBeGreaterThanOrEqual(bounds[index - 1]!.x + bounds[index - 1]!.width);
    }
    const dialogBounds = (await settings.getByRole('tabpanel', { name: 'General', exact: true }).boundingBox())!;
    const controlBounds = (await controls.boundingBox())!;
    expect(controlBounds.x).toBeGreaterThanOrEqual(dialogBounds.x);
    expect(controlBounds.x + controlBounds.width).toBeLessThanOrEqual(dialogBounds.x + dialogBounds.width);
    await page.screenshot({ path: testInfo.outputPath(`geometry-${width}.png`), animations: 'disabled' });
    await settings.getByRole('button', { name: 'Back to the workspace', exact: true }).click();
    await expect(settings).toBeHidden();
  }
  // A wide sidebar can leave only 330px for the conversation at this viewport.
  await separator(page).focus();
  await page.keyboard.press('End');
  await expect.poll(() => sidebarWidth(page)).toBe(430);
  await expect(page.locator('.brand #view-menu')).toBeVisible();
  await expect(page.locator('.header-leading #view-menu')).toHaveCount(0);
  const compactActions = (await page.locator('#action-dock').boundingBox())!;
  const compactHeader = (await page.locator('.workspace-header').boundingBox())!;
  expect(compactActions.x).toBeGreaterThanOrEqual(compactHeader.x);
  expect(compactActions.x + compactActions.width).toBeLessThanOrEqual(760);
  await page.screenshot({ path: testInfo.outputPath('geometry-760-wide-sidebar.png'), animations: 'disabled' });
});

test('layout preferences collapse the sidebar, reclaim its width, and restore both saved choices', async ({ page }) => {
  await open(page);
  await dragSidebar(page, 350);
  await expect.poll(() => sidebarWidth(page)).toBe(350);
  const chosenWidth = await storedWidth(page);
  const mainBefore = (await page.locator('.main-pane').boundingBox())!;
  const toggle = page.locator('#sidebar-toggle');
  await expect(toggle).toHaveAccessibleName('Hide sidebar');
  await expect(page.locator('.brand>#sidebar-toggle')).toBeVisible();
  const expandedToggle = (await toggle.boundingBox())!;
  expect(expandedToggle.x).toBeLessThan(mainBefore.x);
  await expect(toggle).toHaveAttribute('aria-controls', 'workspace-sidebar');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  const toggleNode = await toggle.elementHandle();
  await toggle.focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect(separator(page)).toBeHidden();
  await expect(toggle).toHaveAccessibleName('Show sidebar');
  await expect(page.locator('.header-leading>#sidebar-toggle')).toBeVisible();
  await expect(toggle).toBeFocused();
  expect(await toggleNode!.evaluate(node => node === document.querySelector('#sidebar-toggle'))).toBe(true);
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  await expect.poll(async () => (await page.locator('.main-pane').boundingBox())!.width).toBeCloseTo(mainBefore.width + 350, 0); // the collapsed pane runs full-bleed to the left edge
  expect(await page.evaluate(() => localStorage.getItem('pandacode.sidebarCollapsed'))).toBe('true');
  expect(await storedWidth(page)).toBe(chosenWidth);
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect(toggle).toHaveAccessibleName('Show sidebar');
  await toggle.click();
  await expect(page.locator('.sidebar')).toBeVisible();
  await expect(page.locator('.brand>#sidebar-toggle')).toBeVisible();
  await expect.poll(() => sidebarWidth(page)).toBe(350);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.sidebarCollapsed'))).toBe('false');
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await expect(toggle).toHaveAccessibleName('Hide sidebar');
  await expect.poll(() => sidebarWidth(page)).toBe(350);
});

test('layout preferences sidebar shortcuts survive board roundtrips and hide the compact rail', async ({ page }) => {
  await open(page);
  await prompt(page).fill('Keep this draft while changing the sidebar view.');
  await page.keyboard.press('Meta+b');
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect(prompt(page)).toBeFocused();
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  await expect(page.locator('#sidebar-toggle')).toBeHidden();
  await page.keyboard.press('Control+b');
  expect(await page.evaluate(() => localStorage.getItem('pandacode.sidebarCollapsed'))).toBe('true');
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Conversation', exact: true }).click();
  await expect(page.locator('#sidebar-toggle')).toHaveAccessibleName('Show sidebar');
  await expect(page.locator('.sidebar')).toBeHidden();
  await page.keyboard.press('Control+b');
  await expect(page.locator('.sidebar')).toBeVisible();
  await expect(page.getByRole('complementary', { name: 'Project inspector', exact: true })).toBeVisible();
  await page.keyboard.press('Control+Shift+b');
  await expect(page.getByRole('complementary', { name: 'Project inspector', exact: true })).toBeHidden();
  await page.keyboard.press('Control+Shift+b');
  await expect(page.getByRole('complementary', { name: 'Project inspector', exact: true })).toBeVisible();
  await expect(page.locator('.sidebar')).toBeVisible();
  await page.setViewportSize({ width: 620, height: 940 });
  await expect.poll(() => sidebarWidth(page)).toBe(58);
  const mainBefore = (await page.locator('.main-pane').boundingBox())!;
  await page.getByRole('button', { name: 'Hide sidebar', exact: true }).click();
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect.poll(async () => (await page.locator('.main-pane').boundingBox())!.width).toBeCloseTo(mainBefore.width + 58, 0);
  await page.getByRole('button', { name: 'Show sidebar', exact: true }).click();
  await expect.poll(() => sidebarWidth(page)).toBe(58);
  await expect(prompt(page)).toHaveValue('Keep this draft while changing the sidebar view.');
});

test('layout preferences collapse the sidebar without replacing the draft or live terminal session', async ({ page }) => {
  await recordTerminalCalls(page);
  await open(page);
  await prompt(page).fill('Keep my composer and terminal while toggling the sidebar.');
  await page.getByRole('button', { name: 'Toggle terminal', exact: true }).click();
  const terminal = page.locator('#terminal-host .xterm-screen');
  const terminalInput = page.locator('#terminal-host .xterm-helper-textarea');
  await expect(terminal).toBeVisible();
  await expect(terminalInput).toBeFocused();
  const terminalNode = await terminal.elementHandle();
  const promptNode = await prompt(page).elementHandle();
  const transcriptNode = await page.locator('#transcript').elementHandle();
  await page.keyboard.press('Meta+b');
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect(terminalInput).toBeFocused();
  await page.keyboard.press('Control+b');
  await expect(page.locator('.sidebar')).toBeVisible();
  await expect(terminalInput).toBeFocused();
  expect(await terminalNode!.evaluate(node => node === document.querySelector('#terminal-host .xterm-screen'))).toBe(true);
  expect(await promptNode!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
  expect(await transcriptNode!.evaluate(node => node === document.querySelector('#transcript'))).toBe(true);
  await expect(prompt(page)).toHaveValue('Keep my composer and terminal while toggling the sidebar.');
  const calls = await page.evaluate(() => (window as any).__layoutTerminalCalls);
  expect(calls.filter((call: any) => call.command === 'start_terminal')).toHaveLength(1);
  expect(calls.filter((call: any) => call.command === 'close_terminal' || call.command === 'write_terminal')).toEqual([]);
});

test('layout preferences reserve Mac window controls when the sidebar is collapsed at 160 percent', async ({ page }, testInfo) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.sidebarCollapsed', 'true');
    localStorage.setItem('pandacode.uiScale', '1.6');
  });
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-platform', 'macos');
  for (const width of [1440, 620]) {
    await page.setViewportSize({ width, height: 940 });
    const toggle = page.getByRole('button', { name: 'Show sidebar', exact: true });
    await expect(toggle).toBeVisible();
    await expect(page.locator('.sidebar')).toBeHidden();
    await expect.poll(() => rootSize(page)).toBeCloseTo(22.4, 2);
    const header = (await page.locator('.workspace-header').boundingBox())!;
    const bounds = (await toggle.boundingBox())!;
    const actions = (await page.locator('#action-dock').boundingBox())!;
    expect(bounds.x - header.x).toBeGreaterThanOrEqual(104);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(actions.x);
    expect(actions.x + actions.width).toBeLessThanOrEqual(width);
    await page.screenshot({ path: testInfo.outputPath(`collapsed-macos-${width}.png`), animations: 'disabled' });
  }
});

test('layout preferences keep the left sidebar button clear of Mac controls and narrow branding', async ({ page }, testInfo) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.uiScale', '1.6'));
  await open(page);
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-platform', 'macos');
  const toggle = page.locator('#sidebar-toggle');
  const original = await toggle.elementHandle();
  for (const width of [190, 235, 440]) {
    await dragSidebar(page, width);
    await expect.poll(() => sidebarWidth(page)).toBe(width);
    const button = (await toggle.boundingBox())!;
    const sidebar = (await page.locator('.sidebar').boundingBox())!;
    expect(button.x - sidebar.x).toBeGreaterThanOrEqual(104);
    // The narrowest sidebar keeps its panda; wider sidebars show the whole wordmark.
    const name = page.locator('.brand-name .desktop-brand-word');
    if (width === 190) await expect(name).toBeHidden();
    else {
      await expect(name).toBeVisible();
      const brand = (await name.boundingBox())!;
      expect(button.x + button.width).toBeLessThanOrEqual(brand.x);
      expect(brand.x + brand.width).toBeLessThanOrEqual(sidebar.x + sidebar.width);
    }
    if (await name.isVisible()) expect(await name.evaluate(node => node.scrollWidth <= node.clientWidth)).toBe(true);
  }
  await toggle.focus();
  await page.keyboard.press('Enter');
  await expect(toggle).toHaveAccessibleName('Show sidebar');
  await expect(toggle).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('.brand>#sidebar-toggle')).toBeVisible();
  await expect(toggle).toBeFocused();
  expect(await original!.evaluate(node => node === document.querySelector('#sidebar-toggle'))).toBe(true);
  await page.screenshot({ path: testInfo.outputPath('sidebar-toggle-left-macos.png'), animations: 'disabled' });
});

test('layout preferences constrain a saved wide sidebar when browser styles first load', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 940 });
  await page.addInitScript(() => localStorage.setItem('pandacode.sidebarWidth', '440'));
  await open(page);
  await expect.poll(() => sidebarWidth(page)).toBe(440);
  await page.getByRole('button', { name: 'Open browser', exact: true }).click();
  await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
  const inspectorRight = () => page.locator('#inspector').evaluate(node => node.getBoundingClientRect().right + parseFloat(getComputedStyle(node).marginRight));
  await expect.poll(inspectorRight).toBeCloseTo(1100, 0);
  expect(await sidebarWidth(page)).toBeLessThan(440);
  expect(await storedWidth(page)).toBe('440');
  await openInspectorTab(page, 'tab-files');
  await page.locator('#inspector [data-action="tab-files"]').click();
  await expect.poll(() => sidebarWidth(page)).toBe(440);
});

test('layout preferences resize the right sidebar live and retain its width across tabs, tasks, and reload', async ({ page }) => {
  await open(page);
  await openInspector(page);
  await prompt(page).fill('Keep this draft while I resize the right sidebar.');
  const promptNode = await prompt(page).elementHandle();
  const transcriptNode = await page.locator('#transcript').elementHandle();
  const initial = await inspectorWidth(page);
  const handle = (await inspectorSeparator(page).boundingBox())!;
  const panel = (await page.locator('#inspector').boundingBox())!;
  expect(Math.abs(handle.x + handle.width / 2 - panel.x)).toBeLessThan(8);
  await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await page.mouse.down();
  await page.mouse.move(handle.x + handle.width / 2 - 60, handle.y + handle.height / 2, { steps: 5 });
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(initial + 60, 0);
  await page.mouse.move(handle.x + handle.width / 2 - 100, handle.y + handle.height / 2, { steps: 5 });
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(initial + 100, 0);
  await page.mouse.up();
  await expect(prompt(page)).toHaveValue('Keep this draft while I resize the right sidebar.');
  expect(await promptNode!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
  expect(await transcriptNode!.evaluate(node => node === document.querySelector('#transcript'))).toBe(true);
  const chosen = await inspectorWidth(page);
  expect(Number(await storedInspectorWidth(page))).toBeCloseTo(chosen, 0);

  for (const tab of ['tab-files', 'browser', 'tab-changes']) {
    await openInspectorTab(page, tab);
    await page.locator(`#inspector [data-action="${tab}"]`).click();
    if (tab === 'browser') await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
    await expect.poll(() => inspectorWidth(page)).toBeCloseTo(chosen, 0);
  }
  await page.locator('#inspector-toggle').click();
  await expect(inspectorSeparator(page)).toBeHidden();
  await openInspector(page);
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(chosen, 0);
  for (const id of ['session-2', 'session-1']) {
    await page.locator(`.task-item[data-id="${id}"]`).click();
    await expect(prompt(page)).toHaveAttribute('data-session-id', id);
    await expect(prompt(page)).toBeEnabled();
    await openInspector(page);
    await expect.poll(() => inspectorWidth(page)).toBeCloseTo(chosen, 0);
  }
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await openInspector(page);
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(chosen, 0);
});

test('layout preferences right sidebar keyboard limits and reset preserve the wider browser default', async ({ page }) => {
  await open(page);
  await openInspector(page);
  const initial = await inspectorWidth(page);
  await expect(inspectorSeparator(page)).toHaveAttribute('aria-orientation', 'vertical');
  await inspectorSeparator(page).focus();
  await page.keyboard.press('ArrowLeft');
  const oneStep = await inspectorWidth(page);
  expect(oneStep).toBeGreaterThan(initial);
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(initial, 0);
  await page.keyboard.press('Shift+ArrowLeft');
  expect(await inspectorWidth(page) - initial).toBeGreaterThan(oneStep - initial);
  await page.keyboard.press('Home');
  await expect.poll(() => inspectorWidth(page)).toBe(270);
  await expect(inspectorSeparator(page)).toHaveAttribute('aria-valuemin', '270');
  await expect(inspectorSeparator(page)).toHaveAttribute('aria-valuenow', '270');
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => inspectorWidth(page)).toBe(270);
  const maximum = Number(await inspectorSeparator(page).getAttribute('aria-valuemax'));
  expect(maximum).toBeGreaterThan(initial);
  await page.keyboard.press('End');
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(maximum, 0);
  await expect(inspectorSeparator(page)).toHaveAttribute('aria-valuenow', String(maximum));
  await page.keyboard.press('ArrowLeft');
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(maximum, 0);
  await inspectorSeparator(page).dblclick();
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(initial, 0);
  expect(await storedInspectorWidth(page)).toBeNull();

  await page.locator('#browser-toggle').click();
  await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
  const browserDefault = await inspectorWidth(page);
  expect(browserDefault).toBeGreaterThan(initial);
  await inspectorSeparator(page).focus();
  await page.keyboard.press('Home');
  await expect.poll(() => inspectorWidth(page)).toBe(270);
  expect((await page.getByRole('textbox', { name: 'Browser URL', exact: true }).boundingBox())!.width).toBeGreaterThan(140);
  expect(await page.locator('#inspector').evaluate(node => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
  await dragInspector(page, 480);
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(480, 0);
  await inspectorSeparator(page).dblclick();
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(browserDefault, 0);
  expect(await storedInspectorWidth(page)).toBeNull();
});

test('layout preferences keep a resized right sidebar within collapsed, board, and narrow layouts', async ({ page }, testInfo) => {
  await open(page);
  await openInspector(page);
  await dragInspector(page, 620);
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(620, 0);
  const chosen = await storedInspectorWidth(page);
  const checkGeometry = async () => {
    await expect.poll(() => page.evaluate(() => {
      const workspace = document.querySelector<HTMLElement>('.workspace')!;
      // Panels are insets inside their tracks; their margin boxes tile the window.
      const outer = (node: Element) => { const box = node.getBoundingClientRect(), style = getComputedStyle(node); return { left: box.left - parseFloat(style.marginLeft), right: box.right + parseFloat(style.marginRight) }; };
      const main = outer(document.querySelector<HTMLElement>('.main-pane')!);
      const inspector = document.querySelector<HTMLElement>('#inspector')!;
      const panel = outer(inspector);
      const bounds = workspace.getBoundingClientRect();
      const overlay = getComputedStyle(inspector).position === 'absolute';
      return Math.max(Math.abs(panel.right - bounds.right), bounds.left - panel.left,
        workspace.scrollWidth - workspace.clientWidth, overlay ? 0 : Math.abs(main.right - panel.left));
    })).toBeLessThan(1);
    expect(await storedInspectorWidth(page)).toBe(chosen);
  };
  await page.locator('#sidebar-toggle').click();
  await expect(page.locator('.sidebar')).toBeHidden();
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(620, 0);
  await checkGeometry();
  await page.locator('#browser-toggle').click();
  await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
  await checkGeometry();
  await page.screenshot({ path: testInfo.outputPath('right-sidebar-browser-collapsed.png'), animations: 'disabled' });
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  await expect(inspectorSeparator(page)).toBeHidden();
  await page.getByRole('button', { name: 'Open browser', exact: true }).click();
  await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
  await expect(inspectorSeparator(page)).toBeVisible();
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(620, 0);
  await checkGeometry();
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Conversation', exact: true }).click();
  await page.locator('#sidebar-toggle').click();
  await expect(page.locator('.sidebar')).toBeVisible();

  for (const width of [1100, 960, 760, 620]) {
    await page.setViewportSize({ width, height: 940 });
    // Crossing the existing narrow-window breakpoint closes the inspector.
    if (width === 760) await expect(page.locator('#inspector')).toBeHidden();
    await openInspector(page);
    await checkGeometry();
    expect(await inspectorWidth(page)).toBeLessThanOrEqual(620);
  }
  await page.setViewportSize({ width: 1440, height: 940 });
  await expect.poll(() => inspectorWidth(page)).toBeCloseTo(620, 0);
  await checkGeometry();
});

for (const width of [2048, 1440, 1100, 960, 760, 620]) {
  for (const scale of [1, 1.6]) {
    test(`layout preferences fill the workspace through inspector tabs at ${width}px and ${scale * 100} percent`, async ({ page }, testInfo) => {
      await page.setViewportSize({ width, height: 940 });
      await page.addInitScript(scale => {
        localStorage.setItem('pandacode.uiScale', String(scale));
        localStorage.setItem('pandacode.sidebarWidth', '250');
      }, scale);
      await page.goto('/', { waitUntil: 'domcontentloaded' });
      await expect(prompt(page)).toBeEnabled();
      await page.evaluate(async () => {
        const { initializeNativeAppearance } = await import('/src/appearance.ts');
        initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
      });
      await expect(page.locator('html')).toHaveAttribute('data-native-platform', 'macos');

      const inspector = page.locator('#inspector');
      const checkGeometry = async () => {
        await expect.poll(() => page.evaluate(() => {
          const workspace = document.querySelector<HTMLElement>('.workspace')!;
          const main = document.querySelector<HTMLElement>('.main-pane')!;
          const sidebar = document.querySelector<HTMLElement>('.sidebar')!;
          const inspector = document.querySelector<HTMLElement>('#inspector')!;
          const bounds = workspace.getBoundingClientRect();
          // Panels are insets inside their tracks; their margin boxes tile the window.
          const outer = (node: Element) => { const box = node.getBoundingClientRect(), style = getComputedStyle(node); return { left: box.left - parseFloat(style.marginLeft), right: box.right + parseFloat(style.marginRight) }; };
          const mainBounds = outer(main);
          const sidebarBounds = sidebar.getBoundingClientRect();
          const inspectorBounds = outer(inspector);
          const overlay = getComputedStyle(inspector).position === 'absolute';
          const left = sidebar.hidden ? bounds.left : sidebarBounds.right;
          const right = inspector.hidden || overlay ? bounds.right : inspectorBounds.left;
          return Math.max(Math.abs(mainBounds.left - left), Math.abs(mainBounds.right - right),
            inspector.hidden ? 0 : Math.abs(inspectorBounds.right - bounds.right));
        })).toBeLessThan(1);
      };

      for (const collapsed of [true, false, true, false]) {
        if (collapsed !== await page.locator('.sidebar').isHidden()) await page.locator('#sidebar-toggle').click();
        if (!await inspector.isVisible()) await page.locator('#inspector-toggle').click();
        for (const tab of ['tab-changes', 'browser', 'tab-files', 'tab-changes']) {
          await openInspectorTab(page, tab);
          await inspector.locator(`[data-action="${tab}"]`).click();
          if (tab === 'browser') {
            await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
            if (collapsed) await page.screenshot({ path: testInfo.outputPath('collapsed-browser.png'), animations: 'disabled' });
          }
          await checkGeometry();
          if (!collapsed) await expect.poll(() => sidebarWidth(page)).toBe(width <= 650 ? 58 : 250);
        }
        await page.locator('#inspector-toggle').click();
        await expect(inspector).toBeHidden();
        await checkGeometry();
      }
      await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
      await page.getByRole('button', { name: 'Open browser', exact: true }).click();
      await expect(page.getByRole('textbox', { name: 'Browser URL', exact: true })).toBeVisible();
      await checkGeometry();
    });
  }
}

test('the title bar row keeps its on-screen height under interface zoom so it stays level with the window buttons', async ({ page }) => {
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  const heights = () => page.evaluate(() => ['.workspace-header', '.sidebar>.brand'].map(selector => Math.round(document.querySelector(selector)!.getBoundingClientRect().height * 10) / 10));
  // The frame gap is a native point, so the conversation panel sits 8pt inside the window's top at
  // every interface size and its header is the title bar less 8pt above and below: both rows centre
  // on the same line as the window buttons. The corner stays the card role, so it scales with the
  // cards the panels hold instead of holding a point size.
  const middles = () => page.evaluate(() => ['.workspace-header', '.sidebar>.brand'].map(selector => { const box = document.querySelector(selector)!.getBoundingClientRect(); return Math.round((box.top + box.height / 2) * 10) / 10; }));
  const frame = () => page.evaluate(() => { const style = getComputedStyle(document.querySelector('.main-pane')!); return [style.marginTop, style.borderTopLeftRadius].map(value => Math.round(parseFloat(value) * 100) / 100); });
  expect(await heights()).toEqual([39, 55]);
  expect(await middles()).toEqual([27.5, 27.5]);
  expect(await frame()).toEqual([8, 16]);
  // In the app, ⌘+ zooms the webview by --page-zoom: CSS pixels shrink by that factor, points do not.
  await page.evaluate(() => document.documentElement.style.setProperty('--page-zoom', '1.25'));
  expect((await heights()).map(value => Math.round(value * 1.25 * 10) / 10)).toEqual([39, 55]);
  expect(await middles()).toEqual([22, 22]);
  expect(await frame()).toEqual([6.4, 16]);
  await page.evaluate(() => document.documentElement.style.setProperty('--page-zoom', '1.6'));
  expect(await frame()).toEqual([5, 16]);
  await page.evaluate(() => document.documentElement.style.removeProperty('--page-zoom'));
  expect(await frame()).toEqual([8, 16]);
});

for (const wallpaper of [false, true]) {
  test(`layout preferences draw the conversation and inspector as inset panels on one frame${wallpaper ? ' over a wallpaper' : ''}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript(on => localStorage.setItem('pandacode.wallpaperPreferences', JSON.stringify({ version: 3, enabled: on, visibility: 20, blur: 0, set: 'automatic', pinned: null })), wallpaper);
    await open(page);
    await openInspector(page);
    // Geometry is read once the panel's entrance slide has finished.
    await page.locator('#inspector').evaluate(node => Promise.all(node.getAnimations().map(animation => animation.finished.catch(() => undefined))));
    const shell = () => page.evaluate(() => {
      const css = (selector: string) => getComputedStyle(document.querySelector(selector)!);
      const rect = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const main = css('.main-pane'), inspector = css('#inspector'), sidebar = css('.sidebar'), frame = css('.workspace');
      const mainBox = rect('.main-pane'), inspectorBox = rect('#inspector'), sidebarBox = rect('.sidebar');
      return {
        mainRadius: main.borderTopLeftRadius, mainBorder: main.borderTopWidth, inspectorRadius: inspector.borderTopRightRadius,
        mainTop: mainBox.top, mainBottom: innerHeight - mainBox.bottom, mainLeft: mainBox.left - sidebarBox.right, mainRight: innerWidth - mainBox.right,
        gap: inspectorBox.left - mainBox.right, inspectorTop: inspectorBox.top, inspectorRight: innerWidth - inspectorBox.right, inspectorBottom: innerHeight - inspectorBox.bottom,
        sidebar: sidebar.backgroundColor, sidebarBlur: sidebar.backdropFilter, frame: frame.backgroundColor, main: main.backgroundColor, inspector: inspector.backgroundColor,
        overflow: main.overflow,
      };
    });
    // The scene (sky or wallpaper) lands after boot; until then the main pane keeps its solid fill.
    await expect(page.locator('.workspace')).toHaveAttribute('data-scene', wallpaper ? 'wallpaper' : 'sky');
    const open_ = await shell();
    expect(open_).toMatchObject({ mainRadius: '16px', mainBorder: '0px', inspectorRadius: '16px', mainTop: 8, mainBottom: 8, mainLeft: 0, inspectorTop: 8, inspectorRight: 8, inspectorBottom: 8, overflow: 'hidden' });
    // The inspector is its own inset panel, a gap to the right of the main pane.
    expect(open_.gap).toBe(8);
    // The sidebar has no fill: it is the window frame's tone, which the panels sit on.
    expect(open_.sidebar).toBe('rgba(0, 0, 0, 0)');
    expect(open_.sidebarBlur).toBe('none');
    expect(open_.frame).not.toBe('rgba(0, 0, 0, 0)');
    expect(open_.main).not.toBe(open_.frame);
    // The thread is a window: the main pane is clear over its scene (the sky, or the wallpaper); the inspector stays solid.
    expect(open_.main).toBe('rgba(0, 0, 0, 0)');
    expect(open_.inspector).not.toBe('rgba(0, 0, 0, 0)');
    if (wallpaper) await expect(page.locator('.workspace')).toHaveAttribute('data-wallpaper');

    // Closed, the inspector fades out where it stood (out of the grid at once) and the pane takes the right inset.
    await page.locator('#inspector-toggle').click();
    await expect(page.locator('#inspector')).toBeHidden();
    await expect(page.locator('#inspector')).not.toHaveAttribute('data-leaving');
    await expect.poll(async () => (await shell()).mainRight).toBe(8);
    expect((await shell()).mainTop).toBe(8);
  });
}

test('layout preferences run the main pane full-bleed at the top left while the sidebar is hidden, clear of the traffic lights', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-platform', 'macos');
  await openInspector(page);
  await page.locator('#sidebar-toggle').click();
  await expect(page.locator('.sidebar')).toBeHidden();
  const geometry = () => page.evaluate(() => {
    const main = document.querySelector<HTMLElement>('.main-pane')!, style = getComputedStyle(main), box = main.getBoundingClientRect();
    const inspector = document.querySelector<HTMLElement>('#inspector')!.getBoundingClientRect();
    const header = document.querySelector<HTMLElement>('.workspace-header')!;
    const toggle = document.querySelector<HTMLElement>('#sidebar-toggle')!.getBoundingClientRect();
    return {
      left: box.left, top: box.top, bottom: innerHeight - box.bottom,
      radii: [style.borderTopLeftRadius, style.borderTopRightRadius, style.borderBottomRightRadius, style.borderBottomLeftRadius],
      inspectorTop: inspector.top, inspectorRight: innerWidth - inspector.right, gap: Math.round(inspector.left - box.right),
      gutter: parseFloat(getComputedStyle(header).paddingLeft), toggleLeft: toggle.left, toggleMiddle: toggle.top + toggle.height / 2,
      headerHeight: header.getBoundingClientRect().height,
    };
  });
  await expect.poll(async () => (await geometry()).top).toBe(0);
  await page.locator('#inspector').evaluate(node => Promise.all(node.getAnimations().map(animation => animation.finished.catch(() => undefined))));
  const collapsed = await geometry();
  // Fully full-bleed and square; the open inspector is a flat full-height pane past an 8px frame gutter.
  expect(collapsed).toMatchObject({ left: 0, top: 0, bottom: 0, radii: ['0px', '0px', '0px', '0px'], inspectorTop: 0, inspectorRight: 0, gap: 8, headerHeight: 55 });
  expect(await page.locator('#inspector').evaluate(node => [getComputedStyle(node).borderTopLeftRadius, Math.round((node.querySelector('.inspector-strip') as HTMLElement).getBoundingClientRect().height)])).toEqual(['0px', 55]);
  // The header keeps the traffic-light gutter, and the leading toggle sits past the lights on their centre line.
  expect(collapsed.gutter).toBeGreaterThanOrEqual(100);
  expect(collapsed.toggleLeft).toBeGreaterThanOrEqual(collapsed.gutter - 1);
  expect(collapsed.toggleMiddle).toBeCloseTo(27.5, 0);
  // Showing the sidebar again restores the inset.
  await page.locator('#sidebar-toggle').click();
  await expect(page.locator('.sidebar')).toBeVisible();
  await expect.poll(async () => (await geometry()).top).toBe(8);
  expect((await geometry()).radii).toEqual(['16px', '16px', '16px', '16px']);
});

test('layout preferences hand focus to the inspector toggle when the inspector is closed from inside it', async ({ page }) => {
  await open(page);
  await openInspector(page);
  const hide = page.locator('#inspector .inspector-hide');
  await hide.focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('#inspector-toggle')).toBeFocused();
  await expect(page.locator('#inspector')).toBeHidden();
  await expect(page.locator('#inspector-toggle')).toBeFocused();
});

/** Horizontal overflow of the page and the shell grid (0 when everything fits the window). */
const overflow = (page: Page) => page.evaluate(() => Math.max(document.documentElement.scrollWidth - document.documentElement.clientWidth, (document.querySelector('.workspace') as HTMLElement).scrollWidth - (document.querySelector('.workspace') as HTMLElement).clientWidth));
/** Thread rows whose box reaches into the floating action dock's column (it floats from 651px up). */
const rowsUnderDock = (page: Page) => page.evaluate(() => {
  const dock = document.querySelector('#action-dock')!.getBoundingClientRect();
  return [...document.querySelectorAll<HTMLElement>('#transcript > *')].filter(row => {
    const box = row.getBoundingClientRect();
    return box.width > 0 && box.height > 0 && !['absolute', 'fixed'].includes(getComputedStyle(row).position) && box.right > dock.left;
  }).map(row => row.className);
});

test('layout preferences never overflow the window or slide thread rows under the floating dock at narrow widths', async ({ page }) => {
  await open(page);
  await openInspector(page);
  // A docked inspector narrows the thread: rows keep clear of the dock's lane.
  for (const width of [1440, 1100, 1000]) {
    await page.setViewportSize({ width, height: 800 });
    await expect(page.locator('#inspector')).toBeVisible();
    await expect.poll(() => overflow(page)).toBe(0);
    await expect.poll(() => rowsUnderDock(page)).toEqual([]);
  }
  // The browser view stays docked down to the shell's 920px overlay breakpoint, so it never covers the composer.
  await openInspectorTab(page, 'Browser');
  await page.getByRole('tab', { name: 'Browser', exact: true }).click();
  await expect(page.locator('.workspace')).toHaveClass(/browser-open/);
  await expect(page.locator('#inspector')).toHaveCSS('position', 'relative');
  await expect.poll(() => overflow(page)).toBe(0);
  const composer = (await page.locator('#composer').boundingBox())!, inspector = (await page.locator('#inspector').boundingBox())!;
  expect(composer.x + composer.width).toBeLessThanOrEqual(inspector.x);
  for (const width of [920, 800, 700, 500]) {
    await page.setViewportSize({ width, height: 800 });
    await expect.poll(() => overflow(page)).toBe(0);
    if (width > 650) await expect.poll(() => rowsUnderDock(page)).toEqual([]);
  }
  // The overlay inspector of a narrow window floats inside it too.
  await page.locator('#inspector-toggle').click();
  await expect(page.locator('#inspector')).toBeVisible();
  await expect.poll(() => overflow(page)).toBe(0);
});

test('layout preferences close the thread pane so the inspector fills the main area, and bring it back', async ({ page }) => {
  await open(page);
  await openInspector(page);
  await prompt(page).fill('Draft kept while the thread is closed');
  const workspace = page.locator('.workspace'), thread = page.locator('#main-pane');
  // Hide thread sits in the dock beside the inspector toggle; Show thread in the inspector strip, only while it is closed.
  const toggle = page.getByRole('toolbar', { name: 'Workspace actions' }).getByRole('button', { name: 'Hide thread', exact: true });
  const show = page.locator('#inspector').getByRole('button', { name: 'Show thread', exact: true });
  await expect(show).toBeHidden();
  await expect(toggle).toHaveAttribute('aria-controls', 'main-pane');
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
  await expect(toggle).toHaveAttribute('aria-keyshortcuts', 'Meta+\\ Control+\\');
  await expect(toggle).toHaveAttribute('data-dock-tip', 'Hide thread (⌘ \\)');
  await expect(page.locator('#action-dock [data-action]').nth(1)).toHaveId('thread-pane-toggle');
  const sidebarBefore = await sidebarWidth(page);
  await toggle.click();
  await expect(workspace).toHaveClass(/thread-closed/);
  await expect(thread).toBeHidden();
  await expect(show).toBeVisible();
  await expect(show).toHaveAttribute('aria-controls', 'main-pane');
  await expect(show).toHaveAttribute('aria-expanded', 'false');
  await expect(show).toHaveAttribute('title', 'Show thread (⌘ \\)');
  await expect(show).toBeFocused();
  await expect(inspectorSeparator(page)).toBeHidden();
  // The inspector spans the whole main area: from the sidebar's edge to the window's, past the 8px frame gaps.
  const fills = async () => {
    const sidebar = (await page.locator('.sidebar').boundingBox())!, inspector = (await page.locator('#inspector').boundingBox())!;
    return [Math.round(inspector.x - sidebar.x - sidebar.width), Math.round(page.viewportSize()!.width - inspector.x - inspector.width)];
  };
  await expect.poll(fills).toEqual([8, 8]);
  // The sidebar keeps its width: the wide inspector never squeezes it to its minimum.
  expect(await sidebarWidth(page)).toBe(sidebarBefore);
  // Kept across launches.
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(page.locator('.task-item.selected')).toBeVisible();
  await expect(workspace).toHaveClass(/thread-closed/);
  await expect(thread).toBeHidden();
  // Show thread brings it back as it was, handing focus to the dock's toggle.
  await show.click();
  await expect(workspace).not.toHaveClass(/thread-closed/);
  await expect(thread).toBeVisible();
  await expect(show).toBeHidden();
  await expect(page.locator('#thread-pane-toggle')).toBeFocused();
  await expect(prompt(page)).toHaveValue('Draft kept while the thread is closed');
  await expect(page.locator('#inspector')).toBeVisible();
  // Hiding the inspector never leaves an empty window: the thread comes back and stays.
  await page.keyboard.press('Meta+Backslash');
  await expect(workspace).toHaveClass(/thread-closed/);
  await page.locator('#inspector .inspector-hide').click();
  await expect(page.locator('#inspector')).toBeHidden();
  await expect(workspace).not.toHaveClass(/thread-closed/);
  await expect(thread).toBeVisible();
  await page.keyboard.press('Meta+Shift+B');
  await expect(page.locator('#inspector')).toBeVisible();
  await expect(thread).toBeVisible();
  // Closing the thread while the inspector is hidden opens the inspector to fill the area.
  await page.keyboard.press('Meta+Shift+B');
  await expect(page.locator('#inspector')).toBeHidden();
  await page.keyboard.press('Meta+Backslash');
  await expect(page.locator('#inspector')).toBeVisible();
  await expect(workspace).toHaveClass(/thread-closed/);
  // A narrow window: the inspector fills the area in flow, never the floating overlay.
  await page.setViewportSize({ width: 700, height: 800 });
  await expect(page.locator('#inspector')).toBeHidden();
  await expect(thread).toBeVisible();
  await page.keyboard.press('Meta+Backslash');
  await expect(workspace).toHaveClass(/thread-closed/);
  await expect(page.locator('#inspector')).toHaveCSS('position', 'relative');
  await expect.poll(fills).toEqual([8, 8]);
  await expect.poll(() => overflow(page)).toBe(0);
});

// Far rows can skip layout even at rest. Watch a turn in the viewport through the resize instead.
test.describe('window resize in a long thread', () => {
  const rows = Array.from({ length: 80 }, (_, index) => [
    { id: 5000 + index * 2, sessionId: 'session-1', role: 'user', content: `Question ${index}`, createdAt: index },
    { id: 5001 + index * 2, sessionId: 'session-1', role: 'assistant', content: 'A reply that wraps across the column. '.repeat(30), createdAt: index },
  ]).flat();
  async function openLong(page: Page): Promise<void> {
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch(), source = await response.text();
      await route.fulfill({ response, body: source.replace(/async function invoke\(command, args\) \{/, `async function invoke(command, args) {
        if (!window.__longThread) { window.__longThread = true; messages['session-1'] = ${JSON.stringify(rows)}; id = Math.max(id, 6000); }`) });
    });
    await open(page);
    await expect(page.locator('#transcript [data-message-id="5159"]')).toBeAttached();
    await settled(page);
  }
  async function resize(page: Page, replyId: number, widths: number[], height: number): Promise<void> {
    const card = page.locator(`#transcript > .turn-card:has([data-message-id="${replyId}"])`);
    await expect(card).toBeInViewport();
    await expect(card).toHaveCSS('content-visibility', 'visible');
    // A negative attribute check alone can pass before the browser delivers the first resize event.
    const states = await card.evaluateHandle(node => {
      const seen: string[] = [];
      new MutationObserver(() => seen.push(getComputedStyle(node).contentVisibility))
        .observe(node.parentElement!, { attributes: true, attributeFilter: ['data-window-resizing'] });
      return seen;
    });
    for (const width of widths) await page.setViewportSize({ width, height });
    await expect.poll(() => states.jsonValue()).toEqual(['auto', 'visible']);
    await expect(page.locator('#transcript')).not.toHaveAttribute('data-window-resizing');
    await settled(page);
  }

  test('rows skip work only while the size changes, and a following thread stays pinned', async ({ page }) => {
    await openLong(page);
    await resize(page, 5157, [1200], 900);
    const gap = await page.locator('#transcript').evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight);
    expect(gap).toBeLessThanOrEqual(2);
    // A resize event with no size change (the sidebar's layout notification) is not a window drag.
    await page.evaluate(() => window.dispatchEvent(new Event('resize')));
    await expect(page.locator('#transcript')).not.toHaveAttribute('data-window-resizing');
  });

  test('a reader scrolled up keeps their place when the width settles', async ({ page }) => {
    await openLong(page);
    // Opening draws just the tail. Bring the middle turn into the window before placing the reader.
    await scrollTopUntil(page, '#transcript', 'Question 40');
    await settled(page);
    const row = page.locator('#transcript [data-message-id="5081"]');
    await row.evaluate(node => { const scroller = document.querySelector('#transcript')!; scroller.scrollTop += node.getBoundingClientRect().top - scroller.getBoundingClientRect().top - 120; });
    await page.locator('#transcript').dispatchEvent('wheel', { deltaY: -10 });
    await settled(page);
    const before = (await row.boundingBox())!;
    const top = (await page.locator('#transcript').boundingBox())!.y;
    expect(Math.abs(before.y - top - 120)).toBeLessThanOrEqual(2);
    await resize(page, 5081, [1300, 1100, 1000], 940);
    const after = (await row.boundingBox())!;
    expect(after.height).toBeGreaterThan(before.height);
    expect(Math.abs(after.y - before.y)).toBeLessThanOrEqual(2);
  });
});
