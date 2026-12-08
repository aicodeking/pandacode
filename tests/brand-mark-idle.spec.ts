import { expect, test, type Page } from '@playwright/test';

/** The header panda (src/brand-mark.ts) sleeps between its rest blinks. It also stops entirely while the window is
 * blurred or hidden, and after 3 seconds with no pointer or keyboard input; the next input or focus brings it back.
 * `__brand` (preview only) counts the mark's animation frames and shortens the no-input stretch via `idleAfterMs`. */
type Brand = { frames: number; dormant: boolean; idleAfterMs: number };
const brand = (page: Page) => page.getByRole('button', { name: 'Replay PandaCode animation', exact: true });
const read = (page: Page) => page.evaluate(() => {
  const b = (window as any).__brand as Brand;
  return { frames: b.frames, dormant: b.dormant };
});
const setIdleAfter = (page: Page, ms: number) => page.evaluate(value => { (window as any).__brand.idleAfterMs = value; }, ms);
const frames = async (page: Page) => (await read(page)).frames;

/** Counts animation frames and timeouts scheduled by brand-mark.ts, plus its fired timeouts. */
async function instrument(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const w = window as any;
    w.__brandRaf = 0; w.__allRaf = 0; w.__brandTimers = 0; w.__brandTimeoutsFired = 0; w.__eyes = [] as string[];
    const raf = window.requestAnimationFrame.bind(window);
    const timeout = window.setTimeout.bind(window);
    window.requestAnimationFrame = (callback: FrameRequestCallback) => {
      w.__allRaf++;
      if (new Error().stack?.includes('brand-mark')) w.__brandRaf++;
      return raf(callback);
    };
    window.setTimeout = (callback, delay, ...args) => {
      if (typeof callback !== 'function' || !new Error().stack?.includes('brand-mark')) return timeout(callback, delay, ...args);
      w.__brandTimers++;
      return timeout(() => { w.__brandTimeoutsFired++; callback(...args); }, delay);
    };
  });
}
const callbacks = (page: Page) => page.evaluate(() => {
  const w = window as any;
  return {
    frames: w.__brand.frames as number, raf: w.__brandRaf as number,
    timers: w.__brandTimers as number, timeoutsFired: w.__brandTimeoutsFired as number,
  };
});
const watchEyes = (page: Page) => page.evaluate(() => {
  const w = window as any, eye = document.querySelector('.brand-name [data-part="eyeL"]')!;
  w.__eyes = [];
  new MutationObserver(records => { for (const r of records) w.__eyes.push((r.target as Element).getAttribute('transform')); })
    .observe(eye, { attributes: true, attributeFilter: ['transform'] });
});
/** The window loses focus to another app: `document.hasFocus()` reads false (a blur into the app's own browser panel or a
 * frame leaves it true, and the mark keeps blinking). */
const blurApp = (page: Page) => page.evaluate(() => { document.hasFocus = () => false; window.dispatchEvent(new Event('blur')); });
const focusApp = (page: Page) => page.evaluate(() => { delete (document as any).hasFocus; window.dispatchEvent(new Event('focus')); });
/** Focus moves into the in-app browser (a native child webview): the page loses focus and sees a blur, while the native
 * window (`__windowFocus`, the preview's stand-in for Tauri's window focus) stays focused. */
const focusInBrowser = (page: Page) => page.evaluate(() => {
  (window as any).__windowFocus.set(true);
  document.hasFocus = () => false;
  window.dispatchEvent(new Event('blur'));
});
const OPEN_EYES ='translate(0 10.3) scale(1 1) translate(0 -10.3)';
const eyeScale = (value: string) => Number(/scale\(1 ([\d.e-]+)\)/.exec(value)?.[1] ?? NaN);

async function open(page: Page, waitForHandoff = true): Promise<void> {
  await instrument(page);
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled({ timeout: 20_000 });
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(brand(page)).toHaveAttribute('data-brand-ready', '');
  if (waitForHandoff) await expect(brand(page)).not.toHaveAttribute('data-brand-launch', { timeout: 15_000 });
  await page.waitForFunction(() => (window as any).__brand !== undefined);
}

async function openWithPausedClock(page: Page): Promise<void> {
  const start = new Date('2026-11-08T12:00:00Z').getTime();
  await page.clock.install({ time: start });
  await page.clock.pauseAt(start + 1000);
  await instrument(page);
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled({ timeout: 20_000 });
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.clock.runFor(100);
}

