import { expect, test, type Page } from '@playwright/test';
import { HOLD_MS, fallbackGradientContrast, frames, open, openLiveSwitch, parkForSwitch, previewScene, sceneCanvas, sky, wakeSky, worstContrast } from './helpers';

/** Check every rendering opportunity until the new canvas is opaque or a new still replaces the old one. */
const watchSkyCoverage = (page: Page) => sky(page).evaluateHandle((node: HTMLElement) => {
  const canvas = node.querySelector('canvas:not(.thread-sky-fade)')!;
  const fade = node.querySelector('.thread-sky-fade')!;
  const samples = { frames: 0, fallbackFrames: 0, stop: false };
  const sample = () => {
    if (samples.stop) return;
    samples.frames++;
    const opaque = (element: Element) => {
      const style = getComputedStyle(element);
      return style.display !== 'none' && style.opacity === '1';
    };
    const still = node.style.backgroundImage.startsWith('url(');
    if ((!still && !opaque(canvas) && !opaque(fade)) || getComputedStyle(node, '::after').content !== 'none') samples.fallbackFrames++;
    requestAnimationFrame(sample);
  };
  requestAnimationFrame(sample);
  return samples;
});

test('a live scene stays opaque through delayed and superseded shader loads', async ({ page }) => {
  const superseded = previewScene('session-2'), incoming = previewScene('session-3');
  const delayShader = async (id: string) => {
    const gate = Promise.withResolvers<void>();
    await page.route(`**/src/scenes/${id}.ts*`, async route => { await gate.promise; await route.continue(); });
    return gate.resolve;
  };
  const releaseSuperseded = await delayShader(superseded), releaseIncoming = await delayShader(incoming);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await page.waitForFunction(() => Boolean((window as any).__sky));
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-gl', '');
  await expect(sky(page)).toHaveAttribute('data-thread-scene', previewScene('session-1'));

  const getFade = sky(page).locator('.thread-sky-fade');
  await getFade.evaluate(node => {
    const drawArrays = WebGLRenderingContext.prototype.drawArrays;
    let draws = 0;
    WebGLRenderingContext.prototype.drawArrays = function (mode, first, count) {
      drawArrays.call(this, mode, first, count);
      draws++;
    };
    const animate = node.animate.bind(node);
    node.animate = (keyframes, options) => {
      (node as HTMLElement).dataset.drawsAtFade = String(draws);
      return animate(keyframes, options);
    };
    Object.defineProperty(node, 'skyDraws', { get: () => draws });
  });
  const draws = () => getFade.evaluate(node => (node as Element & { skyDraws: number }).skyDraws);
  const switchTo = async (id: string) => {
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await expect(sky(page)).toHaveAttribute('data-thread-scene', previewScene(id));
  };
  const expectOpaque = async () => {
    await expect(sky(page)).toHaveAttribute('data-gl', '');
    await expect(sky(page)).toHaveCSS('content', 'none', { pseudo: 'after' });
    expect(await sky(page).getAttribute('data-fading')).toBeNull();
    await expect(getFade).toBeVisible();
    await expect(getFade).toHaveCSS('opacity', '1');
  };

  try {
    await switchTo('session-2');
    await expectOpaque();
    const outgoing = await getFade.evaluate((node: HTMLCanvasElement) => node.toDataURL());
    expect(outgoing).not.toBe('data:,');
    await switchTo('session-3');
    releaseSuperseded();
    await expect.poll(() => page.evaluate(() => (window as any).__sky.shaders)).toContain(superseded);
    // Keep the latest shader blocked longer than a full fade and check coverage at every rendering opportunity.
    const opaqueThroughout = await getFade.evaluate(async node => {
      const layer = node.parentElement!;
      const until = performance.now() + 350;
      do {
        await new Promise(requestAnimationFrame);
        if (getComputedStyle(layer, '::after').content !== 'none') return false;
        const style = getComputedStyle(node);
        if (style.display === 'none' || style.opacity !== '1') return false;
      } while (performance.now() < until);
      return true;
    });
    expect(opaqueThroughout).toBe(true);
    await expectOpaque();
    expect(await getFade.evaluate((node: HTMLCanvasElement) => node.toDataURL())).toBe(outgoing);
    const beforeIncoming = await draws();

    releaseIncoming();
    await expect.poll(() => draws()).toBeGreaterThan(beforeIncoming);
    await expect.poll(async () => Number(await getFade.getAttribute('data-draws-at-fade'))).toBeGreaterThan(beforeIncoming);
    await expect(sky(page)).toHaveAttribute('data-gl', '');
    await expect(sky(page)).toHaveAttribute('data-thread-scene', incoming);
    await expect(sky(page)).not.toHaveAttribute('data-fading');
    await expect(getFade).toBeHidden();
    expect(await getFade.evaluate((node: HTMLCanvasElement) => [node.width, node.height])).toEqual([0, 0]);
    expect(await page.evaluate(() => (window as any).__sky.fades)).toBe(1);
  } finally {
    releaseSuperseded();
    releaseIncoming();
  }
});

