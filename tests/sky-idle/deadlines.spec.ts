import { expect, test, type Page } from '@playwright/test';
import { sky, wakeSky, park, expectStill, holdEncodes, held, stillState, openLiveForCapture } from '../helpers/sky-idle';


test('worker failure filters thin features from the full readback into the fallback JPEG', async ({ page }) => {
  test.skip(process.env.PW_PROD === '1', 'Exercises the encoder through its development module URL.');
  await page.route('**/encoder-test', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
  await page.goto('/encoder-test');
  const result = await page.evaluate(async () => {
    const { reserveEncode } = await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
    const Native = Worker;
    const durations: number[] = [];
    const later = window.setTimeout.bind(window);
    window.setTimeout = ((fn: TimerHandler, delay?: number, ...args: unknown[]) => {
      if (typeof fn !== 'function' || fn.name !== 'resumeFilter') return later(fn, delay, ...args);
      return later(() => {
        const start = performance.now();
        fn(...args);
        durations.push(performance.now() - start);
      }, delay);
    }) as typeof window.setTimeout;
    window.Worker = class extends Native {
      override postMessage(message: unknown, transfer: Transferable[]): void {
        super.postMessage(message, transfer);
        queueMicrotask(() => this.dispatchEvent(new ErrorEvent('error', { message: 'worker failed', cancelable: true })));
      }
    };
    const readSizes: number[][] = [];
    const capture = reserveEncode(2560, 1600, new AbortController().signal)!;
    const url = await capture(1, () => ({
      isContextLost: () => false,
      readPixels: (_x: number, _y: number, width: number, height: number, _format: number, _type: number, pixels: Uint8ClampedArray) => {
        readSizes.push([width, height]);
        for (let y = 0; y < height; y++) {
          const gray = y % 5 === 0 ? 255 : y < height / 2 ? 80 : 20;
          for (let i = y * width * 4, end = i + width * 4; i < end; i += 4) {
            pixels[i] = pixels[i + 1] = pixels[i + 2] = gray;
            pixels[i + 3] = 255;
          }
        }
      },
    }) as WebGLRenderingContext, () => true);
    const image = new Image();
    image.src = url;
    await image.decode();
    const canvas = document.createElement('canvas');
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const ctx = canvas.getContext('2d')!;
    ctx.drawImage(image, 0, 0);
    return {
      readSizes, size: [canvas.width, canvas.height], durations,
      samples: [40, 280].map(y => ctx.getImageData(64, y, 1, 1).data[0]),
    };
  });
  expect(result.readSizes).toEqual([[2560, 1600]]);
  expect(result.size).toEqual([512, 320]);
  expect(result.durations.length).toBeGreaterThan(0);
  await test.info().attach('filter-slice-ms', { body: JSON.stringify(result.durations), contentType: 'application/json' });
  for (const [i, gray] of [67, 115].entries()) expect(Math.abs(result.samples[i] - gray)).toBeLessThan(5);
});

test('a capture draw that crosses its deadline skips allocation and readback', async ({ page }) => {
  await holdEncodes(page);
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  const before = await stillState(page);
  const calls = await page.evaluate(() => {
    const now = performance.now.bind(performance);
    const { drawArrays, readPixels } = WebGLRenderingContext.prototype;
    let draws = 0, reads = 0;
    WebGLRenderingContext.prototype.drawArrays = function (...args) {
      drawArrays.apply(this, args);
      draws++;
      performance.now = () => now() + 5100;
    };
    WebGLRenderingContext.prototype.readPixels = function (...args: any[]) {
      reads++;
      (readPixels as any).apply(this, args);
    };
    try { window.dispatchEvent(new Event('blur')); }
    finally {
      performance.now = now;
      WebGLRenderingContext.prototype.drawArrays = drawArrays;
      WebGLRenderingContext.prototype.readPixels = readPixels;
    }
    return { draws, reads };
  });
  expect(calls).toEqual({ draws: 1, reads: 0 });
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', captures: before.captures, shown: false });
  await expect.poll(() => park(page)).toMatchObject({ glLive: false });
  expect(await held(page)).toBe(0);
});

test('the outgoing GL deadline spans encode fallback and decode, and the current still can land afterward', async ({ page }) => {
  test.setTimeout(30_000);
  await page.addInitScript(() => {
    const Native = Worker, toBlob = HTMLCanvasElement.prototype.toBlob, decode = HTMLImageElement.prototype.decode;
    const getContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, ...args: unknown[]) {
      if (type !== '2d' || !this.hasAttribute('data-capture-cover')) return (getContext as any).call(this, type, ...args);
      const w = window as any, start = performance.now();
      const live = document.querySelector('.thread-sky > canvas:first-child') as HTMLCanvasElement;
      w.__coverAfterGl = live.hidden && live.width === 0 && live.height === 0;
      const ctx = getContext.call(this, '2d', ...args as []) as CanvasRenderingContext2D;
      const put = ctx.putImageData;
      ctx.putImageData = function (image, x, y) {
        put.call(this, image, x, y);
        w.__coverMaterializeMs = performance.now() - start;
      };
      return ctx;
    } as typeof getContext;
    (window as any).Worker = class extends Native {
      constructor(url: URL, options?: WorkerOptions) {
        super(url, options);
        if (/\/(?:scenes\/gl\.ts|assets\/gl-[\w-]+\.js)/.test(String(url))) {
          this.addEventListener('message', event => event.stopImmediatePropagation());
        }
      }
    };
    HTMLCanvasElement.prototype.toBlob = function (callback, ...args) {
      toBlob.call(this, blob => setTimeout(() => callback(blob), 1800), ...args);
    };
    let heldDecode = false;
    HTMLImageElement.prototype.decode = function () {
      if (heldDecode || !this.src.startsWith('data:image/jpeg')) return decode.call(this);
      heldDecode = true;
      return decode.call(this).then(() => new Promise<void>(resolve => { (window as any).__finishDecode = resolve; }));
    };
    Object.defineProperty(window, '__sky', {
      configurable: true,
      set(sky) {
        sky.parkAfterMs = 1e9;
        sky.encodeTimeoutMs = 2500;
        Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
      },
    });
  });
  await page.goto('/?sky=23:30&scene=sky');
  // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
  await wakeSky(page);
  const canvas = sky(page).locator('canvas:not(.thread-sky-fade):not([data-capture-cover])');
  const cover = sky(page).locator('canvas[data-capture-cover]');
  await expect(canvas).toBeVisible({ timeout: 15_000 });
  await canvas.evaluate(node => {
    const w = window as any;
    const captureStart = performance.now();
    const observer = new MutationObserver(() => {
      if (!(node as HTMLCanvasElement).hidden) return;
      w.__releaseAt = performance.now() - captureStart;
      observer.disconnect();
    });
    observer.observe(node, { attributeFilter: ['hidden'] });
    window.dispatchEvent(new Event('blur'));
  });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect(canvas).toBeVisible();
  await expect.poll(() => page.evaluate(() => {
    const w = window as any;
    return typeof w.__finishDecode === 'function' && w.__sky.glLive;
  }), { timeout: 4800, intervals: [50] }).toBe(true);
  await expect(canvas).toBeVisible();
  await expect(cover).toHaveCount(0);
  await expect.poll(() => park(page), { timeout: 1800 }).toMatchObject({ glLive: false, stillShown: false });
  await expect(cover).toBeVisible();
  await expect(sky(page)).toHaveAttribute('data-gl', '');
  const materialized = await page.evaluate(() => ({
    afterGl: (window as any).__coverAfterGl as boolean, ms: (window as any).__coverMaterializeMs as number,
  }));
  expect(materialized.afterGl).toBe(true);
  await test.info().attach('cover-materialize-ms', { body: JSON.stringify(materialized.ms), contentType: 'application/json' });
  const coverPixels = await cover.evaluate((node: HTMLCanvasElement) => {
    const ctx = node.getContext('2d')!;
    const pixel = ctx.getImageData(Math.floor(node.width / 2), Math.floor(node.height / 2), 1, 1).data;
    return { longest: Math.max(node.width, node.height), alpha: pixel[3], light: pixel[0] + pixel[1] + pixel[2] };
  });
  expect(coverPixels.longest).toBeLessThanOrEqual(256);
  expect(coverPixels.alpha).toBe(255);
  expect(coverPixels.light).toBeGreaterThan(0);
  const elapsed = await page.evaluate(() => (window as any).__releaseAt as number);
  expect(elapsed).toBeGreaterThanOrEqual(4900);
  expect(elapsed).toBeLessThan(5600);
  expect((await stillState(page)).pending).not.toBe('');
  await page.evaluate(() => (window as any).__finishDecode());
  await expect.poll(() => park(page)).toMatchObject({ glLive: false, stillShown: true });
  await expect(cover).toHaveCount(0);
  await expectStill(page, true);
});
