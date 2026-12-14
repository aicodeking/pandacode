import { expect, test } from '@playwright/test';
import { back, dialog, open, panel, prompt, settings, tab } from './helpers';

const GROUPS = ['Recommended', 'General', 'Notifications', 'Appearance', 'Voice', 'Agents', 'Local Models', 'Schedules', 'Tools', 'Git', 'Connections', 'About'];
const FIRST: Record<string,string> = { Agents: 'Harnesses', Tools: 'Add-ons', Connections: 'Cloud sandboxes' };

for (const theme of ['dark', 'light']) for (const { width, scale } of [{ width: 460, scale: 1.4 }, { width: 540, scale: 1.6 }, { width: 1100, scale: 1 }]) {
  test(`settings organization keeps full Agents tabs readable at ${width}px ${scale * 100}% ${theme}`, async ({ page }, testInfo) => {
    test.slow();
    await page.setViewportSize({ width, height: 740 });
    await page.addInitScript(({ theme, scale }) => {
      localStorage.setItem('pandacode.theme', theme);
      localStorage.setItem('pandacode.uiScale', String(scale));
    }, { theme, scale });
    await open(page);
    await settings(page);
    await tab(page, 'Agents').click();
    await tab(page, 'Providers').click();
    const track = dialog(page).getByRole('tablist', { name: 'Agents', exact: true });
    await expect(page.getByRole('region', { name: 'Claude Code accounts', exact: true })).toBeVisible();
    const rows: number[] = [];
    for (const name of ['Harnesses', 'Providers', 'Agent teams', 'Model routing']) {
      const button = track.getByRole('tab', { name, exact: true });
      const text = await button.evaluate(button => {
        const range = document.createRange(); range.selectNodeContents(button);
        const glyphs = range.getBoundingClientRect(), bounds = button.getBoundingClientRect();
        return { left: glyphs.left - bounds.left, right: bounds.right - glyphs.right, width: glyphs.width, top: bounds.top };
      });
      expect(text.width, name).toBeGreaterThan(40);
      expect(text.left, `${name} left inset`).toBeGreaterThanOrEqual(8);
      expect(text.right, `${name} right inset`).toBeGreaterThanOrEqual(8);
      rows.push(text.top);
    }
    if (width === 1100) expect(Math.max(...rows) - Math.min(...rows)).toBeLessThan(1);
    for (const reducedMotion of ['no-preference', 'reduce'] as const) {
      await page.emulateMedia({ reducedMotion });
      await tab(page, 'Providers').focus();
      for (const [key, name] of [['ArrowRight', 'Agent teams'], ['End', 'Model routing'], ['Home', 'Harnesses'], ['ArrowRight', 'Providers']]) {
        await page.keyboard.press(key);
        const selected = track.getByRole('tab', { name, exact: true });
        await expect(selected).toBeFocused();
        await expect(selected).toHaveAttribute('aria-selected', 'true');
        const bounds = await selected.boundingBox();
        expect(bounds!.x).toBeGreaterThanOrEqual(0);
        expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width);
        await expect.poll(() => track.evaluate(track => {
          const selected = track.querySelector('[aria-selected="true"]')!.getBoundingClientRect();
          const thumb = track.querySelector('.segment-thumb')!.getBoundingClientRect();
          return Math.max(Math.abs(selected.x - thumb.x), Math.abs(selected.y - thumb.y), Math.abs(selected.width - thumb.width));
        })).toBeLessThan(1.1);
      }
    }
    await page.screenshot({ path: testInfo.outputPath('agents-providers.png') });
    expect(await page.locator('.settings-content').evaluate(node => node.scrollWidth - node.clientWidth)).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => document.scrollingElement!.scrollLeft)).toBe(0);
  });
}