test('Ctrl+Tab from the prompt holds a live scene before drawing and fading to a precompiled scene', async ({ page }) => {
  test.slow();
  const incoming = previewScene('session-2');
  await openLiveSwitch(page);

  const layer = sky(page), fade = layer.locator('.thread-sky-fade');
  const compiled = () => page.evaluate(() => (window as any).__sky.compiled as string[]);
  // Compile both programs in the same live context without depending on browser idle slots.
  for (const id of ['session-2', 'session-1']) {
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await expect(layer).toHaveAttribute('data-thread-scene', previewScene(id));
    await expect.poll(compiled, { timeout: 12_000 }).toContain(previewScene(id));
    await expect(fade).toBeHidden({ timeout: 12_000 });
  }
  expect(await compiled()).toContain(incoming);

  const timing = await fade.evaluateHandle((node, incoming) => {
    const timing = { keyAt: 0, drawAt: 0, fadeAt: 0, outgoingOpacity: '' };
    addEventListener('keydown', event => {
      if (event.ctrlKey && event.key === 'Tab' && (event.target as Element).id === 'prompt') timing.keyAt = performance.now();
    }, { capture: true });
    const draw = WebGLRenderingContext.prototype.drawArrays;
    WebGLRenderingContext.prototype.drawArrays = function (mode, first, count) {
      if (timing.keyAt && !timing.drawAt && node.parentElement!.dataset.threadScene === incoming) {
        timing.drawAt = performance.now();
        const style = getComputedStyle(node);
        timing.outgoingOpacity = style.display === 'none' ? '' : style.opacity;
      }
      draw.call(this, mode, first, count);
    };
    const animate = node.animate.bind(node);
    node.animate = (keyframes, options) => {
      timing.fadeAt = performance.now();
      return animate(keyframes, options);
    };
    return timing;
  }, incoming);

  await page.locator('#prompt').press('Control+Tab');
  await expect(layer).toHaveAttribute('data-thread-scene', incoming);
  await expect.poll(() => timing.evaluate(sample => sample.fadeAt)).toBeGreaterThan(0);
  const sample = await timing.jsonValue();
  expect(sample.keyAt).toBeGreaterThan(0);
  expect(sample.drawAt - sample.keyAt, 'the first incoming draw waits for the reader').toBeGreaterThanOrEqual(HOLD_MS);
  expect(sample.fadeAt).toBeGreaterThanOrEqual(sample.drawAt);
  expect(sample.outgoingOpacity, 'the outgoing frame is opaque until the incoming draw').toBe('1');
  await expect(fade).toBeHidden();
});

