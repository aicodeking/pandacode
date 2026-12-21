import './sky-window.css';
import { defaultLoomGovernor, displayTimestamp } from './loom-governor';
import { noteDiffThread } from './diff-prefetch';
import { DARK_CEILING, lightFloor, minutesOf, moonPosition, skyColorsAt, sunPosition } from './sky-math';
import { fragmentOf, loadFragment, sceneById, sceneFor, type SceneMeta } from './scenes';
import { bufferSize, cachedStill, context, copyFrame, programFor, release,
  type Context, type Program } from './scenes/gl';
import { watchPageState } from './scenes/page-state';
import { releaseOnEnd } from './motion';
import { CLOCK_MS, PARK_AFTER_MS, RESIZE_SETTLE_MS, STILL_SKY_EVENT, css, gradeFallbackStop, mountCrowd, stillSkyEnabled } from './sky-still';
import { mountStill } from './sky-capture';
import { exposeSky, type PreviewSky } from './sky-preview-hooks';
import { GROWTH_MS, HOLD_MS, IDLE_AFTER_MS, IDLE_FPS, REST_PACE, SLOW_DT, SkyGovernor, WIND_FPS, renderRatio, sceneIdleRate, stepSprings } from './sky-governor';
export { setStillSkyEnabled, stillSkyEnabled } from './sky-still';

/** The thread's window: a procedural scene (src/scenes/: the sky, the aurora, …; WebGL fragment shader, CSS gradient
 * fallback) behind the conversation, picked per thread by `setThread` and crossfaded (~300 ms) on a switch.
 * Wind follows the open thread's run (`#transcript[data-running]`), the pointer parts the clouds, and it renders
 * only while visible: about 8 fps at rest (on a timer, not rAF; after 10 s with no run, wind or pointer, the scene's idle
 * rate — 3 fps, or 6–8 for a scene with fast motion — at the same scene pace, and 8 again on the next activity), 30 while
 * only the wind moves, 60 while the pointer does,
 * and 8 again while a run is churning the transcript (`churning`: it is streaming, or the scroller's content height moved
 * within GROWTH_MS) — a thread relaying out on every frame cannot also pay a canvas frame every other frame, and the wind
 * still follows the run there, just a quarter as often, with the pointer's 60 fps burst held back for the same reason. It
 * also stands still while the reader moves a transcript or types in a composer — the pane's or any tile's — and for
 * HOLD_MS after the last such input: the canvas is the backdrop of the whole transcript, so every frame it paints makes
 * the compositor redo the region above it. The scene's glass is a plain fill on the surfaces that scroll with the text and
 * on the composer's (and a tile's) glass, where a blur would re-blur its backdrop on every canvas frame and every scroll
 * step; the action dock, always on screen, is a plain dense 90% `--dock-fill` with no blur (action-dock.css: a blur
 * there was a backdrop layer over the transcript for the whole session). The transient floating ones keep theirs: the
 * dock's label tip, the agents flyout blur over that same dense fill (the progress pills take its plain fill) (dense enough that the blur
 * only adds depth). The agents popover and the tip bubbles are the wider glass instead —
 * `--glass-warm` to `--glass-tint`, .58–.72 — where the blur rather than the fill separates them from the canvas
 * (pre-existing). Reader intent is read off the events (a wheel, a touch, a press, a key), never off the scroll position,
 * so the app's own scrolling never holds a frame.
 * The drawing buffer follows the display (`liveRatio` and `bufferSize` in scenes/gl.ts: 0.6 of device pixels with DPR
 * capped at 2, at least 0.75 per CSS pixel, within the large LIVE_LONG × LIVE_SHORT guard) and CSS stretches it over the
 * pane, so the near clouds, stars and drops stay crisp at DPR 1 and 2 alike (a fixed 480 × 300 cap lost them).
 * The hold's resumed frame and the springs, and the paint governors: sky-governor.ts. Parking on a still, its capture
 * and WebGL's release and recovery: sky-capture.ts.
 * Shaders load on demand (src/scenes/index.ts `loadFragment`). During a live switch the outgoing frame stays opaque
 * until the reader hold has lifted and the incoming shader has loaded, compiled and drawn. On startup the CSS sky or
 * a kept still fills the wait. */
export interface SkyOptions {
  /** Whether the sky should show at all (wallpapers off, no accessibility override, no software WebGL: gpu-renderer.ts). */
  wanted(): boolean;
  /** Fixed clock for previews and specs (`?sky=06:30`). */
  fixedMinutes?: number | null;
  /** A tile's own scene (thread-tiles.ts): pointer moves come from this ancestor, since the real pane may lie over the
   * tile. */
  tileRoot?: HTMLElement;
  /** Preview only: `window.__sky.frames` counts painted frames for specs, and `ptrAmt`/`ptrVel`/`ptrTarget` are the parting
   * spring's own state (read-only), so a spec can hold it to its 0..1 contract on every frame across a resumed one. */
  expose?: boolean;
  /** Preview only (`?scene=aurora`): every thread shows this scene. */
  pinnedScene?: string | null;
  /** How many agents are streaming right now (`crowded`); without it the sidebar's running indicators are counted. */
  streams?(): number;
}
export interface SkyController {
  refresh(): void;
  /** The open thread (null: none, which shows the sky). A change crossfades to that thread's scene. */
  setThread(id: string | null): void;
  dispose(): void;
}
type WakeReason = 'passive' | 'pointer' | 'urgent';
const FADE_MS = 300;
// All skies draw synchronously. Retire a missed slot before the next sky
// ticks, so it can never retain a canvas or replay a stale draw.
let skyFrontier = 0;
// Native callbacks otherwise run in the same order every frame. Give the
// least recently admitted canvas first chance at the next display budget.
const skyFrames = new Map<number, { tick: FrameRequestCallback; lastDraw: number }>();
const skyTimers = new Map<number, { tick: FrameRequestCallback; lastDraw: number; due: number }>();
let nextSkyFrame = 0, skyRequest = 0;
function runSkyFrames(now: number): void {
  skyRequest = 0;
  drainSkyTimers(undefined, now);
}
function drainSkyTimers(id?: number, now = performance.now()): void {
  if (id !== undefined && !skyTimers.has(id)) return;
  // Coalesce timers within one 120 Hz slot. Rejected draws join the next rAF.
  const batch = id === undefined ? [...skyFrames.values()] : [];
  if (id === undefined) skyFrames.clear();
  for (const [key, item] of skyTimers) {
    if (key !== id && item.due > now + 9) continue;
    skyTimers.delete(key);
    window.clearTimeout(key);
    batch.push(item);
  }
  for (const { tick } of batch.sort((a, b) => a.lastDraw - b.lastDraw)) {
    // Preserve native rAF isolation if another canvas loses its context.
    try { tick(now); } catch (error) { queueMicrotask(() => { throw error; }); }
  }
}
/** Pointer influence stops over the thread's readable surfaces: the clouds answer only where the sky shows. */
const READABLE = '.message,.turn-activity,.message-error,.empty-conversation,.turn-changes-row,.thinking-block,#composer-area,.new-task-welcome,.workspace-header,#action-dock,.file-tabs,#thread-scroll-indicator,#thread-scroll-preview';
/** The reader's input surfaces (`readerMoves`, `readerTypes`): what scrolls a thread, and what takes typing in one. Each
 * has two spellings — the real one and a tile's read-only replica (`docs/agent-reference.md`: a rule that targets
 * `#transcript` needs `:is(#transcript,.thread-mirror-rows)`) — and a tile's `pane` holds neither the focused thread's
 * `#transcript`/`#composer-area` nor another tile's rows, so the listeners that use these are on `document`. The By the
 * way panel's own log and composer (`.btw-transcript`, `.btw-input`) are the reader's too, though they live in the
 * inspector: that is its own opaque panel (`--panel-surface`) over the main pane, so no sky shows behind it, and its
 * scrolls hold the pane's sky all the same. */
