import { expect, test } from '@playwright/test';
import { agentTurns, exposePreviewMessages, settled } from '../transcript-fixtures';
import { OLDEST_LOADED, transcriptOf, watchErrors, openLong, scrollUntilDrawn } from '../helpers/transcript';

test.describe('transcript window', () => {
test('a row set aside that changed size holds the reader still as it comes near', async ({ page }) => {
  const errors = watchErrors(page);
  // Keep the history prefetch margin below 1800px, so the scroll only exercises far-row reveals.
  await page.setViewportSize({ width: 1440, height: 640 });
  // As WKWebView: no scroll anchoring, so the hold is the transcript's own correction (skipFarRows).
  await page.addInitScript(() => {
    const supports = CSS.supports.bind(CSS);
    CSS.supports = ((...args: [string, string?]) => /overflow-anchor/.test(args.join(' ')) ? false : supports(...(args as [string, string]))) as typeof CSS.supports;
    document.addEventListener('DOMContentLoaded', () => document.head.append(Object.assign(document.createElement('style'), { textContent: '#transcript{overflow-anchor:none}' })));
  });
  await openLong(page);
  await scrollUntilDrawn(page, OLDEST_LOADED);
  await settled(page);
  const transcript = transcriptOf(page);
  // Mid-thread, so the oldest rows sit far above the reader and nothing trims.
  await transcript.evaluate(node => { node.scrollTop = Math.min(3600, node.scrollHeight - node.clientHeight - 400); });
  const first = transcript.locator(':scope > *').first();
  await expect.poll(() => first.evaluate(node => (node as HTMLElement).style.contentVisibility), { message: 'the oldest row is set aside' }).toBe('auto');
  // It grows while aside (a worker joining its slot): its box keeps the height it was set aside at.
  await first.evaluate(node => node.append(Object.assign(document.createElement('div'), { style: 'height:400px' })));
  // Scrolled up so it comes near (still past ROWS_MARGIN, so nothing older draws); the reader's line is measured in
  // the task that scrolls.
  const before = await transcript.evaluate(node => {
    node.scrollTop = 1800;
    const box = node.getBoundingClientRect();
    const seen = [...node.querySelectorAll<HTMLElement>('.user-prose')].find(item => { const top = item.getBoundingClientRect().top; return top > box.top + 40 && top < box.bottom - 40; })!;
    (window as any).__anchor = seen;
    return seen.getBoundingClientRect().top;
  });
  await expect.poll(() => first.evaluate(node => (node as HTMLElement).style.contentVisibility)).toBe('');
  await settled(page);
  expect(Math.abs(await transcript.evaluate(() => (window as any).__anchor.getBoundingClientRect().top) - before)).toBeLessThanOrEqual(2);
  expect(errors).toEqual([]);
});

test('far rows that come near together reveal across frames without moving the reader', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { skipFarRows } = await import(/* @vite-ignore */ `${location.origin}/src/transcript-window.ts`);
    const scroller = document.createElement('div');
    scroller.style.cssText = 'position:fixed;inset:0 auto auto 0;width:300px;height:350px;overflow:auto;overflow-anchor:none';
    const rows = Array.from({ length: 60 }, () => {
      const row = document.createElement('div');
      row.append(Object.assign(document.createElement('div'), { style: 'height:80px' }));
      return row;
    });
    scroller.append(...rows);
    document.body.append(scroller);
    const nextFrame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    scroller.scrollTop = 3500;
    const far = skipFarRows(scroller, () => {});
    far.sync(rows);
    for (let i = 0; i < 20 && !far.isAside(rows[0]); i++) await nextFrame();
    await nextFrame();
    const above = rows.slice(0, 12).filter(row => far.isAside(row));
    // All of these rows stay within the reveal margin after the full anchor correction.
    for (const row of above) (row.firstElementChild as HTMLElement).style.height = '105px';
    scroller.scrollTop = 1950;
    const anchor = rows[27], before = anchor.getBoundingClientRect().top;
    const batches: number[] = [];
    let remaining = above.length, drift = 0;
    for (let frame = 0; frame < 40 && remaining; frame++) {
      await nextFrame();
      const count = above.filter(row => far.isAside(row)).length;
      if (remaining !== count) batches.push(remaining - count);
      remaining = count;
      drift = Math.max(drift, Math.abs(anchor.getBoundingClientRect().top - before));
    }
    const top = scroller.scrollTop;
    far.sync([]);
    scroller.remove();
    return { count: above.length, remaining, batches, drift, top };
  });
  expect(result.count).toBeGreaterThan(8);
  expect(result.remaining).toBe(0);
  expect(result.batches.length).toBeGreaterThan(1);
  expect(Math.max(...result.batches)).toBeLessThanOrEqual(4);
  expect(result.top).toBe(1950 + result.count * 25);
  expect(result.drift).toBeLessThanOrEqual(2);
});

