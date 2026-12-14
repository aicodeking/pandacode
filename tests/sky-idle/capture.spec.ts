import { expect, test, type Page } from '@playwright/test';
import { sky, wakeSky, frames, instrumentSky, park, openParked, stillUrl, expectParked, stillDetail, holdEncodes, held, releaseEncodes, stillState, browserLoses, openLiveForCapture, expectGradedFallback, skyCalls } from '../helpers/sky-idle';

const flipTheme = (page: Page) => page.evaluate(() => {
  const root = document.documentElement;
  root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
});

async function resumeLive(page: Page): Promise<void> {
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await expect.poll(() => park(page)).toMatchObject({ parked: false, glLive: true, stillShown: false });
}

async function restoreWhileParked(page: Page): Promise<void> {
  const before = await park(page), contexts = (await skyCalls(page)).contexts.length;
  await sky(page).locator('canvas:not(.thread-sky-fade)').evaluate(canvas => {
    canvas.addEventListener('webglcontextrestored', () => { canvas.dataset.restored = ''; }, { once: true });
  });
  await browserLoses(page, true);
  await expect(sky(page).locator('canvas:not(.thread-sky-fade)')).toHaveAttribute('data-restored', '');
  expect(await park(page)).toMatchObject({ parked: true, glLive: false, generations: before.generations });
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
}

test('a capture in flight lands once however often the sky settles meanwhile, and a wake drops it', async ({ page }) => {
  test.setTimeout(30_000);
  await holdEncodes(page);
  await openParked(page, '23:30');
  await expect.poll(() => held(page)).toBe(1);
  expect((await stillState(page)).pending, 'the first park is encoding').not.toBe('');
  // Focus, visibility and resize-free schedules settle again while it encodes: nothing is painted or encoded twice.
  for (let i = 0; i < 3; i++) await page.evaluate(() => { window.dispatchEvent(new Event('focus')); document.dispatchEvent(new Event('visibilitychange')); });
  expect(await held(page)).toBe(1);
  expect((await stillState(page)).captures).toBe(1);
  await releaseEncodes(page);
  await expectParked(page);
  expect(await stillState(page)).toMatchObject({ captures: 1, pending: '', kept: 1 });
  // A wake while the next capture encodes: the live sky draws, and the late JPEG never lands over it.
  await flipTheme(page);
  await resumeLive(page);
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expect.poll(() => held(page)).toBe(1);
  await resumeLive(page);
  const frames = (await park(page)).frames;
  await releaseEncodes(page);
  await expect.poll(async () => (await park(page)).frames).toBeGreaterThan(frames + 2);
  expect(await stillState(page)).toMatchObject({ pending: '', shown: false, kept: 1 });
  expect(await stillUrl(page), 'no still over the live sky').toBe('');
  await page.evaluate(() => { (window as any).__encodes.hold = false; (window as any).__sky.parkAfterMs = 0; });
  await expectParked(page);
});

test('a theme change while a capture encodes drops the old frame without reopening WebGL', async ({ page }) => {
  test.setTimeout(30_000);
  await holdEncodes(page);
  await openParked(page, '23:30');
  await expect.poll(() => held(page)).toBe(1);
  const before = await stillState(page);
  const contexts = (await skyCalls(page)).contexts.length;
  await page.evaluate(() => document.documentElement.setAttribute('data-theme', document.documentElement.getAttribute('data-theme') === 'dark' ? 'light' : 'dark'));
  const theme = await page.evaluate(() => document.documentElement.dataset.theme ?? '');
  await expectGradedFallback(page);
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
  await releaseEncodes(page, 1);
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', shown: false, captures: before.captures });
  await resumeLive(page);
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expect.poll(() => held(page)).toBe(1);
  await releaseEncodes(page);
  await expectParked(page);
  const after = await stillState(page);
  expect(after.key.split(',')[1], 'the still is the new theme\'s').toBe(theme);
  expect(after).toMatchObject({ captures: before.captures + 1, pending: '', kept: 1 });
});

test('a real context loss during a capture keeps the snapshotted still, and the restore is given back', async ({ page }) => {
  test.setTimeout(30_000);
  await holdEncodes(page);
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expect.poll(() => held(page)).toBe(1);
  await browserLoses(page);
  await expect(sky(page).locator('canvas[data-capture-cover]')).toBeVisible();
  expect((await stillState(page)).pending).not.toBe('');
  await releaseEncodes(page);
  await expectParked(page);
  const detail = await stillDetail(page), url = await stillUrl(page);
  expect(detail.sharp, 'the frame snapshotted before the loss, not a blank one').toBeGreaterThan(detail.soft * 3);
  // The browser restores it: a parked sky gives it straight back and keeps its still.
  await restoreWhileParked(page);
  await expectParked(page);
  expect(await stillUrl(page)).toBe(url);
  // An explicit wake restores live rendering.
  await page.evaluate(() => { (window as any).__encodes.hold = false; });
  await resumeLive(page);
});

