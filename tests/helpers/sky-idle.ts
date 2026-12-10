import { expect, test, type Page } from '@playwright/test';


/** The idle rate (src/sky-window.ts): a sky at rest paints ~8 fps; after a quiet stretch with no run, wind or pointer it
 * drops to the scene's idle rate (~3 fps for the daytime sky, more for a scene with fast motion), keeps the resting
 * scene pace, and comes back to the full rate on the next activity. `__sky.idleAfterMs` (preview only) shortens the
 * quiet stretch so the spec does not wait the real 10 s. */
/** The resting pace as shipped (0.3.126): 8 fps timer frames of ~125 ms, each clamped to .1 s of scene time. */
export const SHIPPED_REST_PACE = .8;
export const sky = (page: Page) => page.locator('.thread-sky');
export type Paint = { at: number; time: number; frames: number };
/** A thread opened at rest holds no WebGL context. Specs that need WebGL move the pointer on the pane (off readable
 * surfaces) until the startup gate opens, then wait for any parting from the pointer to settle. */
export async function wakeSky(page: Page): Promise<void> {
  await expect.poll(() => page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>('.main-pane'), state = (window as any).__sky;
    if (!pane || !state) return false;
    if (!state.booted) {
      const rect = pane.getBoundingClientRect();
      pane.dispatchEvent(new PointerEvent('pointermove', { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, pointerType: 'mouse', bubbles: true }));
    }
    return state.booted as boolean;
  }), { timeout: 10_000 }).toBe(true);
  await expect.poll(() => page.evaluate(() => { const state = (window as any).__sky; return state.ptrTarget === 0 && state.ptrAmt === 0; }), { timeout: 10_000 }).toBe(true);
}

/** Opens a thread with the live loop kept running (parking pushed out of reach): the rate tests below measure the
 * animating sky. The parking tests at the end use `openParked`. */
export async function open(page: Page, scene = 'sky', at = '12:00'): Promise<void> {
  await page.goto(`/?sky=${at}&scene=${scene}`);
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await page.waitForFunction(() => Boolean((window as any).__sky));
  await page.evaluate(() => { (window as any).__sky.parkAfterMs = 1e9; });
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'idle');
}
export const setIdleAfter = (page: Page, ms: number) => page.evaluate(value => { (window as any).__sky.idleAfterMs = value; }, ms);
export const slow = (page: Page) => page.evaluate(() => (window as any).__sky.slow as boolean);
export const frames = (page: Page) => page.evaluate(() => (window as any).__sky.frames as number);
/** Waits for the next paint and returns when it landed (to a few ms), with the scene time it painted. */
export const nextPaint = (page: Page) => page.evaluate(() => new Promise<Paint>(resolve => {
  const read = (window as any).__sky, from = read.frames as number;
  const poll = (): void => {
    if (read.frames !== from) resolve({ at: performance.now(), time: read.time as number, frames: read.frames as number });
    else setTimeout(poll, 2);
  };
  poll();
}));
/** Paints and scene seconds over about `ms` of wall clock, measured paint to paint. */
export async function measure(page: Page, ms: number): Promise<{ fps: number; ratio: number }> {
  const from = await nextPaint(page);
  await page.waitForTimeout(ms);
  const to = await nextPaint(page);
  const wall = (to.at - from.at) / 1000;
  return { fps: (to.frames - from.frames) / wall, ratio: (to.time - from.time) / wall };
}

export const withinTenPercent = (value: number, of: number): boolean => Math.abs(value - of) / of < .1;

/** Records every paint (time, scene seconds) from now on, polled every 2 ms in the page, so the first paint after an
 * action is never missed to a round trip. */
export const record = (page: Page) => page.evaluate(() => {
  const read = (window as any).__sky, paints: Paint[] = [];
  let seen = read.frames as number;
  (window as any).__paints = paints;
  const poll = (): void => {
    if (read.frames !== seen) { seen = read.frames; paints.push({ at: performance.now(), time: read.time, frames: seen }); }
    if (paints.length < 400) setTimeout(poll, 2);
  };
  poll();
});
export const paints = (page: Page) => page.evaluate(() => (window as any).__paints as Paint[]);