test('Ctrl+Tab keeps a parked JPEG visible while two agents stream', async ({ page }) => {
  test.slow();
  const layer = sky(page), prompt = page.locator('#prompt'), incoming = previewScene('session-2');
  await openLiveSwitch(page);
  const outgoing = await parkForSwitch(page);
  const read = () => page.evaluate(() => {
    const { captures, fades, generations } = (window as any).__sky;
    return { captures, fades, generations };
  });
  const before = await read(), watch = await watchSkyCoverage(page);
  const streams = (count: number) => page.evaluate(value => { (window as any).__sky.forceStreams = value; }, count);
  await streams(2);
  await prompt.press('Control+Tab');
  await expect(layer).toHaveAttribute('data-thread-scene', incoming);
  await expect(layer).toHaveAttribute('data-sky-state', 'parked');
  await expect(layer).toHaveCSS('background-image', outgoing);
  await expect(layer).toHaveCSS('content', 'none', { pseudo: 'after' });
  expect(await read(), 'crowding keeps the WebGL context released').toEqual(before);

  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await streams(1);
  await expect.poll(() => read().then(state => state.fades), { timeout: 12_000 }).toBe(before.fades + 1);
  await expect(layer).not.toHaveAttribute('data-fading');
  await expect(sceneCanvas(page)).toBeVisible();
  const incomingStill = await parkForSwitch(page);
  expect(incomingStill).not.toBe(outgoing);

  // Both scenes now have cached stills. Measure each swap from the keydown in the page so test round trips cannot hide
  // an early swap.
  const timing = await layer.evaluateHandle((node: HTMLElement) => {
    const timing = { keyAt: 0, swapAt: 0 };
    let image = node.style.backgroundImage;
    addEventListener('keydown', event => {
      if (!event.ctrlKey || event.key !== 'Tab') return;
      timing.keyAt = performance.now();
      timing.swapAt = 0;
    }, { capture: true });
    new MutationObserver(() => {
      if (node.style.backgroundImage === image) return;
      image = node.style.backgroundImage;
      if (timing.keyAt && !timing.swapAt) timing.swapAt = performance.now();
    }).observe(node, { attributes: true, attributeFilter: ['style'] });
    return timing;
  });
  const parked = await read();
  await streams(2);
  for (const [key, scene, still] of [
    ['Control+Shift+Tab', previewScene('session-1'), outgoing],
    ['Control+Tab', incoming, incomingStill],
  ]) {
    await prompt.press(key);
    await expect(layer).toHaveAttribute('data-thread-scene', scene);
    await expect(layer).toHaveCSS('background-image', still);
    const { keyAt, swapAt } = await timing.jsonValue();
    expect(keyAt).toBeGreaterThan(0);
    expect(swapAt - keyAt, `${key} holds the outgoing still`).toBeGreaterThanOrEqual(HOLD_MS);
    await expect(sceneCanvas(page)).toBeHidden();
    expect(await read()).toEqual(parked);
  }
  const samples = await watch.evaluate(samples => { samples.stop = true; return samples; });
  expect(samples.frames).toBeGreaterThan(0);
  expect(samples.fallbackFrames, 'CSS fallback frames across the switches').toBe(0);
});

test('a theme change replaces the parked background immediately while two agents stream', async ({ page }) => {
  test.slow();
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'dark'));
  await openLiveSwitch(page);
  const layer = sky(page), root = page.locator('html'), toggle = page.locator('#theme-toggle');
  const select = async (id: string) => {
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await expect(layer).toHaveAttribute('data-thread-scene', previewScene(id));
  };
  await select('session-4');
  const prose = '#transcript .agent-message .message-content';
  await expect(page.locator(prose)).toBeVisible();
  await expect(sceneCanvas(page)).toBeVisible();
  const dark = await parkForSwitch(page), before = await frames(page);
  const streams = (count: number) => page.evaluate(value => { (window as any).__sky.forceStreams = value; }, count);
  await streams(2);
  // The sky observer is registered first. Read what it leaves behind in the same theme-mutation delivery, before paint.
  const changes = await layer.evaluateHandle((node: HTMLElement) => {
    const changes: { theme: string | undefined; image: string; overlay: string }[] = [];
    const root = document.documentElement;
    new MutationObserver(() => {
      changes.push({ theme: root.dataset.theme, image: node.style.backgroundImage, overlay: getComputedStyle(node, '::after').content });
    }).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
    return changes;
  });
  await toggle.click();
  await expect(root).toHaveAttribute('data-theme', 'light');
  expect((await changes.jsonValue())[0]).toEqual({ theme: 'light', image: '', overlay: '""' });
  await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
  await expect(layer).toHaveAttribute('data-sky-state', 'parked');
  const contrast = await worstContrast(page, [prose, '#transcript .agent-message .message-meta time']);
  expect(contrast.length).toBeGreaterThan(0);
  for (const { selector, ratio } of contrast) expect(ratio, selector).toBeGreaterThanOrEqual(4.5);
  // Switching scenes while the CSS fallback is showing must keep the refresh queued for the current scene.
  await select('session-2');
  await select('session-4');
  expect(await frames(page)).toBe(before);

  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await streams(1);
  await expect.poll(() => frames(page), { timeout: 12_000 }).toBeGreaterThan(before);
  await expect(sceneCanvas(page)).toBeVisible();
  await expect(layer).toHaveAttribute('data-gl', '');
  const light = await parkForSwitch(page);
  expect(light).not.toBe(dark);

  // With both themes cached, each toggle can replace the JPEG in the same observer delivery.
  await streams(2);
  await toggle.click();
  await expect(root).toHaveAttribute('data-theme', 'dark');
  await toggle.click();
  await expect(root).toHaveAttribute('data-theme', 'light');
  expect((await changes.jsonValue()).slice(1)).toEqual([
    { theme: 'dark', image: dark, overlay: 'none' },
    { theme: 'light', image: light, overlay: 'none' },
  ]);
  await expect(sceneCanvas(page)).toBeHidden();
});

