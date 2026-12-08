import { expect, test, type Page } from '@playwright/test';

test.use({ deviceScaleFactor: 1 });

/** Each thread shows its own scene (src/scenes/: `sceneFor` hashes the thread id), crossfading on a switch. */
const layer = (page: Page) => page.locator('.thread-sky');
const sky = <T>(page: Page, key: string) => page.evaluate(name => (window as any).__sky[name], key) as Promise<T>;
const rows = (page: Page) => page.locator('#navigation .task-item[data-id]');

async function open(page: Page, query = '', { keepLive = false } = {}): Promise<void> {
  await page.goto(`/?sky=12:00${query}`, { waitUntil: keepLive ? 'commit' : 'load' });
  if (keepLive) {
    // Keep the initial context live before data-gl can mark the first parked JPEG.
    await page.waitForFunction(() => {
      const state = (window as any).__sky;
      if (!state) return false;
      state.parkAfterMs = 1e9;
      return true;
    });
  }
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await wakeSky(page);
  await expect(layer(page)).toHaveAttribute('data-gl', '', { timeout: 15_000 });
}
/** The sky starts lazily (src/sky-window.ts `wake`): an animated sky holds no WebGL context and stays
 * `data-sky-state="deferred"` until real activity. These specs need the live sky, so they move the pointer over the pane, off any
 * readable surface, until the gate has opened. Booting lasts for the page, so a reload has to wake it again. */
async function wakeSky(page: Page): Promise<void> {
  await expect.poll(() => page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>('.main-pane'), state = (window as any).__sky;
    if (!pane || !state) return false;
    if (!state.booted) {
      const rect = pane.getBoundingClientRect();
      pane.dispatchEvent(new PointerEvent('pointermove', { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, pointerType: 'mouse', bubbles: true }));
    }
    return state.booted as boolean;
  }), { timeout: 10_000 }).toBe(true);
}
/** Opens each listed thread in turn and records the scene it shows. */
async function scenesByThread(page: Page): Promise<Map<string, string>> {
  const seen = new Map<string, string>();
  const ids = await rows(page).evaluateAll(nodes => nodes.map(node => (node as HTMLElement).dataset.id!));
  for (const id of ids.slice(0, 8)) {
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await expect.poll(() => page.evaluate(() => document.querySelector('.thread-sky')?.getAttribute('data-thread-scene'))).toBeTruthy();
    await page.waitForTimeout(50);
    seen.set(id, (await layer(page).getAttribute('data-thread-scene'))!);
  }
  return seen;
}

test('a thread keeps its scene across switches and reloads, and threads differ', async ({ page }) => {
  test.setTimeout(60_000);
  await open(page);
  const first = await scenesByThread(page);
  expect(new Set(first.values()).size, JSON.stringify([...first])).toBeGreaterThan(1);
  const again = await scenesByThread(page);
  expect([...again]).toEqual([...first]);
  await page.reload();
  await expect(page.locator('#prompt')).toBeEnabled();
  await wakeSky(page);
  await expect(layer(page)).toHaveAttribute('data-gl', '', { timeout: 15_000 });
  await expect(rows(page).nth(first.size - 1)).toBeAttached();
  expect([...await scenesByThread(page)]).toEqual([...first]);
});

test('a switch crossfades, first paint does not, and no thread shows the sky', async ({ page }) => {
  test.setTimeout(45_000);
  await open(page, '', { keepLive: true });
  await page.waitForTimeout(400);
  expect(await sky<number>(page, 'fades'), 'no fade on first paint').toBe(0);
  const scenes = await scenesByThread(page);
  const entries = [...scenes];
  const [a, b] = [entries[0], entries.find(([, scene]) => scene !== entries[0][1])!];
  await page.locator(`#navigation .task-item[data-id="${a[0]}"]`).click();
  await expect(layer(page)).not.toHaveAttribute('data-fading');
  const before = await sky<number>(page, 'fades');
  // The old scene's last frame sits over the new one and fades out (opacity only) in about 300 ms.
  const [fading] = await Promise.all([
    page.waitForFunction(() => {
      const root = document.querySelector<HTMLElement>('.thread-sky');
      const canvas = root?.querySelector<HTMLCanvasElement>('.thread-sky-fade');
      if (!root || !canvas || root.getAttribute('data-fading') !== 'true' || canvas.hidden) return null;
      const style = getComputedStyle(canvas);
      if (style.display === 'none' || style.visibility === 'hidden') return null;
      const rect = canvas.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return null;
      return { opacity: Number(style.opacity) };
    }, undefined, { timeout: 5000 }),
    page.locator(`#navigation .task-item[data-id="${b[0]}"]`).click(),
  ]);
  const fade = layer(page).locator('.thread-sky-fade');
  expect((await fading.jsonValue()).opacity).toBeLessThan(1.01);
  await expect(layer(page)).not.toHaveAttribute('data-fading', { timeout: 1000 });
  await expect(fade).toBeHidden();
  expect(await sky<number>(page, 'fades')).toBe(before + 1);
  await expect(layer(page)).toHaveAttribute('data-thread-scene', b[1]);
  // The new-task page has no thread: the sky.
  await page.getByRole('button', { name: /^New task/ }).click();
  await expect(page.locator('.new-task-welcome h1')).toBeVisible();
  await expect(layer(page)).toHaveAttribute('data-thread-scene', 'sky');
});