/** The rate governor (src/sky-window.ts `rateSample`): where a painted frame costs tens of milliseconds of main-thread work
 * (a CPU-composited WebKit, #348/#351), the rest and idle rates halve at the same pace. `__sky.forceFrameMs` (preview
 * only) stands in for the measured cost. */
export const forceFrameMs = (page: Page, ms: number | null) => page.evaluate(value => { (window as any).__sky.forceFrameMs = value; }, ms);
export const halved = (page: Page) => page.evaluate(() => (window as any).__sky.rateHalved as boolean);

/** Costly paint (src/sky-window.ts `paintVerdict`, #348/#351): frame costs that stay over budget set
 * `html[data-costly-paint]`, and the glass (src/motion.css) takes its solid reduced-transparency fill; a later
 * costly-to-cheap improvement measured with solid fill clears it after a hysteresis. Once settled, the probe stops and samples a fresh burst of 8 frames every 30 s. `__sky.costlyPaintMs`,
 * `cheapPaintMs` and `resampleMs` (preview only) shorten those spans. */
export const setSky = (page: Page, values: Record<string, number>) => page.evaluate(entries => { Object.assign((window as any).__sky, entries); }, values);
export const costlyPaint = (page: Page) => page.evaluate(() => document.documentElement.hasAttribute('data-costly-paint'));
/** A glass tooltip (`.tip-bubble`), and what the panel token resolves to: the solid fill it takes when paint is costly. */
export const glass = (page: Page) => page.evaluate(() => {
  let tip = document.querySelector<HTMLElement>('#costly-paint-tip');
  if (!tip) {
    tip = Object.assign(document.createElement('div'), { id: 'costly-paint-tip', className: 'tip-bubble', textContent: 'Tip' });
    document.body.append(tip);
  }
  const panel = document.createElement('div');
  panel.style.background = 'var(--panel)';
  document.body.append(panel);
  const solid = getComputedStyle(panel).backgroundColor;
  panel.remove();
  const style = getComputedStyle(tip);
  const blurred = [...document.querySelectorAll('*')].filter(el => getComputedStyle(el).backdropFilter !== 'none').length;
  return { filter: style.backdropFilter, background: style.backgroundColor, solid, blurred };
});

/** Background alpha of other glass surfaces (progress pip, Agents dock, goal banner, Codex activity, sidebar row actions),
 * probed with stand-ins placed in the workspace, where their fill tokens are defined. */
export const SURFACES = ['button.pp-pill', 'div.pp-card', 'div.agents-dock-popover', 'div.agents-dock-window-panel', 'div.goal-banner', 'div.jev-activity>button', 'div.skill-manager-float'];
export const surfaceAlphas = (page: Page) => page.evaluate(specs => {
  const host = document.querySelector('.workspace') ?? document.body;
  const alpha = (color: string): number => {
    const parts = color.match(/[\d.]+/g)?.map(Number) ?? [];
    if (color.startsWith('color(')) return parts.length > 3 ? parts[parts.length - 1] : 1;
    return parts.length > 3 ? parts[3] : parts.length === 3 ? 1 : 0;
  };
  return Object.fromEntries(specs.map(spec => {
    const [outer, inner] = spec.split('>');
    const make = (tagged: string) => { const [tag, cls] = tagged.split('.'); return Object.assign(document.createElement(tag), { className: cls }); };
    const probe = make(outer);
    const target = inner ? probe.appendChild(make(inner)) : probe;
    host.append(probe);
    const value = alpha(getComputedStyle(target).backgroundColor);
    probe.remove();
    return [spec, value];
  }));
}, SURFACES);