test('switching a paused Rain sky back to light immediately reuses its cached JPEG', async ({ page }) => {
  await open(page, '18:40', 'light', 'rain');
  const layer = sky(page), root = page.locator('html'), toggle = page.locator('#theme-toggle');
  await expect(sceneCanvas(page)).toBeVisible({ timeout: 12_000 });
  const light = await parkForSwitch(page);
  expect(await layer.evaluate(async (node: HTMLElement) => {
    const image = new Image();
    image.src = node.style.backgroundImage.slice(5, -2);
    await image.decode();
    return [image.naturalWidth, image.naturalHeight];
  })).toEqual(await page.evaluate(() => (window as any).__sky.targetBuffer));

  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(layer).toHaveAttribute('data-sky-state', 'paused');
  const activity = () => page.evaluate(() => {
    const { frames, generations, captures, glLive } = (window as any).__sky;
    return { frames, generations, captures, glLive };
  });
  const before = await activity();
  await toggle.evaluate((button: HTMLButtonElement) => button.click());
  await expect(root).toHaveAttribute('data-theme', 'dark');
  await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
  await expect(sceneCanvas(page)).toBeHidden();
  expect(await activity()).toEqual({ ...before, glLive: false });

  expect(await layer.evaluate((node: HTMLElement, lightStill) => {
    const canvas = node.querySelector<HTMLCanvasElement>('canvas:not(.thread-sky-fade)')!;
    const debug = (window as any).__sky;
    const { frames, generations, captures } = debug;
    return new Promise(resolve => {
      // Sample the same mutation delivery as the sky's observer, before the next frame.
      const observer = new MutationObserver(() => {
        observer.disconnect();
        resolve({
          imageMatches: node.style.backgroundImage === lightStill,
          paused: node.dataset.skyState === 'paused',
          hidden: canvas.hidden,
          glLive: debug.glLive,
          buffer: debug.buffer,
          woke: debug.frames !== frames || debug.generations !== generations || debug.captures !== captures,
        });
      });
      observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
      document.querySelector<HTMLButtonElement>('#theme-toggle')!.click();
    });
  }, light)).toEqual({ imageMatches: true, paused: true, hidden: true, glLive: false, buffer: [0, 0], woke: false });
  await expect(root).toHaveAttribute('data-theme', 'light');
});

