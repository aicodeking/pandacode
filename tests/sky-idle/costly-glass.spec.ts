import { expect, test, type Page } from '@playwright/test';
import { sky, open, setIdleAfter, frames, paints, forceFrameMs, setSky, costlyPaint, glass, SURFACES, surfaceAlphas } from '../helpers/sky-idle';


test('sustained costly paints turn the glass solid, and a later improvement brings it back', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await setIdleAfter(page, 1e9);
  // Load the lazy progress pip stylesheet before measuring its real glass fill.
  await page.evaluate(async () => { await import('/src/progress-pip.ts'); });
  const before = await glass(page);
  const seeThrough = await surfaceAlphas(page);
  for (const spec of ['button.pp-pill', 'div.agents-dock-popover']) expect(seeThrough[spec], `${spec} is see-through glass on a cheap renderer`).toBeLessThan(1);
  expect(before.filter, 'the glass blurs on a cheap renderer').toContain('blur');
  expect(before.background).not.toBe(before.solid);
  expect(await costlyPaint(page)).toBe(false);
  await setSky(page, { costlyPaintMs: 1500, cheapPaintMs: 1500 });
  await forceFrameMs(page, 40);
  await expect.poll(() => costlyPaint(page), { timeout: 15_000 }).toBe(true);
  const costly = await glass(page);
  expect(costly.filter, 'no blur while paint is costly').toBe('none');
  expect(costly.background, 'the solid reduced-transparency fill').toBe(costly.solid);
  expect(costly.blurred, 'elements still blurring their backdrop').toBe(0);
  const opaque = await surfaceAlphas(page);
  for (const spec of SURFACES) expect(opaque[spec], `${spec} takes a solid fill while paint is costly`).toBe(1);
  // Establish that solid rendering is still costly before the independent renderer improvement.
  await expect.poll(() => page.evaluate(() => (window as any).__sky.solidPaintCost), { timeout: 10_000 }).toBe(40);
  await forceFrameMs(page, 1);
  await expect.poll(() => costlyPaint(page), { timeout: 15_000 }).toBe(false);
  const back = await glass(page);
  expect(back.filter).toContain('blur');
  expect(back.background).toBe(before.background);
  expect(await surfaceAlphas(page), 'the glass surfaces are see-through again').toEqual(seeThrough);
});

test('cheap paints never set costly paint, and the probe goes quiet once settled, sampling a burst now and then', async ({ page }) => {
  test.setTimeout(60_000);
  await page.addInitScript(() => {
    (window as any).__costlyPaintSeen = false;
    new MutationObserver(() => { if (document.documentElement.hasAttribute('data-costly-paint')) (window as any).__costlyPaintSeen = true; })
      .observe(document.documentElement, { attributes: true, attributeFilter: ['data-costly-paint'] });
  });
  await open(page);
  await setIdleAfter(page, 1e9);
  const samples = () => page.evaluate(() => (window as any).__sky.samples as number);
  const settled = () => page.evaluate(() => (window as any).__sky.resampleIn as number > 0);
  // The renderer's own costs settle as well (logged only: a loaded box can make a real frame look costly).
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  await page.waitForTimeout(1500);
  console.log(`measured frame costs: ${(await page.evaluate(() => (window as any).__sky.frameCosts as number[])).map(ms => ms.toFixed(1)).join(', ')}; settled: ${await settled()}`);
  await setSky(page, { resampleMs: 3000 });
  await forceFrameMs(page, 2);
  await expect.poll(settled, { timeout: 10_000 }).toBe(true);
  const from = await samples(), paintsFrom = await frames(page);
  await page.waitForTimeout(1500);
  expect(await frames(page), 'the sky keeps painting').toBeGreaterThan(paintsFrom);
  expect(await samples(), 'no samples while settled').toBe(from);
  // The next burst: 8 fresh frames, then quiet again.
  await expect.poll(samples, { timeout: 10_000 }).toBe(from + 8);
  await expect.poll(settled).toBe(true);
  expect(await samples()).toBe(from + 8);
  expect(await page.evaluate(() => (window as any).__costlyPaintSeen as boolean), 'costly paint on a cheap renderer').toBe(false);
  expect(await costlyPaint(page)).toBe(false);
});

test('cheap solid frames cannot repeatedly restore expensive glass', async ({ page }) => {
  test.setTimeout(30_000);
  await open(page);
  await setIdleAfter(page, 1e9);
  await setSky(page, { costlyPaintMs: 300, cheapPaintMs: 300, resampleMs: 300 });
  await page.evaluate(() => {
    const read = (window as any).__sky;
    (window as any).__glassSwitches = [];
    const update = () => {
      const solid = document.documentElement.hasAttribute('data-costly-paint');
      (window as any).__glassSwitches.push(solid);
      read.forceFrameMs = solid ? 1 : 40;
    };
    new MutationObserver(update).observe(document.documentElement, { attributes: true, attributeFilter: ['data-costly-paint'] });
    update();
  });
  await expect.poll(() => costlyPaint(page), { timeout: 10_000 }).toBe(true);
  const from = await frames(page);
  await page.waitForTimeout(6500);
  expect(await page.evaluate(() => (window as any).__glassSwitches)).toEqual([false, true]);
  expect(await frames(page), 'solid fallback keeps the sky moving').toBeGreaterThan(from);
  expect((await glass(page)).filter).toBe('none');
});

test('a later sustained costly solid period, then sustained cheap solid frames, bring the glass back', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await setIdleAfter(page, 1e9);
  await setSky(page, { costlyPaintMs: 2500, cheapPaintMs: 600, resampleMs: 300 });
  const solidCost = () => page.evaluate(() => (window as any).__sky.solidPaintCost as number | null);
  await forceFrameMs(page, 40);
  await expect.poll(() => costlyPaint(page), { timeout: 15_000 }).toBe(true);
  // The first solid frames are cheap: that only shows the fallback helped, so the probe settles and nothing recovers.
  await forceFrameMs(page, 1);
  await expect.poll(() => page.evaluate(() => (window as any).__sky.resampleIn as number), { timeout: 10_000 }).toBeGreaterThan(0);
  await page.waitForTimeout(1500);
  expect(await costlyPaint(page)).toBe(true);
  expect(await solidCost()).toBeNull();
  // A spike shorter than the costly sustain is no evidence either.
  await forceFrameMs(page, 40);
  await page.waitForTimeout(2000);
  await forceFrameMs(page, 1);
  await page.waitForTimeout(1500);
  expect(await solidCost(), 'a short costly spike is not recovery evidence').toBeNull();
  expect(await costlyPaint(page)).toBe(true);
  // Solid frames that stay costly for the whole sustain, then stay cheap for the hysteresis, restore the glass.
  await forceFrameMs(page, 40);
  await expect.poll(solidCost, { timeout: 15_000 }).toBe(40);
  expect(await costlyPaint(page), 'still solid while solid frames are costly').toBe(true);
  await forceFrameMs(page, 1);
  await expect.poll(() => costlyPaint(page), { timeout: 15_000 }).toBe(false);
  expect((await glass(page)).filter).toContain('blur');
  expect(await solidCost(), 'the evidence is spent once glass is back').toBeNull();
});