/** Parking (src/sky-window.ts `settle`): an idle sky paints one last frame, encodes it as a JPEG data URL for the layer's
 * own background, hides both canvases at zero size (no compositing layer left), releases WebGL and schedules nothing at
 * all, not even a timer, until a run, the pointer or a switch wakes it. `instrumentSky` counts every timer, frame request, idle callback and WebGL context the sky's own
 * module asks for (by call stack), and when html[data-ready] appeared. */
export type SkyCalls = { timers: number; frames: number; idles: number; contexts: number[]; readyAt: number };
export async function instrumentSky(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const w = window as any, calls = { timers: 0, frames: 0, idles: 0, contexts: [] as number[], readyAt: 0 };
    w.__skyCalls = calls;
    // The sky's own modules (src/sky-window.ts and the parts split out of it); src/sky-math.ts and scenes/ never schedule.
    const fromSky = (): boolean => /\/src\/sky-(window|still|capture|governor|preview-hooks)\.ts/.test(new Error().stack ?? '');
    const wrap = <T extends (...args: any[]) => any>(fn: T, key: 'timers' | 'frames' | 'idles'): T =>
      ((...args: any[]) => { if (fromSky()) calls[key]++; return fn(...args); }) as T;
    window.setTimeout = wrap(window.setTimeout.bind(window), 'timers') as typeof setTimeout;
    window.setInterval = wrap(window.setInterval.bind(window), 'timers') as typeof setInterval;
    window.requestAnimationFrame = wrap(window.requestAnimationFrame.bind(window), 'frames');
    if (window.requestIdleCallback) window.requestIdleCallback = wrap(window.requestIdleCallback.bind(window), 'idles');
    const getContext = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, type: string, ...rest: unknown[]) {
      if (type === 'webgl' && fromSky()) calls.contexts.push(performance.now());
      return (getContext as any).call(this, type, ...rest);
    } as typeof getContext;
    new MutationObserver(() => { if (!calls.readyAt && document.documentElement.hasAttribute('data-ready')) calls.readyAt = performance.now(); })
      .observe(document, { attributes: true, subtree: true, attributeFilter: ['data-ready'] });
  });
}
export const skyCalls = (page: Page) => page.evaluate(() => ({ ...(window as any).__skyCalls }) as SkyCalls);
export const resetCalls = (page: Page) => page.evaluate(() => { const c = (window as any).__skyCalls; c.timers = 0; c.frames = 0; c.idles = 0; });
export type Park = { parked: boolean; stillShown: boolean; glLive: boolean; generations: number; frames: number };
export const park = (page: Page) => page.evaluate(() => {
  const s = (window as any).__sky;
  return { parked: s.parked, stillShown: s.stillShown, glLive: s.glLive, generations: s.generations, frames: s.frames } as Park;
});
export async function openParked(page: Page, at = '12:00'): Promise<void> {
  await instrumentSky(page);
  await page.goto(`/?sky=${at}&scene=sky`);
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked', { timeout: 15_000 });
}
/** The data URL on the layer's background ('' for none). */
export const stillUrl = (page: Page) => sky(page).evaluate(node => /^url\("(data:[^"]+)"\)/.exec(getComputedStyle(node).backgroundImage)?.[1] ?? '');
/** The JPEG background uses the still buffer (STILL_RATIO per CSS pixel, scenes/gl.ts) on the worker path or capped
 * dimensions on fallback, both encoded at STILL_QUALITY (.92, not full quality: a memory trade). The canvases are hidden
 * and zeroed while parked. */