test('switching theme while a paused sky JPEG decodes immediately shows the graded fallback', async ({ page }) => {
  test.slow();
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'dark'));
  await page.goto('/?sky=23:00&scene=aurora');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 12_000 });
  await page.waitForFunction(() => Boolean((window as any).__sky));
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await wakeSky(page);
  const layer = sky(page), root = page.locator('html');
  const prose = '#transcript .agent-message .message-content';
  await page.locator('#navigation .task-item[data-id="session-4"]').click();
  await expect(page.locator(prose)).toBeVisible();
  await expect(sceneCanvas(page)).toBeVisible({ timeout: 12_000 });

  const pending = await layer.evaluateHandle((node: HTMLElement) => {
    const canvas = node.querySelector<HTMLCanvasElement>('canvas:not(.thread-sky-fade)')!;
    const snapshot = () => ({
      hidden: canvas.hidden,
      glLive: (window as any).__sky.glLive as boolean,
      image: node.style.backgroundImage,
      overlay: getComputedStyle(node, '::after').content,
    });
    const decode = HTMLImageElement.prototype.decode;
    let finish!: () => void;
    const gate = new Promise<void>(resolve => { finish = resolve; });
    const decodes: Promise<void>[] = [];
    HTMLImageElement.prototype.decode = function () {
      const decoded = decode.call(this);
      if (!this.src.startsWith('data:image/jpeg')) return decoded;
      const delayed = Promise.all([decoded, gate]).then(() => {});
      decodes.push(delayed);
      // Only the paused capture's decode is gated (its JPEG is encoded asynchronously, after the blur).
      HTMLImageElement.prototype.decode = decode;
      return delayed;
    };
    window.dispatchEvent(new Event('blur'));

    // Read the result in the same mutation delivery as the sky's observer, before the next frame.
    const changes: ReturnType<typeof snapshot>[] = [];
    new MutationObserver(() => changes.push(snapshot())).observe(document.documentElement, {
      attributes: true, attributeFilter: ['data-theme'],
    });
    return { decodes, finish, changes, snapshot };
  });
  await expect.poll(() => pending.evaluate(state => state.decodes.length)).toBe(1);
  await expect(layer).toHaveAttribute('data-sky-state', 'paused');
  await expect(sceneCanvas(page)).toBeVisible();
  expect(await pending.evaluate(state => state.snapshot().glLive)).toBe(true);

  // Switch themes without bringing the unfocused window back to the foreground.
  await page.locator('#theme-toggle').evaluate((button: HTMLButtonElement) => button.click());
  await expect(root).toHaveAttribute('data-theme', 'light');
  const fallback = { hidden: true, glLive: false, image: '', overlay: '""' };
  expect(await pending.evaluate(state => state.changes)).toEqual([fallback]);
  await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
  const contrast = await worstContrast(page, [prose, '#transcript .agent-message .message-meta time']);
  expect(contrast.map(({ selector }) => selector)).toContain(prose);
  for (const { selector, ratio } of contrast) expect(ratio, selector).toBeGreaterThanOrEqual(4.5);

  expect(await pending.evaluate(async state => {
    state.finish();
    await Promise.all(state.decodes);
    return state.snapshot();
  })).toEqual(fallback);
  await expect(layer).toHaveAttribute('data-sky-state', 'paused');
});

