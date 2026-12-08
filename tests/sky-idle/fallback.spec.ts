import { expect, test, type Page } from '@playwright/test';
import { sky, wakeSky, frames, park, openParked, stillUrl, expectStill, expectParked, stillState } from '../helpers/sky-idle';


test('a stalled toBlob recovers the first park without another capture', async ({ page }) => {
  test.setTimeout(30_000);
  await page.addInitScript(() => {
    const Native = Worker;
    const stats = { blob: 0, url: 0, outgoing: false, finish: () => {} };
    (window as any).__fallback = stats;
    (window as any).Worker = class extends Native {
      constructor(url: string | URL, options?: WorkerOptions) {
        if (/\/(?:scenes\/gl\.ts|assets\/gl-[\w-]+\.js)/.test(String(url))) throw new Error('no worker');
        super(url, options);
      }
    };
    const toDataURL = HTMLCanvasElement.prototype.toDataURL, toBlob = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function (callback, ...args) {
      stats.blob++;
      stats.outgoing = !!document.querySelector('.thread-sky[data-gl] canvas:not(.thread-sky-fade):not([hidden])');
      toBlob.call(this, blob => { stats.finish = () => callback(blob); }, ...args);
    };
    HTMLCanvasElement.prototype.toDataURL = function (...args) { stats.url++; return toDataURL.apply(this, args); };
    Object.defineProperty(window, '__sky', {
      configurable: true,
      set(sky) {
        sky.encodeTimeoutMs = 1200;
        sky.parkAfterMs = 1e9;
        Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
      },
    });
  });
  await page.goto('/?sky=23:30&scene=sky');
  // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-gl', '', { timeout: 15_000 });
  await expect.poll(async () => (await park(page)).frames).toBeGreaterThan(0);
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expect.poll(() => park(page)).toMatchObject({ parked: true, glLive: false, stillShown: true });
  await expect(sky(page).locator('canvas:not(.thread-sky-fade)')).toBeHidden();
  const captured = await stillUrl(page);
  await expectStill(page, true);
  expect(captured).toMatch(/^data:image\/jpeg;base64,/);
  expect(await page.evaluate(() => ({ ...(window as any).__fallback, finish: undefined }))).toMatchObject({ blob: 1, url: 1, outgoing: true });
  if (process.env.PW_PROD !== '1') {
    const available = () => page.evaluate(async () => {
      const { reserveEncode } = await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
      const slots = Array.from({ length: 4 }, () => new AbortController());
      try { return slots.filter(slot => reserveEncode(1, 1, slot.signal)).length; }
      finally { for (const slot of slots) slot.abort(); }
    });
    expect(await available()).toBe(3);
    await page.evaluate(() => (window as any).__fallback.finish());
    await expect.poll(available).toBe(4);
  } else {
    await page.evaluate(() => (window as any).__fallback.finish());
  }
  await expect.poll(() => stillState(page)).toMatchObject({ captures: 1, pending: '', shown: true });
  expect(await stillUrl(page)).toBe(captured);
});

for (const outcome of ['success', 'error', 'timeout'] as const) {
  test(`a stalled toBlob preserves a parked still after retry worker ${outcome}`, async ({ page }) => {
    test.setTimeout(30_000);
    await page.addInitScript(outcome => {
      const Native = Worker;
      const stats = { workers: 0, blob: 0, sync: 0, transferred: false };
      (window as any).__recovery = stats;
      (window as any).Worker = class extends Native {
        private attempt = 0;
        constructor(url: string | URL, options?: WorkerOptions) {
          super(url, options);
          if (!/\/(?:scenes\/gl\.ts|assets\/gl-[\w-]+\.js)/.test(String(url))) return;
          const attempt = this.attempt = ++stats.workers;
          this.addEventListener('message', event => {
            if (attempt === 1 || outcome !== 'success') event.stopImmediatePropagation();
          });
        }
        override postMessage(message: any, transfer: Transferable[]): void {
          super.postMessage(message, transfer);
          if (this.attempt !== 2 || stats.transferred) return;
          stats.transferred = message.pixels.byteLength === 0;
          if (outcome === 'error') queueMicrotask(() => {
            this.dispatchEvent(new ErrorEvent('error', { message: 'retry failed', cancelable: true }));
          });
        }
      };
      HTMLCanvasElement.prototype.toBlob = function () {
        stats.blob++;
        (window as any).__sky.encodeTimeoutMs = outcome === 'timeout' ? 600 : 15_000;
      };
      const toDataURL = HTMLCanvasElement.prototype.toDataURL;
      HTMLCanvasElement.prototype.toDataURL = function (...args) {
        stats.sync++;
        return toDataURL.apply(this, args);
      };
      Object.defineProperty(window, '__sky', {
        configurable: true,
        set(sky) {
          sky.encodeTimeoutMs = 600;
          Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
        },
      });
    }, outcome);
    await openParked(page, '23:30');
    await expectParked(page, outcome !== 'success');
    expect(await page.evaluate(() => (window as any).__recovery)).toEqual({
      workers: 2, blob: 1, sync: outcome === 'success' ? 0 : 1, transferred: true,
    });
    expect(await stillState(page)).toMatchObject({ captures: 1, pending: '', shown: true });
    if (outcome === 'success' && process.env.PW_PROD !== '1') {
      const next = await page.evaluate(async () => {
        const { reserveEncode } = await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
        const reads: number[][] = [];
        const draw = () => ({
          isContextLost: () => false,
          readPixels: (_x: number, _y: number, w: number, h: number, _format: number, _type: number, pixels: Uint8ClampedArray) => {
            reads.push([w, h]);
            pixels.fill(255);
          },
        }) as WebGLRenderingContext;
        const url = await reserveEncode(2560, 1600, new AbortController().signal)?.(1, draw, () => true);
        return { reads, jpeg: url?.startsWith('data:image/jpeg;base64,') };
      });
      expect(next).toEqual({ reads: [[512, 320]], jpeg: true });
      expect(await page.evaluate(() => (window as any).__recovery)).toMatchObject({ workers: 2, blob: 1, sync: 1 });
    }
  });
}