for (const theme of ['dark', 'light']) test(`settings organization separates the account hint from its inner card at 140% ${theme}`, async ({ page }, testInfo) => {
  await page.setViewportSize({ width: 1100, height: 740 });
  await page.addInitScript(theme => {
    localStorage.setItem('pandacode.theme', theme);
    localStorage.setItem('pandacode.uiScale', '1.4');
  }, theme);
  await open(page);
  await settings(page);
  await tab(page, 'Agents').click();
  await tab(page, 'Providers').click();
  const pool = page.getByRole('region', { name: 'Claude Code accounts', exact: true });
  await expect(pool.locator('.account-pool-hint')).toBeVisible();
  const gap = await pool.evaluate(pool => {
    const hint = pool.querySelector('.account-pool-hint')!.getBoundingClientRect();
    const inner = getComputedStyle(pool, '::before'), style = getComputedStyle(pool);
    // Absolute grid children use their grid area as the containing block.
    const gridOffset = inner.gridRowStart === 'auto' ? 0 : parseFloat(style.borderTopWidth) + parseFloat(style.paddingTop)
      + style.gridTemplateRows.split(' ').slice(0, Number(inner.gridRowStart) - 1).reduce((sum, size) => sum + parseFloat(size), 0);
    return pool.getBoundingClientRect().top + gridOffset + parseFloat(inner.top) - hint.bottom;
  });
  await page.screenshot({ path: testInfo.outputPath('account-heading.png') });
  expect(gap).toBeGreaterThanOrEqual(8);
});

test('settings organization keeps long default model names clear of labels', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.defaultProvider', 'claude');
    localStorage.setItem('pandacode.defaultModel.claude', 'custom-provider/model-' + 'x'.repeat(160));
  });
  await open(page);
  await settings(page);
  await tab(page, 'Agents').click();
  const model = page.getByRole('button', { name: 'Default model for new tasks', exact: true });
  for (const width of [1440, 900]) {
    await page.setViewportSize({ width, height: 940 });
    const label = (await model.locator('..').locator('strong').boundingBox())!;
    const button = (await model.boundingBox())!;
    expect(label.width).toBeGreaterThan(60);
    expect(label.x + label.width + 8).toBeLessThanOrEqual(button.x);
    expect(button.x + button.width).toBeLessThanOrEqual(width);
  }
});

const startNativeAppearance = (page: Parameters<typeof open>[0]) => page.evaluate(async () => {
  const [{ initializeNativeAppearance }, { call }] = await Promise.all([import('/src/appearance.ts'), import('/src/bridge.ts')]);
  initializeNativeAppearance(preferences => call('configure_window_appearance', preferences));
});

test('Window glass is off by default, persists, and re-applies the native window material at once', async ({ page }) => {
  // The switch is a macOS window material: report a Mac however the suite runs.
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  // The preview never configures a native window: start the real sync, forwarding to configure_window_appearance.
  await startNativeAppearance(page);
  const sent = () => page.evaluate(() => ((window as any).__windowAppearance ?? []).map((args: { translucent?: boolean }) => args.translucent));
  await expect.poll(sent, 'the solid window is the default').toEqual([false]);
  await settings(page);
  await tab(page, 'Appearance').click();
  const glass = panel(page, 'Appearance').getByRole('checkbox', { name: 'Window glass', exact: true });
  await expect(glass).not.toBeChecked();
  await expect(panel(page, 'Appearance').getByText(/^A solid window draws faster\. Turn on for the translucent macOS glass window/)).toBeAttached();
  await glass.check();
  await expect.poll(sent, 'turning it on sends translucent at once').toEqual([false, true]);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass'))).toBe('on');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'liquidGlass');
  // It survives a reload.
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  await settings(page);
  await tab(page, 'Appearance').click();
  await expect(glass).toBeChecked();
  await startNativeAppearance(page);
  await expect.poll(sent).toEqual([true]);
  await glass.uncheck();
  await expect.poll(sent, 'turning it off sends the solid window').toEqual([true, false]);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass')), 'off is stored, never mistaken for an undecided install').toBe('off');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
});

