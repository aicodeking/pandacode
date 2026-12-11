import { expect, test, type Page } from '@playwright/test';
import { openInspectorTab } from './inspector-tab-helper';

const dock = (page: Page) => page.getByRole('toolbar', { name: 'Workspace actions', exact: true });
const rect = (page: Page, selector: string) => page.locator(selector).first().evaluate(node => node.getBoundingClientRect().toJSON() as DOMRect);
const overlaps = (a: DOMRect, b: DOMRect) => a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom;
// Every animation the dock starts, recorded when it starts: counting running ones a round trip later races a
// ~267 ms spring on a loaded machine (the cause of the old flakes).
const recordDock = (page: Page) => page.evaluate(() => {
  const w = window as unknown as { __dockStarted: string[]; __dockWrapped?: boolean };
  w.__dockStarted = [];
  if (w.__dockWrapped) return;
  w.__dockWrapped = true;
  const animate = Element.prototype.animate;
  Element.prototype.animate = function (this: Element, keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) {
    if (this.closest('#action-dock')) w.__dockStarted.push(`${this.id || this.className}${typeof options === 'object' && options.pseudoElement ? options.pseudoElement : ''}`);
    return animate.call(this, keyframes, options);
  };
});
const dockStarted = (page: Page) => page.evaluate(() => (window as unknown as { __dockStarted: string[] }).__dockStarted);
const dockAnimations = (page: Page) => page.evaluate(() => document.getAnimations().filter(animation => animation.playState === 'running' && ((animation.effect as KeyframeEffect | null)?.target as Element | null)?.closest('#action-dock')).length);