test('switching theme mid-crossfade clears the old-theme fade layer immediately', async ({ page }) => {
  test.slow();
  const incoming = previewScene('session-2'), delayed = previewScene('session-3');
  const gate = Promise.withResolvers<void>();
  await page.route(`**/src/scenes/${delayed}.ts*`, async route => { await gate.promise; await route.continue(); });
  await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'dark'));

  try {
    await openLiveSwitch(page);
    const layer = sky(page), fade = layer.locator('.thread-sky-fade'), root = page.locator('html'), toggle = page.locator('#theme-toggle');
    const compiled = () => page.evaluate(() => (window as any).__sky.compiled as string[]);
    // Precompile session-2 and return to session-1 so Ctrl+Tab enters a live crossfade held only by the reader hold.
    for (const id of ['session-2', 'session-1']) {
      await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
      await expect(layer).toHaveAttribute('data-thread-scene', previewScene(id));
      await expect.poll(compiled, { timeout: 12_000 }).toContain(previewScene(id));
      await expect(fade).toBeHidden({ timeout: 12_000 });
    }

    const probe = await layer.evaluateHandle((node: HTMLElement, targetScene: string) => {
      const fadeCanvas = node.querySelector<HTMLCanvasElement>('.thread-sky-fade')!;
      const docRoot = document.documentElement;
      const drawArrays = WebGLRenderingContext.prototype.drawArrays;
      let draws = 0, triggered = false;
      WebGLRenderingContext.prototype.drawArrays = function (mode, first, count) {
        drawArrays.call(this, mode, first, count);
        draws++;
      };
      const result: {
        before?: { fadeHidden: boolean; fadeSize: [number, number]; fading: string | null; still: string; draws: number };
        after: { theme: string | undefined; fadeHidden: boolean; fadeSize: [number, number]; fading: string | null; gl: boolean; overlay: string; draws: number }[];
      } = { after: [] };
      // Toggle theme in the same task/microtask window that Ctrl+Tab arms the held live crossfade.
      new MutationObserver(() => {
        if (triggered || node.dataset.threadScene !== targetScene) return;
        triggered = true;
        result.before = {
          fadeHidden: fadeCanvas.hidden,
          fadeSize: [fadeCanvas.width, fadeCanvas.height],
          fading: node.dataset.fading ?? null,
          still: node.style.backgroundImage,
          draws,
        };
        document.getElementById('theme-toggle')!.click();
      }).observe(node, { attributes: true, attributeFilter: ['data-thread-scene'] });
      // Registered after sky-window's observer, so each entry reflects what sky-window left before paint.
      new MutationObserver(() => {
        result.after.push({
          theme: docRoot.dataset.theme,
          fadeHidden: fadeCanvas.hidden,
          fadeSize: [fadeCanvas.width, fadeCanvas.height],
          fading: node.dataset.fading ?? null,
          gl: node.hasAttribute('data-gl'),
          overlay: getComputedStyle(node, '::after').content,
          draws,
        });
      }).observe(docRoot, { attributes: true, attributeFilter: ['data-theme'] });
      return result;
    }, incoming);

    // 1) Mid-live-crossfade while holding() is true (heldScene !== null, stillUrl === ''):
    //    theme flip must cancel the fade, clear the hold, and repaint immediately in the new theme.
    await page.locator('#prompt').press('Control+Tab');
    await expect(root).toHaveAttribute('data-theme', 'light');
    await expect(layer).toHaveAttribute('data-thread-scene', incoming);
    const heldSwitch = await probe.jsonValue();
    expect(heldSwitch.before).toBeTruthy();
    expect(heldSwitch.before!.fadeHidden, 'outgoing dark frame was held before the theme flip').toBe(false);
    expect(heldSwitch.before!.fadeSize[0]).toBeGreaterThan(0);
    expect(heldSwitch.before!.fadeSize[1]).toBeGreaterThan(0);
    expect(heldSwitch.before!.still).toBe('');
    expect(heldSwitch.after[0]).toMatchObject({
      theme: 'light',
      fadeHidden: true,
      fadeSize: [0, 0],
      fading: null,
      gl: true,
      overlay: 'none',
    });
    expect(heldSwitch.after[0].draws, 'theme flip repainted immediately instead of returning early on hold').toBeGreaterThan(heldSwitch.before!.draws);
    await expect(fade).toBeHidden();
    const lightContrast = await worstContrast(page, ['#transcript .message-content', '.workspace-header .preview-status']);
    expect(lightContrast.length).toBeGreaterThan(0);
    for (const { selector, ratio } of lightContrast) expect(ratio, `light after mid-hold flip ${selector}`).toBeGreaterThanOrEqual(4.5);

    // 2) Mid-live-crossfade while the incoming shader is still blocked (program === undefined):
    //    theme flip must hide the light-theme fade layer and immediately drop to the dark graded CSS fallback.
    await page.locator('#navigation .task-item[data-id="session-3"]').click();
    await expect(layer).toHaveAttribute('data-thread-scene', delayed);
    await expect(fade).toBeVisible();
    await expect(fade).toHaveCSS('opacity', '1');
    await toggle.click();
    await expect(root).toHaveAttribute('data-theme', 'dark');
    const blockedSwitch = (await probe.jsonValue()).after[1];
    expect(blockedSwitch).toMatchObject({
      theme: 'dark',
      fadeHidden: true,
      fadeSize: [0, 0],
      fading: null,
      gl: false,
      overlay: '""',
    });
    await expect(fade).toBeHidden();
    await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
    for (const { ink, ratio } of await fallbackGradientContrast(page))
      expect(ratio, `dark fallback after mid-crossfade flip ${ink}`).toBeGreaterThanOrEqual(4.5);
    const darkContrast = await worstContrast(page, ['#transcript .message-content', '.workspace-header .preview-status']);
    expect(darkContrast.length).toBeGreaterThan(0);
    for (const { selector, ratio } of darkContrast) expect(ratio, `dark after mid-crossfade flip ${selector}`).toBeGreaterThanOrEqual(4.5);

    // Once the delayed shader arrives, it draws in the new dark theme with the fade layer still cleared.
    gate.resolve();
    await expect(layer).toHaveAttribute('data-gl', '', { timeout: 12_000 });
    await expect(sceneCanvas(page)).toBeVisible();
    await expect(fade).toBeHidden();
  } finally {
    gate.resolve();
  }
});