test('an undecided Window glass adopts the native first-launch decision and later sends explicit choices', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  // Native macOS leaves the key unset and lets Rust's seeded marker decide (here: an upgrade, glass on).
  await page.evaluate(async () => {
    localStorage.removeItem('pandacode.windowGlass');
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    const calls: string[] = (window as any).__glassCalls = [];
    initializeNativeAppearance(async preferences => {
      calls.push('translucent' in preferences ? String(preferences.translucent) : 'omitted');
      const glass = preferences.translucent ?? true;
      return { platform: 'macos', material: glass ? 'liquidGlass' : 'solid', windowGlass: glass };
    });
  });
  const sent = () => page.evaluate(() => (window as any).__glassCalls as string[]);
  await expect.poll(sent).toEqual(['omitted']);
  await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.windowGlass')), 'Rust’s decision is mirrored').toBe('on');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'liquidGlass');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const glass = appearance.getByRole('checkbox', { name: 'Window glass', exact: true });
  await expect(glass).toBeChecked();
  await expect(appearance.locator('#window-glass-note')).toBeHidden();
  await expect(appearance.locator('#window-glass-note')).not.toHaveText('Takes effect after relaunch.');
  expect(await sent(), 'adopting the reply makes no second native call').toEqual(['omitted']);
  await glass.uncheck();
  await expect.poll(sent, 'turning it off sends an explicit false').toEqual(['omitted', 'false']);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass'))).toBe('off');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
});

test('Window glass disables and notes override while Solid surfaces is enabled', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  await startNativeAppearance(page);
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const glass = appearance.getByRole('checkbox', { name: 'Window glass', exact: true });
  const solid = appearance.getByRole('checkbox', { name: 'Solid surfaces', exact: true });
  const note = appearance.locator('#window-glass-note');
  await expect(glass).toBeEnabled();
  await expect(note).toBeHidden();
  await expect(appearance.getByText(/takes effect after relaunch/)).toBeAttached();

  await solid.check();
  await expect(glass).toBeDisabled();
  await expect(note).toBeVisible();
  await expect(note).toHaveText('Overridden by Solid surfaces.');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');

  await solid.uncheck();
  await expect(glass).toBeEnabled();
  await expect(note).toBeHidden();

  // External Solid surfaces toggles (such as the app menu) keep the Window glass row in sync too.
  await page.evaluate(async () => { (await import('/src/solid-surfaces.ts')).setSolidSurfacesEnabled(true); });
  await expect(solid).toBeChecked();
  await expect(glass).toBeDisabled();
  await expect(note).toBeVisible();
});

for (const reply of ['liquidGlass', 'solid'] as const) test(`unchecking Solid surfaces with Window glass on waits for the native reply (${reply}) before any relaunch note`, async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true });
    localStorage.setItem('pandacode.windowGlass', 'on');
  });
  await open(page);
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    const w = window as any;
    w.__hold = false;
    w.__held = [];
    initializeNativeAppearance(prefs => {
      if (prefs.reducedTransparency) return Promise.resolve({ platform: 'macos', material: 'solid' });
      if (!w.__hold) return Promise.resolve({ platform: 'macos', material: 'liquidGlass' });
      return new Promise(resolve => w.__held.push(resolve));
    });
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'liquidGlass');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const solid = appearance.getByRole('checkbox', { name: 'Solid surfaces', exact: true });
  const note = appearance.locator('#window-glass-note');
  await solid.check();
  await expect(note).toHaveText('Overridden by Solid surfaces.');
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');

  // Record every text the note shows from here on, so a one-frame flash is caught too.
  await page.evaluate(() => {
    const w = window as any;
    const el = document.getElementById('window-glass-note')!;
    w.__noteTexts = [];
    new MutationObserver(records => {
      for (const record of records) for (const node of record.addedNodes) w.__noteTexts.push(node.textContent);
    }).observe(el, { childList: true, characterData: true, subtree: true });
    w.__hold = true;
  });
  await solid.uncheck();
  await expect.poll(() => page.evaluate(() => (window as any).__held.length), 'the native call is in flight').toBe(1);
  await expect(note).toBeHidden();
  const relaunchTexts = async () => (await page.evaluate((): string[] => (window as any).__noteTexts))
    .filter(text => text === 'Takes effect after relaunch.').length;
  expect(await relaunchTexts(), 'no relaunch note while the reply is pending').toBe(0);
  await page.evaluate(material => (window as any).__held[0]({ platform: 'macos', material }), reply);
  await expect(page.locator('html')).toHaveAttribute('data-native-material', reply);
  if (reply === 'liquidGlass') {
    await expect(note).toBeHidden();
    expect(await relaunchTexts(), 'restored glass never shows the relaunch note').toBe(0);
  } else {
    await expect(note).toHaveText('Takes effect after relaunch.');
    // Focus (and theme) refreshes re-sync the native style but never hide the existing note, even mid-flight.
    await page.evaluate(() => {
      const w = window as any;
      const el = document.getElementById('window-glass-note')!;
      w.__blinks = 0;
      new MutationObserver(() => { if (el.hidden || el.textContent !== 'Takes effect after relaunch.') w.__blinks += 1; })
        .observe(el, { attributes: true, childList: true, characterData: true, subtree: true });
      window.dispatchEvent(new Event('focus'));
    });
    await expect.poll(() => page.evaluate(() => (window as any).__held.length), 'the focus refresh is in flight').toBe(2);
    await expect(note).toBeVisible();
    await page.evaluate(() => (window as any).__held[1]({ platform: 'macos', material: 'solid' }));
    await expect(note).toHaveText('Takes effect after relaunch.');
    expect(await page.evaluate(() => (window as any).__blinks), 'the relaunch note never blinks on focus').toBe(0);
  }
});

