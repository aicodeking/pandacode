import { expect, test, type Page } from '@playwright/test';
import { SHIPPED_REST_PACE, sky, Paint, open, setIdleAfter, slow, frames, nextPaint, measure, withinTenPercent, record, paints, forceFrameMs, halved } from '../helpers/sky-idle';


test('the resting sky drops to the idle rate after a quiet stretch and keeps the shipped resting pace', async ({ page }) => {
  await open(page);
  await setIdleAfter(page, 1e9);
  const rest = await measure(page, 2000);
  console.log(`rest: ${rest.fps.toFixed(2)} fps, ${rest.ratio.toFixed(3)} scene s per wall s`);
  expect(rest.fps, `${rest.fps.toFixed(1)} fps at rest`).toBeGreaterThan(5);
  // The ~8 fps rest runs the scene at the shipped ~0.8 of the wall clock (125 ms frames clamped to .1 s), never faster.
  expect(withinTenPercent(rest.ratio, SHIPPED_REST_PACE), `scene seconds per wall second at rest (${rest.ratio.toFixed(3)})`).toBe(true);
  expect(rest.ratio).toBeLessThanOrEqual(SHIPPED_REST_PACE + .01);
  expect(await slow(page)).toBe(false);
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  expect(await page.evaluate(() => (window as any).__sky.idleFps as number), 'the daytime sky idles at 3 fps').toBe(3);
  const idle = await measure(page, 3000);
  console.log(`idle: ${idle.fps.toFixed(2)} fps, ${idle.ratio.toFixed(3)} scene s per wall s`);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps when idle`).toBeGreaterThanOrEqual(2);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps when idle`).toBeLessThanOrEqual(4);
  // The scene keeps the resting pace (the old .1 s clamp would make this ~0.3; the wall clock, 1.0, would speed it up).
  expect(withinTenPercent(idle.ratio, SHIPPED_REST_PACE), `scene seconds per wall second when idle (${idle.ratio.toFixed(3)})`).toBe(true);
  expect(idle.ratio).toBeLessThanOrEqual(SHIPPED_REST_PACE + .01);
  // So the drift does not visibly change speed at the switch: the two rates' paces agree within 10%.
  expect(withinTenPercent(idle.ratio, rest.ratio), `rest ${rest.ratio.toFixed(3)} vs idle ${idle.ratio.toFixed(3)}`).toBe(true);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
});

test('a scene with fast motion never drops to 3 fps when idle', async ({ page }) => {
  test.setTimeout(60_000);
  // Rain's sliding drops would jump tens of pixels a paint at 3 fps: it keeps its full rest rate.
  await open(page, 'rain');
  await setIdleAfter(page, 0);
  await page.waitForTimeout(600);
  expect(await page.evaluate(() => (window as any).__sky.idleFps as number)).toBe(8);
  const rain = await measure(page, 2000);
  expect(rain.fps, `${rain.fps.toFixed(1)} fps for idle rain`).toBeGreaterThan(5);
  expect(withinTenPercent(rain.ratio, SHIPPED_REST_PACE), `rain pace ${rain.ratio.toFixed(3)}`).toBe(true);
  // The aurora's shimmer and the stars' twinkle: 6 fps, at the same pace.
  await open(page, 'aurora', '23:00');
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  expect(await page.evaluate(() => (window as any).__sky.idleFps as number)).toBe(6);
  const aurora = await measure(page, 2000);
  expect(aurora.fps, `${aurora.fps.toFixed(1)} fps for the idle aurora`).toBeGreaterThan(4.5);
  expect(withinTenPercent(aurora.ratio, SHIPPED_REST_PACE), `aurora pace ${aurora.ratio.toFixed(3)}`).toBe(true);
  // The sky at night twinkles too; by day it has nothing fast and idles at 3.
  await open(page, 'sky', '23:00');
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  expect(await page.evaluate(() => (window as any).__sky.idleFps as number)).toBe(6);
});

