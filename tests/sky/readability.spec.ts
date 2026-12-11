import { expect, test, type Page } from '@playwright/test';
import { SCENE_IDS, fallbackGradientContrast, open, parkForSwitch, sceneCanvas, sky, worstContrast } from './helpers';

test('parked rain keeps the fine drops and text contrast with WebGL released', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 940 });
  await open(page, '18:40', 'light', 'rain');
  await expect(sceneCanvas(page)).toBeVisible({ timeout: 12_000 });
  await parkForSwitch(page);
  expect(await sceneCanvas(page).evaluate((canvas: HTMLCanvasElement) => ({
    buffer: [canvas.width, canvas.height],
    lost: canvas.getContext('webgl')?.isContextLost(),
    live: (window as any).__sky.glLive,
  }))).toEqual({ buffer: [0, 0], lost: true, live: false });
  const metrics = await sky(page).evaluate(async (layer: HTMLElement) => {
    const image = new Image();
    image.src = layer.style.backgroundImage.slice(5, -2);
    await image.decode();
    const { naturalWidth: width, naturalHeight: height } = image;
    const makeContext = (width: number, height: number) => {
      const canvas = document.createElement('canvas');
      canvas.width = width; canvas.height = height;
      return canvas.getContext('2d')!;
    };
    const full = makeContext(width, height), small = makeContext(160, 100);
    // Vertical streaks create small horizontal color differences. Compare the same frame after resampling to the
    // soft-scene size and back so variation in the bokeh or the time of the capture cannot account for the result.
    const horizontalVariance = () => {
      const pixels = full.getImageData(0, 0, width, height).data;
      let variance = 0;
      for (let y = 0; y < height; y++) for (let x = 1; x < width; x++) {
        const i = (y * width + x) * 4;
        for (let channel = 0; channel < 3; channel++) variance += (pixels[i + channel] - pixels[i + channel - 4]) ** 2;
      }
      return variance / (height * (width - 1) * 3);
    };
    full.drawImage(image, 0, 0);
    const sharp = horizontalVariance();
    small.drawImage(image, 0, 0, 160, 100);
    full.drawImage(small.canvas, 0, 0, width, height);
    return { width, height, sharp, soft: horizontalVariance() };
  });
  expect([metrics.width, metrics.height], 'the still is the full-scale live buffer').toEqual(await page.evaluate(() => (window as any).__sky.targetBuffer));
  expect(metrics.sharp).toBeGreaterThan(metrics.soft * 1.3);
  const contrast = await worstContrast(page, TEXT);
  expect(contrast.length).toBeGreaterThan(0);
  for (const { selector, ratio } of contrast) expect(ratio, selector).toBeGreaterThanOrEqual(4.5);
});