/** After the launch handoff, only rest blinks remain. */
const untilRestBlinks = (page: Page) => expect.poll(() => page.evaluate(() => {
  const b = (window as any).__brand; return b.time >= b.restFrom;
}), { timeout: 90_000 }).toBe(true);

test.describe('brand mark at idle', () => {
  test.describe.configure({ timeout: 120_000 });

  for (const phase of ['startup show', 'rest blinks'] as const) test(`no animation frames while the window is blurred during the ${phase}; focus resumes them`, async ({ page }) => {
    await open(page, phase === 'rest blinks');
    await setIdleAfter(page, 1e9);
    if (phase === 'rest blinks') await untilRestBlinks(page);
    await blurApp(page);
    // A rest blink already in flight finishes first; the startup show skips straight to rest.
    await page.waitForTimeout(1000);
    const before = await page.evaluate(() => (window as any).__brandRaf as number);
    const from = await frames(page);
    await page.waitForTimeout(7000);
    expect(await frames(page), 'brand frames while blurred').toBe(from);
    expect(await page.evaluate(() => (window as any).__brandRaf as number), 'brand rAF while blurred').toBe(before);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform'), 'eyes rest open while blurred').toBe(OPEN_EYES);
    await focusApp(page);
    await expect.poll(() => frames(page), { timeout: 10_000 }).toBeGreaterThan(from);
  });

  test('keeps blinking when focus moves into the app\'s own browser panel or a frame (document.hasFocus() stays true)', async ({ page }) => {
    await open(page);
    await setIdleAfter(page, 1e9);
    await untilRestBlinks(page);
    // The in-app browser is a native child webview: focusing it blurs the window while the document keeps focus.
    await page.evaluate(() => window.dispatchEvent(new Event('blur')));
    expect(await page.evaluate(() => document.hasFocus())).toBe(true);
    await watchEyes(page);
    // Rest blinks come about every 5 s.
    await expect.poll(() => page.evaluate(() => ((window as any).__eyes as string[]).map(v => Number(/scale\(1 ([\d.e-]+)\)/.exec(v)?.[1])).some(n => n < .4)), { timeout: 20_000 }).toBe(true);
    await expect.poll(() => brand(page).locator('[data-part="eyeL"]').getAttribute('transform')).toBe(OPEN_EYES);
  });

  test('parks after inactivity while the in-app browser holds focus and wakes when focus returns', async ({ page }) => {
    await open(page);
    await setIdleAfter(page, 1e9);
    await page.getByRole('button', { name: 'Open browser', exact: true }).click();
    await expect(page.locator('#browser-panel')).toBeVisible({ timeout: 20_000 });
    await untilRestBlinks(page);
    // The browser panel's native child webview takes the page's focus and all its input; the native window keeps focus.
    await focusInBrowser(page);
    expect(await page.evaluate(() => document.hasFocus())).toBe(false);
    await setIdleAfter(page, 2000);
    await expect.poll(() => read(page), { timeout: 8_000 }).toMatchObject({ dormant: true });
    await expect(brand(page).locator('[data-part="eyeL"]')).toHaveAttribute('transform', OPEN_EYES);
    const parked = await callbacks(page);
    // Stay parked through the next roughly 5-second blink interval.
    await page.waitForTimeout(5500);
    expect(await callbacks(page)).toEqual(parked);
    expect(await page.evaluate(() => document.hasFocus())).toBe(false);

    await focusApp(page);
    await expect.poll(() => read(page)).toMatchObject({ dormant: false });
    await expect.poll(() => frames(page)).toBeGreaterThan(parked.frames);
  });

  test('with the in-app browser open, a window that truly loses focus still stops and resumes on focus', async ({ page }) => {
    await open(page);
    await setIdleAfter(page, 1e9);
    await page.getByRole('button', { name: 'Open browser', exact: true }).click();
    await expect(page.locator('#browser-panel')).toBeVisible({ timeout: 20_000 });
    await untilRestBlinks(page);
    await focusInBrowser(page);
    // Then another app takes focus: the native window reports the blur (the page saw its own blur already).
    await page.evaluate(() => (window as any).__windowFocus.set(false));
    // A rest blink already in flight finishes first.
    await page.waitForTimeout(1000);
    const from = await frames(page), raf = await page.evaluate(() => (window as any).__brandRaf as number);
    await page.waitForTimeout(7000);
    expect(await frames(page), 'brand frames while the window is blurred').toBe(from);
    expect(await page.evaluate(() => (window as any).__brandRaf as number), 'brand rAF while the window is blurred').toBe(raf);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform'), 'eyes rest open while blurred').toBe(OPEN_EYES);
    await page.evaluate(() => (window as any).__windowFocus.set(true));
    await expect.poll(() => frames(page), { timeout: 10_000 }).toBeGreaterThan(from);
  });

  test('a blur and then a resize during a finishing blink never leave the eyes half-closed', async ({ page }) => {
    await open(page);
    await setIdleAfter(page, 1e9);
    await untilRestBlinks(page);
    // On the first half-closed write: the window loses focus, then (once the blur has landed) it resizes.
    await page.evaluate(() => {
      const w = window as any, eye = document.querySelector('.brand-name [data-part="eyeL"]')!;
      w.__hit = false;
      const observer = new MutationObserver(() => {
        const scale = Number(/scale\(1 ([\d.e-]+)\)/.exec(eye.getAttribute('transform') ?? '')?.[1]);
        if (!(scale < .9)) return;
        observer.disconnect();
        w.__hit = true;
        document.hasFocus = () => false;
        window.dispatchEvent(new Event('blur'));
        setTimeout(() => window.dispatchEvent(new Event('resize')), 0);
      });
      observer.observe(eye, { attributes: true, attributeFilter: ['transform'] });
    });
    await expect.poll(() => page.evaluate(() => (window as any).__hit as boolean), { timeout: 20_000 }).toBe(true);
    await page.waitForTimeout(1500);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform'), 'eyes after blur plus resize').toBe(OPEN_EYES);
    const from = await frames(page);
    await page.waitForTimeout(2000);
    expect(await frames(page), 'no frames while blurred').toBe(from);
    // A second resize while blurred changes nothing either.
    await page.evaluate(() => window.dispatchEvent(new Event('resize')));
    await page.waitForTimeout(300);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform')).toBe(OPEN_EYES);
    await focusApp(page);
    await expect.poll(() => frames(page), { timeout: 10_000 }).toBeGreaterThan(from);
  });

  test('a blur during the launch flight ends the show at the rest pose and plays nothing unseen', async ({ page }) => {
    await instrument(page);
    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await expect(brand(page)).toHaveAttribute('data-brand-launch', '', { timeout: 20_000 });
    await page.waitForFunction(() => (window as any).__brand !== undefined);
    await blurApp(page);
    await expect(brand(page)).not.toHaveAttribute('data-brand-launch', { timeout: 2000 });
    await expect(page.locator('.desktop-brand-launch')).toHaveCount(0);
    expect(await page.evaluate(() => { const b = (window as any).__brand; return b.time >= b.restFrom; }), 'header at its rest pose').toBe(true);
    await page.waitForTimeout(500);
    const from = await frames(page), raf = await page.evaluate(() => (window as any).__brandRaf as number);
    await page.waitForTimeout(3000);
    expect(await frames(page), 'brand frames after a blur in the launch').toBe(from);
    expect(await page.evaluate(() => (window as any).__brandRaf as number), 'brand rAF after a blur in the launch').toBe(raf);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform')).toBe(OPEN_EYES);
    await focusApp(page);
    await expect.poll(() => frames(page), { timeout: 10_000 }).toBeGreaterThan(from);
  });

  test('startup settles by the default three-second idle deadline and keyboard input wakes it', async ({ page }) => {
    await openWithPausedClock(page);
    await expect(brand(page)).toHaveAttribute('data-brand-launch', '');
    expect(await page.evaluate(() => ((window as any).__brand as Brand).idleAfterMs)).toBe(3000);
    await page.clock.runFor(2990);
    expect((await read(page)).dormant).toBe(true);
    await expect(page.locator('.desktop-brand-launch')).toHaveCount(0);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform')).toBe(OPEN_EYES);
    expect(await brand(page).locator('[data-part="feet"]').getAttribute('transform')).toBe('translate(0 0)');
    const parked = await callbacks(page);
    expect(parked.raf).toBeGreaterThan(0);
    expect(parked.timeoutsFired).toBeGreaterThan(0);
    await page.clock.runFor(7000);
    expect(await callbacks(page)).toEqual(parked);

    await page.keyboard.press('Shift');
    expect((await read(page)).dormant).toBe(false);
    await page.clock.runFor(100);
    expect(await frames(page)).toBeGreaterThan(parked.frames);
    await page.clock.runFor(2900);
    expect((await read(page)).dormant).toBe(true);
    const parkedAgain = await callbacks(page);
    await page.clock.runFor(7000);
    expect(await callbacks(page)).toEqual(parkedAgain);
  });

  test('pointer movement also counts as input', async ({ page }) => {
    await open(page);
    await expect.poll(async () => (await read(page)).dormant).toBe(true);
    const from = await frames(page);
    await page.mouse.move(400, 300);
    await page.mouse.move(420, 320);
    await expect.poll(async () => (await read(page)).dormant).toBe(false);
    await expect.poll(() => frames(page)).toBeGreaterThan(from);
  });

  test('idle during a blink lets the eyes reopen before parking', async ({ page }) => {
    await open(page);
    await setIdleAfter(page, 1e9);
    await untilRestBlinks(page);
    await page.evaluate(() => {
      const w = window as any;
      const eye = document.querySelector('.brand-name [data-part="eyeL"]')!;
      const observer = new MutationObserver(() => {
        const scale = Number(/scale\(1 ([\d.e-]+)\)/.exec(eye.getAttribute('transform') ?? '')?.[1]);
        if (!(scale < .9)) return;
        observer.disconnect();
        w.__brand.idleAfterMs = 0;
      });
      observer.observe(eye, { attributes: true, attributeFilter: ['transform'] });
    });
    await expect.poll(async () => (await read(page)).dormant, { timeout: 10_000 }).toBe(true);
    expect(await brand(page).locator('[data-part="eyeL"]').getAttribute('transform')).toBe(OPEN_EYES);
    const parked = await callbacks(page);
    await page.waitForTimeout(6000);
    expect(await callbacks(page)).toEqual(parked);
  });

  test('raising the idle timeout wakes a parked mark and resumes rest blinks', async ({ page }) => {
    await openWithPausedClock(page);
    await page.clock.runFor(2990);
    const parked = await read(page);
    expect(parked.dormant).toBe(true);
    await watchEyes(page);
    await setIdleAfter(page, 1e9);
    expect((await read(page)).dormant).toBe(false);
    await page.clock.runFor(10_000);
    const eyes = await page.evaluate(() => (window as any).__eyes as string[]);
    const scales = eyes.map(eyeScale);
    expect(scales.every(Number.isFinite)).toBe(true);
    expect(Math.min(...scales), 'the blink closes the eyes').toBeLessThan(.4);
    expect(scales[scales.length - 1], 'the eyes reopen fully').toBe(1);
    // Only changes are written: no two consecutive writes repeat the same value.
    expect(eyes.some((value, i) => i > 0 && value === eyes[i - 1]), 'repeated eye writes').toBe(false);
    // Between blinks the loop sleeps on a timer: frames come in short bursts, not continuously.
    const per10s = (await frames(page)) - parked.frames;
    expect(per10s).toBeGreaterThan(0);
    expect(per10s, 'frames over 10 s at rest').toBeLessThan(200);
  });

  test('measure: brand rAF per minute over 60 s idle', async ({ page }) => {
    test.skip(!process.env.BRAND_IDLE_MEASURE, 'set BRAND_IDLE_MEASURE=1 (and BRAND_IDLE_AFTER_MS / BRAND_IDLE_BLUR) to measure');
    test.setTimeout(180_000);
    await instrument(page);
    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await expect(page.locator('html')).toHaveAttribute('data-ready', '');
    await expect(brand(page)).not.toHaveAttribute('data-brand-launch', { timeout: 15_000 });
    await page.waitForTimeout(4000); // past the startup flight and the default idle deadline
    if (process.env.BRAND_IDLE_AFTER_MS) {
      await setIdleAfter(page, Number(process.env.BRAND_IDLE_AFTER_MS));
      await expect.poll(async () => (await read(page)).dormant, { timeout: 20_000 }).toBe(true);
    }
    if (process.env.BRAND_IDLE_BLUR) await blurApp(page);
    const count = () => page.evaluate(() => ({ brand: (window as any).__brandRaf as number, all: (window as any).__allRaf as number }));
    await page.evaluate(() => {
      const w = window as any; w.__brandWrites = 0;
      new MutationObserver(records => { w.__brandWrites += records.length; })
        .observe(document.querySelector('.brand-name')!, { attributes: true, subtree: true });
    });
    const a = await count();
    await page.waitForTimeout(60_000);
    const b = await count();
    const writes = await page.evaluate(() => (window as any).__brandWrites as number);
    console.log(`brand rAF/min: ${b.brand - a.brand}; all rAF/min: ${b.all - a.all}; brand attribute writes/min: ${writes}`);
  });
});