test('?scene= pins one scene for every thread and the new-task page', async ({ page }) => {
  test.setTimeout(45_000);
  await open(page, '&scene=aurora');
  await expect(layer(page)).toHaveAttribute('data-thread-scene', 'aurora');
  const scenes = await scenesByThread(page);
  expect(new Set(scenes.values())).toEqual(new Set(['aurora']));
  expect(await sky<number>(page, 'fades')).toBe(0);
  await page.getByRole('button', { name: /^New task/ }).click();
  await expect(page.locator('.new-task-welcome h1')).toBeVisible();
  await expect(layer(page)).toHaveAttribute('data-thread-scene', 'aurora');
});

test('reduced motion switches scenes at once', async ({ page }) => {
  test.setTimeout(45_000);
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/?sky=12:00');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });
  await expect(layer(page)).toHaveAttribute('data-sky-state', 'static', { timeout: 15_000 });
  const scenes = [...await scenesByThread(page)];
  const b = scenes.find(([, scene]) => scene !== scenes.at(-1)![1])!;
  await page.locator(`#navigation .task-item[data-id="${b[0]}"]`).click();
  await expect(layer(page)).toHaveAttribute('data-thread-scene', b[1]);
  expect(await sky<number>(page, 'fades')).toBe(0);
  expect(await sky<number>(page, 'generations')).toBe(0);
  expect(await sky<string[]>(page, 'shaders')).toEqual([]);
  await expect(layer(page)).toHaveAttribute('data-sky-state', 'static');
});

test('scene shaders load on demand: a parked sky has fetched its own scene module and no other', async ({ page }) => {
  // The dev server serves hundreds of modules: keep every resource entry, not the default 250.
  await page.addInitScript(() => performance.setResourceTimingBufferSize(100_000));
  await open(page, '&scene=sky');
  await expect(layer(page)).toHaveAttribute('data-sky-state', 'parked', { timeout: 10_000 });
  expect(await sky<string[]>(page, 'shaders')).toEqual(['sky']);
  const fetched = await page.evaluate(() => performance.getEntriesByType('resource').map(entry => new URL(entry.name).pathname)
    .filter(path => /\/src\/scenes\/(?!index|gl|pick|types)[a-z]+\.ts$/.test(path)));
  expect([...new Set(fetched)]).toEqual(['/src/scenes/sky.ts']);
  // The metadata is there without them: every scene is registered, and a pinned one shows its CSS sky at once.
  expect(await sky<string[]>(page, 'scenes')).toEqual(['alpine', 'aurora', 'dunes', 'lagoon', 'nebula', 'ocean', 'rain', 'sky']);
});

// No idle precompile (removed from src/sky-window.ts for memory): the first live context no longer warms every scene,
// since that loaded every shader chunk and held programs for scenes the reader may never open. A live, never-parked sky
// keeps only its own scene's module and program; another scene compiles on its first visit.
test('a live sky leaves other scene shaders unloaded on idle', async ({ page }) => {
  test.setTimeout(45_000);
  test.skip(await page.evaluate(() => typeof requestIdleCallback !== 'function'), 'requestIdleCallback unavailable');
  // A scene module whose fields differ from src/scenes/index.ts's eager metadata is reported in development.
  const problems: string[] = [];
  page.on('console', message => { if (/Scene metadata|shader failed to load/.test(message.text())) problems.push(message.text()); });
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, '&scene=sky', { keepLive: true });
  await expect.poll(() => sky<string[]>(page, 'compiled'), { timeout: 10_000 }).toEqual(['sky']);
  // Idle slots well past the input quiet time: still only its own scene.
  await page.waitForTimeout(2500);
  expect(await sky<string[]>(page, 'compiled')).toEqual(['sky']);
  expect(await sky<number>(page, 'generations')).toBe(1);
  expect(await sky<string[]>(page, 'shaders'), 'only the shown scene module loaded').toEqual(['sky']);
  expect(problems, 'eager scene metadata matches each module').toEqual([]);
});

