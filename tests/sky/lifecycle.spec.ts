import { expect, test } from '@playwright/test';
import { frames, open, parkForSwitch, sceneCanvas, sky } from './helpers';

// No idle precompile (removed from src/sky-window.ts for memory): warming every scene would load every scene's shader
// chunk and hold a program for scenes the reader may never open. A scene compiles on its first visit, without blocking
// (the outgoing frame stays up meanwhile). Before this change the first live context warmed every scene on idle slots.
test('a live sky compiles only its own scene, on idle and after a park', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  const compiled = () => page.evaluate(() => (window as any).__sky.compiled as string[]);
  const shaders = () => page.evaluate(() => (window as any).__sky.shaders as string[]);
  await expect(sceneCanvas(page)).toBeVisible({ timeout: 12_000 });
  await expect.poll(compiled, { timeout: 12_000 }).toEqual(['sky']);
  // Seconds of idle slots after the last input: nothing else is fetched or compiled.
  await page.waitForTimeout(2500);
  expect(await compiled()).toEqual(['sky']);
  expect(await shaders()).toEqual(['sky']);

  await parkForSwitch(page);
  expect(await compiled()).toEqual([]);

  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await expect.poll(compiled, { timeout: 12_000 }).toContain('sky');
  await page.waitForTimeout(1500);
  await expect.poll(compiled).toEqual(['sky']);
  expect(await shaders()).toEqual(['sky']);
});

test('the sky is the default scene and the Wallpapers switch starts off', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toBeVisible();
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
  await expect(page.locator('.workspace')).not.toHaveAttribute('data-wallpaper');
  // The sky sits behind the conversation inside the main pane, never over the sidebar, and takes no input.
  const [layer, pane] = await Promise.all([sky(page).boundingBox(), page.locator('.main-pane').boundingBox()]);
  expect(layer).toEqual(pane);
  await expect(sky(page)).toHaveCSS('pointer-events', 'none');
  await expect(sky(page)).toHaveAttribute('aria-hidden', 'true');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Appearance', exact: true }).click();
  const toggle = page.getByRole('checkbox', { name: 'Wallpapers', exact: true });
  await expect(toggle).not.toBeChecked();
  // Settings covers the thread: the sky pauses.
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  // The Custom swatch is a hue wheel until a custom colour is picked, never a copy of Blue.
  await expect(page.locator('.accent-custom .accent-swatch')).toHaveClass(/accent-swatch-pick/);
  const builtIn = page.locator('.vsix-choice[data-theme-id=""] small');
  await expect(builtIn).toHaveText('Built in · your accent, over the sky');
  await toggle.check();
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'wallpaper');
  await expect(sky(page)).toBeHidden();
  // The theme and accent rows follow the switch at once.
  await expect(builtIn).toHaveText('Built in · accent and wallpaper apply');
  await toggle.uncheck();
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
  await expect(builtIn).toHaveText('Built in · your accent, over the sky');
});

test('a running agent raises the wind smoothly and lets it fall again', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-wind', '0');
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  // Eased over about a second, never a jump.
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind'))).toBeGreaterThan(0);
  const early = Number(await sky(page).getAttribute('data-wind'));
  expect(early).toBeLessThan(.9);
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind')), { timeout: 4000 }).toBeGreaterThan(.97);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await page.locator('#transcript').evaluate(node => node.removeAttribute('data-running'));
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind')), { timeout: 4000 }).toBe(0);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
});

test('the sky pauses while the document is hidden and resumes when shown', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  const hide = (hidden: boolean) => page.evaluate(value => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => value });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
  await hide(true);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
  const before = await frames(page);
  await page.waitForTimeout(600);
  expect(await frames(page)).toBe(before);
  await hide(false);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  await expect.poll(() => frames(page)).toBeGreaterThan(before);
});

test('the sky pauses in the board and GitHub views and resumes in the conversation', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  for (const view of ['Board', 'GitHub']) {
    await page.getByRole('button', { name: /^Workspace view: / }).click();
    await page.getByRole('menuitemradio', { name: view, exact: true }).click();
    await expect(sky(page)).toHaveAttribute('data-sky-state', 'paused');
    await expect(page.locator('.workspace')).not.toHaveAttribute('data-scene');
    const before = await frames(page);
    await page.waitForTimeout(600);
    expect(await frames(page), `no paints in ${view}`).toBe(before);
  }
  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name: 'Conversation', exact: true }).click();
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  await expect(page.locator('.workspace')).toHaveAttribute('data-scene', 'sky');
});

test('the pointer over a message or the composer leaves the clouds alone', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  const box = (await page.locator('#composer').boundingBox())!;
  await page.mouse.move(box.x + 40, box.y + 20); await page.mouse.move(box.x + 120, box.y + 30, { steps: 6 });
  await page.waitForTimeout(200);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
});

test('the wind starts on the frame the run starts', async ({ page }) => {
  await open(page);
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving', { timeout: 100 });
  await expect.poll(async () => Number(await sky(page).getAttribute('data-wind')), { timeout: 150, intervals: [16] }).toBeGreaterThan(0);
});

