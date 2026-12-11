import { expect, test, type Page } from '@playwright/test';
import { sky, wakeSky, open, frames, paints, instrumentSky, skyCalls, resetCalls, park, openParked, stillUrl, expectStill, expectParked, expectParkedQuiet, expectSilent, held } from '../helpers/sky-idle';


test('an idle restored thread holds no WebGL context and paints nothing until real activity, then parks after its settle', async ({ page }) => {
  test.setTimeout(30_000);
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => skyCalls(page).then(calls => calls.readyAt)).toBeGreaterThan(0);
  // Past where a timed startup gate would have opened (~1.2 s after the ready mark): the graded CSS sky, nothing else.
  await page.waitForTimeout(2000);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'deferred');
  expect((await skyCalls(page)).contexts.length, 'no WebGL context at rest').toBe(0);
  expect(await page.evaluate(() => (window as any).__sky.booted), 'the gate stays shut at rest').toBe(false);
  await expectSilent(page, 700);
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await page.waitForTimeout(800);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'deferred');
  expect(await park(page)).toMatchObject({ frames: 0, generations: 0 });
  expect((await skyCalls(page)).contexts).toEqual([]);
  expect(await page.evaluate(() => (window as any).__sky.shaders)).toEqual([]);
  await page.locator('#transcript').evaluate(node => node.removeAttribute('data-running'));
  // The pointer over the sky is real activity: the gate opens, the sky animates, then rests and parks on its still.
  await wakeSky(page);
  expect((await skyCalls(page)).contexts.length).toBeGreaterThan(0);
  await expectParkedQuiet(page);
  await expectSilent(page, 1500);
});

test('idle thread switches update the cold CSS scene, then crossfade after a pointer wake', async ({ page }) => {
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  const layer = sky(page);
  const row = (id: string) => page.locator(`#navigation .task-item[data-id="${id}"]`);
  const gradient = () => layer.evaluate(node => getComputedStyle(node).backgroundImage);
  const booted = () => page.evaluate(() => (window as any).__sky.booted as boolean);
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await expect.poll(() => skyCalls(page).then(calls => calls.readyAt)).toBeGreaterThan(0);
  await expect(layer).toHaveAttribute('data-sky-state', 'deferred');
  const homeScene = (await layer.getAttribute('data-thread-scene'))!, homeGradient = await gradient();
  expect(homeGradient).toMatch(/^linear-gradient/);

  await row('session-2').click();
  await expect(layer).not.toHaveAttribute('data-thread-scene', homeScene);
  const awayGradient = await gradient();
  expect(awayGradient).toMatch(/^linear-gradient/);
  expect(awayGradient).not.toBe(homeGradient);
  await expect(layer).toHaveAttribute('data-sky-state', 'deferred');

  await row('session-1').click();
  await expect(layer).toHaveAttribute('data-thread-scene', homeScene);
  expect(await gradient()).toBe(homeGradient);
  await expect(layer).toHaveAttribute('data-sky-state', 'deferred');
  expect(await booted()).toBe(false);
  expect((await skyCalls(page)).contexts).toHaveLength(0);

  await wakeSky(page);
  expect(await booted()).toBe(true);
  await expect(layer).toHaveAttribute('data-gl', '');
  expect((await skyCalls(page)).contexts).toHaveLength(1);

  const fades = () => page.evaluate(() => (window as any).__sky.fades as number);
  const before = await fades();
  await row('session-2').click();
  await expect.poll(fades).toBe(before + 1);
  expect((await skyCalls(page)).contexts).toHaveLength(1);
});