test('typing then Ctrl+Tab keeps the parked sky opaque until the incoming scene draws', async ({ page }) => {
  test.slow();
  const incoming = previewScene('session-2');
  const shader = Promise.withResolvers<void>();
  await page.route(`**/src/scenes/${incoming}.ts*`, async route => { await shader.promise; await route.continue(); });

  try {
    await openLiveSwitch(page);
    const layer = sky(page), prompt = page.locator('#prompt');
    const outgoing = await parkForSwitch(page), watch = await watchSkyCoverage(page);

    await prompt.press('a');
    await expect(prompt).toHaveValue('a');
    await page.keyboard.press('Control+Tab');
    await expect(page.locator('#navigation .task-item.selected')).toHaveAttribute('data-id', 'session-2');
    await expect(layer).toHaveAttribute('data-thread-scene', incoming);
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
    await watch.evaluate(async () => { await new Promise(requestAnimationFrame); await new Promise(requestAnimationFrame); });
    expect(await watch.evaluate(samples => samples.fallbackFrames), 'CSS fallback frames with shader blocked').toBe(0);
    await expect(layer).toHaveCSS('background-image', outgoing);

    const before = await frames(page);
    shader.resolve();
    await expect.poll(() => frames(page), { timeout: 12_000 }).toBeGreaterThan(before);
    await expect(layer).toHaveAttribute('data-gl', '');
    await expect(sceneCanvas(page)).toBeVisible();
    await expect(layer).not.toHaveAttribute('data-fading');
    await expect(layer).toHaveCSS('background-image', /^linear-gradient/);
    const samples = await watch.evaluate(samples => { samples.stop = true; return samples; });
    expect(samples.frames).toBeGreaterThan(0);
    expect(samples.fallbackFrames, 'CSS fallback frames across the complete switch').toBe(0);
  } finally {
    shader.resolve();
  }
});

test('a third thread switch preserves the parked JPEG and live sky blend mid-fade', async ({ page }) => {
  test.slow();
  const incoming = previewScene('session-2'), delayed = previewScene('session-3');
  const shader = Promise.withResolvers<void>(), requested = Promise.withResolvers<void>();
  await page.route(`**/src/scenes/${delayed}.ts*`, async route => {
    requested.resolve();
    await shader.promise;
    await route.continue();
  });

  try {
    await openLiveSwitch(page);
    await parkForSwitch(page);
    const layer = sky(page), fade = layer.locator('.thread-sky-fade');
    const sample = await layer.evaluateHandle(async (node: HTMLElement) => {
      const canvas = node.querySelector<HTMLCanvasElement>('canvas:not(.thread-sky-fade)')!;
      const still = new Image();
      still.src = node.style.backgroundImage.slice(5, -2);
      await still.decode();
      const expected = document.createElement('canvas');
      const blend = expected.getContext('2d', { alpha: false })!;
      const sample = { expected, opacity: 0, skyDifference: 0 };
      const animate = canvas.animate;
      canvas.animate = function (keyframes, options) {
        canvas.animate = animate;
        const animation = animate.call(canvas, keyframes, options);
        animation.pause();
        // On the production easing curve this leaves the live canvas at roughly 12.5% opacity.
        animation.currentTime = Number(animation.effect!.getComputedTiming().duration) * .165;
        sample.opacity = Number(getComputedStyle(canvas).opacity);
        expected.width = canvas.width;
        expected.height = canvas.height;
        const width = expected.width, height = expected.height;
        blend.drawImage(canvas, 0, 0);
        const livePixels = blend.getImageData(0, 0, width, height).data;
        blend.drawImage(still, 0, 0, width, height);
        blend.globalAlpha = sample.opacity;
        blend.drawImage(canvas, 0, 0);
        const pixels = blend.getImageData(0, 0, width, height).data;
        for (let i = 0; i < pixels.length; i++) sample.skyDifference = Math.max(sample.skyDifference, Math.abs(pixels[i] - livePixels[i]));
        return animation;
      };
      return sample;
    });

    await page.locator('#navigation .task-item[data-id="session-2"]').click();
    await expect(layer).toHaveAttribute('data-thread-scene', incoming);
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
    await expect.poll(() => sample.evaluate(value => value.opacity)).toBeGreaterThan(.1);
    expect(await sample.evaluate(value => value.opacity)).toBeLessThan(.15);
    expect(await sample.evaluate(value => value.skyDifference), 'the Alpine still contributes to the blend').toBeGreaterThan(15);
    await page.locator('#navigation .task-item[data-id="session-3"]').click();
    await requested.promise;
    await expect(layer).toHaveAttribute('data-thread-scene', delayed);
    await expect(layer).toHaveAttribute('data-gl', '');
    await expect(layer).not.toHaveAttribute('data-fading');
    await expect(fade).toBeVisible();
    expect(await sample.evaluate(({ expected }) => {
      const held = document.querySelector<HTMLCanvasElement>('.thread-sky-fade')!;
      const { width, height } = expected;
      const pixels = expected.getContext('2d')!.getImageData(0, 0, width, height).data;
      const actual = held.getContext('2d')!.getImageData(0, 0, width, height).data;
      let maxDifference = 0;
      for (let i = 0; i < pixels.length; i++) maxDifference = Math.max(maxDifference, Math.abs(pixels[i] - actual[i]));
      return maxDifference;
    }), 'the held frame preserves the visible blend while Aurora loads').toBeLessThanOrEqual(2);

    const before = await frames(page);
    shader.resolve();
    await expect.poll(() => frames(page), { timeout: 12_000 }).toBeGreaterThan(before);
    await expect(fade).toBeHidden();
  } finally {
    shader.resolve();
  }
});

