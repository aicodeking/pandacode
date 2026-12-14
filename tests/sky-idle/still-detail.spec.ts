import { expect, test, type Page } from '@playwright/test';
import { sky, record, paints, instrumentSky, Park, park, openParked, stillUrl, expectParked, stillDetail } from '../helpers/sky-idle';


/* Parked fidelity: a parked still is drawn at STILL_RATIO (0.6 buffer pixels per CSS pixel, scenes/gl.ts) whatever the
 * display's DPR, a memory trade (~1 MB decoded for a typical pane instead of the ~5 MB a DPR 2 live buffer costs), yet
 * Rain's drops and the night sky's stars and clouds keep the detail a 480 × 300 still lost. A wake draws the live buffer
 * at its own live ratio again (0.6 of the device pixels, at least 0.75 per CSS pixel). */
for (const dpr of [1, 2]) test.describe(`parked at DPR ${dpr}`, () => {
  test.use({ deviceScaleFactor: dpr });
  for (const [scene, at, theme] of [['rain', '18:40', 'light'], ['sky', '23:30', 'dark']] as const)
    test(`${scene} at ${at} (${theme}) parks on a still at the still ratio and wakes at the live size`, async ({ page }) => {
      test.setTimeout(30_000);
      await instrumentSky(page);
      await page.addInitScript(value => localStorage.setItem('pandacode.theme', value), theme);
      await page.addInitScript(() => {
        const read = WebGLRenderingContext.prototype.readPixels;
        WebGLRenderingContext.prototype.readPixels = function (...args: any[]) {
          (read as any).apply(this, args);
          const [, , width, height, , , pixels] = args;
          if (pixels instanceof Uint8ClampedArray) {
            (window as any).__sameFrame = { width, height, rgba: pixels.slice() };
          }
        };
      });
      await page.goto(`/?sky=${at}&scene=${scene}`);
      await expect(page.locator('#prompt')).toBeEnabled();
      await expectParked(page);
      expect(await page.evaluate(() => devicePixelRatio)).toBe(dpr);
      const pane = await sky(page).evaluate(node => [node.clientWidth, node.clientHeight]);
      const stillRatio = .6, liveRatio = Math.max(.75, .6 * dpr), detail = await stillDetail(page);
      expect(Math.abs(detail.width - pane[0] * stillRatio), 'still width follows the pane at the still ratio, whatever the DPR').toBeLessThanOrEqual(1);
      expect(Math.abs(detail.height - pane[1] * stillRatio), 'still height follows the pane at the still ratio, whatever the DPR').toBeLessThanOrEqual(1);
      expect(detail.sharp, 'detail a 480 × 300 still would lose').toBeGreaterThan(detail.soft * 3);
      const error = await sky(page).evaluate(async node => {
        const { width, height, rgba } = (window as any).__sameFrame as { width: number; height: number; rgba: Uint8ClampedArray };
        const image = new Image();
        image.src = (node as HTMLElement).style.backgroundImage.slice(5, -2);
        await image.decode();
        const decoded = new OffscreenCanvas(width, height).getContext('2d')!;
        decoded.drawImage(image, 0, 0);
        const jpeg = decoded.getImageData(0, 0, width, height).data;
        let error = 0, samples = 0;
        for (let y = 0; y < height; y += 7) for (let x = 0; x < width; x += 7) {
          const top = (y * width + x) * 4, bottom = ((height - 1 - y) * width + x) * 4;
          for (let c = 0; c < 3; c++) error += Math.abs(jpeg[top + c] - rgba[bottom + c]);
          samples += 3;
        }
        return error / samples;
      });
      expect(error, 'mean RGB error against the exact captured frame in top-down order').toBeLessThan(3);
      // Wake: the live buffer is drawn at the live ratio (the governor locked at full scale), not the still's.
      await page.evaluate(() => { const s = (window as any).__sky; s.fixedScale = true; s.parkAfterMs = 1e9; });
      await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true, stillShown: false });
      const live = await page.evaluate(() => (window as any).__sky.buffer as [number, number]);
      expect(Math.abs(live[0] - pane[0] * liveRatio), 'the live buffer width follows the live ratio').toBeLessThanOrEqual(1);
      expect(Math.abs(live[1] - pane[1] * liveRatio), 'the live buffer height follows the live ratio').toBeLessThanOrEqual(1);
      // Park again: the same size, the same fidelity.
      await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
      await expectParked(page);
      expect((await stillDetail(page)).width).toBe(detail.width);
    });
});

test('a DPR change while parked keeps the still: its size and key do not follow the DPR', async ({ page, browserName }) => {
  test.skip(browserName !== 'chromium', 'changes the device scale over CDP');
  test.setTimeout(30_000);
  // Headless Chrome changes devicePixelRatio and the `resolution` media query's answer under a CDP override but never
  // dispatches the query's `change` event, which a display move does dispatch: record the sky's resolution listeners so
  // the spec can deliver it.
  await page.addInitScript(() => {
    const add = MediaQueryList.prototype.addEventListener, listeners = new Map<MediaQueryList, EventListener>();
    MediaQueryList.prototype.addEventListener = function (this: MediaQueryList, type: string, listener: any, options?: any) {
      if (type === 'change' && this.media.includes('resolution')) listeners.set(this, listener);
      return add.call(this, type, listener, options);
    } as typeof add;
    (window as any).__dprChanged = () => { for (const [query, listener] of [...listeners]) if (!query.matches) { listeners.delete(query); listener(new Event('change')); } };
  });
  await openParked(page, '23:30');
  await expectParked(page);
  const state = () => page.evaluate(() => { const s = (window as any).__sky; return { captures: s.captures as number, hits: s.stillHits as number, kept: s.kept.count as number }; });
  const first = await stillUrl(page), one = await stillDetail(page), before = await state();
  const viewport = page.viewportSize()!, cdp = await page.context().newCDPSession(page);
  const scaleTo = async (deviceScaleFactor: number) => {
    await cdp.send('Emulation.setDeviceMetricsOverride', { ...viewport, deviceScaleFactor, mobile: false });
    await expect.poll(() => page.evaluate(() => devicePixelRatio)).toBe(deviceScaleFactor);
    await page.evaluate(() => (window as any).__dprChanged());
  };
  // The still is drawn at STILL_RATIO per CSS pixel at any DPR (scenes/gl.ts), so its key holds: no new capture, the
  // same still, both ways.
  const unchanged = async (label: string): Promise<void> => {
    await page.waitForTimeout(600); // past RESIZE_SETTLE_MS, when a parked resize paints again if its key changed
    await expectParked(page);
    expect(await stillUrl(page), label).toBe(first);
    expect((await state()).captures, `${label}: nothing captured`).toBe(before.captures);
    expect(await stillDetail(page), `${label}: the same size and detail`).toEqual(one);
  };
  await scaleTo(2);
  await unchanged('on DPR 2');
  await scaleTo(1);
  await unchanged('back on DPR 1');
});