test('over the sky the glass is a plain fill, and only the header keeps its halo', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-gl', '');
  // The two surfaces this material is built on. The composer is read inside #composer-area, where the sky rule lands; a
  // `none` on an element that never had a blur would pin nothing.
  const composer = page.locator('#composer-area .composer');
  await expect(composer).toHaveCount(1);
  const card = page.locator('#transcript .turn-card').first();
  await expect(card).toBeVisible();
  for (const [name, target] of [['composer', composer], ['turn card', card]] as const) {
    // The fill is the documented glass — `color-mix(in srgb, var(--bg) 92%, transparent)` — so it is resolved into channels
    // and checked against THIS element's own `--bg` at 92%: an 88% fill (the tile bar's old number) or a tint of another
    // surface's tone fails, where "alpha > .5" passed both. Read through a canvas, so `rgb()`/`rgba()`/`color(srgb …)` agree.
    const style = await target.evaluate(node => {
      const computed = getComputedStyle(node), probe = document.createElement('canvas').getContext('2d')!;
      // A canvas keeps its last fillStyle when handed a value it cannot parse, so clear it first and read the pixel back.
      const channels = (color: string) => {
        probe.fillStyle = '#000'; probe.fillStyle = color; probe.fillRect(0, 0, 1, 1);
        const [r, g, b, a] = probe.getImageData(0, 0, 1, 1).data;
        return { r, g, b, a };
      };
      return { backdrop: computed.backdropFilter, background: computed.backgroundColor, textShadow: computed.textShadow,
        fill: channels(computed.backgroundColor), base: channels(computed.getPropertyValue('--bg').trim()) };
    });
    expect(style.backdrop, `${name}: a blur over the animating sky re-blurs on every canvas frame and scroll step`).toBe('none');
    // 92% of 255 is 234.6, and a canvas alpha is an 8-bit byte: one step either way is the rounding, not the mix.
    expect(Math.abs(style.fill.a - .92 * 255), `${name}: the fill ${style.background} must be --bg at 92%, the glass's number`).toBeLessThanOrEqual(1.5);
    for (const channel of ['r', 'g', 'b'] as const)
      expect(Math.abs(style.fill[channel] - style.base[channel]), `${name}: the fill ${style.background} must resolve to this element's own --bg ${JSON.stringify(style.base)}, not another surface's tone`).toBeLessThanOrEqual(1);
    expect(style.textShadow, `${name}: text on the card carries no halo`).toBe('none');
  }
  // Nothing in the scrollers carries a live filter: a text-shadow or an icon drop-shadow is re-rastered on every canvas
  // frame and every scroll step. The two roots are covered even when empty (the run's own #stream-region).
  const filtered = await page.evaluate(() => [...new Set([...document.querySelectorAll('#transcript, #stream-region')].flatMap(root => [root, ...root.querySelectorAll('*')]))].flatMap(node => {
    const style = getComputedStyle(node);
    if (style.textShadow === 'none' && style.filter === 'none') return [];
    const classes = (node.getAttribute('class') ?? '').trim().split(/\s+/).slice(0, 3).join('.');
    return [{ node: `${node.tagName.toLowerCase()}${node.id ? `#${node.id}` : ''}${classes ? `.${classes}` : ''}`, textShadow: style.textShadow, filter: style.filter }];
  }));
  expect(filtered, 'no text-shadow or filter inside #transcript/#stream-region').toEqual([]);
  // The header sits outside the scroller, so its halo is the one the patch keeps.
  const halo = await page.locator('.workspace-header').first().evaluate(node => getComputedStyle(node).textShadow);
  expect(halo, 'the workspace header keeps its page-tone halo').not.toBe('none');
});

test('crowded dark↔light theme switches clear 4.5:1 on dark scenes in light mode and bright scenes in dark mode', async ({ page }) => {
  test.setTimeout(180_000);
  const cases: { scene: string; time: string; from: 'dark' | 'light'; to: 'dark' | 'light' }[] = [
    { scene: 'aurora', time: '23:00', from: 'dark', to: 'light' },
    { scene: 'nebula', time: '23:00', from: 'dark', to: 'light' },
    { scene: 'rain', time: '18:40', from: 'dark', to: 'light' },
    { scene: 'alpine', time: '23:00', from: 'dark', to: 'light' },
    { scene: 'alpine', time: '12:00', from: 'light', to: 'dark' },
    { scene: 'dunes', time: '12:00', from: 'light', to: 'dark' },
    { scene: 'ocean', time: '12:00', from: 'light', to: 'dark' },
    { scene: 'sky', time: '12:00', from: 'light', to: 'dark' },
  ];
  const layer = sky(page), root = page.locator('html'), toggle = page.locator('#theme-toggle');
  const prose = '#transcript .agent-message .message-content';
  const meta = '#transcript .agent-message .message-meta time';
  await page.addInitScript(() => {
    const theme = new URLSearchParams(location.search).get('startTheme');
    if (theme) localStorage.setItem('pandacode.theme', theme);
  });
  for (const { scene, time, from, to } of cases) {
    await page.goto(`/?sky=${time}&scene=${scene}&startTheme=${from}`);
    await expect(page.locator('#prompt')).toBeEnabled({ timeout: 12_000 });
    await page.locator('#navigation .task-item[data-id="session-4"]').click();
    await expect(page.locator(prose)).toBeVisible();
    await expect(layer).toHaveAttribute('data-thread-scene', scene);
    // A restored thread can already be parked by the time the transcript is visible.
    await parkForSwitch(page);
    await page.evaluate(() => { (window as any).__sky.forceStreams = 2; });
    await expect(root).toHaveAttribute('data-theme', from);
    await toggle.click();
    await expect(root).toHaveAttribute('data-theme', to);
    await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
    await expect(layer).toHaveCSS('content', '""', { pseudo: 'after' });
    await expect(layer).toHaveAttribute('data-sky-state', 'parked');
    for (const { ink, ratio } of await fallbackGradientContrast(page))
      expect(ratio, `${scene} ${time} ${from}->${to} gradient ${ink}`).toBeGreaterThanOrEqual(4.5);
    const measured = await worstContrast(page, [prose, meta, '.workspace-header .preview-status']);
    expect(measured.length).toBeGreaterThan(0);
    for (const { selector, ratio } of measured)
      expect(ratio, `${scene} ${time} ${from}->${to} ${selector}`).toBeGreaterThanOrEqual(4.5);
  }
});

/** Text on the bare sky (no card behind it): agent prose, inline code, meta, trace rows, the changed-files list; plus the composer. */
const TEXT = ['#transcript .message-content', '#transcript .markdown :not(pre)>code', '.message-meta strong', '.message-meta time', '.turn-activity-label',
  '.trace-row-head', '.trace-row-meta', '.composer-tray .model-detail', '.composer-tray .branch-chip', '.turn-change-list'];
/** Nothing but the composer and the user's bubble draws a fill behind thread text over the sky. */
const BARE = ['#transcript>.message:not(.user-message)', '#transcript>.turn-activity', '.message>.message-actions', '.workspace-header .preview-status'];
for (const scene of SCENE_IDS) {
  const over = scene === 'sky' ? 'the sky' : `the ${scene} scene`;
  test(`CSS sky fallback clears 4.5:1 across all hours and both themes for ${over}`, async ({ page }) => {
    test.slow();
    // Force CSS fallback (no WebGL context) to verify startup-defer and WebGL-less grading across every hour and theme.
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.theme', 'light');
      const original = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, ...args: unknown[]) {
        if (type === 'webgl' || type === 'experimental-webgl') return null;
        return (original as any).call(this, type, ...args);
      } as typeof original;
    });
    await page.setViewportSize({ width: 1280, height: 860 });
    const layer = sky(page), root = page.locator('html'), toggle = page.locator('#theme-toggle');
    const selectors = ['#transcript .agent-message .message-content', '#transcript .agent-message .message-meta time', '.workspace-header .preview-status'];
    for (const time of ['06:30', '12:00', '18:40', '23:00']) {
      await page.goto(`/?sky=${time}&scene=${scene}`);
      await expect(page.locator('#prompt')).toBeEnabled({ timeout: 12_000 });
      await page.locator('#navigation .task-item[data-id="session-4"]').click();
      await expect(page.locator(selectors[0])).toBeVisible();
      await expect(layer).toHaveAttribute('data-thread-scene', scene);
      for (const theme of ['light', 'dark'] as const) {
        if ((await root.getAttribute('data-theme')) !== theme) {
          await toggle.click();
          await expect(root).toHaveAttribute('data-theme', theme);
        }
        await expect(layer).not.toHaveAttribute('data-gl');
        await expect(layer).toHaveCSS('content', '""', { pseudo: 'after' });
        for (const { ink, ratio } of await fallbackGradientContrast(page))
          expect(ratio, `${scene} ${time} ${theme} gradient ${ink}`).toBeGreaterThanOrEqual(4.5);
        const measured = await worstContrast(page, selectors);
        expect(measured.length).toBeGreaterThan(0);
        for (const { selector, ratio } of measured)
          expect(ratio, `${scene} ${time} ${theme} ${selector}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });
  for (const theme of ['light', 'dark'] as const) {
  for (const time of ['06:30', '12:00', '18:40', '23:00']) {
    test(`thread text clears 4.5:1 over ${over} at ${time} in ${theme}`, async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 860 });
      await open(page, time, theme, scene);
      await expect(sky(page)).toHaveAttribute('data-thread-scene', scene);
      await expect(sky(page)).toHaveAttribute('data-gl', '');
      await page.locator('#transcript .turn-activity-summary').first().click();
      await page.waitForTimeout(300);
      for (const selector of BARE) for (const node of await page.locator(selector).all()) {
        await expect(node, selector).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
        await expect(node, selector).toHaveCSS('backdrop-filter', 'none');
      }
      const results = await worstContrast(page, TEXT);
      if (process.env.SKY_LOG) console.log(time, theme, JSON.stringify(results));
      expect(results.length).toBeGreaterThan(4);
      for (const result of results) expect(result.ratio, `${result.selector} at ${time} ${theme}`).toBeGreaterThanOrEqual(4.5);
    });
    test(`reply action icons clear 3:1 on bare ${over} at ${time} in ${theme}`, async ({ page }) => {
      await page.setViewportSize({ width: 1280, height: 860 });
      await open(page, time, theme, scene);
      await expect(sky(page)).toHaveAttribute('data-gl', '');
      const message = page.locator('#transcript>.message').first();
      await message.hover();
      const actions = message.locator(':scope>.message-actions');
      await expect(actions).toHaveCSS('opacity', '1');
      const results = await worstContrast(page, ['#transcript>.message:hover>.message-actions button']);
      if (process.env.SKY_LOG) console.log(time, theme, JSON.stringify(results));
      expect(results.length).toBeGreaterThan(0);
      for (const result of results) expect(result.ratio, `reply actions at ${time} ${theme}`).toBeGreaterThanOrEqual(3);
    });
    test(`header items read on bare ${over} at ${time} in ${theme}`, async ({ page }) => {
      await page.setViewportSize({ width: 1440, height: 860 });
      await page.addInitScript(() => localStorage.setItem('pandacode.preview.agents-dock', JSON.stringify({ enabled: true, keepOnScreen: true, pinned: false })));
      await open(page, time, theme, scene);
      await expect(sky(page)).toHaveAttribute('data-gl', '');
      // The count badge overlaps the icon's corner by design; measure the icon against the sky behind it.
      await page.addStyleTag({ content: '.agents-dock-count{visibility:hidden !important}' });
      const results = await worstContrast(page, ['.workspace-header .agents-dock-trigger>.icon', '.workspace-header .preview-status']);
      const icons = results.filter(result => result.selector.endsWith('.icon')), text = results.filter(result => !result.selector.endsWith('.icon'));
      if (process.env.SKY_LOG) console.log(time, theme, JSON.stringify([...icons, ...text]));
      expect(icons.length).toBeGreaterThan(0);
      expect(text.length).toBeGreaterThan(0);
      for (const result of icons) expect(result.ratio, `${result.selector} at ${time} ${theme}`).toBeGreaterThanOrEqual(3);
      for (const result of text) expect(result.ratio, `${result.selector} at ${time} ${theme}`).toBeGreaterThanOrEqual(4.5);
    });
  }
  for (const time of ['06:30', '12:00', '18:40', '23:00']) test(`the new-task heading clears 4.5:1 over ${over} at ${time} in ${theme}`, async ({ page }) => {
    await open(page, time, theme, scene);
    await page.getByRole('button', { name: /^New task/ }).click();
    await expect(page.locator('.new-task-welcome h1')).toBeVisible();
    await page.waitForTimeout(400);
    await expect(page.locator('.new-task-welcome')).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
    const results = await worstContrast(page, ['.new-task-welcome h1', '.welcome-project']);
    if (process.env.SKY_LOG) console.log('new task', time, theme, JSON.stringify(results));
    expect(results.length).toBeGreaterThan(0);
    for (const result of results) expect(result.ratio, result.selector).toBeGreaterThanOrEqual(4.5);
  });
  }
}