test('switching threads during one stream keeps a cold sky on CSS until the pointer wakes it', async ({ page }) => {
  await instrumentSky(page);
  await page.goto('/?sky=12:00&slowturn');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await expect.poll(() => skyCalls(page).then(calls => calls.readyAt)).toBeGreaterThan(0);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'deferred');
  const scene = await sky(page).getAttribute('data-thread-scene');
  expect((await skyCalls(page)).contexts).toEqual([]);

  await prompt.fill('Keep streaming while I switch threads');
  await prompt.press('Enter');
  await expect(page.locator('#transcript')).toHaveAttribute('data-running', '');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(sky(page)).not.toHaveAttribute('data-thread-scene', scene!);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'deferred');
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  expect(await page.evaluate(() => (window as any).__sky.booted)).toBe(false);
  expect((await skyCalls(page)).contexts).toEqual([]);

  await wakeSky(page);
  await expect.poll(() => park(page)).toMatchObject({ glLive: true, generations: 1 });
  expect((await skyCalls(page)).contexts).toHaveLength(1);
});

test('a crowded startup stays on the CSS sky through pointer movement and crowd thinning', async ({ page }) => {
  await instrumentSky(page);
  await page.addInitScript(() => {
    Object.defineProperty(window, '__sky', {
      configurable: true,
      set(sky) {
        sky.forceStreams = 2;
        Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
      },
    });
  });
  await page.goto('/?sky=12:00&scene=sky');
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked', { timeout: 15_000 });
  await page.mouse.move(700, 600);
  await expectSilent(page, 500);
  expect((await skyCalls(page)).contexts).toEqual([]);
  expect(await page.evaluate(() => (window as any).__sky.shaders)).toEqual([]);
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);

  await expect.poll(() => skyCalls(page).then(calls => calls.readyAt)).toBeGreaterThan(0);
  await page.evaluate(() => {
    // A pointer wake is deferred while crowded. Let the crowd thin with that wake still pending.
    document.querySelector('.main-pane')!.dispatchEvent(new PointerEvent('pointermove', {
      pointerType: 'mouse', clientX: 700, clientY: 600,
    }));
    (window as any).__sky.forceStreams = 1;
  });
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  expect(await page.evaluate(() => (window as any).__sky.booted)).toBe(false);
  expect((await skyCalls(page)).contexts).toHaveLength(0);
});

test('a run leaves the parked sky alone until the pointer wakes it', async ({ page }) => {
  test.setTimeout(40_000);
  await openParked(page);
  await expectParked(page);
  const before = await park(page);
  const contexts = (await skyCalls(page)).contexts.length;
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expectSilent(page, 800);
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
  await page.mouse.move(700, 600);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind'))).toBeGreaterThan(0);
  // The context comes back on the same canvas and the live canvas takes over from the still.
  await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true, stillShown: false });
  const live = await park(page);
  expect(live.generations, 'the released context was restored').toBeGreaterThan(before.generations);
  expect(live.frames, 'the run animates the sky').toBeGreaterThan(before.frames);
  await page.waitForTimeout(1500);
  await expect(sky(page)).not.toHaveAttribute('data-sky-state', 'parked');
  // The run ends: the wind falls, the sky rests PARK_AFTER_MS and parks, giving WebGL back.
  await page.locator('#transcript').evaluate(node => node.removeAttribute('data-running'));
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind')), { timeout: 5000 }).toBe(0);
  await expectParked(page);
  await expectSilent(page, 1500);
});

test('the pointer over the sky wakes it, and it parks again once the pointer rests; typing never wakes it', async ({ page }) => {
  test.setTimeout(30_000);
  await openParked(page);
  await expectParked(page);
  // Typing in the composer is the reader's: it holds an animating sky, and never wakes a parked one.
  await page.locator('#prompt').focus();
  await resetCalls(page);
  await page.keyboard.type('quiet please', { delay: 30 });
  expect((await skyCalls(page)).frames + (await skyCalls(page)).timers, 'keystrokes schedule nothing on a parked sky').toBe(0);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  const before = await park(page);
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 6 });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await expect.poll(() => park(page).then(state => state.frames)).toBeGreaterThan(before.frames + 2);
  expect((await park(page)).glLive).toBe(true);
  await expectParked(page);
  await expectSilent(page, 1000);
});