test('a failed still after context loss leaves the graded fallback', async ({ page }) => {
  await holdEncodes(page);
  await openLiveForCapture(page, '/?sky=23:30&scene=sky');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect.poll(() => held(page)).toBe(1);
  await page.evaluate(() => {
    const decode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = function () {
      return this.src.startsWith('data:image/jpeg') ? Promise.reject(new Error('bad JPEG')) : decode.call(this);
    };
  });
  await browserLoses(page);
  await expect.poll(() => park(page)).toMatchObject({ glLive: false });
  await releaseEncodes(page);
  await expect.poll(() => stillState(page)).toMatchObject({ pending: '', shown: false, kept: 0 });
  await expectGradedFallback(page);
});

test('a scene switch while paused releases the old frame before the pending JPEG can land', async ({ page }) => {
  await holdEncodes(page);
  await openLiveForCapture(page, '/?sky=12:00');
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expect.poll(() => held(page)).toBe(1);
  expect(await park(page)).toMatchObject({ glLive: true, stillShown: false });
  await browserLoses(page);
  await expect(sky(page).locator('canvas[data-capture-cover]')).toBeVisible();
  const previous = await sky(page).getAttribute('data-thread-scene');
  for (const task of await page.locator('#navigation .task-item[data-id]').all()) {
    await task.evaluate((node: HTMLElement) => node.click());
    if (await sky(page).getAttribute('data-thread-scene') !== previous) break;
  }
  await expect(sky(page)).not.toHaveAttribute('data-thread-scene', previous!);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  await expectGradedFallback(page);
  await expect(sky(page).locator('canvas[data-capture-cover]')).toHaveCount(0);
  expect(await park(page)).toMatchObject({ glLive: false, stillShown: false });
  await releaseEncodes(page);
  expect(await stillState(page)).toMatchObject({ pending: '', shown: false, kept: 0 });
});

test('a real context loss while parked keeps the still and recovers on the browser\'s restore', async ({ page }) => {
  test.setTimeout(30_000);
  // Without WEBGL_lose_context a parked sky keeps its context (at zero size), so the browser can still lose it.
  await page.addInitScript(() => {
    const getExtension = WebGLRenderingContext.prototype.getExtension;
    WebGLRenderingContext.prototype.getExtension = function (this: WebGLRenderingContext, name: string) {
      return name === 'WEBGL_lose_context' && !(window as any).__allowLose ? null : getExtension.call(this, name);
    } as typeof getExtension;
  });
  await openParked(page, '23:30');
  await expectParked(page);
  const url = await stillUrl(page);
  await browserLoses(page);
  await page.evaluate(() => new Promise(done => setTimeout(done, 200)));
  await expectParked(page);
  expect(await stillUrl(page), 'the still needs no GPU: it stays').toBe(url);
  await restoreWhileParked(page);
  await expectParked(page);
  expect(await stillUrl(page)).toBe(url);
  await resumeLive(page);
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  await expectParked(page);
});

test('a still over the shared budget shows without being cached, and the cache never exceeds its budget', async ({ page }) => {
  test.setTimeout(30_000);
  await instrumentSky(page);
  await page.goto('/?sky=23:30&scene=sky');
  await page.waitForFunction(() => { const s = (window as any).__sky; if (!s) return false; s.stillBudget = 1000; return true; });
  await expect(page.locator('#prompt')).toBeEnabled();
  await expectParked(page);
  expect(await page.evaluate(() => (window as any).__sky.kept), 'oversize: shown, not admitted').toEqual({ count: 0, bytes: 0, budget: 1000 });
  async function captureOtherTheme(): Promise<void> {
    await flipTheme(page);
    await resumeLive(page);
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
  }
  // The real budget admits it: one kept still.
  await page.evaluate(() => { (window as any).__sky.stillBudget = null; });
  let captures = (await stillState(page)).captures;
  await captureOtherTheme();
  await expect.poll(async () => (await stillState(page)).captures).toBe(captures + 1);
  await expectParked(page);
  const one = await page.evaluate(() => (window as any).__sky.kept as { count: number; bytes: number });
  expect(one.count).toBe(1);
  // A budget with room for one: the next still evicts it, and the cache stays within the budget.
  await page.evaluate(bytes => { (window as any).__sky.stillBudget = bytes; }, Math.round(one.bytes * 1.5));
  captures = (await stillState(page)).captures;
  await captureOtherTheme();
  await expect.poll(async () => (await stillState(page)).captures).toBe(captures + 1);
  await expectParked(page);
  const kept = await page.evaluate(() => (window as any).__sky.kept as { count: number; bytes: number; budget: number });
  expect(kept.count).toBe(1);
  expect(kept.bytes).toBeLessThanOrEqual(kept.budget);
});