test('at rest the sky paints at a low frame rate, and reduced motion leaves one still frame', async ({ page }) => {
  await open(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
  // Under load (8 WebKit workers) the shader can still be compiling here: count from the first drawn frame, not before it.
  await expect.poll(() => frames(page), { timeout: 12_000 }).toBeGreaterThan(0);
  const start = await frames(page);
  await page.waitForTimeout(2000);
  const idle = (await frames(page)) - start;
  expect(idle).toBeGreaterThan(4);
  expect(idle).toBeLessThanOrEqual(20);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'static');
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  const still = await frames(page);
  await page.mouse.move(600, 400); await page.mouse.move(700, 450, { steps: 5 });
  await page.waitForTimeout(800);
  expect(await frames(page)).toBe(still);
  await expect(sky(page)).toHaveAttribute('data-wind', '0');
});

test('the governor drops the render scale under long paints and restores it after a quiet stretch', async ({ page }) => {
  await open(page);
  const scale = () => page.evaluate(() => (window as any).__sky.scale as number);
  expect(await scale()).toBe(.6);
  // A live run churns the transcript, so the loop paints at the idle 8 fps, not the wind's 30: 30 samples take ~3.75 s.
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await page.evaluate(() => { (window as any).__sky.quietMs = 400; (window as any).__sky.forcePaintMs = 20; });
  await expect.poll(scale, { timeout: 15000 }).toBe(.45);
  // The live buffer follows the scale down (the 0.75-per-CSS-pixel floor drops with it, so DPR 1 gives up detail too).
  await expect.poll(() => page.evaluate(() => {
    const s = (window as any).__sky, [width] = s.buffer as [number, number];
    return Math.abs(width / document.querySelector('.thread-sky')!.clientWidth - Math.max(.75 * .45 / .6, Math.min(devicePixelRatio, 2) * .45)) < .01;
  }), { timeout: 5000 }).toBe(true);
  // Still slow: it stays down.
  await page.waitForTimeout(1500);
  expect(await scale()).toBe(.45);
  await page.evaluate(() => { (window as any).__sky.forcePaintMs = 1; });
  await expect.poll(scale, { timeout: 15000 }).toBe(.6);
});

/* The live drawing buffer follows the display (src/scenes/gl.ts `liveRatio`): 0.6 of device pixels with DPR capped at 2,
 * at least 0.75 per CSS pixel, within the 2560 × 1600 guard. A fixed 480 × 300 cap lost the near clouds, stars and drops. */
for (const dpr of [1, 2]) test.describe(`at DPR ${dpr}`, () => {
  test.use({ deviceScaleFactor: dpr });
  test('the live WebGL drawing buffer keeps DPR-aware detail, stretched over the pane by CSS', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await open(page);
    await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
    await expect.poll(() => page.evaluate(() => (window as any).__sky.glLive as boolean), { timeout: 12_000 }).toBe(true);
    expect(await page.evaluate(() => devicePixelRatio)).toBe(dpr);
    const [width, height] = await page.evaluate(() => (window as any).__sky.buffer as [number, number]);
    const pane = await sky(page).evaluate(node => [node.clientWidth, node.clientHeight]);
    const ratio = Math.max(.75, dpr * .6);
    expect(Math.abs(width - pane[0] * ratio), `buffer width ${width} for a ${pane[0]} px pane at ${ratio}`).toBeLessThanOrEqual(1);
    expect(Math.abs(height - pane[1] * ratio), `buffer height ${height} for a ${pane[1]} px pane at ${ratio}`).toBeLessThanOrEqual(1);
    expect(Math.max(width, height), 'long side within the guard').toBeLessThanOrEqual(2560);
    expect(Math.min(width, height), 'short side within the guard').toBeLessThanOrEqual(1600);
    expect(await page.evaluate(() => (window as any).__sky.drawingBufferWidth as number), 'the context holds that buffer').toBe(width);
  });
});

test('the pointer over the sky stirs the clouds without taking clicks, focus or selection', async ({ page }) => {
  await open(page);
  await page.locator('#prompt').focus();
  const start = await frames(page);
  await page.mouse.move(700, 600); await page.mouse.move(760, 640, { steps: 6 });
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'moving');
  await expect.poll(() => frames(page)).toBeGreaterThan(start + 3);
  await expect(page.locator('#prompt')).toBeFocused();
  // Once the pointer rests, the clouds settle and the loop drops back to the idle rate within about a second.
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle', { timeout: 1500 });
  expect(await page.evaluate(() => (window as any).__sky.scale)).toBeGreaterThan(0);
  // Text under the pointer stays selectable (a word near the start: the box's centre can fall on a space).
  const message = page.locator('#transcript .message-content').first();
  await message.dblclick({ position: { x: 40, y: 14 } });
  expect(await page.evaluate(() => getSelection()?.toString().trim().length ?? 0)).toBeGreaterThan(0);
});