test('two rain wakes reuse the parked JPEG and compile only rain', async ({ page }) => {
  await page.addInitScript(() => {
    // Exercise the idle path even in a browser that does not supply this API.
    window.requestIdleCallback ??= callback => window.setTimeout(() => callback({ didTimeout: false, timeRemaining: () => 50 }), 0);
    window.cancelIdleCallback ??= id => window.clearTimeout(id);
    const fragments = new WeakSet<WebGLShader>();
    const { createShader, compileShader } = WebGLRenderingContext.prototype;
    let compiles = 0;
    Object.defineProperty(window, '__fragmentCompiles', { get: () => compiles });
    WebGLRenderingContext.prototype.createShader = function (type) {
      const shader = createShader.call(this, type);
      if (shader && type === this.FRAGMENT_SHADER) fragments.add(shader);
      return shader;
    };
    WebGLRenderingContext.prototype.compileShader = function (shader) {
      if (fragments.has(shader)) compiles++;
      compileShader.call(this, shader);
    };
  });
  const state = () => page.evaluate(() => {
    const s = (window as any).__sky;
    return { captures: s.captures as number, hits: s.stillHits as number, shaders: s.shaders as string[], compiles: (window as any).__fragmentCompiles as number };
  });
  await page.goto('/?sky=12:00&scene=rain');
  await expect(page.locator('#prompt')).toBeEnabled();
  // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
  await wakeSky(page);
  await expect.poll(() => park(page), { timeout: 10_000 }).toMatchObject({ parked: true, stillShown: true, glLive: false });
  const firstUrl = await stillUrl(page), first = await state();
  expect(firstUrl).toMatch(/^data:image\/jpeg;base64,/);
  expect(first).toMatchObject({ captures: 1, shaders: ['rain'], compiles: 1 });

  for (let cycle = 0; cycle < 2; cycle++) {
    await page.mouse.move(700 + 30 * cycle, 610);
    await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true, stillShown: false });
    await expect.poll(() => park(page), { timeout: 10_000 }).toMatchObject({ parked: true, stillShown: true, glLive: false });
    expect(await stillUrl(page)).toBe(firstUrl);
  }
  const after = await state();
  expect(after.compiles).toBeLessThanOrEqual(3);
  expect(after).toMatchObject({ captures: 1, shaders: ['rain'] });
  expect(after.hits).toBeGreaterThanOrEqual(first.hits + 2);
});

test('a blur, a hidden document or Settings over the thread park the sky at once and release WebGL', async ({ page }) => {
  test.setTimeout(30_000);
  await openParked(page);
  const wakeLive = async (): Promise<void> => {
    await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
    await page.mouse.move(700, 600);
    await expect.poll(() => park(page)).toMatchObject({ glLive: true });
  };
  await wakeLive();
  // Blurred: paused with the frame kept as the still, the context released, nothing scheduled.
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => park(page)).toMatchObject({ glLive: false, stillShown: true });
  await expectSilent(page, 800);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await expect.poll(() => park(page)).toMatchObject({ glLive: true });
  // Hidden.
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => park(page)).toMatchObject({ glLive: false, stillShown: true });
  await expectSilent(page, 800);
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(() => park(page)).toMatchObject({ glLive: true });
  // Covered by Settings.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => park(page)).toMatchObject({ glLive: false, stillShown: true });
  await expectSilent(page, 800);
});

for (const mode of ['reduced motion', 'Still sky']) test(`${mode} starts with the CSS sky and never opens WebGL`, async ({ page }) => {
  if (mode === 'reduced motion') await page.emulateMedia({ reducedMotion: 'reduce' });
  else await page.addInitScript(() => localStorage.setItem('pandacode.sky.still', '1'));
  await instrumentSky(page);
  await page.goto('/?sky=12:00&scene=sky');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static', { timeout: 15_000 });
  await expect.poll(() => park(page)).toMatchObject({ parked: true, stillShown: false, glLive: false, generations: 0 });
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 5 });
  await expectSilent(page, 1000);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static');
  expect((await skyCalls(page)).contexts).toEqual([]);
});