test('switching threads while the outgoing park JPEG decodes keeps the live sky covered', async ({ page }) => {
  test.slow();
  const incoming = previewScene('session-2'), shader = Promise.withResolvers<void>();
  await page.route(`**/src/scenes/${incoming}.ts*`, async route => { await shader.promise; await route.continue(); });

  try {
    await openLiveSwitch(page);
    const layer = sky(page), fade = layer.locator('.thread-sky-fade');
    const pending = await page.evaluateHandle(() => {
      const decode = HTMLImageElement.prototype.decode;
      const gate = Promise.withResolvers<void>();
      let pending: Promise<void> | undefined;
      HTMLImageElement.prototype.decode = function () {
        const decoded = decode.call(this);
        if (!this.src.startsWith('data:image/jpeg')) return decoded;
        HTMLImageElement.prototype.decode = decode;
        pending = Promise.all([decoded, gate.promise]).then(() => {});
        return pending;
      };
      (window as any).__sky.parkAfterMs = 0;
      return { started: () => !!pending, finish: () => { gate.resolve(); return pending; } };
    });
    await expect.poll(() => pending.evaluate(state => state.started())).toBe(true);
    await expect(layer).toHaveAttribute('data-sky-state', 'parked');
    await expect(layer).toHaveAttribute('data-gl', '');
    await expect(sceneCanvas(page)).toBeVisible();
    expect(await layer.evaluate(node => (node as HTMLElement).style.backgroundImage)).toBe('');

    const watch = await watchSkyCoverage(page);
    await page.locator('#navigation .task-item[data-id="session-2"]').evaluate((node: HTMLElement) => node.click());
    await expect(layer).toHaveAttribute('data-thread-scene', incoming);
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
    await watch.evaluate(async () => { await new Promise(requestAnimationFrame); await new Promise(requestAnimationFrame); });
    expect(await watch.evaluate(samples => samples.fallbackFrames), 'CSS fallback frames with shader blocked').toBe(0);
    await expect(fade).toBeVisible();
    await expect(fade).toHaveCSS('opacity', '1');
    const outgoing = await fade.evaluate((node: HTMLCanvasElement) => node.toDataURL());
    expect(outgoing).not.toBe('data:,');

    // The outgoing decode completes with the new shader still blocked. It must leave the held canvas intact.
    await pending.evaluate(state => state.finish());
    expect(await fade.evaluate((node: HTMLCanvasElement) => node.toDataURL())).toBe(outgoing);
    expect(await layer.evaluate(node => (node as HTMLElement).style.backgroundImage)).toBe('');
    await expect(fade).toBeVisible();

    const before = await frames(page);
    shader.resolve();
    await expect.poll(() => frames(page), { timeout: 12_000 }).toBeGreaterThan(before);
    await expect(sceneCanvas(page)).toBeVisible();
    await expect(fade).toBeHidden();
    const samples = await watch.evaluate(samples => { samples.stop = true; return samples; });
    expect(samples.frames).toBeGreaterThan(0);
    expect(samples.fallbackFrames, 'CSS fallback frames across the complete switch').toBe(0);
  } finally {
    shader.resolve();
  }
});