test('rapid upward jumps reveal the viewport before the deferred rows below it', async ({ page }) => {
  await page.goto('/');
  const results = await page.evaluate(async () => {
    const { skipFarRows } = await import(/* @vite-ignore */ `${location.origin}/src/transcript-window.ts`) as typeof import('../../src/transcript-window');
    const nextFrame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    const until = async (ready: () => boolean) => {
      for (let frame = 0; frame < 120; frame++) {
        if (ready()) return;
        await nextFrame();
      }
      throw new Error('Deferred rows did not enter the observer margin');
    };
    const results = [];
    for (const skipped of [40, 70, 100]) {
      const scroller = document.body.appendChild(document.createElement('div'));
      const height = 18, visibleIndex = 6;
      scroller.style.cssText = `position:fixed;inset:0 auto auto 0;width:200px;height:${height}px;overflow:auto;overflow-anchor:none`;
      const seen = new Set<HTMLElement>();
      let reads = 0;
      const rows = Array.from({ length: visibleIndex + 1 + skipped }, () => {
        const row = scroller.appendChild(document.createElement('div'));
        row.style.height = `${height}px`;
        const rect = row.getBoundingClientRect.bind(row);
        row.getBoundingClientRect = () => { reads++; seen.add(row); return rect(); };
        return row;
      });
      scroller.appendChild(document.createElement('div')).style.height = '5000px';
      const scroll = (top: number) => {
        scroller.scrollTop = top;
        scroller.dispatchEvent(new Event('scroll'));
      };
      scroll(5000);
      const far = skipFarRows(scroller, () => {}, () => true);
      far.sync(rows);
      await until(() => rows.every(far.isAside));
      const cutoff = rows.length * height + 400;
      scroll(cutoff);
      await until(() => seen.size === rows.length);
      const allHeld = rows.every(far.isAside);

      reads = 0;
      for (let step = 1; step <= 8; step++) scroll(cutoff + step);
      for (let step = 7; step >= 0; step--) scroll(cutoff + step);
      const idleReads = reads;
      reads = 0;
      scroll(visibleIndex * height);
      const jumpReads = reads;
      const visible = rows[visibleIndex];
      const belowHeld = rows.slice(visibleIndex + 1).every(far.isAside);
      let frames = 0;
      while (far.isAside(visible) && frames < 2) {
        await nextFrame();
        frames++;
      }
      const view = scroller.getBoundingClientRect(), box = visible.getBoundingClientRect();
      results.push({ skipped, allHeld, idleReads, jumpReads, belowHeld, frames, revealed: !far.isAside(visible), intersects: box.bottom > view.top && box.top < view.bottom });
      far.sync([]);
      scroller.remove();
    }
    return results;
  });
  for (const result of results) {
    const jump = `jump past ${result.skipped} deferred rows`;
    expect(result.allHeld, jump).toBe(true);
    expect(result.idleReads, jump).toBe(16);
    expect(result.revealed && result.intersects, jump).toBe(true);
    expect(result.frames, jump).toBeLessThanOrEqual(1);
    expect(result.belowHeld, jump).toBe(true);
    expect(result.jumpReads, jump).toBeLessThanOrEqual(Math.ceil(Math.log2(result.skipped + 7)) + 2);
  }
});