// The encoder worker is this module: src/scenes/gl.ts in dev, assets/gl-<hash>.js in a production build.
test.describe('the still encoder', () => {
  const parksSharp = async (page: Page) => {
    await openParked(page, '23:30');
    await expectParked(page);
    const detail = await stillDetail(page);
    expect(detail.sharp, 'the read-back frame, not a blank or flipped-out one').toBeGreaterThan(detail.soft * 3);
  };
  const parksCapped = async (page: Page) => {
    await openParked(page, '23:30');
    await expectParked(page, true);
  };
  test('encodes on a worker', async ({ page }) => {
    await page.addInitScript(() => {
      const Native = Worker;
      const encodes = { workers: 0, main: 0, url: '' };
      (window as any).__healthyEncodes = encodes;
      const toBlob = HTMLCanvasElement.prototype.toBlob;
      HTMLCanvasElement.prototype.toBlob = function (this: HTMLCanvasElement, ...args: Parameters<typeof toBlob>) {
        encodes.main++;
        return toBlob.apply(this, args);
      };
      (window as any).Worker = class extends Native {
        constructor(url: string | URL, options?: WorkerOptions) {
          super(url, options);
          if (!/\/(?:scenes\/gl\.ts|assets\/gl-[\w-]+\.js)/.test(String(url))) return;
          encodes.workers++;
          this.addEventListener('message', event => { encodes.url = event.data.url; });
        }
      };
    });
    await parksSharp(page);
    const encodes = await page.evaluate(() => (window as any).__healthyEncodes);
    expect(encodes).toMatchObject({ workers: 1, main: 0 });
    expect(encodes.url).toMatch(/^data:image\/jpeg;base64,/);
    expect(await stillUrl(page), 'the worker JPEG becomes the visible still').toBe(encodes.url);
  });
  test('encodes on the main thread where the worker cannot start', async ({ page }) => {
    await page.addInitScript(() => {
      const Native = Worker;
      (window as any).Worker = class extends Native {
        constructor(url: string | URL, options?: WorkerOptions) { if (/\/(?:scenes\/gl\.ts|assets\/gl-[\w-]+\.js)/.test(String(url))) throw new Error('no worker'); super(url, options); }
      };
    });
    await parksCapped(page);
  });
  /** The encoder worker's answers are swallowed (`silent`) or turned into an uncaught worker error (`error`), its requests
   * refused by `postMessage` (`throw`); main-thread `toBlob` encodes are counted. */
  const breakWorker = (page: Page, how: 'silent' | 'error' | 'throw') => page.addInitScript(mode => {
    const encoderReply = (data: any) => typeof data?.url === 'string' && typeof data?.id === 'number';
    const listen = Worker.prototype.addEventListener, post = Worker.prototype.postMessage, toBlob = HTMLCanvasElement.prototype.toBlob;
    (window as any).__mainEncodes = 0;
    HTMLCanvasElement.prototype.toBlob = function (this: HTMLCanvasElement, ...args: any[]) { (window as any).__mainEncodes++; return (toBlob as any).apply(this, args); } as typeof toBlob;
    Worker.prototype.addEventListener = function (this: Worker, type: string, listener: any, options?: any) {
      if (type !== 'message') return listen.call(this, type, listener, options);
      return listen.call(this, type, (event: MessageEvent) => {
        if (!encoderReply(event.data)) listener(event);
        else if (mode === 'error') this.dispatchEvent(new ErrorEvent('error', { message: 'encoder crashed', cancelable: true }));
      }, options);
    } as typeof listen;
    Worker.prototype.postMessage = function (this: Worker, message: any, ...rest: any[]) {
      if (mode === 'throw' && message?.pixels instanceof ArrayBuffer) throw new DOMException('refused', 'DataCloneError');
      return (post as any).call(this, message, ...rest);
    } as typeof post;
  }, how);
  const mainEncodes = (page: Page) => page.evaluate(() => (window as any).__mainEncodes as number);
  test('a silent worker times out and the still is encoded on the main thread', async ({ page }) => {
    await breakWorker(page, 'silent');
    await page.addInitScript(() => {
      const wait = setInterval(() => { const s = (window as any).__sky; if (s) { s.encodeTimeoutMs = 300; clearInterval(wait); } }, 5);
    });
    await parksCapped(page);
    expect(await mainEncodes(page), 'one main-thread encode, after the timeout').toBe(1);
  });
  test('a timed-out capture the sky no longer wants is not encoded on the main thread', async ({ page }) => {
    test.setTimeout(30_000);
    await breakWorker(page, 'silent');
    await instrumentSky(page);
    await page.goto('/?sky=23:30&scene=sky');
    await page.waitForFunction(() => { const s = (window as any).__sky; if (!s) return false; s.encodeTimeoutMs = 1500; return true; });
    await expect(page.locator('#prompt')).toBeEnabled();
    // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
    await wakeSky(page);
    await expect.poll(() => page.evaluate(() => (window as any).__sky.pendingCapture as string), { timeout: 10_000 }).not.toBe('');
    // Wake it while the worker stays silent: the capture is dropped, and the timeout encodes nothing for it.
    await resumeLive(page);
    await page.waitForTimeout(2000);
    expect(await mainEncodes(page), 'the stale capture is never encoded').toBe(0);
    expect(await page.evaluate(() => (window as any).__sky.pendingCapture)).toBe('');
    // The next park encodes on the main thread (the worker was given up on) and lands.
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 0; });
    await expectParked(page, true);
    expect(await mainEncodes(page)).toBe(1);
  });
  test('an uncaught worker error falls back to the main thread', async ({ page }) => {
    await breakWorker(page, 'error');
    await parksCapped(page);
    expect(await mainEncodes(page)).toBe(1);
  });
  test('a refused postMessage falls back to the main thread', async ({ page }) => {
    await breakWorker(page, 'throw');
    await parksCapped(page);
    expect(await mainEncodes(page)).toBe(1);
  });
  test('falls back to the main thread when the worker cannot encode', async ({ page }) => {
    await page.addInitScript(() => {
      const listen = Worker.prototype.addEventListener;
      (window as any).__refused = 0;
      Worker.prototype.addEventListener = function (this: Worker, type: string, listener: any, options?: any) {
        if (type !== 'message') return listen.call(this, type, listener, options);
        return listen.call(this, type, (event: MessageEvent) => {
          if (typeof event.data?.url !== 'string' || typeof event.data?.id !== 'number') { listener(event); return; }
          (window as any).__refused++;
          listener(new MessageEvent('message', { data: { id: event.data.id, url: '', error: 'no OffscreenCanvas 2D' } }));
        }, options);
      } as typeof listen;
    });
    await parksCapped(page);
    expect(await page.evaluate(() => (window as any).__refused), 'the worker answered and was refused').toBe(1);
  });
});