test('Window glass does not promise a relaunch when the native call fails', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => { throw new Error('configure_window_appearance failed'); });
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const note = appearance.locator('#window-glass-note');
  await appearance.getByRole('checkbox', { name: 'Window glass', exact: true }).check();
  await expect(note).toHaveText('Window glass is unavailable in this session.');
  await expect(note).not.toHaveText('Takes effect after relaunch.');
});

test('Window glass note updates live when the native call fails on an already-solid window', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  // A solid launch whose first native call succeeds; later calls reject without changing the attribute.
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    let calls = 0;
    initializeNativeAppearance(async () => {
      calls += 1;
      if (calls > 1) throw new Error('configure_window_appearance failed');
      return { platform: 'macos', material: 'solid' };
    });
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const note = appearance.locator('#window-glass-note');
  await expect(note).toBeHidden();
  await appearance.getByRole('checkbox', { name: 'Window glass', exact: true }).check();
  await expect(note).toHaveText('Window glass is unavailable in this session.');
  await expect(note).not.toHaveText('Takes effect after relaunch.');
});

test('Window glass notes relaunch when enabled from a solid launch', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  // Simulate a solid launch whose native swap stays solid until relaunch.
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const glass = appearance.getByRole('checkbox', { name: 'Window glass', exact: true });
  const solid = appearance.getByRole('checkbox', { name: 'Solid surfaces', exact: true });
  const note = appearance.locator('#window-glass-note');

  await expect(glass).not.toBeChecked();
  await expect(note).toBeHidden();

  await glass.check();
  await expect(note).toBeVisible();
  await expect(note).toHaveText('Takes effect after relaunch.');
  await expect(glass).toHaveAttribute('aria-describedby', 'window-glass-note');

  // Solid surfaces still takes precedence over the relaunch note.
  await solid.check();
  await expect(note).toHaveText('Overridden by Solid surfaces.');
  await solid.uncheck();
  await expect(note).toHaveText('Takes effect after relaunch.');

  // Turning Window glass back off hides the note.
  await glass.uncheck();
  await expect(note).toBeHidden();
});

test('Window glass explains macOS Reduce transparency and Increase contrast instead of promising relaunch', async ({ page, browserName }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  // Simulate a solid launch whose native swap stays solid.
  await page.evaluate(async () => {
    const { initializeNativeAppearance } = await import('/src/appearance.ts');
    initializeNativeAppearance(async () => ({ platform: 'macos', material: 'solid' }));
  });
  await expect(page.locator('html')).toHaveAttribute('data-native-material', 'solid');
  await settings(page);
  await tab(page, 'Appearance').click();
  const appearance = panel(page, 'Appearance');
  const glass = appearance.getByRole('checkbox', { name: 'Window glass', exact: true });
  const note = appearance.locator('#window-glass-note');

  await glass.check();
  await expect(note).toHaveText('Takes effect after relaunch.');

  // Enabling Increase contrast updates the note live instead of promising relaunch.
  await page.emulateMedia({ contrast: 'more' });
  await expect(note).toHaveText('Solid while macOS Reduce transparency or Increase contrast is on.');
  await page.emulateMedia({ contrast: 'no-preference' });
  await expect(note).toHaveText('Takes effect after relaunch.');

  // Enabling Reduce transparency also updates the note live on Chromium.
  if (browserName === 'chromium') {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-transparency', value: 'reduce' }] });
    await expect(note).toHaveText('Solid while macOS Reduce transparency or Increase contrast is on.');
    await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-transparency', value: 'no-preference' }] });
    await expect(note).toHaveText('Takes effect after relaunch.');
  }
});