test('a withheld capped toBlob keeps later captures bounded until its callback arrives', async ({ page }) => {
  test.skip(process.env.PW_PROD === '1', 'Exercises the encoder through its development module URL.');
  await page.route('**/encoder-test', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
  await page.goto('/encoder-test');
  const result = await page.evaluate(async () => {
    const { reserveEncode, setEncodeTimeout } =
      await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
    const { toBlob, toDataURL } = HTMLCanvasElement.prototype;
    const worker = window.Worker;
    const width = 2560, height = 1600;
    let finishFirst: (() => void) | undefined;
    let finishAborted: BlobCallback | undefined;
    let firstCanvas: HTMLCanvasElement | undefined;
    const blobSizes: number[][] = [], readSizes: number[][] = [];
    let syncCalls = 0, roomDuringRetry: boolean | undefined;
    const probe = (w: number, h: number): boolean => {
      const slot = new AbortController();
      try { return !!reserveEncode(w, h, slot.signal); }
      finally { slot.abort(); }
    };
    const draw = (w = width, h = height) => ({
      isContextLost: () => false,
      readPixels: (_x: number, _y: number, _w: number, _h: number, _format: number, _type: number, pixels: Uint8ClampedArray) => {
        readSizes.push([_w, _h]);
        for (let i = 0; i < pixels.length; i += 4) {
          pixels[i] = Math.floor((i / 4 % w) * 220 / w);
          pixels[i + 1] = Math.floor(Math.floor(i / 4 / w) * 180 / h);
          pixels[i + 2] = 90;
          pixels[i + 3] = 255;
        }
      },
    }) as WebGLRenderingContext;
    const capture = (signal = new AbortController().signal) => reserveEncode(width, height, signal)?.(1, draw, () => true);
    window.Worker = class extends worker {
      constructor() { throw new Error('no worker'); }
    };
    HTMLCanvasElement.prototype.toBlob = function (callback, ...args) {
      blobSizes.push([this.width, this.height]);
      if (blobSizes.length === 3) { finishAborted = callback; return; }
      if (blobSizes.length !== 1) return toBlob.call(this, callback, ...args);
      firstCanvas = this;
      toBlob.call(this, blob => { finishFirst = () => callback(blob); }, ...args);
    };
    HTMLCanvasElement.prototype.toDataURL = function (...args) {
      syncCalls++;
      if (syncCalls === 1) roomDuringRetry = probe(1, 1);
      return toDataURL.apply(this, args);
    };
    try {
      setEncodeTimeout(400);
      const retry = await capture();
      const backingSize = [firstCanvas?.width, firstCanvas?.height];
      const roomWithStalledSnapshot = probe(width, height);
      const whileStalled = [await capture(), await capture()];
      // Only now deliver the original callback. It must free its reservation and restore async fallback.
      await new Promise<void>((resolve, reject) => {
        const deadline = performance.now() + 3000;
        const check = () => {
          if (finishFirst) { finishFirst(); finishFirst(); resolve(); }
          else if (performance.now() > deadline) reject(new Error('No original JPEG to release'));
          else setTimeout(check, 10);
        };
        check();
      });
      await new Promise(resolve => setTimeout(resolve, 0));
      setEncodeTimeout(null);
      const normal = await capture();
      const abort = new AbortController();
      const canceled = capture(abort.signal);
      while (!finishAborted) await new Promise(resolve => setTimeout(resolve, 10));
      abort.abort();
      const available = () => {
        const slots = Array.from({ length: 5 }, () => new AbortController());
        try { return slots.filter(slot => reserveEncode(1, 1, slot.signal)).length; }
        finally { slots.forEach(slot => slot.abort()); }
      };
      const chargedAfterAbort = available();
      const afterAbort = await capture();
      finishAborted(null);
      finishAborted(null);
      const availableAfterCallback = available();
      const dimensions = await Promise.all([retry, ...whileStalled, normal, afterAbort].map(async url => {
        const image = new Image();
        image.src = url ?? '';
        await image.decode();
        const canvas = document.createElement('canvas');
        canvas.width = image.naturalWidth; canvas.height = image.naturalHeight;
        const ctx = canvas.getContext('2d')!;
        ctx.drawImage(image, 0, 0);
        const samples = [[64, 40], [448, 40], [64, 280], [448, 280]].map(([x, y]) =>
          Array.from(ctx.getImageData(x, y, 1, 1).data.slice(0, 3)));
        return { size: [image.naturalWidth, image.naturalHeight], samples };
      }));
      return {
        backingSize, roomDuringRetry, roomWithStalledSnapshot, blobSizes, readSizes, syncCalls, dimensions,
        canceled: await canceled, chargedAfterAbort, availableAfterCallback,
        jpeg: retry?.startsWith('data:image/jpeg;base64,'),
      };
    } finally {
      window.Worker = worker;
      HTMLCanvasElement.prototype.toBlob = toBlob;
      HTMLCanvasElement.prototype.toDataURL = toDataURL;
      setEncodeTimeout(null);
    }
  });
  expect(result).toMatchObject({
    backingSize: [0, 0], roomDuringRetry: true, roomWithStalledSnapshot: true,
    blobSizes: [[512, 320], [512, 320], [512, 320]], syncCalls: 4,
    readSizes: Array.from({ length: 6 }, () => [512, 320]), jpeg: true,
    canceled: '', chargedAfterAbort: 3, availableAfterCallback: 4,
  });
  for (const { size, samples } of result.dimensions) {
    expect(size).toEqual([512, 320]);
    const expected = [[27, 156, 90], [192, 156, 90], [27, 21, 90], [192, 21, 90]];
    for (const [i, sample] of samples.entries()) {
      for (const [channel, actual] of sample.entries()) expect(Math.abs(actual - expected[i][channel])).toBeLessThan(5);
    }
  }
});

test('aborting a maximum-size worker capture wakes waiters and null or failed blobs recover', async ({ page }) => {
  test.skip(process.env.PW_PROD === '1', 'Exercises the encoder through its development module URL.');
  await page.route('**/encoder-test', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
  await page.goto('/encoder-test');
  const result = await page.evaluate(async () => {
    const { reserveEncode, onEncodeCapacity, setEncodeTimeout } =
      await import('/src/scenes/gl.ts' as string) as typeof import('../../src/scenes/gl');
    const Native = Worker;
    let workers = 0;
    window.Worker = class extends Native {
      constructor(url: URL, options?: WorkerOptions) {
        super(url, options);
        if (++workers === 1) this.addEventListener('message', event => event.stopImmediatePropagation());
      }
    };
    let late: BlobCallback | undefined;
    HTMLCanvasElement.prototype.toBlob = function (callback) { late = callback; setEncodeTimeout(4000); };
    setEncodeTimeout(350);
    const readSizes: number[][] = [];
    const draw = (width: number, height: number) => ({
      isContextLost: () => false,
      readPixels: (_x: number, _y: number, w: number, h: number, _format: number, _type: number, pixels: Uint8ClampedArray) => {
        if (width !== w || height !== h) throw new Error('draw size differs from readback');
        readSizes.push([w, h]);
        pixels.fill(255);
      },
    }) as WebGLRenderingContext;
    const reserve = (signal: AbortSignal) => reserveEncode(2560, 1600, signal);
    const abort = new AbortController(), waiter = new AbortController();
    const cancelled = reserve(abort.signal)!(1, draw, () => true);
    const opened = new Promise<void>(resolve => onEncodeCapacity(1, 1, waiter.signal, resolve));
    abort.abort();
    await opened;
    const afterAbort = await cancelled;
    const preparing = reserveEncode(800, 500, new AbortController().signal)!;
    // Let the first worker retire. The next capture uses the known-unavailable, capped path.
    await new Promise(resolve => setTimeout(resolve, 450));
    const recover = () => reserve(new AbortController().signal)?.(1, draw, () => true);
    const fallback = recover();
    while (!late) await new Promise(resolve => setTimeout(resolve, 10));
    // A null callback also takes the capped synchronous recovery path.
    late(null);
    const afterNull = await fallback;
    HTMLCanvasElement.prototype.toBlob = function () { throw new Error('legacy encoder failed'); };
    const afterThrow = await preparing(1, draw, () => true);
    return { afterAbort, workers, readSizes, recovered: [afterNull, afterThrow].every(url => url?.startsWith('data:image/jpeg;base64,')) };
  });
  expect(result).toEqual({
    afterAbort: '', workers: 1, readSizes: [[2560, 1600], [512, 320], [512, 320]], recovered: true,
  });
});