test('a capture can land when focus returns to a crowded sky without reopening WebGL', async ({ page }) => {
  test.setTimeout(30_000);
  await holdEncodes(page);
  await instrumentSky(page);
  await page.goto('/?sky=23:30&scene=sky');
  await page.waitForFunction(() => { const s = (window as any).__sky; if (!s) return false; s.parkAfterMs = 1e9; return true; });
  await expect(page.locator('#prompt')).toBeEnabled();
  // At rest the startup gate keeps WebGL untouched (`armGate`): real activity opens it.
  await wakeSky(page);
  await expect.poll(() => park(page), { timeout: 10_000 }).toMatchObject({ parked: false, glLive: true });
  // Blur pauses the live sky: its capture is in flight, its JPEG held.
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await expect.poll(() => held(page)).toBe(1);
  const before = await stillState(page);
  const contexts = (await skyCalls(page)).contexts.length;
  // Two streams crowd it as focus returns, so the in-flight JPEG can land on the parked layer.
  await page.evaluate(() => {
    (window as any).__sky.forceStreams = 2;
    window.dispatchEvent(new Event('focus'));
    (window as any).__encodes.hold = false;
    (window as any).__encodes.release();
  });
  await expect.poll(() => stillState(page), { timeout: 10_000 }).toMatchObject({ pending: '', shown: true, captures: before.captures });
  await expectParked(page);
  expect((await skyCalls(page)).contexts).toHaveLength(contexts);
});