const SCROLLERS = '#transcript,.thread-mirror-rows,.btw-transcript';
const TYPING = '#transcript,.thread-mirror-rows,#composer-area,.thread-mirror-composer,.btw-transcript,.btw-input';
const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
const lessTransparency = matchMedia('(prefers-reduced-transparency: reduce), (prefers-contrast: more), (forced-colors: active)');

function createSkyCanvas(): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.setAttribute('aria-hidden', 'true');
  canvas.hidden = true; canvas.width = 0; canvas.height = 0;
  return canvas;
}

export function mountSky(pane: HTMLElement, workspace: HTMLElement, options: SkyOptions): SkyController {
  const layer = document.createElement('div');
  layer.className = 'thread-sky';
  layer.setAttribute('aria-hidden', 'true');
  layer.hidden = true; // Match the initial `shown` state before the first refresh.
  // The live WebGL canvas: hidden (no layout box, so no compositing layer) until it has drawn, and again once it is
  // released; the parked still is the layer's own background meanwhile (`applyStill`).
  let canvas = createSkyCanvas();
  // The outgoing frame of a live crossfade, held over the live canvas and faded out over the new scene (opacity only).
  // Hidden at zero size otherwise.
  const fade = document.createElement('canvas');
  fade.className = 'thread-sky-fade';
  fade.hidden = true; fade.width = 0; fade.height = 0;
  layer.append(canvas, fade);
  pane.prepend(layer);
  const pointerRoot = options.tileRoot ?? pane;
  const transcript = (): HTMLElement | null => pane.querySelector('#transcript');
  // One WebGL context; each scene's program compiles on first use (`programFor`).
  let ctx: Context | null | undefined, bound: Program | undefined, fades = 0;
  let scene: SceneMeta = sceneById(options.pinnedScene) ?? sceneFor(null), hadThread = false, fading: Animation | null = null;
  let heldScene: SceneMeta | null = null, heldBlend = false;
  let frame = 0, timer = 0, last = 0, frames = 0, disposed = false, shown = false, visible = true, focused = true;
  let still = reducedMotion.matches || stillSkyEnabled();
  // Size from the ResizeObserver, so a paint never reads layout.
  let paneWidth = 0, paneHeight = 0;
  const ownsPaint = !options.tileRoot;
  const gov = new SkyGovernor({ ctx: () => ctx, measuring: () => !disposed && !still }, ownsPaint);
  // The page's load signals (scenes/page-state.ts): paused pulses while the window is inactive, solid glass while agents stream.
  const stopPageState = ownsPaint ? watchPageState() : null;
  // The reader-input hold (`hold`): no frame is painted before this time, and `resumeIn` marks the frame that ends it
  // (armed by `armResume`, cleared by the frame it fires).
  let holdUntil = 0, resumeIn = false, retried = false;
  // A growing transcript (`churning`): the content height last sampled from its scroller, and when it last moved (a long
  // time ago, so a page that has not grown yet never reads as growing).
  let seenHeight = -1, grewAt = -1e9;
  // The idle rate (SLOW_FPS): the last run, wind or pointer activity, and whether the pending wake was armed at the slow
  // rate, which marks the frame it fires as one whose `dt` spans a slow interval (cleared by that frame).
  // A restored thread stays on the graded CSS until the first explicit wake.
  const ready = (): boolean => document.documentElement.hasAttribute('data-ready');
  let activityAt = ready() ? performance.now() : -Infinity, slow = false, idleAfterMs = IDLE_AFTER_MS;
  // Parking (`settle`): whether the loop rests on its still (the layer's background image, while `stillShown`), what that still shows
  // (`stillKey`: scene, theme, size, clock), the resize settle, and the context's state across a release: a restore asked
  // for (`wantContext`), whether our own loss has been dispatched (a restore before it is refused), and the contexts made
  // (`generations`, preview). The startup gate keeps WebGL untouched until an explicit wake.
  let parked = false, stillShown = false, stillKey = '', parkAfterMs = PARK_AFTER_MS, resizeTimer = 0;
  // Whether the next live frame fades in over a still (a switch while parked). The still itself is sky-capture.ts's.
  let fadeFromStill = false;
  // Staying parked (`stayParked`): the reader's last input (kept while parked too) and the wake that waits for its hold to
  // lift. The crowd check is sky-still.ts's (`mountCrowd`): deferred wakes expire once the reader has been idle.
  let readerAt = -Infinity, deferTimer = 0;
  let crowdRefreshPending = false, crowdPendingAt = -Infinity;
  const crowd = mountCrowd({ streams: options.streams && (() => options.streams!()), running: () => running(), thinned: finishCrowdRefresh });
  const { crowded, crowdedNow, watch: watchCrowd } = crowd;
  // `realLoss`: the context was lost by the browser (a GPU reset), not released by us, so only the browser restores it.
  let wantContext = false;
  let lossSeen = false, realLoss = false, generations = 0;
  // Quiet startup and static modes use the scene's graded CSS sky. Pointer activity or turning Still sky off enables WebGL.
  let booted = false;
  // The last painted clock's `night` (0..1): a scene's idle rate may depend on it (stars twinkle only at night).
  let night = 0;
  // Wind and pointer are critically damped springs; drift is integrated so a speed change never jumps the clouds.
  let wind = 0, windVelocity = 0, drift = 0, time = 0;
  const restingPointer = { x: .5, y: .5, tx: .5, ty: .5, sx: 0, sy: 0, amt: 0, amtVelocity: 0, target: 0, vx: 0, vy: 0, movedAt: 0 };
  const pointer = { ...restingPointer };

  let shownGradient = '';
  const setData = (key: string, value: string): void => { if (layer.dataset[key] !== value) layer.dataset[key] = value; };
  const running = (): boolean => transcript()?.hasAttribute('data-running') ?? pane.hasAttribute('data-running');
  const dialog = document.querySelector<HTMLDialogElement>('#dialog');
  const covered = (): boolean => dialog?.open === true || workspace.matches('.settings-open,.board-view,.github-view') || pane.querySelector('.conversation-pane')?.hasAttribute('inert') === true;
  const active = (): boolean => shown && visible && !document.hidden && focused && !covered();
  const wantsLive = (): boolean => booted && !disposed && !still && !parked && active() && !crowded();
  const minutes = (): number => options.fixedMinutes ?? minutesOf(new Date());
  // The parked still (sky-capture.ts) and the preview hooks read and write this sky's state in place, and call back into its loop.
  const sky: PreviewSky = {
    get canvas() { return canvas; }, layer, fade, options,
    get ctx() { return ctx; }, set ctx(value) { ctx = value; }, get bound() { return bound; }, set bound(value) { bound = value; },
    get query() { return gov.query; }, set query(value) { gov.query = value; }, get queryMeta() { return gov.queryMeta; }, set queryMeta(value) { gov.queryMeta = value; },
    get lossSeen() { return lossSeen; }, set lossSeen(value) { lossSeen = value; }, get realLoss() { return realLoss; }, set realLoss(value) { realLoss = value; },
    get generations() { return generations; }, set generations(value) { generations = value; },
    get wantContext() { return wantContext; }, set wantContext(value) { wantContext = value; },
    get drift() { return drift; }, set drift(value) { drift = value; }, get time() { return time; }, set time(value) { time = value; },
    get stillShown() { return stillShown; }, set stillShown(value) { stillShown = value; }, get stillKey() { return stillKey; }, set stillKey(value) { stillKey = value; },
    get fadeFromStill() { return fadeFromStill; }, set fadeFromStill(value) { fadeFromStill = value; },
    get crowdRefreshPending() { return crowdRefreshPending; }, set crowdRefreshPending(value) { crowdRefreshPending = value; },
    get scene() { return scene; }, get fading() { return fading; }, get parked() { return parked; }, get booted() { return booted; },
    get shown() { return shown; }, get disposed() { return disposed; }, get paneWidth() { return paneWidth; }, get paneHeight() { return paneHeight; },
    active, looping: () => looping(), wantsLive, syncFallback: () => { syncFallback(); },
    paint: (count, show, size) => paint(count, show, size),
    cancelFade: keepFrame => cancelFade(keepFrame), schedule: () => schedule(), hideFade: () => hideFade(),
    holdBlend: () => { heldScene = scene; heldBlend = true; },
    get still() { return still; }, endHold: () => { holdUntil = 0; }, settle: (state, theme) => settle(state, theme),
    // Preview only (sky-preview-hooks.ts).
    get frames() { return frames; }, get fades() { return fades; }, pointer, get slow() { return slow; }, get crowdSeen() { return crowd.seen; }, idleRate: () => idleRate(),
    setForceStreams: count => crowd.setForce(count),
    setParkAfterMs: ms => {
      parkAfterMs = ms;
      activityAt = performance.now();
      if (!active()) return;
      if (!booted) {
        if (ms > 0) wake('pointer');
        else if (!parked) settle(still ? 'static' : 'parked');
      } else if (parked) wake();
    },
    setIdleAfterMs: ms => { idleAfterMs = ms; },
  };
  const stills = mountStill(sky);
  const { currentStillTheme, currentStillKey, adoptStill, cancelCapture, clearFrameRetention, captureStill, clearStill, releaseGl, dropStill, restored, lost, holdFadeBlend, themeChanged } = stills;

  function deferCrowdRefresh(): void {
    watchCrowd();
    crowdRefreshPending = true;
    crowdPendingAt = performance.now();
  }
  function finishCrowdRefresh(): void {
    if (!parked || !crowdRefreshPending) return;
    crowdRefreshPending = false;
    window.clearTimeout(deferTimer); deferTimer = 0;
    if (disposed || still || !active()) return;
    if (!booted) { syncFallback(); return; }
    if (running() || performance.now() - crowdPendingAt <= parkAfterMs * 2) {
      wake('urgent');
      return;
    }
    const key = currentStillKey();
    if ((!stillShown || stillKey !== key) && !adoptStill(key, false, true)) dropStill();
  }

  /** The CSS fallback (theme-graded gradient vars) and the layer's clock attributes for the current scene and time. */
  function syncFallback(): ReturnType<typeof skyColorsAt> {
    const colors = skyColorsAt(minutes());
    const dark = currentStillTheme() === 'dark';
    // Style writes only on change: each one would cost a style recalc on every frame.
    const [top, mid, bottom] = scene.fallback(colors).map(stop => css(gradeFallbackStop(stop, dark, colors.night)));
    const gradient = [top, mid, bottom].join();
    if (gradient !== shownGradient) {
      shownGradient = gradient;
      layer.style.setProperty('--sky-top', top);
      layer.style.setProperty('--sky-mid', mid);
      layer.style.setProperty('--sky-horizon', bottom);
    }
    night = colors.night;
    setData('night', String(colors.night > .5));
    setData('threadScene', scene.id);
    return colors;
  }
  /** The scene's program: undefined while its shader module loads (asked for here, once) or the driver compiles it, null
   * when either failed (the CSS sky shows). */
  function programOf(c: Context, meta: SceneMeta): Program | null | undefined {
    const fragment = fragmentOf(meta.id);
    if (fragment === null) return null;
    if (fragment === undefined) { void loadFragment(meta.id); return undefined; }
    // A crowd can arrive between the loop's cached checks while a scene module is loading.
    if (!c.programs.has(meta.id) && !c.pending.has(meta.id) && !wantsLive()) return undefined;
    return programFor(c, { id: meta.id, fragment }, false);
  }
  /** The context to draw with: created on first use once the startup gate is open, null before that, without WebGL, or
   * while a released one is being restored (`restore`: the still stays up meanwhile). */
  function liveContext(): Context | null {
    if (!booted || !active() || disposed || still || parked || crowdedNow(performance.now())) return null;
    if ((ctx === undefined || ctx?.lost) && !wantsLive()) return null;
    if (ctx === undefined) { ctx = context(canvas); if (ctx) generations++; }
    if (ctx?.lost) {
      // A restore requested before our own loss was dispatched is refused; the loss handler makes it then.
      if (!wantContext && lossSeen && !realLoss) ctx.lose?.restoreContext();
      wantContext = true;
      return null;
    }
    return ctx ?? null;
  }
  /** Draws one frame; `count` false for the frames a still or a crossfade copies (not part of the animation), `show`
   * false for a frame drawn only to be encoded (`captureStill`: the canvas stays hidden and whatever shows keeps showing),
   * A capture supplies its own buffer dimensions, independent of the paint governor.
   * Never waits for a shader: while the scene's module loads or its program compiles it draws nothing and keeps the
   * outgoing frame, still or CSS sky in place. Returns whether WebGL drew it. */
  function paint(count = true, show = true, size?: { width: number; height: number }): boolean {
    if (show && (heldScene || fadeFromStill) && holding()) return false;
    const colors = syncFallback(), m = minutes(), sun = sunPosition(m), moon = moonPosition(m);
    // Copies for capture and crossfades can redraw an outgoing program but never acquire a context or compile shaders.
    const live = count ? liveContext() : ctx && !ctx.lost ? ctx : null;
    const program = live ? (count ? programOf(live, scene) : live.programs.get(scene.id)) : ctx === null ? null : undefined;
    if (!live || !program) {
      if (show && program === null) {
        if (heldScene) cancelFade();
        if (fadeFromStill) dropStill();
      }
      if (show && !stillShown && !fading && !heldScene) layer.removeAttribute('data-gl');
      return false;
    }
    const { gl } = live, u = program.locations;
    if (bound !== program) { gl.useProgram(program.program); bound = program; }
    // 0.6 of the device pixels, at least 0.75 per CSS pixel (both × .75 when the governor drops the scale): CSS stretches it over the pane.
    // A still passes its own `size` (`fullBuffer`: STILL_RATIO per CSS pixel at any DPR).
    const { width, height } = size ?? bufferSize(paneWidth, paneHeight, renderRatio(gov.scale));
    if (canvas.width !== width || canvas.height !== height) { canvas.width = width; canvas.height = height; }
    gl.viewport(0, 0, width, height);
    gl.uniform2f(u.res, width, height);
    gl.uniform1f(u.aspect, width / height);
    gl.uniform1f(u.drift, drift); gl.uniform1f(u.time, time); gl.uniform1f(u.wind, wind);
    gl.uniform1f(u.night, colors.night); gl.uniform1f(u.floorY, lightFloor(colors.night)); gl.uniform1f(u.ceilY, DARK_CEILING);
    gl.uniform1f(u.dark, document.documentElement.dataset.theme === 'dark' ? 1 : 0);
    for (const key of ['top', 'mid', 'glow', 'shade'] as const) gl.uniform3fv(u[key], colors[key]);
    gl.uniform3fv(u.hor, colors.horizon); gl.uniform3fv(u.lit, colors.light);
    gl.uniform3f(u.sun, sun.x, sun.y, sun.visible ? Math.min(1, Math.max(0, sun.elevation * 6 + .15)) : 0);
    gl.uniform3f(u.moon, moon.x, moon.y, moon.visible ? Math.min(1, Math.max(0, moon.elevation * 3)) * colors.night : 0);
    gl.uniform2f(u.ptr, pointer.x, pointer.y); gl.uniform2f(u.ptrVel, pointer.vx, pointer.vy);
    gl.uniform1f(u.ptrAmt, pointer.amt);
    const ext = count ? live.timer : null;
    if (ext) gov.readQuery(ext);
    const measure = ext && !gov.query ? ext.createQueryEXT() : null;
    if (ext && measure) ext.beginQueryEXT(ext.TIME_ELAPSED_EXT, measure);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (ext && measure) {
      ext.endQueryEXT(ext.TIME_ELAPSED_EXT);
      gov.query = measure;
      gov.queryMeta = { width: gl.drawingBufferWidth, height: gl.drawingBufferHeight, scale: gov.scale };
    }
    if (!show) return true;
    crowdRefreshPending = false;
    layer.setAttribute('data-gl', '');
    if (canvas.hidden) canvas.hidden = false;
    clearFrameRetention();
    if (heldScene) {
      // A return to the held scene simply resumes it. Otherwise the incoming draw is now under the opaque copy.
      if (heldScene === scene && !heldBlend) hideFade(); else startFade(fade, 1, 0);
      heldScene = null; heldBlend = false;
    }
    // The live canvas has drawn: the still comes down, or the canvas fades in over it after a switch while parked (the
    // still goes when that ends). A capture still encoding or decoding is dropped: the loop is live again.
    if (stills.pendingCapture) cancelCapture();
    if (stillShown) {
      stillShown = false; stills.invalidate();
      if (fadeFromStill) { fadeFromStill = false; startFade(canvas, 0, 1); } else clearStill();
    }
    if (count) frames++;
    return true;
  }
  function startFade(target: HTMLCanvasElement, from: number, to: number): void {
    setData('fading', 'true'); fades++;
    fading = releaseOnEnd(target.animate([{ opacity: from }, { opacity: to }], { duration: FADE_MS, easing: 'cubic-bezier(.33,0,.2,1)' }));
    const done = fading;
    void done.finished.then(() => {
      if (fading !== done) return;
      fading = null; delete layer.dataset.fading;
      if (!stillShown) { hideFade(); clearStill(); }
    }, () => {});
  }
  /** The reader is moving the transcript or typing: keep frames off for HOLD_MS after each such
   * event. Additive to the schedule — it never stops the loop, it only makes the next tick wait, and it always releases: the
   * armed wake fires at `holdUntil` at the latest, so nothing can extend the hold but another reader event. */
  function hold(): void {
    const now = performance.now();
    if (ownsPaint) defaultLoomGovernor.markInputActivity(now);
    readerAt = now;
    // The still, the parked sky and the CSS sky before the startup gate paint nothing, so there is no animation to defer
    // (and typing never wakes them: a resumed tick there would park, reserve an encode and start the encoder worker).
    if (disposed || still || parked || !booted) return;
    holdUntil = Math.max(holdUntil, now + HOLD_MS);
    // Nothing is scheduled at all (the last frame was the idle one): arm the wake that ends the hold.
    if (!frame && !timer && active()) armResume();
  }
  /** Arms the wake that ends a reader hold, and marks the frame it fires as the resumed one: `resumeIn` is what tells
   * `step` that this frame's `dt` spans the wait, so its pointer step is the one that has to be clamped. Every path that
   * arms a wake for the end of a hold goes through here — the hold's own early return below, the idle arm above and
   * `wake`'s — and that frame is the one that clears it. */
  function armResume(): void {
    resumeIn = true;
    if (!timer) timer = window.setTimeout(() => tick(performance.now()), Math.max(1, holdDeadline() - performance.now()));
  }
  // A switch must honor the reader hold even if it began while the sky was parked.
  const holdDeadline = (): number => heldScene || fadeFromStill ? Math.max(holdUntil, readerAt + HOLD_MS) : holdUntil;
  function holding(): boolean { return performance.now() < holdDeadline(); }
  /** The reader typed or scrolled within HOLD_MS, whether or not the sky was animating (`hold` records it either way). */
  const readerHeld = (): boolean => performance.now() - readerAt < HOLD_MS;
  /** A parked sky asked to wake stays parked while the agents crowd it (until the sidebar shows fewer streams: `watchCrowd`)
   * or while the reader's hand is on a transcript or a composer (the wake comes back once the hold lifts). */
  function stayParked(reason: WakeReason): boolean {
    const crowd = crowded();
    if (crowd) {
      deferCrowdRefresh();
      if (stillShown && !fadeFromStill) return true;
    }
    // A crowded switch also holds the outgoing still before it can adopt the incoming one from cache.
    if (readerHeld()) {
      window.clearTimeout(deferTimer);
      deferTimer = window.setTimeout(() => { deferTimer = 0; wake(reason); }, Math.max(1, readerAt + HOLD_MS - performance.now()));
      return true;
    }
    if (crowd) settle('parked');
    return crowd;
  }
  /** The scroller whose content a run grows: the open thread's transcript, or a tile's read-only rows (a tile's `pane`
   * holds neither: `docs/agent-reference.md`'s `:is(#transcript,.thread-mirror-rows)`). */
  const scroller = (): HTMLElement | null => transcript() ?? pane.querySelector('.thread-mirror-rows');
  /** Records the scroller's content height, once per painted frame (`tick`) and nowhere else: `scrollHeight` is the whole
   * cost of the growth signal — one integer read per paint, which forces a style/layout flush only when the DOM is dirty,
   * and a frame that is painting a streaming thread has just made it dirty, so the flush it moves forward would have
   * happened in that same frame anyway (paint() reads no layout, so this is the instance's only read). It is 8 reads a
   * second under the cap it arms, at most 30 while only the wind moves and 60 while the pointer burst runs, and none at
   * all while nothing paints. A `ResizeObserver` would not
   * do: the transcript is a fixed-height scroller, so a growing thread does not resize its box. */
  function sampleGrowth(now: number): void {
    const height = scroller()?.scrollHeight ?? -1;
    if (height === seenHeight) return;
    if (seenHeight >= 0) grewAt = now;
    seenHeight = height;
  }
  /** Whether a run is churning the transcript: it is streaming (`#transcript[data-running]`, or a tile's), or the content
   * height sampled above moved within GROWTH_MS. Costs one attribute read, never a layout: `grewAt` is written by
   * `sampleGrowth` alone. */
  const churning = (now: number): boolean => running() || now - grewAt < GROWTH_MS;
  /** Spring steps for one frame (`stepSprings`, sky-governor.ts); `resumed` marks the frame that ends a reader hold (see
   * `resumeIn`), the one whose `dt` spans the wait. Returns whether anything is still moving fast enough to need full frame rate. */
  function step(dt: number, resumed: boolean): boolean {
    const springs = { wind, windVelocity };
    const settling = stepSprings(springs, pointer, dt, resumed, running() ? 1 : 0);
    ({ wind, windVelocity } = springs);
    // Tenths, rounded up (any breeze reads 0.1): a write per frame would cost a style recalc per frame.
    setData('wind', String(Math.ceil(wind * 10) / 10));
    drift += dt * (.012 + wind * .11);
    time += dt;
    if (!settling) { pointer.amt = 0; pointer.amtVelocity = 0; pointer.sx = 0; pointer.sy = 0; }
    // 60 fps while the pointer is live and while the parting closes fast; its last slow stretch is fine at the wind's 30 —
    // and none of it while a run churns the transcript, where `tick` keeps the timer at IDLE_FPS instead.
    stirring = settling && (pointer.target > 0 || Math.abs(pointer.amtVelocity) > 1.5);
    return windVelocity !== 0 || wind > 0 || settling;
  }
  let stirring = false;
  /** The open scene's idle rate (fps) for the clock it last painted (`sceneIdleRate`, sky-governor.ts). */
  const idleRate = (): number => sceneIdleRate(scene, night);
  let previousFrame: number | undefined;
  let lastDraw = -Infinity;
  function clearTimer(): void {
    skyTimers.delete(timer);
    window.clearTimeout(timer);
    timer = 0;
  }
  function requestTimer(delay: number): void {
    const id = timer = window.setTimeout(() => drainSkyTimers(id), delay);
    skyTimers.set(id, { tick, get lastDraw() { return lastDraw; }, due: performance.now() + delay });
  }
  function requestFrame(): void {
    frame = ++nextSkyFrame;
    skyFrames.set(frame, { tick, get lastDraw() { return lastDraw; } });
    if (!skyRequest) skyRequest = requestAnimationFrame(runSkyFrames);
  }
  /** One frame: on rAF while anything moves, else on a timer at IDLE_FPS, so the idle sky never wakes every vsync. */
  function tick(now: number): void {
    const onFrame = frame !== 0;
    frame = 0; timer = 0;
    // Only consecutive display timestamps measure refresh rate. Ignore the
    // slower wind/idle timers, reader holds, and duplicate samples from tiles.
    if (ownsPaint && onFrame && previousFrame !== undefined) defaultLoomGovernor.recordFrameDelta(now - previousFrame);
    previousFrame = onFrame ? now : undefined;
    // An idle-rate wait (`slow`) is read and cleared before the hold below: a held idle frame does not pass its longer
    // span on to the frame that resumes after the hold, which keeps the .1 s clamp.
    const spanSlow = slow;
    slow = false;
    if (still || !active()) return;
    // The reader is moving the transcript or typing: paint nothing, and come back when the hold lifts. `last` stays where
    // it was, so the resumed frame spans the hold the way a slow frame spans its gap: `dt` is clamped at .1 s below, so a
    // hold shorter than that is taken up and a longer one is dropped rather than jumped — the clock never rewinds. That
    // .1 s is then integrated in 1/60 s substeps (`step`), so the springs cannot overshoot on the resumed frame — and the
    // pointer is seeded from the resumed instant there, one frame's worth, while the wind catches up over the whole span.
    if (now < holdDeadline()) {
      armResume();
      return;
    }
    // A wheel can interrupt a queued retry without a pointer wake. The resumed draw gets its own retry.
    if (resumeIn) retried = false;
    // The growth signal, sampled once here and nowhere else (`sampleGrowth`): it decides this frame's interval, and the
    // release needs no timer of its own, since every paint compares the height again.
    sampleGrowth(now);
    const churn = churning(now);
    const interval = now - (last || now);
    // A frame that spans an idle-rate wait (`spanSlow`, not one resuming after a hold) integrates the real gap up to
    // SLOW_DT at REST_PACE, so the idle scene moves exactly as fast as the 8 fps rest, whose .1 s clamp gives it that
    // pace; every other frame keeps the .1 s clamp. Such a frame also steps the pointer once, like a resumed one: if a
    // pointer move cut the wait short (`wake`), the parting starts from that instant instead of jumping by the whole wait.
    const idleSpan = spanSlow && !resumeIn;
    const dt = idleSpan ? Math.min(SLOW_DT, interval / 1000) * REST_PACE : Math.min(.1, interval / 1000);
    last = now;
    // Without a GPU timer, a 60 Hz frame that took longer than its slot is the paint cost showing. A held tick returned
    // above, before `paint()` and this sample; its wait is never sampled: the wake is a timer (`onFrame` false), and
    // `schedule()`, the only path that queues a frame across a hold, zeroes `last`.
    if (gov.forcePaintMs !== null) gov.sample(gov.forcePaintMs);
    else if (onFrame && !idleSpan && gov.timing === 'frame' && interval > 0) gov.sample(Math.max(0, interval - 1000 / 60));
    const busy = step(dt, resumeIn || idleSpan);
    resumeIn = false;
    if (busy || churn) activityAt = now;
    // Rested for parkAfterMs: one last frame becomes the still and WebGL goes (`settle`); nothing is scheduled after it.
    // Two or more agents streaming: park on the still at once and stay there until they thin out (`stayParked`).
    if ((!busy && !churn && rested(now)) || crowdedNow(now)) { settle('parked'); return; }
    const quiet = !busy && !churn;
    // A deferred draw retries once on the next frame, so tiles share the display budget; one deferred again waits for
    // this state's own timer, so a governor that keeps shedding never turns the idle or 8 fps loop into a vsync loop.
    const retry = !draw(now, onFrame, quiet) && !retried;
    retried = retry;
    setData('skyState', busy ? 'moving' : 'idle');
    // Full frame rate only while the pointer stirs the clouds and the transcript is not churning under it; the wind alone
    // moves slowly enough for 30, and a streaming thread, relaying out every frame, gets the idle 8 — the wind keeps
    // following the run there, it just paints a quarter of the frames.
    //
    // The pointer's rAF burst is gated by `churn` too, deliberately: while a run streams the thread relays out on every
    // frame, and 60 canvas frames a second make the compositor redo the pane's region 60 times a second on top of that
    // relayout — the owner's "pins a core while streaming". Waggling the mouse over the sky through a run must not reopen
    // it, so a run is a heavy state and the scene answers the pointer at 8 fps there. Nothing is lost but smoothness: the
    // parting's springs integrate the real elapsed time (`step`), so at 8 fps the parting still arrives in its ~150 ms,
    // drawn one or two paints, and the moment the churn window closes the burst comes back — the parting is still live
    // then, so it finishes at 60 fps.
    //
    // At rest for idleAfterMs (no run, wind, churn or pointer) the timer drops to the scene's idle rate: the scene looks
    // the same and keeps its pace, it just paints less often; `wake` cuts that wait short on any activity. A scene whose
    // idle rate is IDLE_FPS (fast motion) never goes slow. Where frames are costly (`restRate`) the rest and idle rates
    // halve, and such a wait is slow too: its frame integrates the real gap at REST_PACE, and activity cuts it short.
    if (retry || busy && stirring && !churn) requestFrame();
    else {
      const rate = quiet ? gov.restRate(now - activityAt >= idleAfterMs, idleRate()) : busy && !churn ? WIND_FPS : IDLE_FPS;
      slow = quiet && rate < IDLE_FPS;
      requestTimer(1000 / rate);
    }
  }
  function draw(now: number, onFrame = false, quiet = false): boolean {
    const queued = defaultLoomGovernor.enqueue({
      world: 'sky', frontier: skyFrontier, id: 'sky-draw', kind: 'sky-gpu', priority: 0, attentionProbability: 1,
      deadlineMs: performance.now() + defaultLoomGovernor.budgetMs, estimatedMs: 1, cancellable: true,
      run() {
        lastDraw = now;
        const paintFrom = performance.now();
        paint();
        if (quiet) gov.measureFrame(performance.now() - paintFrom);
      },
    });
    if (queued && defaultLoomGovernor.runFrame(onFrame ? now : displayTimestamp() ?? now).includes('sky-draw')) return true;
    defaultLoomGovernor.setFrontier('sky', ++skyFrontier);
    return false;
  }
  function stop(): void {
    previousFrame = undefined;
    retried = false;
    clearTimer();
    window.clearTimeout(resizeTimer); resizeTimer = 0;
    window.clearTimeout(deferTimer); deferTimer = 0;
    if (frame) {
      skyFrames.delete(frame); frame = 0;
      if (!skyFrames.size && skyRequest) { cancelAnimationFrame(skyRequest); skyRequest = 0; }
    }
    if ((still || disposed || parked) && gov.probeFrame) { cancelAnimationFrame(gov.probeFrame); gov.probeFrame = 0; gov.probing = false; }
  }
  /** The live loop has a frame queued. The CSS and parked skies only have a clock timer. */
  const looping = (): boolean => booted && !parked && (frame !== 0 || timer !== 0);
  /** Quiet long enough to park: no run, wind or pointer for parkAfterMs, and no switch waiting to draw or fading. */
  const rested = (now: number): boolean => now - activityAt >= parkAfterMs && !heldScene && !fading && !fadeFromStill && !running() && wind === 0 && windVelocity === 0 && pointer.target === 0 && pointer.amt === 0;
  /** Parks on the outgoing frame, a cached still or the CSS fallback. The clock refresh never opens WebGL. */
  function settle(state: 'parked' | 'static', themeChanged = false): void {
    parked = true;
    stop(); cancelFade();
    last = 0; slow = false; resumeIn = false; holdUntil = 0; stirring = false; retried = false;
    setData('skyState', state);
    if (state === 'static') setData('wind', '0');
    if (!stillShown || stillKey !== currentStillKey()) captureStill(themeChanged);
    else { fadeFromStill = false; releaseGl(); }
    timer = window.setTimeout(() => {
      timer = 0;
      if (!active()) return;
      if (stillKey && stillKey.split(',').at(-1) !== currentStillKey().split(',').at(-1)) dropStill();
      schedule();
    }, CLOCK_MS);
  }
  function hideFade(): void { fade.hidden = true; fade.width = 0; fade.height = 0; }
  function schedule(): void {
    stop();
    last = 0; slow = false;
    if (!shown) { parked = false; cancelCapture(); cancelFade(); releaseGl(); dropStill(); setData('skyState', 'off'); return; }
    if (!active()) {
      // Paused: keep the frame on screen until the still is ready, then give WebGL back.
      cancelFade();
      if (fadeFromStill && !crowdRefreshPending) dropStill();
      captureStill();
      setData('skyState', 'paused');
      return;
    }
    syncFallback();
    if (still) { settle('static'); return; }
    if (crowded()) { watchCrowd(); settle('parked'); return; }
    if (parked && crowdRefreshPending) {
      finishCrowdRefresh();
      if (!parked || deferTimer) return;
    }
    if (!booted) {
      // The CSS sky follows the clock too (one timer every CLOCK_MS, like the parked still's refresh); no WebGL.
      parked = false; setData('skyState', 'deferred');
      timer = window.setTimeout(() => { timer = 0; syncFallback(); schedule(); }, CLOCK_MS);
      return;
    }
    if (parked || rested(performance.now())) { settle('parked'); return; }
    parked = false;
    if (stills.waitingForEncode) cancelCapture();
    requestFrame();
  }
  function motionChanged(event: Event): void {
    const next = reducedMotion.matches || stillSkyEnabled();
    if (next === still) return;
    still = next;
    if (still) {
      wind = 0; windVelocity = 0; stirring = false;
      holdUntil = 0; resumeIn = false;
      crowdRefreshPending = false;
      Object.assign(pointer, restingPointer);
      cancelFade();
      cancelCapture();
      releaseGl();
    } else if (event.type === STILL_SKY_EVENT) {
      // Turning Still sky off is an explicit request to enable animation.
      booted = true;
      parked = false;
    }
    activityAt = performance.now();
    schedule();
  }
  /** Wakes the loop at once (pointer, wind); a frame already queued on rAF is left alone. While a run churns the transcript
   * (`churning`) a pointer move must not queue a frame of its own — the burst is gated by churn on purpose (see `tick`) — so
   * it is dropped: the loop's own IDLE_FPS timer paints within 125 ms and steps the parting then, by the real elapsed time.
   * A run flipping still gets its frame (`urgent`, `windChanged`): one rAF, with the clock kept (`last` untouched, unlike
   * `schedule`) so that frame advances the wind by the time since the last paint. */
  function wake(reason: WakeReason = 'passive'): void {
    activityAt = performance.now();
    if (frame || disposed || !active() || still || !ready()) return;
    // Activity starts a fresh retry budget; a queued retry frame returned above, so this never chains retries.
    retried = false;
    if (!booted) {
      if (crowded()) { deferCrowdRefresh(); if (!parked) settle('parked'); return; }
      if (reason !== 'pointer') return;
      if (readerHeld()) { stayParked(reason); return; }
      booted = true;
      // Replace the CSS clock timer so a cold pointer wake during a run can queue its first animation tick.
      if (!parked) { clearTimer(); }
    }
    // Parked: it stays so while the agents crowd it or the reader types or scrolls (`stayParked`). Otherwise the clock
    // refresh is the only timer, and it goes; the loop restores the context on its first frame.
    if (parked) {
      if (stayParked(reason)) return;
      parked = false; clearTimer();
      if (stills.waitingForEncode) cancelCapture();
    }
    // An idle-rate wait (up to 333 ms) is cut short so the full rate is back at once. `slow` stays set, and `last` is kept
    // below, so the next frame integrates the real gap since the last paint: the scene neither loses that time nor jumps.
    if (slow) { clearTimer(); }
    // Held by the reader: a rAF burst now would only be skipped, and its frames counted. The hold's own wake starts the
    // burst (and, through `step`, lets the parting settle) the moment the input stops.
    if (holding()) {
      armResume();
      return;
    }
    if (churning(performance.now())) {
      // Nothing queued at all (the loop was stopped and this is the first nudge back): arm one idle tick, never a burst.
      // Say so now. The previous state could stay `idle` until that tick (up to 125 ms) while the pointer was already
      // parting the clouds.
      if (reason !== 'urgent') {
        setData('skyState', 'moving');
        if (!timer) requestTimer(1000 / IDLE_FPS);
        return;
      }
      clearTimer();
      setData('skyState', 'moving');
      requestFrame();
      return;
    }
    setData('skyState', 'moving');
    if (slow) { requestFrame(); return; }
    schedule();
  }
  /** The run flipped: the wind starts moving on this frame (a small push, still eased by its spring), not a beat later. */
  function windChanged(): void {
    if (still || !active() || !looping()) return;
    windVelocity += ((running() ? 1 : 0) - wind) * 1.2;
    wake('urgent');
  }
  function refresh(): void {
    if (disposed) return;
    const want = options.wanted() && !lessTransparency.matches;
    if (want !== shown) {
      shown = want;
      layer.hidden = !want;
      // No context here: WebGL waits for the startup gate and for `schedule` (the CSS sky shows meanwhile).
      if (want && !paneWidth) { paneWidth = layer.clientWidth; paneHeight = layer.clientHeight; }
      if (want) syncFallback();
    }
    syncScene();
    schedule();
  }
  /** `data-scene` on the workspace drives the thread's readable surfaces (wallpapers.css, sky-window.css). */
  function syncScene(): void {
    const scene = workspace.dataset.wallpaper ? 'wallpaper' : shown && !workspace.matches('.board-view,.github-view') ? 'sky' : '';
    if ((workspace.dataset.scene ?? '') === scene) return;
    if (scene) workspace.dataset.scene = scene; else delete workspace.dataset.scene;
  }
  function cancelFade(keepFrame = false): void {
    if (!fading && !heldScene) return;
    fading?.cancel(); fading = null; heldScene = null; heldBlend = false;
    delete layer.dataset.fading;
    if (!stillShown && !keepFrame) { hideFade(); clearStill(); }
  }
  /** The open thread changed: show its scene, crossfading from the last frame of the old one. Instant on the first
   * thread, before the startup gate opens, with a still sky, while paused, or without WebGL. */
  function setThread(id: string | null): void {
    if (disposed) return;
    if (ownsPaint) noteDiffThread(id);
    const next = sceneById(options.pinnedScene) ?? sceneFor(id), first = !hadThread;
    if (id) hadThread = true;
    if (next === scene) return;
    const animate = !first && active() && !still && booted && layer.hasAttribute('data-gl') && ready();
    // If another scene is already loading, keep the same outgoing frame for the newest request.
    if (!animate || (!heldScene && !holdFadeBlend())) cancelFade();
    // A capture still compiling, encoding or decoding is the old scene's: it never lands.
    cancelCapture(); crowdRefreshPending = false;
    window.clearTimeout(deferTimer); deferTimer = 0;
    // The outgoing frame. A live canvas on screen is painted once more and copied within this task, before its drawing
    // buffer is cleared. A park keeps that canvas visible until its JPEG decodes. Hold the outgoing frame through
    // reader input and shader loading so the incoming canvas can fade in over it or the new still can replace it.
    const onScreen = !stillShown && !!ctx && !ctx.lost && !canvas.hidden;
    const fromStill = animate && stillShown && !onScreen;
    if (animate && onScreen && !heldScene && paint(false) && copyFrame(canvas, fade)) {
      heldScene = scene;
      fade.hidden = false;
    }
    stillKey = '';
    if (!fromStill) dropStill();
    fadeFromStill = fromStill;
    scene = next;
    shownGradient = '';
    // The new scene carries on from its kept still, if there is one (the clock jump is hidden by the switch), so parking
    // again after a short look shows that same still (`adoptStill`) rather than encoding another.
    const kept = cachedStill(currentStillKey());
    if (kept) { drift = kept.drift; time = kept.time; }
    if (!shown) return;
    syncFallback();
    if (!onScreen && !heldScene && !fromStill) layer.removeAttribute('data-gl');
    if (!booted) { schedule(); return; }
    if (!active()) { releaseGl(); return; }
    // A switch is activity: the new scene shows live (restoring a parked context) and parks once it has rested; a still
    // sky paints its one frame of it.
    activityAt = performance.now();
    if (onScreen && !readerHeld() && !crowded()) paint();
    if (still) schedule(); else wake();
  }
  function move(event: PointerEvent): void {
    if (!shown || still || dialog?.open || event.pointerType === 'touch') return;
    if ((event.target as Element | null)?.closest?.(READABLE)) { leave(); return; }
    const rect = layer.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    if (options.tileRoot && (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom)) { leave(); return; }
    pointer.tx = (event.clientX - rect.left) / rect.width;
    pointer.ty = 1 - (event.clientY - rect.top) / rect.height;
    if (pointer.target === 0 && pointer.amt < .05) { pointer.x = pointer.tx; pointer.y = pointer.ty; pointer.sx = 0; pointer.sy = 0; }
    pointer.target = 1; pointer.movedAt = performance.now();
    wake('pointer');
  }
  function leave(): void { pointer.target = 0; }
  /** The reader moving a transcript holds frames: a wheel, a touch drag, or a press on it (its scrollbar included). Reader
   * intent is read from the event, never from the scroll position, so every scroll the app makes itself — a send's eased
   * follow, a fold or a handoff keeping its own card still, the browser anchoring an older page — holds nothing, and nothing
   * here depends on a follow constant in main.ts. One `closest()` on the target, and no layout read: a wheel that lands
   * anywhere else (the sidebar, an inspector view that is not the side thread, a dialog) costs that call and nothing
   * more. */
  function readerMoves(event: Event): void {
    if (event.target instanceof Element && event.target.closest(SCROLLERS)) hold();
  }
  /** Keys in a transcript (the reader scrolling it from the keyboard) and keystrokes or text input in a composer hold
   * frames; `input` also covers what a keystroke does not fire: paste, IME composition, dictation. A tile's composer is a
   * button (`.thread-mirror-composer`) that focuses the real `#prompt`, so the keystrokes that follow land in
   * `#composer-area`; the button itself takes the press. */
  function readerTypes(event: Event): void {
    if (event.target instanceof Element && event.target.closest(TYPING)) hold();
  }
  function onFocus(event: Event): void { focused = event.type === 'focus'; schedule(); }

  const observer = new MutationObserver(records => {
    if (records.some(record => record.attributeName === 'data-theme' &&
        record.oldValue !== document.documentElement.getAttribute('data-theme'))) themeChanged();
    // A native modal makes the thread inert without setting an inert attribute in the workspace.
    if (records.some(record => record.target === dialog)) {
      if (dialog?.open) {
        leave();
        cancelFade();
      }
      schedule();
    }
    for (const record of records) {
      if (record.attributeName === 'data-running') windChanged();
      if (record.attributeName === 'class' || record.attributeName === 'data-wallpaper' ||
          (record.attributeName === 'inert' && (record.target as Element).matches('.conversation-pane'))) { syncScene(); schedule(); return; }
    }
  });
  observer.observe(workspace, { attributes: true, attributeFilter: ['class', 'data-wallpaper'] });
  observer.observe(pane, { attributes: true, subtree: true, attributeFilter: ['data-running', 'inert'] });
  observer.observe(document.documentElement, { attributes: true, attributeOldValue: true, attributeFilter: ['data-theme'] });
  if (dialog) observer.observe(dialog, { attributes: true, attributeFilter: ['open'] });
  const intersection = new IntersectionObserver(entries => { visible = entries.at(-1)?.isIntersecting ?? true; schedule(); });
  intersection.observe(layer);
  const resize = new ResizeObserver(entries => {
    const box = entries.at(-1)?.contentRect;
    if (box) { paneWidth = box.width; paneHeight = box.height; }
    resized();
  });
  resize.observe(layer);
  /** The display's DPR changed (the window moved to another screen, or zoom): the pane keeps its CSS size, so no resize
   * reports it, but the live buffer and the still's key follow it. One `resolution` query, swapped on each change. */
  let dprQuery: MediaQueryList | null = null;
  function watchDpr(): void {
    dprQuery?.removeEventListener('change', dprChanged);
    dprQuery = matchMedia(`(resolution: ${devicePixelRatio}dppx)`);
    dprQuery.addEventListener('change', dprChanged);
  }
  function dprChanged(): void { watchDpr(); resized(); }
  watchDpr();
  function resized(): void {
    if (!shown) return;
    if (looping()) {
      if (!draw(performance.now()) && !frame) { clearTimer(); requestFrame(); }
      return;
    }
    // A paused or parked capture belongs to its original buffer. Keep any existing still as cover.
    if (stills.pendingCapture && stills.pendingCapture !== currentStillKey()) {
      cancelCapture();
      releaseGl();
    }
    // Parked: paint again once the resize rests. Paused skies wait for resume.
    if (!parked) return;
    window.clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => { resizeTimer = 0; if (parked) schedule(); }, RESIZE_SETTLE_MS);
  }
  function onMemoryShed(): void {
    if (disposed) return;
    const stay = parked || still || crowded();
    if (!stay && active()) return;
    // A passive crowd-thinning refresh after an idle memory shed must not wake WebGL back up;
    // only genuine user activity (pointer, thread switch, or turning Still sky off) wakes it.
    crowdRefreshPending = false;
    window.clearTimeout(deferTimer); deferTimer = 0;
    if (fadeFromStill) {
      fadeFromStill = false;
      if (!adoptStill(currentStillKey(), false, true)) dropStill();
    }
    if (stay) {
      parked = true;
      stop();
      cancelFade();
      if (shown && active()) setData('skyState', still ? 'static' : 'parked');
    }
    if (!ctx) return;
    // Losing WebGL frees GPU resources; discarding its canvas lets WebContent reclaim the lost context too.
    cancelCapture();
    releaseGl();
    canvas.width = 0; canvas.height = 0;
    canvas.removeEventListener('webglcontextlost', lost);
    canvas.removeEventListener('webglcontextrestored', restored);
    const replacement = createSkyCanvas();
    replacement.addEventListener('webglcontextlost', lost);
    replacement.addEventListener('webglcontextrestored', restored);
    canvas.replaceWith(replacement);
    canvas = replacement;
    ctx = undefined; bound = undefined;
    gov.query = null; gov.queryMeta = null;
    lossSeen = false; realLoss = false; wantContext = false;
  }
  canvas.addEventListener('webglcontextlost', lost);
  canvas.addEventListener('webglcontextrestored', restored);
  const early = { capture: true, passive: true }, passive = { passive: true };
  // Every listener below, added in this order and removed by `dispose`.
  const listeners: (readonly [EventTarget, string, EventListener, AddEventListenerOptions?])[] = [
    // The reader's own input holds frames (`hold`); a scroll that arrives without one of these is the app's and holds nothing.
    // On `document`, never on `pane` or on #transcript/#composer-area: no single instance's pane holds them all — a tile's
    // `pane` is its own `.thread-tile`, whose scroller is `.thread-mirror-rows`, while the focused thread's `#transcript` and
    // `#composer-area` are its siblings in `.work-area` — so a pane-scoped listener would leave every tile painting at 30 fps
    // through a reader's scroll of the real transcript. The filter is the only thing that decides (one `closest()` per
    // event), so input from the sidebar, an inspector view other than the side thread, or a dialog still holds nothing.
    ...(['wheel', 'touchmove', 'pointerdown'] as const).map(type => [document, type, readerMoves, early] as const),
    ...(['keydown', 'input'] as const).map(type => [document, type, readerTypes, early] as const),
    [pointerRoot, 'pointermove', move as EventListener, passive], [pointerRoot, 'pointerleave', leave, passive],
    [document, 'visibilitychange', schedule], [window, 'focus', onFocus], [window, 'blur', onFocus],
    [window, 'pandacode:memory-shed', onMemoryShed],
    [reducedMotion, 'change', motionChanged], [window, STILL_SKY_EVENT, motionChanged], [lessTransparency, 'change', refresh],
  ];
  for (const [target, type, listener, opts] of listeners) target.addEventListener(type, listener, opts);
  if (options.expose) exposeSky(sky, stills, gov);
  refresh();

  return {
    refresh,
    setThread,
    dispose(): void {
      disposed = true;
      stop();
      cancelCapture();
      clearFrameRetention();
      cancelFade();
      if (gov.costlyPaint) gov.setCostlyPaint(false);
      gov.probe.port1.close(); gov.probe.port2.close();
      for (const [target, type, listener, opts] of listeners) target.removeEventListener(type, listener, opts);
      observer.disconnect(); intersection.disconnect(); resize.disconnect();
      dprQuery?.removeEventListener('change', dprChanged);
      canvas.removeEventListener('webglcontextlost', lost);
      canvas.removeEventListener('webglcontextrestored', restored);
      crowd.disconnect();
      stopPageState?.();
      if (ctx && !ctx.lost) release(ctx, canvas);
      hideFade(); clearStill();
      layer.remove();
    },
  };
}