async function open(page: Page, width = 1440, height = 940): Promise<void> {
  await page.setViewportSize({ width, height });
  await page.addInitScript(() => localStorage.setItem('pandacode.wallpapers', 'false'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  // The open thread's wake-up strip arrives with the boot work after the first paint and grows the composer, which
  // re-centres the dock: measure once it is drawn (the preview's first thread has wake-ups).
  await expect(page.locator('#wake-strip:not([hidden])')).toBeVisible();
  // Measure after the entrance has settled and the opening thread switch has let go (items snap during one).
  await expect(page.locator('#action-dock:not([data-snap])')).toHaveCount(1);
  await expect.poll(() => dockAnimations(page)).toBe(0);
}

test.describe('action dock', () => {
  test('floats as a vertical stack under the header, beside the inspector or at the window edge', async ({ page }) => {
    await open(page);
    const toolbar = dock(page);
    await expect(toolbar).toHaveAttribute('aria-orientation', 'vertical');
    // The header keeps only its leading items; every action lives in the dock.
    await expect(page.locator('.workspace-header .header-actions button')).toHaveCount(0);
    for (const name of ['Toggle inspector', /^Toggle terminal/, 'Open browser', 'Project moodboards', 'Deploy', 'Task actions']) {
      await expect(toolbar.getByRole('button', { name, exact: typeof name === 'string' })).toBeVisible();
    }
    const items = await toolbar.locator('button:visible').evaluateAll(nodes => nodes.map(node => node.getBoundingClientRect().toJSON() as DOMRect));
    expect(items.length).toBeGreaterThanOrEqual(6);
    for (let index = 1; index < items.length; index++) {
      expect(Math.abs(items[index].left - items[0].left)).toBeLessThan(1);
      expect(items[index].top).toBeGreaterThanOrEqual(items[index - 1].bottom);
    }
    for (const item of items) { expect(item.width).toBe(38); expect(item.height).toBe(38); }

    const box = await rect(page, '#action-dock');
    const header = await rect(page, '.workspace-header');
    const inspector = await rect(page, '#inspector');
    expect(box.top).toBeGreaterThanOrEqual(header.bottom);
    // The dock floats at the inset main pane's right edge, which stops short of the inspector panel.
    const main = await rect(page, '.main-pane');
    expect(box.right).toBeLessThanOrEqual(main.right);
    expect(main.right).toBeLessThan(inspector.left);
    expect(main.right - box.right).toBeLessThan(16);
    // It hovers over the thread, and stays clear of the composer.
    expect(overlaps(box, await rect(page, '#composer'))).toBe(false);
    const glass = await toolbar.evaluate(node => getComputedStyle(node).backdropFilter);
    expect(glass).toBe('none');

    await toolbar.getByRole('button', { name: 'Toggle inspector', exact: true }).click();
    await expect(page.locator('#inspector')).toBeHidden();
    const closed = await rect(page, '#action-dock');
    expect(page.viewportSize()!.width - closed.right).toBeLessThan(16 + 8);
    expect(overlaps(closed, await rect(page, '#composer'))).toBe(false);
  });

  test('is one Tab stop with arrow-key roving, and panels show their active state', async ({ page }) => {
    await open(page);
    const toolbar = dock(page);
    const inspector = toolbar.getByRole('button', { name: 'Toggle inspector', exact: true });
    const terminal = page.locator('#terminal-toggle'), browser = page.locator('#browser-toggle'), more = page.locator('#task-menu-trigger');
    await expect(toolbar.locator('button[tabindex="0"]')).toHaveCount(1);
    await expect(inspector).toHaveClass(/\bactive\b/);
    // Panel toggles expose their state; shortcuts live in aria-keyshortcuts, not the name.
    await expect(inspector).toHaveAttribute('aria-pressed', 'true');
    await expect(browser).toHaveAttribute('aria-pressed', 'false');
    await expect(inspector).toHaveAttribute('aria-keyshortcuts', 'Meta+Shift+B Control+Shift+B');
    await inspector.focus();
    // Hide thread sits right after the inspector toggle (it shows and hides a region, so aria-expanded, not aria-pressed).
    const thread = toolbar.getByRole('button', { name: 'Hide thread', exact: true });
    await page.keyboard.press('ArrowDown');
    await expect(thread).toBeFocused();
    await expect(thread).toHaveAttribute('aria-expanded', 'true');
    await expect(thread).not.toHaveAttribute('aria-pressed');
    await page.keyboard.press('ArrowDown');
    await expect(terminal).toBeFocused();
    await expect(terminal).toHaveAttribute('tabindex', '0');
    await expect(inspector).toHaveAttribute('tabindex', '-1');
    // The label pops out on the dock's left for keyboard focus.
    const tip = page.locator('.action-dock-tip');
    await expect(tip).toBeVisible();
    await expect(tip).toHaveText(/^Toggle terminal/);
    // Polled: the bubble springs into place, and a loaded machine may read it mid-spring.
    await expect.poll(async () => (await rect(page, '.action-dock-tip')).right - (await rect(page, '#action-dock')).left).toBeLessThanOrEqual(0);
    await page.keyboard.press('End');
    await expect(more).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await expect(inspector).toBeFocused();
    await page.keyboard.press('ArrowUp');
    await expect(more).toBeFocused();
    await page.keyboard.press('Home');
    await expect(inspector).toBeFocused();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('Enter');
    await expect(terminal).toHaveClass(/\bactive\b/);
    await expect(terminal).toHaveAttribute('aria-expanded', 'true');
    await expect(page.locator('#terminal-drawer')).toBeVisible();
    // The terminal may take focus once its shell starts, so the next item is reached directly.
    await expect(async () => {
      if (!await browser.evaluate(node => node.classList.contains('active'))) { await browser.focus(); await page.keyboard.press(' '); }
      await expect(browser).toHaveClass(/\bactive\b/, { timeout: 1000 });
    }).toPass();
    await expect(browser).toHaveAttribute('aria-pressed', 'true');
    await expect(page.locator('#browser-panel')).toBeVisible();
    // Focus that left the dock comes back to the last item through one Tab stop.
    await expect(toolbar.locator('button[tabindex="0"]')).toHaveCount(1);
    await expect(toolbar.locator('button[tabindex="0"]')).toHaveId('browser-toggle');
    // The active fill paints behind the icon.
    await expect.poll(() => browser.evaluate(node => getComputedStyle(node, '::before').opacity)).toBe('1');
    expect(await page.locator('#action-dock [data-action="moodboards"]').evaluate(node => getComputedStyle(node, '::before').opacity)).toBe('0');
  });

  test('springs items in and out as they appear, and animates hover and entrance', async ({ page }) => {
    await open(page);
    await expect.poll(() => dockAnimations(page)).toBe(0);
    const run = page.locator('#run-project-button');
    await expect(run).toBeHidden();
    await recordDock(page);
    await run.evaluate(node => { (node as HTMLElement).hidden = false; });
    await expect(run).toBeVisible();
    expect(await dockStarted(page)).toContain('run-project-button');
    // Leaving, the item keeps its box (inert) until the collapse ends, then it is gone.
    await expect.poll(() => dockAnimations(page)).toBe(0);
    await run.evaluate(node => { (node as HTMLElement).hidden = true; });
    expect(await run.evaluate(node => node.hasAttribute('data-leaving') && (node as HTMLElement).inert)).toBe(true);
    await expect(run).not.toHaveAttribute('data-leaving');
    await expect(run).toBeHidden();
    // Hover grows the icon a little with a spring; nothing uses a CSS transition.
    await recordDock(page);
    await page.locator('#browser-toggle').hover();
    await expect.poll(async () => (await dockStarted(page)).length).toBeGreaterThan(0);
    await expect(page.locator('.action-dock-tip')).toHaveText('Open browser');
    await expect(page.locator('#browser-toggle')).toHaveCSS('transition-duration', '0s');
    await expect.poll(() => page.locator('#browser-toggle .icon').evaluate(node => getComputedStyle(node).scale)).toBe('1.05');
    // Pressing scales the button with `scale`, never `transform`.
    const box = await rect(page, '#browser-toggle');
    await page.mouse.down();
    await expect.poll(() => page.locator('#browser-toggle').evaluate(node => getComputedStyle(node).scale)).toBe('0.94');
    expect(await page.locator('#browser-toggle').evaluate(node => getComputedStyle(node).transform)).toBe('none');
    await page.mouse.move(box.left - 200, box.top);
    await page.mouse.up();
    // The entrance plays once per app session: a reload in the same window skips it.
    await page.reload();
    await expect(page.locator('#prompt')).toBeEnabled();
    expect(await dockAnimations(page)).toBe(0);
  });

  test('a fresh session plays a quick staggered entrance', async ({ page }) => {
    // Record every animation as it starts, so the check never races the (short) entrance itself.
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.wallpapers', 'false');
      const started: { delay: number; duration: number }[] = ((window as any).__dockEntrance = []);
      const animate = Element.prototype.animate;
      Element.prototype.animate = function (this: Element, keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) {
        const animation = animate.call(this, keyframes, options);
        if (this.matches('#action-dock button') && typeof options === 'object' && options.fill === 'backwards') started.push({ delay: Number(options.delay ?? 0), duration: Number(options.duration) });
        return animation;
      };
    });
    await page.goto('/');
    await expect.poll(() => page.evaluate(() => (window as any).__dockEntrance.length as number), { timeout: 3000 }).toBeGreaterThan(3);
    const timing: { delay: number; duration: number }[] = await page.evaluate(() => (window as any).__dockEntrance);
    const delays = timing.map(entry => entry.delay).sort((a, b) => a - b);
    expect(delays[1] - delays[0]).toBe(16);
    for (const { duration } of timing) { expect(duration).toBeGreaterThan(240); expect(duration).toBeLessThan(300); }
  });

  test('one shared pill slides between hovered items and fades out on leave', async ({ page }) => {
    await open(page);
    const pill = page.locator('.action-dock-indicator');
    const at = () => pill.evaluate(node => { const box = node.getBoundingClientRect(); return { top: Math.round(box.top), opacity: getComputedStyle(node).opacity }; });
    await expect(pill).toHaveCount(1);
    expect((await at()).opacity).toBe('0');
    await page.locator('#terminal-toggle').hover();
    const terminal = await rect(page, '#terminal-toggle');
    await expect.poll(async () => (await at()).top).toBe(Math.round(terminal.top));
    await expect.poll(async () => (await at()).opacity).toBe('1');
    // Moving on slides the same pill (it passes through the space between), never a second fill.
    await page.locator('#task-menu-trigger').hover();
    const between = await at();
    const menu = await rect(page, '#task-menu-trigger');
    expect(between.opacity).not.toBe('0');
    expect(between.top).toBeLessThan(Math.round(menu.top));
    await expect.poll(async () => (await at()).top).toBe(Math.round(menu.top));
    expect(await page.locator('#terminal-toggle').evaluate(node => getComputedStyle(node, '::after').content)).toBe('none');
    // Keyboard focus moves it too; leaving the dock fades it out.
    await page.mouse.move(10, 10);
    await expect.poll(async () => (await at()).opacity).toBe('0');
    await page.locator('#inspector-toggle').focus();
    await page.keyboard.press('ArrowDown');
    await expect.poll(async () => (await at()).top).toBe(Math.round((await rect(page, '#thread-pane-toggle')).top));
  });

  test('the tooltip waits on hover, then follows instantly, resizing to each label', async ({ page }) => {
    await open(page);
    const tip = page.locator('.action-dock-tip');
    // Time the delay in the page, from the pointer reaching the item to the bubble appearing.
    await page.evaluate(() => {
      const timing = ((window as any).__tipDelay = { over: 0, shown: 0 });
      document.querySelector('#browser-toggle')!.addEventListener('pointerover', () => { timing.over ||= performance.now(); });
      new MutationObserver(() => { if (!document.querySelector<HTMLElement>('#action-dock-tip')!.hidden) timing.shown ||= performance.now(); })
        .observe(document.querySelector('#action-dock-tip')!, { attributes: true, attributeFilter: ['hidden'] });
    });
    await page.locator('#browser-toggle').hover();
    await expect(tip).toHaveText('Open browser');
    await expect(tip).toBeVisible();
    const delay = await page.evaluate(() => { const { over, shown } = (window as any).__tipDelay; return shown - over; });
    expect(delay).toBeGreaterThanOrEqual(340);
    expect(delay).toBeLessThan(600);
    const short = (await rect(page, '.action-dock-tip')).width;
    expect((await rect(page, '.action-dock-tip')).right).toBeLessThanOrEqual((await rect(page, '#action-dock')).left);
    expect(await tip.evaluate(node => getComputedStyle(node).backdropFilter)).toContain('blur');
    // Warm: the next item shows at once and the bubble widens for its longer label.
    await page.locator('#inspector-toggle').hover();
    await expect(tip).toHaveText(/^Toggle inspector/);
    await expect.poll(async () => (await rect(page, '.action-dock-tip')).width).toBeGreaterThan(short + 20);
    // Leaving before the delay never shows it; Escape hides it without reaching the app.
    await page.mouse.move(10, 10);
    await expect(tip).toBeHidden();
    await page.waitForTimeout(400);
    await page.locator('#browser-toggle').hover();
    await page.mouse.move(10, 10);
    await page.waitForTimeout(450);
    await expect(tip).toBeHidden();
    await page.locator('#browser-toggle').focus();
    await page.keyboard.press('ArrowDown');
    await expect(tip).toBeVisible();
    const escapes = await page.evaluate(() => new Promise<boolean>(resolve => {
      document.addEventListener('keydown', event => resolve(event.key === 'Escape'), { once: true });
      document.querySelector<HTMLElement>('#action-dock button[tabindex="0"]')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      setTimeout(() => resolve(false), 50);
    }));
    expect(escapes).toBe(false);
    await expect(tip).toBeHidden();
  });

  test('centres between the header and the composer, stays put for file tabs, and keeps the Bots channel clear', async ({ page }) => {
    await open(page);
    const box = await rect(page, '#action-dock');
    const header = await rect(page, '.workspace-header');
    const composer = await rect(page, '#composer-area');
    expect(box.top - header.bottom).toBeGreaterThanOrEqual(12);
    expect(composer.top - box.bottom).toBeGreaterThanOrEqual(12);
    expect(Math.abs((box.top - header.bottom) - (composer.top - box.bottom))).toBeLessThan(2);
    // Opening the terminal shrinks the space, and the dock follows.
    await page.locator('#terminal-toggle').click();
    await expect(page.locator('#terminal-drawer')).toBeVisible();
    await expect.poll(async () => (await rect(page, '#composer-area')).top - (await rect(page, '#action-dock')).bottom).toBeGreaterThanOrEqual(12);
    await page.locator('#terminal-toggle').click();
    await openInspectorTab(page, 'Files');
    await page.getByRole('tab', { name: 'Files', exact: true }).click();
    await page.locator('#inspector [data-action="open-file"][data-path="README.md"]').click();
    await expect(page.locator('#file-tabs')).toBeVisible();
    await expect.poll(async () => { const dock = await rect(page, '#action-dock'); return Math.abs((dock.top - header.bottom) - ((await rect(page, '#composer-area')).top - dock.bottom)); }).toBeLessThan(2);
    // A shared bot channel's header row sits below the workspace header, clear of the dock.
    await page.goto('/?bots=sample');
    const bar = page.locator('.sidebar-bots-bar');
    if (await bar.getAttribute('aria-pressed') !== 'true') await bar.click();
    await page.getByRole('region', { name: 'Bots', exact: true }).getByRole('group', { name: 'Channels' }).locator('button').first().click();
    const settings = page.locator('.bc-settings');
    await expect(settings).toBeVisible();
    // A channel closes the inspector: its column snaps shut after the fade, moving the header row.
    await expect(page.locator('#inspector')).toBeHidden();
    const button = await rect(page, '.bc-settings');
    expect(button.top).toBeGreaterThanOrEqual((await rect(page, '.workspace-header')).bottom);
    expect(overlaps(button, await rect(page, '#action-dock'))).toBe(false);
    const hit = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest('.bc-settings') !== null, { x: button.left + button.width / 2, y: button.top + button.height / 2 });
    expect(hit).toBe(true);
  });

  test('takes no layout: the thread and composer measure the same with the dock gone', async ({ page }) => {
    await open(page);
    const measure = () => page.evaluate(() => Object.fromEntries(
      ['#transcript', '.conversation-pane>.file-tabs', '.conversation-pane>.task-details-heading', '.conversation-pane>.jev-activity', '.conversation-pane>.file-view', '#composer-area', '#composer']
        .map(selector => [selector, document.querySelector(selector)?.getBoundingClientRect().toJSON() ?? null])));
    for (const closed of [false, true]) {
      if (closed) { await page.getByRole('button', { name: 'Toggle inspector', exact: true }).click(); await expect(page.locator('#inspector')).toBeHidden(); }
      const shown = await measure();
      await page.locator('#action-dock').evaluate(node => { (node as HTMLElement).style.display = 'none'; });
      expect(await measure()).toEqual(shown);
      await page.locator('#action-dock').evaluate(node => { (node as HTMLElement).style.display = ''; });
      // A clearance that does not depend on the dock's box would pass the comparison, so the column itself is checked too.
      const pane = await rect(page, '.conversation-pane');
      expect(shown['#transcript']!.left).toBe(pane.left);
      expect(shown['#transcript']!.right).toBe(pane.right);
      const composer = shown['#composer-area']!;
      expect(Math.abs((composer.left + composer.right) / 2 - (pane.left + pane.right) / 2)).toBeLessThan(1);
    }
  });

  test('only the card takes the pointer, and a wheel over it scrolls the thread', async ({ page }) => {
    await open(page);
    const box = await rect(page, '#action-dock');
    const hit = (x: number, y: number) => page.evaluate(([px, py]) => {
      const node = document.elementFromPoint(px, py);
      return node?.closest('#action-dock') ? 'dock' : node?.closest('#transcript') ? 'transcript' : node?.tagName;
    }, [x, y]);
    const middleX = box.left + box.width / 2, middleY = box.top + box.height / 2;
    expect(await hit(middleX, middleY)).toBe('dock');
    for (const [x, y] of [[box.left - 2, middleY], [box.right + 2, middleY], [middleX, box.top - 2], [middleX, box.bottom + 2]]) expect(await hit(x, y)).toBe('transcript');

    const transcript = page.locator('#transcript');
    const top = () => transcript.evaluate(node => node.scrollTop);
    // Room to scroll either way, whatever the sample thread's length.
    await transcript.evaluate(node => { const room = document.createElement('div'); room.style.height = '3000px'; node.append(room); node.scrollTop = 1200; });
    await page.mouse.move(middleX, middleY);
    const before = await top();
    await page.mouse.wheel(0, -200);
    await expect.poll(top).toBeCloseTo(before - 200, 0);
    await page.mouse.wheel(0, 120);
    await expect.poll(top).toBeCloseTo(before - 80, 0);
  });

  test('a wheel over the row in the header leaves the thread alone', async ({ page }) => {
    await open(page, 620);
    const transcript = page.locator('#transcript');
    await transcript.evaluate(node => { const room = document.createElement('div'); room.style.height = '3000px'; node.append(room); });
    // A real wheel over the thread releases the bottom pin first; a scripted scrollTop would be re-pinned.
    const area = await rect(page, '#transcript');
    await page.mouse.move(area.left + area.width / 2, area.top + area.height / 2);
    await page.mouse.wheel(0, -600);
    const top = () => transcript.evaluate(node => node.scrollTop);
    await expect.poll(async () => { const a = await top(); await page.waitForTimeout(120); return a === await top(); }).toBe(true);
    const before = await top();
    const box = await rect(page, '#action-dock');
    await page.mouse.move(box.left + box.width / 2, box.top + box.height / 2);
    await page.mouse.wheel(0, -200);
    await page.waitForTimeout(100);
    expect(await top()).toBe(before);
  });

  test('is instant under reduced motion', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page);
    expect(await dockAnimations(page)).toBe(0);
    const run = page.locator('#run-project-button');
    await run.evaluate(node => { (node as HTMLElement).hidden = false; });
    await expect(run).toBeVisible();
    await page.locator('#browser-toggle').hover();
    await expect(page.locator('.action-dock-tip')).toBeVisible();
    expect(await dockAnimations(page)).toBe(0);
    expect(await page.locator('#browser-toggle .icon').evaluate(node => getComputedStyle(node).scale)).toBe('none');
    await run.evaluate(node => { (node as HTMLElement).hidden = true; });
    expect(await run.evaluate(node => node.hasAttribute('data-leaving'))).toBe(false);
    await expect(run).toBeHidden();
    expect(await dockAnimations(page)).toBe(0);
  });

  test('the pill dissolves into an active item instead of hiding under its fill', async ({ page }) => {
    await open(page);
    const pill = page.locator('.action-dock-indicator');
    const opacity = () => pill.evaluate(node => getComputedStyle(node).opacity);
    await page.locator('#terminal-toggle').hover();
    await expect.poll(opacity).toBe('1');
    // The inspector toggle is active: the pill glides there and fades out over the active fill.
    await page.locator('#inspector-toggle').hover();
    await expect(pill).toHaveAttribute('data-muted', '');
    await expect.poll(opacity).toBe('0');
    const inspector = await rect(page, '#inspector-toggle');
    await expect.poll(async () => Math.round((await rect(page, '.action-dock-indicator')).top)).toBe(Math.round(inspector.top));
    // A panel turning off under the pointer brings the pill back (toggled in place: closing the
    // real inspector moves the dock to the window edge, away from the pointer).
    await page.locator('#inspector-toggle').evaluate(node => node.classList.remove('active'));
    await expect(pill).not.toHaveAttribute('data-muted', '');
    await expect.poll(opacity).toBe('1');
  });

  test('an item that slides under a resting pointer opens no label until the pointer moves', async ({ page }) => {
    await open(page);
    const tip = page.locator('.action-dock-tip');
    const box = await rect(page, '#inspector-toggle');
    await page.mouse.move(box.left + box.width / 2, box.top + box.height / 2);
    await expect(tip).toHaveText(/^Toggle inspector/);
    // The update prompt appears: the dock springs taller and re-centres, so another item passes under the pointer.
    await page.locator('#update-status').evaluate(node => { (node as HTMLElement).hidden = false; });
    await expect.poll(() => dockAnimations(page)).toBe(0);
    await page.waitForTimeout(450);
    const under = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest('#action-dock button')?.id ?? '', { x: box.left + box.width / 2, y: box.top + box.height / 2 });
    expect(under).not.toBe('inspector-toggle');
    await expect(tip).toBeHidden();
    // Real movement over the new item opens its label as usual.
    await page.mouse.move(box.left + box.width / 2 + 1, box.top + box.height / 2);
    await expect(tip).toBeVisible();
  });

  test('a lone group folds its separator with its item', async ({ page }) => {
    await open(page);
    await page.mouse.click(5, 300);
    const update = page.locator('#update-status');
    const group = page.locator('.action-dock-group[data-group="status"]');
    await expect(group).toBeHidden();
    const before = (await rect(page, '#action-dock')).height;
    const separator = async () => (await dockStarted(page)).filter(started => started.startsWith('action-dock-group') && started.endsWith('::before')).length;
    await recordDock(page);
    await update.evaluate(node => { (node as HTMLElement).hidden = false; });
    await expect.poll(separator).toBeGreaterThan(0);
    await expect.poll(() => dockAnimations(page)).toBe(0);
    const grown = await rect(page, '#action-dock');
    expect(grown.height).toBeGreaterThan(before + 38);
    // Re-centred around its new height, still clear of header and composer.
    expect(grown.top - (await rect(page, '.workspace-header')).bottom).toBeGreaterThanOrEqual(12);
    expect((await rect(page, '#composer-area')).top - grown.bottom).toBeGreaterThanOrEqual(12);
    await recordDock(page);
    await update.evaluate(node => { (node as HTMLElement).hidden = true; });
    // The group stays laid out until its separator and item have folded away.
    await expect.poll(separator).toBeGreaterThan(0);
    await expect(group).toBeHidden();
    await expect.poll(async () => Math.round((await rect(page, '#action-dock')).height)).toBe(Math.round(before));
  });

  test('moves into the header as a row on narrow windows and the board', async ({ page }) => {
    await open(page, 620);
    const toolbar = dock(page);
    const header = await rect(page, '.workspace-header');
    const box = await rect(page, '#action-dock');
    expect(box.top).toBeGreaterThanOrEqual(header.top);
    expect(box.bottom).toBeLessThanOrEqual(header.bottom);
    expect(box.right).toBeLessThanOrEqual(620);
    await toolbar.getByRole('button', { name: 'Task actions', exact: true }).focus();
    await expect(toolbar).toHaveAttribute('aria-orientation', 'horizontal');
    await page.keyboard.press('ArrowLeft');
    await expect(page.locator('#deploy-button')).toBeFocused();
    // The bubble sits under the focused item and inside the window.
    const tip = await rect(page, '.action-dock-tip');
    const deploy = await rect(page, '#deploy-button');
    expect(tip.top).toBeGreaterThanOrEqual(deploy.bottom);
    expect(tip.left).toBeLessThanOrEqual(deploy.left + deploy.width / 2);
    expect(tip.right).toBeGreaterThanOrEqual(deploy.left + deploy.width / 2);
    expect(tip.right).toBeLessThanOrEqual(620);

    await page.setViewportSize({ width: 1440, height: 940 });
    await page.getByRole('button', { name: /^Workspace view: / }).click();
    await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
    await expect(page.locator('.workspace')).toHaveClass(/\bboard-view\b/);
    const boardHeader = await rect(page, '.workspace-header');
    const row = await rect(page, '#action-dock');
    expect(row.top).toBeGreaterThanOrEqual(boardHeader.top);
    expect(row.bottom).toBeLessThanOrEqual(boardHeader.bottom);
    await expect(toolbar.getByRole('button', { name: 'Task actions', exact: true })).toBeVisible();
  });

  for (const theme of ['light', 'dark'] as const) {
    test(`keeps a solid fallback under increased contrast and reduced transparency in ${theme}`, async ({ page, browserName }) => {
      await page.addInitScript(value => localStorage.setItem('pandacode.theme', value), theme);
      await open(page);
      const material = () => dock(page).evaluate(node => ({ filter: getComputedStyle(node).backdropFilter, solid: !/(, | \/ )0?\.\d+\)$/.test(getComputedStyle(node).backgroundColor) }));
      expect(await material()).toEqual({ filter: 'none', solid: false });
      await page.emulateMedia({ contrast: 'more' });
      await expect.poll(material).toEqual({ filter: 'none', solid: true });
      await page.emulateMedia({ contrast: 'no-preference' });
      await expect.poll(material).toEqual({ filter: 'none', solid: false });
      // Reduced transparency is emulated through the DevTools protocol (Chromium only).
      if (browserName !== 'chromium') return;
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-transparency', value: 'reduce' }] });
      await expect.poll(material).toEqual({ filter: 'none', solid: true });
      await cdp.detach();
    });
  }

  test.describe('Agents item', () => {
    const agents = (page: Page) => page.locator('#agents-toggle');
    const flyout = (page: Page) => page.locator('#agents-flyout');
    const subagents = (page: Page) => page.getByRole('region', { name: 'Subagents', exact: true });
    const current = (page: Page) => page.locator('.task-item.selected').getAttribute('data-id');
    const subagent = async (page: Page, id: string, status: string) => page.evaluate(([session, id, status]) => (window as any).__previewSubagent(session, { id, name: `Agent ${id}`, status }), [(await current(page))!, id, status]);

    test('lands at once on a thread switch and springs for a change inside the thread', async ({ page }) => {
      await open(page);
      await subagent(page, 'a', 'running');
      await expect(agents(page)).toBeVisible();
      await expect.poll(() => dockAnimations(page)).toBe(0);
      const other = page.locator('.task-item:not(.selected)').first();
      const moved = await page.evaluate(async () => {
        const seen = (window as any).__dockSeen = new Set<string>();
        let watching = true;
        const watch = () => {
          for (const animation of document.getAnimations()) if (((animation.effect as KeyframeEffect | null)?.target as Element | null)?.closest('#action-dock button')) seen.add(((animation.effect as KeyframeEffect).target as Element).id || 'item');
          if (watching) requestAnimationFrame(watch);
        };
        watch();
        (window as any).__dockStop = () => { watching = false; };
        return true;
      });
      expect(moved).toBe(true);
      await other.click();
      await expect(agents(page)).toBeHidden();
      await page.waitForTimeout(400);
      expect(await page.evaluate(() => { (window as any).__dockStop(); return [...(window as any).__dockSeen]; })).toEqual([]);
      // Inside the thread the item still springs in.
      const animating = await page.evaluate(async id => {
        (window as any).__previewSubagent(id, { id: 'b', name: 'Agent b', status: 'running' });
        await new Promise(requestAnimationFrame);
        return document.getAnimations().filter(animation => ((animation.effect as KeyframeEffect | null)?.target as Element | null)?.id === 'agents-toggle').length;
      }, (await current(page))!);
      expect(animating).toBeGreaterThan(0);
    });

    test('appears with a team or subagents, badges the running count and leaves with neither', async ({ page }) => {
      await open(page);
      await expect(agents(page)).toBeHidden();
      await subagent(page, 'a', 'running'); await subagent(page, 'b', 'running');
      await expect(agents(page)).toBeVisible();
      await expect(agents(page)).toHaveAttribute('aria-label', 'Agents: 2 running');
      await expect(agents(page)).toHaveAttribute('aria-haspopup', 'dialog');
      const badge = agents(page).locator('.dock-badge');
      await expect(badge).toHaveText('2');
      // The badge is a team-tone fill with page-coloured text and no border.
      const style = await badge.evaluate(node => { const s = getComputedStyle(node), probe = document.createElement('i'); probe.style.color = 'var(--ds-tone-team)'; document.body.append(probe); const tone = getComputedStyle(probe).color; probe.style.color = 'var(--bg)'; const on = getComputedStyle(probe).color; probe.remove(); return { fill: s.backgroundColor === tone, text: s.color === on, border: s.borderTopWidth }; });
      expect(style).toEqual({ fill: true, text: true, border: '0px' });
      await subagent(page, 'a', 'completed');
      await expect(badge).toHaveText('1');
      await expect(agents(page)).toHaveAttribute('aria-label', 'Agents: 1 running');
      await subagent(page, 'b', 'failed');
      await expect(badge).toBeHidden();
      await expect(agents(page)).toHaveAttribute('aria-label', 'Agents');
      await expect(agents(page)).toBeVisible();
      // Another task has neither a team nor subagents: the item leaves.
      await page.locator('.task-item:not(.selected)').first().click();
      await expect(agents(page)).toBeHidden();
      // A team brings it back.
      await page.getByRole('button', { name: 'Team: off', exact: true }).click();
      await page.getByRole('menuitemradio', { name: 'Balanced team', exact: true }).click();
      await expect(agents(page)).toBeVisible();
    });

    test('hover opens the panel left of the dock, which stays while the pointer is on it and closes after it leaves', async ({ page }) => {
      await open(page);
      await subagent(page, 'a', 'running');
      await agents(page).hover();
      await expect(subagents(page)).toBeVisible();
      await expect(agents(page)).toHaveAttribute('aria-expanded', 'true');
      // Hovering never steals focus from the prompt.
      await expect(subagents(page).locator(':focus')).toHaveCount(0);
      const panel = await rect(page, '#agents-flyout'), dock = await rect(page, '#action-dock'), item = await rect(page, '#agents-toggle');
      expect(panel.right).toBeLessThanOrEqual(dock.left);
      expect(Math.abs(panel.top - item.top)).toBeLessThanOrEqual(2);
      // Across the gap and onto the panel: it stays.
      await page.mouse.move(panel.right - 30, panel.top + 20, { steps: 6 });
      await page.waitForTimeout(500);
      await expect(flyout(page)).toBeVisible();
      // Off both: it closes after a short grace.
      await page.mouse.move(300, 600);
      await page.waitForTimeout(100);
      await expect(flyout(page)).toBeVisible();
      await expect(flyout(page)).toBeHidden();
      await expect(agents(page)).toHaveAttribute('aria-expanded', 'false');
    });

    test('a click pins it open, Escape closes it, and both a team and subagents show', async ({ page }) => {
      await open(page);
      await page.getByRole('button', { name: 'Team: off', exact: true }).click();
      await page.getByRole('menuitemradio', { name: 'Balanced team', exact: true }).click();
      await subagent(page, 'a', 'running');
      await agents(page).click();
      await expect(flyout(page).getByRole('dialog', { name: 'Workers', exact: true })).toBeVisible();
      await expect(subagents(page)).toBeVisible();
      await page.mouse.move(300, 600);
      await page.waitForTimeout(600);
      await expect(flyout(page)).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(flyout(page)).toBeHidden();
      await expect(agents(page)).toBeFocused();
      await expect(agents(page)).toHaveAttribute('aria-expanded', 'false');
      // Enter pins it again from the keyboard; a second press closes it.
      await page.keyboard.press('Enter');
      await expect(flyout(page)).toBeVisible();
      await agents(page).focus();
      await page.keyboard.press('Space');
      await expect(flyout(page)).toBeHidden();
    });
  });
});