// The live buffer per CSS pixel of the scene pane at full scale (src/scenes/gl.ts `liveRatio`): the 0.75 floor at DPR 1,
// 0.6 of device pixels (1.2) at DPR 2. DPR 2 runs at the shipped window size (tauri.conf.json, 1440 × 940).
for (const { dpr, width, height, ratio } of [
  { dpr: 1, width: 1440, height: 900, ratio: .75 },
  { dpr: 2, width: 1440, height: 940, ratio: 1.2 },
]) test.describe(`DPR ${dpr}`, () => {
  test.use({ deviceScaleFactor: dpr });
  test(`scene GPU paint times stay below 8 ms at ${width}×${height} DPR ${dpr}`, async ({ page }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width, height });
    let expectedBuffer: number[] = [];
    await page.goto('/?sky=12:00', { waitUntil: 'commit' });
    const hasTimerQuery = await page.evaluate(() => {
      // Match the scene renderer's WebGL context options.
      const gl = document.createElement('canvas').getContext('webgl', {
        alpha: false, antialias: false, depth: false, stencil: false,
        powerPreference: 'low-power', preserveDrawingBuffer: false,
      });
      const supported = !!gl?.getExtension('EXT_disjoint_timer_query');
      gl?.getExtension('WEBGL_lose_context')?.loseContext();
      return supported;
    });
    test.skip(!hasTimerQuery, 'WebGL disjoint timer query extension unavailable');

    // Configure each new renderer as soon as the preview exposes it, including after a dev-server reload.
    await page.addInitScript(() => {
      let skyState: { parkAfterMs: number; fixedScale: boolean };
      Object.defineProperty(window, '__sky', {
        configurable: true,
        get: () => skyState,
        set(state: typeof skyState) {
          state.parkAfterMs = 1e9;
          state.fixedScale = true;
          skyState = state;
        },
      });
    });

    await page.waitForFunction(() => !!(window as any).__sky, undefined, { timeout: 15_000 });
    const ids = await sky<string[]>(page, 'scenes');
    type GpuSnapshot = {
      ms: number | null;
      scale: number;
      fixedScale: boolean;
      canvasBuffer: [number, number];
      drawingBuffer: [number, number];
      gpuBuffer: [number, number] | null;
      gpuScale: number | null;
    };
    const readSnapshot = (): Promise<GpuSnapshot> => page.evaluate(() => {
      const s = (window as any).__sky;
      const canvas = document.querySelector<HTMLCanvasElement>('.thread-sky > canvas:not(.thread-sky-fade)')!;
      return {
        ms: s.gpuMs as number | null,
        scale: s.scale as number,
        fixedScale: s.fixedScale as boolean,
        canvasBuffer: [canvas.width, canvas.height],
        drawingBuffer: [s.drawingBufferWidth, s.drawingBufferHeight],
        gpuBuffer: s.gpuBuffer as [number, number] | null,
        gpuScale: s.gpuScale as number | null,
      };
    });
    for (const id of ids) {
      // A fresh page pins the scene from the first paint, locks the full render scale, and starts with no samples.
      await open(page, `&scene=${id}`);
      await expect(layer(page)).toHaveAttribute('data-thread-scene', id);
      expect(await page.evaluate(() => devicePixelRatio), `${id} device pixel ratio`).toBe(dpr);
      expectedBuffer = await layer(page).evaluate((node, k) => { const r = node.getBoundingClientRect(); return [Math.round(r.width * k), Math.round(r.height * k)]; }, ratio);
      // Within LIVE_LONG × LIVE_SHORT, so the buffer is the unclamped ratio.
      expect(Math.max(...expectedBuffer), `${id} live buffer long side`).toBeLessThanOrEqual(2560);
      expect(Math.min(...expectedBuffer), `${id} live buffer short side`).toBeLessThanOrEqual(1600);
      const before = await readSnapshot();
      expect(before.fixedScale, `${id} governor scale lock before sampling`).toBe(true);
      expect(before.scale, `${id} render scale before sampling`).toBe(0.6);
      expect(before.canvasBuffer, `${id} canvas dimensions before sampling`).toEqual(expectedBuffer);
      expect(before.drawingBuffer, `${id} WebGL drawing buffer before sampling`).toEqual(expectedBuffer);

      // Pointer over the bare scene: full frame rate, so the timer queries come in quickly.
      for (let i = 0; i < 60; i++) await page.mouse.move(700 + (i % 20) * 12, 300 + Math.sin(i / 3) * 30);

      let after: GpuSnapshot | null = null;
      await expect.poll(async () => {
        after = await readSnapshot();
        return typeof after.ms === 'number' && Number.isFinite(after.ms) && after.ms >= 0;
      }, { timeout: 5000, message: `${id} produced a valid GPU timing sample` }).toBe(true);
      expect(after!.fixedScale, `${id} governor scale lock after sampling`).toBe(true);
      expect(after!.scale, `${id} render scale stayed at full 0.6`).toBe(0.6);
      expect(after!.gpuScale, `${id} timed GPU batch ran at full 0.6 scale`).toBe(0.6);
      expect(after!.canvasBuffer, `${id} canvas dimensions after sampling`).toEqual(expectedBuffer);
      expect(after!.drawingBuffer, `${id} WebGL drawing buffer after sampling`).toEqual(expectedBuffer);
      expect(after!.gpuBuffer, `${id} timed GPU batch drawing buffer`).toEqual(expectedBuffer);
      expect(after!.ms, `${id} GPU paint ms at ${expectedBuffer.join('×')}`).toBeLessThan(8);
    }
  });
});