test('a switch while parked paints and reads back nothing of the old scene: the new one fades in over its still', async ({ page }) => {
  test.setTimeout(60_000);
  // Every 2D drawImage the sky's module makes (the live crossfade's copy of the WebGL frame) is counted.
  await page.addInitScript(() => {
    const w = window as any, drawImage = CanvasRenderingContext2D.prototype.drawImage;
    w.__copies = 0;
    CanvasRenderingContext2D.prototype.drawImage = function (this: CanvasRenderingContext2D, ...args: unknown[]) {
      if (/\/src\/sky-(window|still|capture|governor|preview-hooks)\.ts/.test(new Error().stack ?? '')) w.__copies++;
      return (drawImage as any).apply(this, args);
    } as typeof drawImage;
  });
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await expectParked(page);
  const ids = await page.locator('#navigation .task-item[data-id]').evaluateAll(nodes => nodes.map(node => (node as HTMLElement).dataset.id!));
  type Probe = { scene: string; fades: number; captures: number; copies: number };
  const probe = () => page.evaluate(() => {
    const s = (window as any).__sky;
    return { scene: s.scene, fades: s.fades, captures: s.captures, copies: (window as any).__copies } as Probe;
  });
  for (const id of ids) {
    const before = await probe();
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await page.waitForTimeout(50);
    const after = await probe();
    // The same scene: nothing to switch, and the sky stays parked on its still.
    if (after.scene === before.scene) { await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked'); continue; }
    expect(after.copies, 'no copy of the old scene’s frame').toBe(before.copies);
    expect(after.captures, 'and no new still of it').toBe(before.captures);
    // The context comes back, the new scene compiles without blocking, and its first live frame fades in over the still.
    await expect.poll(() => probe().then(state => state.fades), { timeout: 5000 }).toBe(before.fades + 1);
    await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true, stillShown: false });
    await expect(sky(page)).not.toHaveAttribute('data-fading', { timeout: 2000 });
    expect(await page.evaluate(() => (window as any).__sky.still), 'the old still goes once the fade ends').toBe('');
    expect((await probe()).copies, 'still no readback').toBe(before.copies);
    // And it parks again on the new scene's still.
    await expectParked(page);
    return;
  }
  throw new Error('no listed thread shows another scene');
});

test('memory shed replaces the parked canvas and the next pointer wake paints on a fresh context', async ({ page }) => {
  test.setTimeout(40_000);
  await openParked(page);
  await expectParkedQuiet(page);
  const canvas = sky(page).locator('canvas:not(.thread-sky-fade)');
  const oldCanvas = await canvas.elementHandle();
  const before = await park(page), contexts = (await skyCalls(page)).contexts.length;
  const jpeg = await stillUrl(page);
  const kept = () => page.evaluate(() => (window as any).__sky.kept.count as number);
  const shed = () => page.evaluate(() => window.dispatchEvent(new Event('pandacode:memory-shed')));

  await shed();
  expect(await oldCanvas!.evaluate(node => node.isConnected)).toBe(false);
  await expect(canvas).toBeHidden();
  expect(await stillUrl(page)).toBe(jpeg);
  expect(await kept()).toBe(1);
  expect(await park(page)).toEqual(before);
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
  await oldCanvas!.dispose();

  // A theme change without a cached still shows the CSS sky. The hidden JPEG can now be evicted.
  await page.evaluate(() => {
    const root = document.documentElement;
    root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
  });
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  await shed();
  expect(await kept()).toBe(0);

  await page.locator('.main-pane').evaluate(pane => {
    const rect = pane.getBoundingClientRect();
    pane.dispatchEvent(new PointerEvent('pointermove', {
      pointerType: 'mouse', bubbles: true, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
    }));
  });
  await expect(canvas).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => park(page)).toMatchObject({ glLive: true, generations: before.generations + 1 });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts + 1);
  expect((await park(page)).frames).toBeGreaterThan(before.frames);
});