test('Window glass: a fresh install stores off once, so its later launches stay solid', async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true }));
  await open(page);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass')), 'decided off before anything wrote the catalog').toBe('off');
  // This launch saves the provider catalog; the next must not read it as an earlier install.
  await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.providerCatalog') !== null)).toBe(true);
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass'))).toBe('off');
  await settings(page);
  await tab(page, 'Appearance').click();
  await expect(panel(page, 'Appearance').getByRole('checkbox', { name: 'Window glass', exact: true })).not.toBeChecked();
});

test('Window glass: an install updated from a version that always drew glass keeps it on', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true });
    // Every earlier launch saved the provider catalog and never wrote the window-glass key; this one was worked in
    // (a project opened, which every version remembers).
    if (localStorage.getItem('pandacode.providerCatalog') === null) localStorage.setItem('pandacode.providerCatalog', '[]');
    if (localStorage.getItem('pandacode.project') === null) localStorage.setItem('pandacode.project', 'p-earlier');
  });
  await open(page);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass')), 'kept on and persisted once').toBe('on');
  await startNativeAppearance(page);
  const sent = () => page.evaluate(() => ((window as any).__windowAppearance ?? []).map((args: { translucent?: boolean }) => args.translucent));
  await expect.poll(sent, 'the glass is sent at launch').toEqual([true]);
  await settings(page);
  await tab(page, 'Appearance').click();
  const glass = panel(page, 'Appearance').getByRole('checkbox', { name: 'Window glass', exact: true });
  await expect(glass).toBeChecked();
  // Turning it off sticks, though the catalog is still there.
  await glass.uncheck();
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass'))).toBe('off');
});

test('Window glass: an earlier install that only launched (catalog, no project) starts solid like a fresh one', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'platform', { value: 'MacIntel', configurable: true });
    // An earlier version launched and saved its catalog, but no project was ever opened in it (an empty remembered
    // project, as such a launch leaves it): its user never worked in the glass window.
    if (localStorage.getItem('pandacode.windowGlass') === null) {
      localStorage.setItem('pandacode.providerCatalog', '[]');
      localStorage.setItem('pandacode.project', '');
    }
  });
  await open(page);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass')), 'decided solid and persisted once').toBe('off');
  await startNativeAppearance(page);
  const sent = () => page.evaluate(() => ((window as any).__windowAppearance ?? []).map((args: { translucent?: boolean }) => args.translucent));
  await expect.poll(sent, 'the solid window is sent at launch').toEqual([false]);
  // The next launch finds a project now, and keeps the stored decision.
  await page.reload({ waitUntil: 'domcontentloaded' });
  await expect(prompt(page)).toBeEnabled();
  expect(await page.evaluate(() => localStorage.getItem('pandacode.windowGlass'))).toBe('off');
});

test('support details are loaded on demand and copied only by the customer', async ({ page }) => {
  await page.addInitScript(() => {
    (window as any).__supportCopies = [];
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async (text: string) => { (window as any).__supportCopies.push(text); } }, configurable: true });
  });
  await open(page);
  await settings(page);
  await tab(page, 'About').click();
  expect(await page.evaluate(() => (window as any).__settingsSupport.calls)).toBe(0);
  const details = page.locator('.support-details');
  await expect(details.getByRole('textbox')).toBeHidden();
  await details.locator('summary').click();
  const expected = 'PandaCode: Preview\nPlatform: Browser preview\nArchitecture: Not reported';
  await expect(details.getByRole('textbox')).toHaveValue(expected);
  expect(await page.evaluate(() => (window as any).__supportCopies)).toEqual([]);
  await details.getByRole('button', { name: 'Copy app details' }).click();
  await expect(details.getByRole('status')).toContainText('App details copied');
  expect(await page.evaluate(() => (window as any).__supportCopies)).toEqual([expected]);
  await details.locator('summary').click();
  await details.locator('summary').click();
  expect(await page.evaluate(() => (window as any).__settingsSupport.calls)).toBe(1);
});