test('transcript window reveals deferred visible rows even when geometry exhausts the frame budget', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { skipFarRows } = await import(/* @vite-ignore */ `${location.origin}/src/transcript-window.ts`) as typeof import('../../src/transcript-window');
    const scroller = document.body.appendChild(document.createElement('div'));
    scroller.style.cssText = 'position:fixed;inset:0 auto auto 0;width:200px;height:90px;overflow:auto;overflow-anchor:none';
    const probed = new Set<HTMLElement>();
    const rows = Array.from({ length: 8 }, () => {
      const row = scroller.appendChild(document.createElement('div'));
      row.style.height = '30px';
      const bounds = row.getBoundingClientRect.bind(row);
      row.getBoundingClientRect = () => { probed.add(row); return bounds(); };
      return row;
    });
    scroller.appendChild(document.createElement('div')).style.height = '5000px';
    const nextFrame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    const until = async (ready: () => boolean) => {
      for (let frame = 0; frame < 120; frame++) {
        if (ready()) return;
        await nextFrame();
      }
      throw new Error('Deferred rows did not enter the observer margin');
    };
    scroller.scrollTop = 5000;
    const far = skipFarRows(scroller, () => {}, () => true);
    far.sync(rows);
    await until(() => rows.every(far.isAside));
    scroller.scrollTop = rows.length * 30 + 400;
    await until(() => probed.size === rows.length);
    const initiallyDeferred = rows.every(far.isAside);

    const realNow = performance.now;
    let clock = realNow.call(performance);
    const bounds = scroller.getBoundingClientRect.bind(scroller);
    performance.now = () => clock;
    scroller.getBoundingClientRect = () => { clock += 5; return bounds(); };
    try {
      scroller.scrollTop = 0;
      scroller.dispatchEvent(new Event('scroll'));
      const visible = rows.slice(0, 3);
      const revealed = () => visible.filter(row => !far.isAside(row)).length;
      const firstPass = revealed();
      for (let frame = 0; frame < 10 && revealed() < visible.length; frame++) await nextFrame();
      return { initiallyDeferred, firstPass, eventuallyRevealed: revealed() };
    } finally {
      performance.now = realNow;
      far.sync([]);
      scroller.remove();
    }
  });
  expect(result).toEqual({ initiallyDeferred: true, firstPass: 1, eventuallyRevealed: 3 });
});

test('revealing unchanged and subpixel-height far rows never writes scrollTop', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { skipFarRows } = await import(/* @vite-ignore */ `${location.origin}/src/transcript-window.ts`);
    const scroller = document.createElement('div');
    scroller.style.cssText = 'position:fixed;inset:0 auto auto 0;width:300px;height:350px;overflow:auto;overflow-anchor:none';
    const rows = Array.from({ length: 60 }, () => {
      const row = document.createElement('div');
      row.append(Object.assign(document.createElement('div'), { style: 'height:80px' }));
      return row;
    });
    scroller.append(...rows);
    document.body.append(scroller);
    const nextFrame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    scroller.scrollTop = 3500;
    let shifts = 0;
    const far = skipFarRows(scroller, () => { shifts++; });
    far.sync(rows);
    for (let i = 0; i < 20 && !far.isAside(rows[0]); i++) await nextFrame();
    const above = rows.slice(0, 15).filter(row => far.isAside(row));
    // The two nearest rows reveal in separate batches (the first batch is one row).
    for (const row of above.slice(-2)) (row.firstElementChild as HTMLElement).style.height = '80.375px';
    scroller.scrollTop = 1950;
    const scrollTop = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollTop')!;
    const writes: number[] = [];
    Object.defineProperty(scroller, 'scrollTop', {
      get() { return scrollTop.get!.call(this); },
      set(top: number) { writes.push(top); scrollTop.set!.call(this, top); },
    });
    for (let i = 0; i < 40 && above.some(row => far.isAside(row)); i++) await nextFrame();
    const remaining = above.filter(row => far.isAside(row)).length;
    far.sync([]);
    scroller.remove();
    return { count: above.length, remaining, writes, shifts };
  });
  expect(result.count).toBeGreaterThan(2);
  expect(result.remaining).toBe(0);
  expect(result.writes).toEqual([]);
  expect(result.shifts).toBe(0);
});

test('a long agent thread opens on a window, and steps deep into it set the far cards aside', async ({ page }) => {
  const errors = watchErrors(page);
  const long = (label: string) => `## Result ${label}\n\n${'Some **formatted** text. '.repeat(30)}`;
  await exposePreviewMessages(page, { 'session-2': agentTurns(60, 'session-2', long) });
  await page.goto('/');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  const transcript = transcriptOf(page), cards = transcript.locator('.turn-card');
  await expect(transcript.getByRole('heading', { name: 'Result 059' })).toBeVisible({ timeout: 20_000 });
  await page.waitForTimeout(800);
  expect(await cards.count()).toBeLessThanOrEqual(10);
  await expect(async () => {
    await transcript.evaluate(node => { node.scrollTop = 0; node.dispatchEvent(new Event('scroll')); });
    expect(await cards.count()).toBeGreaterThanOrEqual(40);
  }).toPass({ timeout: 45_000 });
  await settled(page);
  const aside = await transcript.evaluate(node => [...node.querySelectorAll<HTMLElement>(':scope > *')].filter(row => row.style.contentVisibility === 'auto' && (row.matches('.turn-card') || row.querySelector('.turn-card'))).length);
  expect(aside, 'cards far from the reader skip layout').toBeGreaterThan((await cards.count()) / 3);
  expect(errors).toEqual([]);
});
});
