import { expect, test, type Page } from '@playwright/test';
import { sky, wakeSky, instrumentSky, park, openParked, stillUrl, expectParked, expectSilent, holdEncodes, held, releaseEncodes, stillState, openLiveForCapture, skyCalls } from '../helpers/sky-idle';


test('parked resizes reuse the outgoing still without restoring WebGL or encoding again', async ({ page }) => {
  await page.addInitScript(() => {
    const draw = WebGLRenderingContext.prototype.drawArrays;
    const pixels = WebGLRenderingContext.prototype.readPixels;
    const toBlob = HTMLCanvasElement.prototype.toBlob;
    const work = { draws: 0, reads: 0, main: 0 };
    (window as any).__captureWork = work;
    WebGLRenderingContext.prototype.drawArrays = function (...args) { work.draws++; draw.apply(this, args); };
    WebGLRenderingContext.prototype.readPixels = function (...args: any[]) { work.reads++; (pixels as any).apply(this, args); };
    HTMLCanvasElement.prototype.toBlob = function (...args) { work.main++; toBlob.apply(this, args); };
  });
  await openParked(page, '23:30');
  await expectParked(page);
  const work = () => page.evaluate(() => (window as any).__captureWork as { draws: number; reads: number; main: number });
  const original = await stillUrl(page), initial = await work(), viewport = page.viewportSize()!;
  const contexts = (await skyCalls(page)).contexts.length, captured = await stillState(page);
  const target = () => page.evaluate(() => (window as any).__sky.targetBuffer.join('x') as string);
  for (const step of [1, 2]) {
    const previous = await target();
    await page.setViewportSize({ ...viewport, width: viewport.width + step * 80 });
    await expect.poll(target).not.toBe(previous);
  }
  // Wait for the resize settle, then confirm it has no follow-up work.
  await page.waitForTimeout(300);
  await expectSilent(page, 300);
  expect(await stillState(page)).toEqual(captured);
  expect(await stillUrl(page)).toBe(original);
  expect(await work()).toEqual(initial);
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
  expect(await park(page)).toMatchObject({ parked: true, glLive: false, stillShown: true });
});

test('an outgoing live frame releases WebGL when its JPEG decode stalls', async ({ page }) => {
  test.setTimeout(30_000);
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  const before = await stillState(page), contexts = (await skyCalls(page)).contexts.length;
  await page.evaluate(() => {
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = function () {
      if (!this.src.startsWith('data:image/jpeg')) return decode.call(this);
      return new Promise<void>(resolve => {
        (window as any).__finishResizeDecode = resolve;
      });
    };
  });
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expect.poll(() => page.evaluate(() => typeof (window as any).__finishResizeDecode)).toBe('function');
  expect(await stillState(page)).toMatchObject({ captures: before.captures + 1, shown: false });
  expect((await stillState(page)).pending).not.toBe('');
  await expect.poll(() => stillState(page), { timeout: 7000 }).toMatchObject({ pending: '', shown: false, key: before.key });
  expect(await park(page)).toMatchObject({ parked: true, glLive: false });
  await page.evaluate(() => (window as any).__finishResizeDecode());
  expect(await stillUrl(page)).toBe('');
  expect(await stillState(page)).toMatchObject({ kept: before.kept, shown: false });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
});

test('one capacity opening captures only one of two outgoing live skies', async ({ page }) => {
  test.skip(process.env.PW_PROD === '1', 'Mounts independent skies using the development module URLs.');
  test.setTimeout(30_000);
  await holdEncodes(page, 25_000);
  await openParked(page, '23:30');
  await expect.poll(() => held(page), { timeout: 10_000 }).toBe(1);
  await releaseEncodes(page);
  await expectParked(page);
  await page.evaluate(async () => {
    const { mountSky } = await import('/src/sky-window.ts' as string) as typeof import('../../src/sky-window');
    const { reserveEncode, setStillBudget } =
      await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
    const w = window as any, main = w.__sky;
    setStillBudget(0);
    w.__waitingSkies = [0, 1].map(index => {
      const pane = document.createElement('div');
      pane.style.cssText = `position:fixed;top:${80 + index * 220}px;left:80px;width:${300 + index * 30}px;height:200px`;
      document.body.append(pane);
      const controller = mountSky(pane, pane, {
        wanted: () => true, fixedMinutes: 1410, pinnedScene: 'sky', expose: true, tileRoot: pane,
      });
      w.__sky.parkAfterMs = 1e9;
      // Start live so the parks have rendered frames to capture.
      const rect = pane.getBoundingClientRect();
      pane.dispatchEvent(new PointerEvent('pointermove', { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, pointerType: 'mouse', bubbles: true }));
      return { pane, controller, sky: w.__sky };
    });
    w.__sky = main;
    w.__fillEncodes = () => {
      const slots = Array.from({ length: 4 }, () => new AbortController());
      for (const slot of slots) {
        if (!reserveEncode(1, 1, slot.signal)) throw new Error('Expected an empty encoder');
      }
      w.__freeSlot = () => slots.shift()?.abort();
    };
  });
  const waiters = () => page.evaluate(() => (window as any).__waitingSkies.map(({ sky: s }: any) =>
    ({ shown: s.stillShown, live: s.glLive, pending: !!s.pendingCapture, generations: s.generations, captures: s.captures })));
  await expect.poll(async () => (await waiters()).every((s: any) => s.live)).toBe(true);
  const before = await waiters();
  await page.evaluate(() => {
    const w = window as any;
    w.__fillEncodes();
    for (const { sky } of w.__waitingSkies) sky.parkAfterMs = 0;
  });
  await expect.poll(async () => (await waiters()).every((s: any) => s.pending && s.live)).toBe(true);
  await page.evaluate(() => (window as any).__freeSlot());
  await expect.poll(() => held(page), { timeout: 10_000 }).toBe(1);
  expect((await waiters()).reduce((sum: number, s: any) => sum + s.captures, 0)).toBe(1);
  await releaseEncodes(page);
  await expect.poll(() => held(page), { timeout: 10_000 }).toBe(1);
  await releaseEncodes(page);
  await expect.poll(async () => (await waiters()).every((s: any, i: number) =>
    s.shown && !s.live && !s.pending && s.generations === before[i].generations && s.captures === before[i].captures + 1)).toBe(true);
});