test('support details recover from a fetch error and offer manual copying when clipboard access fails', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: async () => { throw new Error('Clipboard denied'); } }, configurable: true });
    const exec = document.execCommand.bind(document);
    document.execCommand = (command, ...args) => command === 'copy' ? false : exec(command, ...args);
  });
  await open(page);
  await settings(page);
  await tab(page, 'About').click();
  await page.evaluate(() => { (window as any).__settingsSupport.fail = true; });
  const details = page.locator('.support-details');
  await details.locator('summary').click();
  await expect(details.getByRole('status')).toHaveText('Could not load app details.');
  await expect(details.getByRole('button', { name: 'Copy app details' })).toBeDisabled();
  await page.evaluate(() => { (window as any).__settingsSupport.fail = false; });
  await details.getByRole('button', { name: 'Try again' }).click();
  await details.getByRole('button', { name: 'Copy app details' }).click();
  await expect(details.getByRole('status')).toHaveText('Copy the selected app details using your keyboard.');
  await expect(details.getByRole('textbox')).toBeFocused();
  expect(await details.getByRole('textbox').evaluate((node: HTMLTextAreaElement) => node.selectionStart === 0 && node.selectionEnd === node.value.length)).toBe(true);
});

test('settings organization lists groups in order, moves between them by keyboard, embeds Appearance and closes with Escape', async ({ page }) => {
  await open(page);
  await expect(page.locator('.sidebar')).toBeVisible();
  const opener = page.getByRole('button', { name: 'Settings', exact: true });
  await opener.focus();
  await page.keyboard.press('Enter');
  await expect(dialog(page)).toBeVisible();
  await expect(page.locator('.sidebar')).toBeHidden();
  const list = dialog(page).getByRole('tablist', { name: 'Settings', exact: true });
  await expect(list).toHaveAttribute('aria-orientation', 'vertical');
  await expect(list.getByRole('tab')).toHaveText(GROUPS);
  await expect(tab(page, 'Recommended')).toBeFocused();
  await expect(panel(page, 'Recommended').getByRole('heading', { name: 'Recommended', exact: true })).toBeVisible();
  await expect(dialog(page).getByRole('tabpanel')).toHaveCount(1);
  // Arrow keys move through the groups in order and wrap around.
  for (const name of GROUPS.slice(1)) {
    await page.keyboard.press('ArrowDown');
    await expect(tab(page, name)).toBeFocused();
    await expect(tab(page, name)).toHaveAttribute('aria-selected', 'true');
    await expect(panel(page, FIRST[name] ?? name)).toBeVisible();
  }
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Recommended')).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(tab(page, 'About')).toBeFocused();
  await page.keyboard.press('Home');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Appearance')).toHaveAttribute('aria-selected', 'true');
  await expect(tab(page, 'General')).toHaveAttribute('aria-selected', 'false');
  // Colors and wallpapers live inline in Appearance instead of separate dialogs.
  const appearance = panel(page, 'Appearance');
  await expect(appearance.getByRole('heading', { name: /^Colors/ })).toBeVisible();
  await expect(appearance.getByRole('radio', { name: 'Classic', exact: true })).toBeVisible();
  // Wallpapers is a switch, off by default; its scene controls appear once it is on.
  const wallpapers = appearance.getByRole('checkbox', { name: 'Wallpapers', exact: true });
  await expect(wallpapers).not.toBeChecked();
  await expect(appearance.getByRole('slider', { name: 'Wallpaper visibility', exact: true })).toBeHidden();
  await wallpapers.check();
  await expect(appearance.getByRole('heading', { name: 'Wallpapers', exact: true })).toBeVisible();
  await expect(appearance.getByRole('slider', { name: 'Wallpaper visibility', exact: true })).toBeVisible();
  await expect(page.locator('#dialog')).not.toBeVisible();
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toBeHidden();
  await expect(page.locator('.sidebar')).toBeVisible();
  await expect(opener).toBeFocused();
  await expect(prompt(page)).toBeEnabled();
});