export async function expectStill(page: Page, capped = false): Promise<void> {
  await expect(sky(page)).toHaveAttribute('data-gl', '');
  expect(await page.evaluate(() => (window as any).__sky.still as string), 'the still is a JPEG data URL').toBe('data:image/jpeg;base64,');
  expect(await sky(page).evaluate(node => getComputedStyle(node).backgroundImage), 'shown as the layer background').toMatch(/^url\("data:image\/jpeg;base64,/);
  const url = await stillUrl(page);
  const still = await page.evaluate(async src => {
    const image = new Image(); image.src = src; await image.decode();
    const { naturalWidth: width, naturalHeight: height } = image, canvas = new OffscreenCanvas(width, height), g = canvas.getContext('2d')!;
    g.drawImage(image, 0, 0);
    // JPEG blocks: the mean RGB step (summed over the three channels, 0–765) across the 8 × 8 grid against the one inside it.
    const data = g.getImageData(0, 0, width, height).data;
    let edge = 0, edges = 0, inner = 0, inners = 0;
    const step = (a: number, b: number, onGrid: boolean): void => {
      const v = Math.abs(data[a] - data[b]) + Math.abs(data[a + 1] - data[b + 1]) + Math.abs(data[a + 2] - data[b + 2]);
      if (onGrid) { edge += v; edges++; } else { inner += v; inners++; }
    };
    for (let y = 0; y < height; y++) for (let x = 0; x < width - 1; x++) step((y * width + x) * 4, (y * width + x + 1) * 4, x % 8 === 7);
    for (let y = 0; y < height - 1; y++) for (let x = 0; x < width; x++) step((y * width + x) * 4, ((y + 1) * width + x) * 4, y % 8 === 7);
    return { width, height, seam: edges && inners ? edge / edges - inner / inners : 0 };
  }, url);
  const { target, kept } = await page.evaluate(() => ({ target: (window as any).__sky.targetBuffer as [number, number], kept: (window as any).__sky.kept as { count: number; bytes: number; budget: number } }));
  const scale = capped ? Math.min(1, 512 / Math.max(...target)) : 1;
  expect([still.width, still.height], 'the decoded JPEG matches the expected buffer size')
    .toEqual(target.map(size => Math.max(1, Math.round(size * scale))));
  expect(still.width * still.height, 'within the live guard').toBeLessThanOrEqual(2560 * 1600);
  // STILL_QUALITY .92 quantizes each 8 × 8 block a little, by design: on a smooth sky the steps inside a block are only
  // ~1–2 summed levels, so a ratio of grid to inner steps reads 1.3–1.9 although the extra step at a block seam is about
  // one summed level (a third of a level per channel), below what shows. Bound that absolute excess instead, so a
  // coarser encode that would show its blocks still fails.
  expect(still.seam, 'no visible 8 × 8 JPEG blocks').toBeLessThan(2);
  expect(url.length, 'a bounded data URL (under a byte per pixel)').toBeLessThan(still.width * still.height);
  expect(kept.bytes, 'the shared stills stay within their budget').toBeLessThanOrEqual(kept.budget);
  expect(kept.budget).toBeLessThanOrEqual(16 * 1024 * 1024);
  // A still that fits the budget is shared; one over it still shows, uncached.
  if (scale === 1 && still.width * still.height * 4 + url.length <= kept.budget) expect(kept.count, 'the shown still is kept').toBeGreaterThan(0);
  const canvases = await sky(page).locator('canvas').evaluateAll(nodes => nodes.map(node => {
    const canvas = node as HTMLCanvasElement;
    return { hidden: canvas.hidden, display: getComputedStyle(canvas).display, width: canvas.width, height: canvas.height };
  }));
  expect(canvases, 'no canvas composited while parked').toEqual([
    { hidden: true, display: 'none', width: 0, height: 0 },
    { hidden: true, display: 'none', width: 0, height: 0 },
  ]);
}
/** Parked for good: the still shows a WebGL frame, no context is held, and no canvas is on screen. */
export async function expectParked(page: Page, capped = false): Promise<void> {
  // A thread opened at rest never opens the gate by itself: give it the activity whose settle ends in the park.
  if (!(await page.evaluate(() => Boolean((window as any).__sky?.booted)))) await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked', { timeout: 15_000 });
  await expect.poll(() => park(page)).toMatchObject({ parked: true, stillShown: true, glLive: false });
  await expectStill(page, capped);
}
/** Parked with WebGL released and the canvases off screen (the still's own quality is `expectStill`'s). */
export async function expectParkedQuiet(page: Page): Promise<void> {
  if (!(await page.evaluate(() => Boolean((window as any).__sky?.booted)))) await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-sky-state', 'parked', { timeout: 15_000 });
  await expect.poll(() => park(page)).toMatchObject({ parked: true, stillShown: true, glLive: false });
  const canvases = await sky(page).locator('canvas').evaluateAll(nodes => nodes.map(node => (node as HTMLCanvasElement).hidden));
  expect(canvases, 'no canvas composited while parked').toEqual([true, true]);
}
/** Nothing from the sky wakes the page for `ms`: no timer, no frame request, no idle callback. */
export async function expectSilent(page: Page, ms: number): Promise<void> {
  const frames = (await park(page)).frames;
  await resetCalls(page);
  await page.waitForTimeout(ms);
  const calls = await skyCalls(page);
  expect({ timers: calls.timers, frames: calls.frames, idles: calls.idles }, 'a parked sky schedules nothing').toEqual({ timers: 0, frames: 0, idles: 0 });
  expect((await park(page)).frames, 'and paints nothing').toBe(frames);
}

/** High-frequency energy of the layer's still against the same still squeezed through `w` × `h` and back: how much of
 * its detail a still that size would have lost. */
export const stillDetail = (page: Page, w = 480, h = 300) => sky(page).evaluate(async (node: HTMLElement, [w, h]) => {
  const image = new Image();
  image.src = node.style.backgroundImage.slice(5, -2);
  await image.decode();
  const { naturalWidth: width, naturalHeight: height } = image;
  const full = new OffscreenCanvas(width, height).getContext('2d')!, small = new OffscreenCanvas(w, h).getContext('2d')!;
  const energy = (): number => {
    const d = full.getImageData(0, 0, width, height).data;
    let sum = 0;
    for (let y = 0; y < height - 1; y++) for (let x = 0; x < width - 1; x++) {
      const i = (y * width + x) * 4;
      for (let c = 0; c < 3; c++) sum += (d[i + c] - d[i + c + 4]) ** 2 + (d[i + c] - d[i + c + width * 4]) ** 2;
    }
    return sum / ((width - 1) * (height - 1) * 3);
  };
  full.imageSmoothingQuality = small.imageSmoothingQuality = 'high';
  full.drawImage(image, 0, 0);
  const sharp = energy();
  small.drawImage(image, 0, 0, w, h);
  full.drawImage(small.canvas, 0, 0, width, height);
  return { width, height, sharp, soft: energy() };
}, [w, h] as const);

/** Holds every still's encoded answer (the encoder worker's message, or a main-thread `toBlob` where there is no worker)
 * until the spec releases it: a capture stays pending, its frame read back but not landed. */
export async function holdEncodes(page: Page, initialDeadline?: number): Promise<void> {
  await page.addInitScript(deadline => {
    if (deadline !== undefined) {
      Object.defineProperty(window, '__sky', {
        configurable: true,
        set(sky) {
          sky.encodeTimeoutMs = deadline;
          Object.defineProperty(window, '__sky', { configurable: true, writable: true, value: sky });
        },
      });
    }
    const held: (() => void)[] = [];
    const encodes = { hold: true, get held() { return held.length; }, release(count = held.length) { for (const land of held.splice(0, count)) land(); } };
    const later = (land: () => void): void => { if (encodes.hold) held.push(land); else land(); };
    const listen = Worker.prototype.addEventListener;
    Worker.prototype.addEventListener = function (this: Worker, type: string, listener: any, options?: any) {
      if (type !== 'message') return listen.call(this, type, listener, options);
      // Only the sky's encoder answers `{ id, url }`; other workers (the diff highlighter) pass straight through.
      return listen.call(this, type, (event: MessageEvent) => {
        if (typeof event.data?.url === 'string' && typeof event.data?.id === 'number') later(() => listener(event)); else listener(event);
      }, options);
    } as typeof listen;
    const toBlob = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function (this: HTMLCanvasElement, callback: BlobCallback, ...rest: any[]) {
      toBlob.call(this, blob => later(() => callback(blob)), ...rest);
    } as typeof toBlob;
    (window as any).__encodes = encodes;
  }, initialDeadline);
}
export const held = (page: Page) => page.evaluate(() => (window as any).__encodes.held as number);
export const releaseEncodes = (page: Page, count?: number) => page.evaluate(n => (window as any).__encodes.release(n), count);
export const stillState = (page: Page) => page.evaluate(() => {
  const s = (window as any).__sky;
  return { captures: s.captures as number, pending: s.pendingCapture as string, key: s.stillKey as string, kept: s.kept.count as number, shown: s.stillShown as boolean };
});
/** Loses the sky's context the way the browser would (a GPU reset), behind the sky's back, or restores it. */
export const browserLoses = (page: Page, restore = false) => sky(page).locator('canvas:not(.thread-sky-fade)').evaluate((canvas: HTMLCanvasElement, back) => {
  (window as any).__allowLose = true;
  // A lost context answers no extension: the restore uses the one the loss was made with.
  if (back) { (window as any).__loseExt.restoreContext(); return; }
  const ext = canvas.getContext('webgl')!.getExtension('WEBGL_lose_context')!;
  (window as any).__loseExt = ext;
  ext.loseContext();
}, restore);

export async function openLiveForCapture(page: Page, url: string): Promise<void> {
  await instrumentSky(page);
  await page.goto(url);
  await page.waitForFunction(() => {
    const s = (window as any).__sky;
    if (!s) return false;
    s.parkAfterMs = 1e9;
    return true;
  });
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  await wakeSky(page);
  await expect(sky(page)).toHaveAttribute('data-gl', '', { timeout: 10_000 });
}

export async function expectGradedFallback(page: Page): Promise<void> {
  await expect(sky(page)).not.toHaveAttribute('data-gl');
  const fallback = await sky(page).evaluate(node => ({
    image: getComputedStyle(node).backgroundImage,
    veil: getComputedStyle(node, '::after').content,
  }));
  expect(fallback.image).toMatch(/^linear-gradient\(/);
  expect(fallback.veil).toBe('""');
}

/** Page load signals (src/scenes/page-state.ts, src/motion.css): while any agent streams the glass takes the same solid
 * fill as costly paint (a blur would re-render on every streamed frame), and comes back at rest; while the window is
 * inactive the working pulses hold their frame. */
export const streamingAttr = (page: Page) => page.evaluate(() => document.documentElement.hasAttribute('data-streaming'));
/** The flat look cross-fades for a moment at each edge (src/flat-look-fade.ts): read the end state once it is over. */
export const flatFadeOver = (page: Page) => expect(page.locator('html')).not.toHaveAttribute('data-flat-fade');

/** The widest blur radius among an element's box-shadow layers (0 when it has none): a blurred rounded shadow is what
 * WebKit re-renders on each repaint that touches the box. */
export const maxShadowBlur = (page: Page, selector: string) => page.evaluate(sel => {
  const el = document.querySelector<HTMLElement>(sel);
  if (!el) throw new Error(`no ${sel}`);
  const value = getComputedStyle(el).boxShadow;
  if (value === 'none') return 0;
  const layers = value.split(/,(?![^(]*\))/);
  return Math.max(0, ...layers.map(layer => {
    const lengths = layer.replace(/[a-z-]+\([^)]*\)/gi, ' ').match(/-?[\d.]+px/g) ?? [];
    return parseFloat(lengths[2] ?? '0');
  }));
}, selector);

/** These two only read computed styles, so they open the thread without waking the sky. */
export async function openThread(page: Page): Promise<void> {
  await page.goto('/?sky=12:00&scene=sky');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(page.locator('#transcript .message').first()).toBeVisible();
}

/** The composer's look (src/caret-park.ts parks the prompt while the document is hidden, and a focused empty prompt after IDLE_PARK_MS): what a hidden park must match. */
export const composerLook = (page: Page) => page.evaluate(() => {
  const read = (el: Element) => {
    const s = getComputedStyle(el);
    return { boxShadow: s.boxShadow, border: [s.borderTopColor, s.borderRightColor, s.borderBottomColor, s.borderLeftColor].join(' '), outline: `${s.outlineStyle} ${s.outlineWidth} ${s.outlineColor}`, background: s.backgroundColor, backdrop: s.backdropFilter, contain: s.contain };
  };
  return { composer: read(document.querySelector('#composer')!), input: read(document.querySelector('.composer-input')!) };
});

/* Flat-look fade (src/flat-look-fade.ts, src/motion.css): the streaming flat look cross-fades its shadows and fills at
 * its start and end, and holds every transition still in between, so a stream pays nothing per frame. */
export const flip = (page: Page, on: boolean) => page.evaluate(async value => {
  document.documentElement.toggleAttribute('data-streaming', value);
  await Promise.resolve();
  const fade = document.documentElement.getAttribute('data-flat-fade');
  const running = document.querySelector('#composer')!.getAnimations().map(a => (a as CSSTransition).transitionProperty).sort();
  return { fade, running };
}, on);
export const composerTransitions = (page: Page) => page.locator('#composer').evaluate(el => el.getAnimations().map(a => (a as CSSTransition).transitionProperty).sort());

/** Compositing layers (src/motion.css "Compositing layers"): every composited layer is flushed to the GPU process on each
 * commit, a keystroke's included. While a stream paints and the reader types, nothing in the document asks for a layer of
 * its own through `will-change`, a backdrop filter or a 3D transform, apart from this allowlist: the composer, the
 * transcript scroller and the window background (the sky). Pseudo-elements count too. */
export const LAYER_ALLOWLIST = ['#composer', '#transcript', '.thread-sky'] as const;
export const layerPromoters = (page: Page) => page.evaluate((allow: readonly string[]) => {
  const threeD = (s: CSSStyleDeclaration): string | null => {
    if (/matrix3d|3d\(|translateZ|rotate[XYZ]|scaleZ|perspective\(/.test(s.transform)) return `transform:${s.transform}`;
    if (s.translate !== 'none' && s.translate.trim().split(/\s+/).length === 3) return `translate:${s.translate}`;
    if (s.scale !== 'none' && s.scale.trim().split(/\s+/).length === 3) return `scale:${s.scale}`;
    if (s.rotate !== 'none' && /\s/.test(s.rotate.trim())) return `rotate:${s.rotate}`;
    if (s.perspective !== 'none') return `perspective:${s.perspective}`;
    if (s.transformStyle === 'preserve-3d') return 'transform-style:preserve-3d';
    return null;
  };
  const found: string[] = [];
  for (const el of document.querySelectorAll<HTMLElement>('body *')) {
    if (allow.some(sel => el.closest(sel))) continue;
    for (const pseudo of [null, '::before', '::after'] as const) {
      const s = getComputedStyle(el, pseudo);
      if (pseudo && s.content === 'none') continue;
      const backdrop = s.backdropFilter || s.getPropertyValue('-webkit-backdrop-filter') || 'none';
      const reasons = [s.willChange !== 'auto' && `will-change:${s.willChange}`, backdrop !== 'none' && `backdrop-filter:${backdrop}`, threeD(s)].filter(Boolean);
      if (reasons.length) found.push(`${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ''}${[...el.classList].map(c => `.${c}`).join('')}${pseudo ?? ''} ${reasons.join(' ')}`);
    }
  }
  return found;
}, LAYER_ALLOWLIST);