test('a crowd thinning after a long-idle thread switch keeps the graded CSS sky parked', async ({ page }) => {
  test.setTimeout(40_000);
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await expectParkedQuiet(page);
  const scene = await sky(page).getAttribute('data-thread-scene');
  await page.evaluate(() => { (window as any).__sky.forceStreams = 2; });
  await page.locator('#prompt').press('Control+Tab');
  await expect(sky(page)).not.toHaveAttribute('data-thread-scene', scene!);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  await expect(page.locator('#transcript')).not.toHaveAttribute('data-running');
  await expect(sky(page)).toHaveCSS('background-image', /^url\("data:/);
  const before = await park(page), contexts = (await skyCalls(page)).contexts.length;
  await page.evaluate(() => {
    const now = performance.now;
    performance.now = () => now.call(performance) + 6000; // Past twice the default 2500 ms park delay.
    try { (window as any).__sky.forceStreams = 1; }
    finally { performance.now = now; }
  });
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  await expectSilent(page, 400);
  expect(await park(page)).toEqual({ ...before, stillShown: false });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
});

test('two streaming agents keep the sky parked on its still, and one left wakes it', async ({ page }) => {
  test.setTimeout(40_000);
  await openParked(page);
  await expectParked(page);
  const before = await park(page), contexts = (await skyCalls(page)).contexts.length;
  await page.evaluate(() => { (window as any).__sky.forceStreams = 2; });
  // A run and the pointer both ask it to wake: crowded, it stays parked and schedules nothing.
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 6 });
  await expectSilent(page, 1000);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  expect(await park(page)).toMatchObject({ parked: true, glLive: false, generations: before.generations });
  expect((await skyCalls(page)).contexts.length, 'no WebGL context while crowded').toBe(contexts);
  await expectStill(page);
  // One stream left (this pane's run): the sky wakes and animates it.
  await page.evaluate(() => { (window as any).__sky.forceStreams = null; });
  await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  // A second stream starts while it animates: it parks on its still at once and gives WebGL back.
  await page.evaluate(() => { (window as any).__sky.forceStreams = 2; });
  await expectParked(page);
});

test('a wake while the reader types waits for the hold to lift', async ({ page }) => {
  test.setTimeout(30_000);
  await openParked(page);
  await expectParked(page);
  // A keystroke in the composer and a pointer move in the same moment: the wake waits out the hold.
  const held = await page.evaluate(async () => {
    document.querySelector('#prompt')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }));
    const pane = document.querySelector('.main-pane')!;
    const rect = pane.getBoundingClientRect();
    pane.dispatchEvent(new PointerEvent('pointermove', {
      pointerType: 'mouse', bubbles: true, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
    }));
    await new Promise(resolve => setTimeout(resolve, 30));
    const s = (window as any).__sky;
    return { parked: s.parked as boolean, glLive: s.glLive as boolean, state: document.querySelector('.thread-sky')!.getAttribute('data-sky-state') };
  });
  expect(held, 'still parked inside the hold').toEqual({ parked: true, glLive: false, state: 'parked' });
  // Then it wakes on its own, with no further input.
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving', { timeout: 2000 });
  await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true });
});

test('threads showing the same scene share one still: going back parks on the kept one, and nothing is encoded twice', async ({ page }) => {
  test.setTimeout(60_000);
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await expectParked(page);
  // A shorter rest, so each look at a scene is brief (setting it wakes the sky; it parks again on the same kept still).
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 800; });
  await expectParked(page);
  const counts = () => page.evaluate(() => { const s = (window as any).__sky; return { scene: s.scene as string, captures: s.captures as number, hits: s.stillHits as number }; });
  const first = await counts(), firstUrl = await stillUrl(page);
  expect(first.captures, 'one still encoded for the first scene').toBe(1);
  const rows = await page.locator('#navigation .task-item[data-id]').evaluateAll(nodes => nodes.map(node => (node as HTMLElement).dataset.id!));
  const open = async (id: string) => {
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await page.waitForTimeout(50);
    return (await counts()).scene;
  };
  // The thread showing the first scene, and one showing another.
  let home = '', other = '';
  for (const id of rows) {
    const scene = await open(id);
    if (scene === first.scene && !home) home = id;
    if (scene !== first.scene && !other) other = id;
    if (home && other) break;
  }
  expect(home && other, 'two listed threads with different scenes').toBeTruthy();
  await open(other);
  await expectParked(page);
  const away = await counts();
  expect(away.scene).not.toBe(first.scene);
  // Back to the first scene: it wakes, carries on from its kept still, and parks on that very data URL.
  await open(home);
  await expect.poll(() => park(page)).toMatchObject({ parked: false });
  await expectParked(page);
  expect(await stillUrl(page), 'the kept still, shared').toBe(firstUrl);
  const back = await counts();
  expect(back.captures, 'nothing encoded for a scene that already has its still').toBe(away.captures);
  expect(back.hits).toBeGreaterThan(away.hits);
});