for (const layout of [{ width: 860, scale: 1.4 }, { width: 540, scale: 1.6 }]) {
  test(`settings organization fits a ${layout.width}px window at ${layout.scale * 100}% text size without crowded controls`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width: layout.width, height: 740 });
    await page.addInitScript(scale => { localStorage.setItem('pandacode.uiScale', String(scale)); }, layout.scale);
    await open(page);
    await settings(page);
    const size = (await dialog(page).boundingBox())!;
    expect(size.x).toBeGreaterThanOrEqual(0);
    expect(size.x + size.width).toBeLessThanOrEqual(layout.width);
    expect(await dialog(page).locator('.settings-content').evaluate(node => node.scrollWidth - node.clientWidth)).toBeLessThanOrEqual(1);
    // Recommended is what opens first, so it has to fit too.
    for (const group of ['Recommended', 'General']) {
    await tab(page, group).click();
    const rows = panel(page, group).locator('.setting-row');
    const bounds = await rows.evaluateAll(nodes => nodes.map(node => {
      const row = node.getBoundingClientRect();
      const children = Array.from(node.children).map(child => {
        const rect = child.getBoundingClientRect();
        return { left: rect.left, right: rect.right, top: rect.top, bottom: rect.bottom };
      });
      return { left: row.left, right: row.right, top: row.top, bottom: row.bottom, children };
    }));
    expect(bounds.length).toBeGreaterThanOrEqual(3);
    for (let index = 0; index < bounds.length; index++) {
      const row = bounds[index];
      // Sub-pixel layout units may report a hairline overlap between stacked rows.
      if (index) expect(row.top).toBeGreaterThanOrEqual(bounds[index - 1].bottom - 0.5);
      for (const child of row.children) {
        expect(child.left).toBeGreaterThanOrEqual(row.left - 1);
        expect(child.right).toBeLessThanOrEqual(row.right + 1);
      }
      for (let child = 1; child < row.children.length; child++) {
        const before = row.children[child - 1], current = row.children[child];
        const horizontalOverlap = Math.min(before.right, current.right) - Math.max(before.left, current.left);
        const verticalOverlap = Math.min(before.bottom, current.bottom) - Math.max(before.top, current.top);
        expect(horizontalOverlap <= 1 || verticalOverlap <= 1).toBe(true);
      }
    }
    }
    await page.screenshot({ path: testInfo.outputPath(`settings-${layout.width}-${layout.scale}.png`), animations: 'disabled' });
    await tab(page, 'Appearance').click();
    await page.getByRole('checkbox', { name: 'Wallpapers', exact: true }).check();
    await expect(page.getByRole('slider', { name: 'Wallpaper blur', exact: true })).toBeVisible();
    expect(await dialog(page).locator('.settings-content').evaluate(node => node.scrollWidth - node.clientWidth)).toBeLessThanOrEqual(1);
    await back(page).click();
    await expect(dialog(page)).not.toBeVisible();
  });
}

test('resource usage lives in Settings → About, not in a bottom status bar', async ({ page }) => {
  await open(page);
  await expect(page.locator('.statusbar')).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Resource usage', exact: true })).toHaveCount(0);
  await page.keyboard.press(process.platform === 'darwin' ? 'Meta+,' : 'Control+,');
  await tab(page, 'About').click();
  const usage = panel(page, 'About').locator('.settings-resources');
  await expect(usage).toContainText('Resource usage');
  await expect(usage.locator('[data-metric="activeAgents"]')).toHaveText('0');
  await expect(usage.locator('[data-metric="coreRssBytes"]')).toHaveText('—');
  await usage.getByRole('button', { name: 'Refresh', exact: true }).click();
  await expect(usage.getByRole('button', { name: 'Refresh', exact: true })).toBeEnabled();
});