test('the pointer over the sky brings the full rate back at once, without a jump in scene time', async ({ page }) => {
  await open(page);
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  await nextPaint(page);
  await page.evaluate(() => addEventListener('pointermove', () => { (window as any).__movedAt ??= performance.now(); }, { capture: true }));
  await record(page);
  await expect.poll(async () => (await paints(page)).length, { intervals: [10] }).toBeGreaterThan(0);
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 6 });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await page.waitForTimeout(300);
  const moved = await page.evaluate(() => (window as any).__movedAt as number), list = await paints(page);
  const index = list.findIndex(paint => paint.at > moved);
  expect(index, 'a paint after the pointer moved').toBeGreaterThan(0);
  // Not the rest of a 333 ms idle wait: one rAF (headless Chrome wakes its first rAF ~50-75 ms after input, the same from
  // the 8 fps rest state).
  expect(list[index].at - moved, 'the first paint after the pointer moved').toBeLessThan(150);
  // The wake keeps the clock: the first frame spans the idle wait at the resting pace (a wake that restarted the clock
  // would lose it), the burst after it runs at the wall clock, and no single frame jumped ahead of it. Paint times are
  // read off a 2 ms poll and rAF stamps can trail it by a frame or two, hence the margins.
  const before = list[index - 1], first = list[index], end = list.at(-1)!;
  const expected = SHIPPED_REST_PACE * (first.at - before.at) / 1000 + (end.at - first.at) / 1000;
  expect(Math.abs((end.time - before.time) - expected), 'scene time across the wake').toBeLessThan(.05);
  for (let i = index; i < list.length; i++)
    expect(list[i].time - list[i - 1].time, `scene step at paint ${i}`).toBeLessThanOrEqual((list[i].at - list[i - 1].at) / 1000 + .05);
  expect(list.length - index, 'the pointer burst paints well past the idle rate in 300 ms').toBeGreaterThan(5);
});

test('a run starting brings the full rate back at once', async ({ page }) => {
  await open(page);
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  await nextPaint(page);
  await record(page);
  const started = await page.locator('#transcript').evaluate(node => { node.setAttribute('data-running', ''); return performance.now(); });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind'))).toBeGreaterThan(0);
  const list = await paints(page), first = list.find(paint => paint.at > started);
  expect(first, 'a paint after the run started').toBeDefined();
  expect(first!.at - started, 'the first paint after the run started').toBeLessThan(150);
  expect(await slow(page), 'a running thread is never at the idle rate').toBe(false);
  // A run paints at the churn cap (8 fps), never the idle 3.
  const busy = await measure(page, 1500);
  expect(busy.fps, `${busy.fps.toFixed(1)} fps during a run`).toBeGreaterThan(5);
});

test('reduced motion keeps its one still frame, idle rate or not', async ({ page }) => {
  await open(page);
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static');
  expect(await slow(page)).toBe(false);
  await page.waitForTimeout(200);
  const still = await frames(page);
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 5 });
  await page.waitForTimeout(800);
  expect(await frames(page)).toBe(still);
});

test('Still sky pauses animation, survives reload, and hides while wallpapers are on', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await open(page);
  await nextPaint(page);

  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  const openAppearance = async () => {
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await settings.getByRole('tab', { name: 'Appearance', exact: true }).click();
  };
  const back = settings.getByRole('button', { name: 'Back to the workspace' });
  const stillSky = settings.getByRole('checkbox', { name: 'Still sky', exact: true });
  const wallpapers = settings.getByRole('checkbox', { name: 'Wallpapers', exact: true });

  await openAppearance();
  await expect(stillSky).toBeVisible();
  await expect(stillSky).not.toBeChecked();
  await stillSky.check();
  await back.click();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static');
  const still = await frames(page);
  await page.waitForTimeout(400);
  expect(await frames(page)).toBe(still);
  await page.mouse.move(700, 600);
  await page.mouse.move(760, 640, { steps: 5 });
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await page.waitForTimeout(400);
  expect(await frames(page)).toBe(still);
  await expect(sky(page)).toHaveAttribute('data-wind', '0');

  await page.reload();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static');
  // Unchecked below: keep the live loop up afterwards, so the frames it paints can be counted.
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await openAppearance();
  await expect(stillSky).toBeChecked();
  await wallpapers.check();
  await expect(settings.getByText('Still sky', { exact: true })).toBeHidden();
  await wallpapers.uncheck();
  await expect(stillSky).toBeVisible();
  await expect(stillSky).toBeChecked();
  await stillSky.uncheck();
  const paused = await frames(page);
  await back.click();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  await expect.poll(() => frames(page)).toBeGreaterThan(paused + 1);
});