test('a parked sky whose still is kept takes it without touching WebGL', async ({ page }) => {
  test.setTimeout(40_000);
  await openParked(page);
  await expectParked(page);
  const first = await stillUrl(page), before = await park(page);
  const encoded = () => page.evaluate(() => (window as any).__sky.captures as number);
  const captures = await encoded();
  // Without a still for the other theme, the graded CSS sky takes over.
  const theme = await page.evaluate(() => document.documentElement.getAttribute('data-theme'));
  const contexts = (await skyCalls(page)).contexts.length;
  await page.evaluate(next => document.documentElement.setAttribute('data-theme', next), theme === 'dark' ? 'light' : 'dark');
  await expect(sky(page)).toHaveCSS('background-image', /^linear-gradient/);
  expect(await park(page)).toMatchObject({ parked: true, glLive: false, generations: before.generations });
  // …and changing back shows the kept still: no context restored, nothing painted or encoded.
  await page.evaluate(was => { if (was === null) document.documentElement.removeAttribute('data-theme'); else document.documentElement.setAttribute('data-theme', was); }, theme);
  await expect.poll(() => stillUrl(page)).toBe(first);
  await expectParked(page);
  expect(await encoded(), 'no new still').toBe(captures);
  expect((await park(page)).generations, 'no context restored for it').toBe(before.generations);
  expect((await skyCalls(page)).contexts.length).toBe(contexts);
});

test('crowd thinning after memory shed stays parked until user activity wakes WebGL', async ({ page }) => {
  test.setTimeout(40_000);
  await instrumentSky(page);
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expectParkedQuiet(page);
  const scene = await sky(page).getAttribute('data-thread-scene');
  await page.evaluate(() => { (window as any).__sky.forceStreams = 2; });
  // Trigger a crowded thread switch so crowdRefreshPending is armed.
  await page.locator('#prompt').press('Control+Tab');
  await expect(sky(page)).not.toHaveAttribute('data-thread-scene', scene!);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  const before = await park(page), contexts = (await skyCalls(page)).contexts.length;

  // Idle memory shed releases WebGL and cancels any pending passive crowd wake.
  await page.evaluate(() => window.dispatchEvent(new Event('pandacode:memory-shed')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');

  // Crowd thins 2 -> 1 without user interaction: must stay parked and create no WebGL context.
  await page.evaluate(() => {
    (window as any).__sky.forceStreams = 1;
    window.dispatchEvent(new Event('focus'));
  });
  await expectSilent(page, 600);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked');
  expect(await park(page)).toMatchObject({ parked: true, glLive: false, generations: before.generations });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);

  // Genuine user activity (pointer over the sky) wakes a fresh WebGL context.
  await page.locator('.main-pane').evaluate(pane => {
    const rect = pane.getBoundingClientRect();
    pane.dispatchEvent(new PointerEvent('pointermove', {
      pointerType: 'mouse', bubbles: true, clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
    }));
  });
  await expect.poll(() => park(page), { timeout: 10_000 }).toMatchObject({ parked: false, glLive: true, generations: before.generations + 1 });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts + 1);
});