test('the command palette opens Settings pages by name', async ({ page }) => {
  await page.goto('/');
  await page.locator('#prompt').waitFor();
  const shortcut = process.platform === 'darwin' ? 'Meta+K' : 'Control+K';
  await page.keyboard.press(shortcut);
  const query = page.getByRole('textbox', { name: 'Search tasks and commands' });
  await expect(page.locator('#command-results button', { hasText: 'Providers' })).toHaveCount(0);
  await query.fill('providers');
  await page.locator('#command-results button', { hasText: 'Settings › Agents › Providers' }).click();
  await expect(page.locator('#settings-panel-providers')).toBeVisible();
  await expect(page.getByRole('tab', { name: 'Providers', exact: true })).toHaveAttribute('aria-selected', 'true');
});

test('the command palette finds Settings pages by what they hold', async ({ page }) => {
  await page.goto('/');
  await page.locator('#prompt').waitFor();
  const shortcut = process.platform === 'darwin' ? 'Meta+K' : 'Control+K';
  for (const [words, label, panelId] of [['wallpaper', 'Settings › Appearance', 'appearance'], ['api key', 'Settings › Agents › Providers', 'providers'], ['github token', 'Settings › Connections › GitHub', 'github']] as const) {
    await page.keyboard.press('Escape');
    await page.keyboard.press(shortcut);
    await page.getByRole('textbox', { name: 'Search tasks and commands' }).fill(words);
    const hit = page.locator('#command-results button[data-action="settings-page"]');
    await expect(hit.first()).toHaveText(label);
    await hit.first().click();
    await expect(page.locator(`#settings-panel-${panelId}`)).toBeVisible();
  }
});

test('settings open on Recommended, which says what is set and opens the page that owns it', async ({ page }) => {
  await open(page);
  await settings(page);
  const recommended = panel(page, 'Recommended');
  await expect(tab(page, 'Recommended')).toHaveAttribute('aria-selected', 'true');
  await expect(dialog(page).locator('.settings-nav-list>[role="tab"]').first()).toHaveText('Recommended');
  const row = (id: string) => recommended.locator(`[data-recommendation="${id}"]`);
  await expect(row('agent').locator('.recommended-state')).toHaveText('Set');
  await expect(recommended.locator('.recommended-summary')).toHaveText(/^(All set|\d of \d set)$/);
  // Project checks run with the user's credentials, so they are offered apart and off until chosen.
  await expect(recommended.getByRole('heading', { name: 'When you need them', exact: true })).toBeVisible();
  await expect(row('checks').locator('.recommended-state')).toHaveText('Not set');
  // A status that must be asked for arrives.
  await expect(row('routing').locator('.recommended-state')).toHaveText(/^(Set|Not set)$/);

  // Going there lands on the page, focus included, with a setting in a closed fold revealed.
  await row('telemetry').getByRole('button').click();
  await expect(tab(page, 'Agents')).toHaveAttribute('aria-selected', 'true');
  await expect(panel(page, 'Harnesses')).toBeVisible();
  await expect(tab(page, 'Agents')).toBeFocused();
  await expect(panel(page, 'Harnesses').locator('details.settings-fold').first()).toHaveAttribute('open', '');
  await expect(page.getByRole('checkbox', { name: 'Turn off agent telemetry' })).toBeVisible();

  // Nothing was changed by recommending it; changing it reads correctly on the way back.
  const box = page.getByRole('checkbox', { name: 'Project checks after turns', exact: true });
  await expect(box).not.toBeChecked();
  await box.check();
  await tab(page, 'Recommended').click();
  await expect(row('checks').locator('.recommended-state')).toHaveText('Set');
});

test('settings deep links still land on their own page', async ({ page }) => {
  await open(page);
  await settings(page);
  await tab(page, 'General').click();
  await expect(page.getByRole('checkbox', { name: 'Compact conversation', exact: true })).toBeVisible();
  await tab(page, 'Recommended').click();
  await panel(page, 'Recommended').locator('[data-recommendation="routing"]').getByRole('button').click();
  await expect(panel(page, 'Model routing')).toBeVisible();
});