test('costly frames halve the rest and idle rates at the shipped pace, and cheap ones bring them back', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  await setIdleAfter(page, 1e9);
  await forceFrameMs(page, 40);
  await expect.poll(() => halved(page), { timeout: 5000 }).toBe(true);
  await nextPaint(page);
  const rest = await measure(page, 2500);
  console.log(`costly rest: ${rest.fps.toFixed(2)} fps, ${rest.ratio.toFixed(3)} scene s per wall s`);
  expect(rest.fps, `${rest.fps.toFixed(1)} fps at a costly rest`).toBeGreaterThan(3);
  expect(rest.fps, `${rest.fps.toFixed(1)} fps at a costly rest`).toBeLessThan(5);
  expect(withinTenPercent(rest.ratio, SHIPPED_REST_PACE), `costly rest pace (${rest.ratio.toFixed(3)})`).toBe(true);
  // The idle rate halves too, to the 2 fps floor for the daytime sky's 3.
  await setIdleAfter(page, 0);
  await nextPaint(page);
  const idle = await measure(page, 3500);
  console.log(`costly idle: ${idle.fps.toFixed(2)} fps, ${idle.ratio.toFixed(3)} scene s per wall s`);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps at a costly idle`).toBeGreaterThan(1.5);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps at a costly idle`).toBeLessThan(2.6);
  expect(withinTenPercent(idle.ratio, SHIPPED_REST_PACE), `costly idle pace (${idle.ratio.toFixed(3)})`).toBe(true);
  // Cheap frames again: the rates come back, at the same pace.
  await forceFrameMs(page, 1);
  await expect.poll(() => halved(page), { timeout: 10_000 }).toBe(false);
  await setIdleAfter(page, 1e9);
  await nextPaint(page);
  const back = await measure(page, 2000);
  console.log(`restored rest: ${back.fps.toFixed(2)} fps, ${back.ratio.toFixed(3)} scene s per wall s`);
  expect(back.fps, `${back.fps.toFixed(1)} fps once frames are cheap`).toBeGreaterThan(5);
  expect(withinTenPercent(back.ratio, SHIPPED_REST_PACE), `restored pace (${back.ratio.toFixed(3)})`).toBe(true);
});

test('costly frames keep rain at its 4 fps floor, and a run keeps its rate', async ({ page }) => {
  await open(page, 'rain');
  await forceFrameMs(page, 40);
  await setIdleAfter(page, 0);
  await expect.poll(() => halved(page), { timeout: 5000 }).toBe(true);
  await nextPaint(page);
  const rain = await measure(page, 2500);
  expect(rain.fps, `${rain.fps.toFixed(1)} fps for costly idle rain`).toBeGreaterThan(3);
  expect(rain.fps, `${rain.fps.toFixed(1)} fps for costly idle rain`).toBeLessThan(5);
  expect(withinTenPercent(rain.ratio, SHIPPED_REST_PACE), `costly rain pace ${rain.ratio.toFixed(3)}`).toBe(true);
  // A run churning the transcript keeps its 8 fps cap however costly the frames: streaming rates are untouched.
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  const busy = await measure(page, 1500);
  expect(busy.fps, `${busy.fps.toFixed(1)} fps during a costly run`).toBeGreaterThan(5);
  expect(await slow(page)).toBe(false);
});

test('cheap frames keep the shipped rest and idle rates', async ({ page }) => {
  await open(page);
  // What this renderer measures on its own (logged only: a loaded box can make a real frame look costly).
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  await page.waitForTimeout(1500);
  console.log(`measured frame costs: ${(await page.evaluate(() => (window as any).__sky.frameCosts as number[])).map(ms => ms.toFixed(1)).join(', ')}`);
  await forceFrameMs(page, 2);
  await setIdleAfter(page, 1e9);
  await page.waitForTimeout(1200);
  expect(await halved(page)).toBe(false);
  const rest = await measure(page, 2000);
  expect(rest.fps, `${rest.fps.toFixed(1)} fps at a cheap rest`).toBeGreaterThan(5);
  expect(withinTenPercent(rest.ratio, SHIPPED_REST_PACE), `cheap rest pace (${rest.ratio.toFixed(3)})`).toBe(true);
  await setIdleAfter(page, 0);
  await expect.poll(() => slow(page)).toBe(true);
  const idle = await measure(page, 3000);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps at a cheap idle`).toBeGreaterThanOrEqual(2);
  expect(idle.fps, `${idle.fps.toFixed(1)} fps at a cheap idle`).toBeLessThanOrEqual(4);
  expect(await halved(page)).toBe(false);
});