test('byte saturation keeps the outgoing first park frame briefly and skips expired readback', async ({ page }) => {
  test.skip(process.env.PW_PROD === '1', 'Fills the encoder using its development module URL.');
  test.setTimeout(30_000);
  await instrumentSky(page);
  await page.addInitScript(() => {
    Object.defineProperty(window, '__sky', {
      configurable: true,
      set(sky) {
        sky.parkAfterMs = 1e9;
        Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
      },
    });
  });
  await page.goto('/?sky=23:30&scene=sky');
  // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-gl', '', { timeout: 15_000 });
  await expect.poll(() => park(page)).toMatchObject({ glLive: true, stillShown: false });
  await expect.poll(async () => (await park(page)).frames).toBeGreaterThan(0);
  const before = await stillState(page);
  const saturation = await page.evaluate(async () => {
    const { reserveEncode, setStillBudget } =
      await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
    setStillBudget(0);
    const first = new AbortController(), second = new AbortController(), probe = new AbortController();
    const biggest = !!reserveEncode(2304, 1600, first.signal);
    const anotherBiggest = !!reserveEncode(2560, 1600, probe.signal);
    probe.abort();
    const rest = !!reserveEncode(256, 1600, second.signal);
    (window as any).__freeBytes = () => { first.abort(); second.abort(); };
    (window as any).__sky.parkAfterMs = 0;
    return { biggest, anotherBiggest, rest };
  });
  expect(saturation).toEqual({ biggest: true, anotherBiggest: false, rest: true });
  const canvas = sky(page).locator('canvas:not(.thread-sky-fade)');
  await expect.poll(() => park(page)).toMatchObject({ parked: true, glLive: true, stillShown: false });
  await expect(canvas).toBeVisible();
  await expect(sky(page)).toHaveAttribute('data-gl', '');
  expect(await stillState(page)).toMatchObject({ captures: before.captures, shown: false });
  await expect.poll(() => park(page), { timeout: 8000 }).toMatchObject({ parked: true, glLive: false, stillShown: false });
  await expect(canvas).toBeHidden();
  await page.evaluate(() => (window as any).__freeBytes());
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', captures: before.captures, shown: false });
  await expect.poll(() => park(page)).toMatchObject({ glLive: false });
});

test('resizing a paused sky discards an outstanding worker still', async ({ page }) => {
  await holdEncodes(page, 15_000);
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => held(page)).toBe(1);
  const before = await stillState(page);
  expect(before.pending).not.toBe('');
  const target = () => page.evaluate(() => (window as any).__sky.targetBuffer.join('x') as string);
  const oldSize = await target();
  const viewport = page.viewportSize()!;
  await page.setViewportSize({ ...viewport, width: viewport.width + 238 });
  await expect.poll(target).not.toBe(oldSize);
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', shown: before.shown });
  expect(await held(page)).toBe(1);
  await releaseEncodes(page);
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', key: before.key, shown: before.shown, kept: before.kept });
  await expect.poll(() => park(page)).toMatchObject({ glLive: false });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
});

/* The commit rechecks the still's key, and DPR is not part of it (the still is drawn at STILL_RATIO per CSS pixel at any
 * DPR, scenes/gl.ts): a DPR change before the resolution query reports it leaves a paused decode current, so it lands. */
test('a paused decode lands across a DPR change, since the still does not follow the DPR', async ({ page }) => {
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  await page.evaluate(() => {
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = function () {
      if (!this.src.startsWith('data:image/jpeg')) return decode.call(this);
      return decode.call(this).then(() => new Promise<void>(resolve => { (window as any).__finishPausedDecode = resolve; }));
    };
  });
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__finishPausedDecode)).toBe('function');
  expect((await stillState(page)).pending).not.toBe('');
  const sizes = await page.evaluate(() => {
    const w = window as any, old = w.__sky.targetBuffer.join('x');
    // Change DPR before the resolution query delivers an event. Only the commit check can see it here.
    Object.defineProperty(window, 'devicePixelRatio', { configurable: true, value: 2 });
    w.__finishPausedDecode();
    return { old, next: w.__sky.targetBuffer.join('x') };
  });
  expect(sizes.next, 'the still buffer ignores the DPR').toBe(sizes.old);
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', shown: true });
  expect((await stillState(page)).key).toContain(sizes.next);
  expect(await stillUrl(page)).toMatch(/^data:image\/jpeg/);
});
