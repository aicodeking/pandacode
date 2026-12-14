/* The sky's paint governor and spring step (sky-window.ts): the render scale under GPU or frame-time paint costs, the
 * rate governor that halves the quiet rates where a painted frame stays costly, costly paint's solid glass, and the
 * fixed-step springs that move the wind and the pointer's parting.
 * The hold only defers the loop, it never stops it, and the resumed frame spans the wait with `dt` clamped at .1 s
 * (`tick`): a hold shorter than that is taken up, a longer one is dropped rather than jumped, so the clock never rewinds.
 * That spanned `dt` is integrated in substeps of at most 1/60 s (`step`), so the springs advance by the elapsed time
 * without ever overshooting. The wind is caught up over the whole span — that is what makes it look continuous — while the
 * pointer is seeded from the resumed instant and steps at most one frame's worth, so a freeze resumes the parting where it
 * stopped instead of handing it the whole wait in one 16 ms frame.
 * A governor drops the render scale from 0.6 to 0.45 of device pixels (the floor from 0.75 to ~0.56 per CSS pixel) when a
 * paint averages over ~8 ms, and a second one
 * halves the rest and idle rates where a painted frame stays costly (`rateSample`: a CPU-composited WebKit, where one
 * costs ~40 ms of main-thread work), at the same scene pace; streaming, wind and pointer rates are never touched. Paints
 * that stay costly for ~10 s also set `html[data-costly-paint]`, which turns the glass solid (`paintVerdict`). */
import { liveRatio, type Context, type TimerExt } from './scenes/gl';
import { streamingGlass } from './scenes/page-state';
import { type SceneMeta } from './scenes';

export const IDLE_FPS = 8, WIND_FPS = 30;
/** The idle rate: after IDLE_AFTER_MS with no run, no wind and no pointer on the sky, the resting sky paints at the
 * scene's idle rate (`Scene.idleFps`, SLOW_FPS unless the scene has fast motion that would step at it; never above
 * IDLE_FPS) — the same scene, still moving, only fewer paints — and any activity brings IDLE_FPS back on the next frame.
 * Its frames span up to ~333 ms (500 ms under the rate governor, with room left for a late timer), so they integrate up
 * to SLOW_DT of it (the ordinary .1 s clamp would run the scene at a third of the pace); `step` splits that span into
 * 1/60 s substeps like any other. */
export const SLOW_FPS = 3, IDLE_AFTER_MS = 10_000, SLOW_DT = .75;
/** The resting pace, in scene seconds per wall second: the 8 fps rest timer's ~125 ms frames are clamped to .1 s, so the
 * resting scene has always run at ~0.8× the wall clock (as shipped; do not change it). Idle-rate frames are scaled by it,
 * so nothing changes speed when the sky goes idle. */
export const REST_PACE = .1 * IDLE_FPS;
/** Reader input holds frames this long past the last piece of it (a wheel, a touch drag, a press or a key on a
 * transcript, a keystroke or text input in a composer): long enough to span the gap between two wheel notches or two
 * keystrokes, short enough to read as an instant resume, and re-armed by the next one. */
export const HOLD_MS = 150;
/** How long past its last growth a streaming run still counts as churning the transcript (`churning`): long enough to span
 * the gap between two streamed chunks, short enough that the cap lifts between two turns. It costs no timer of its own —
 * every paint samples the height and compares it — so it releases on the first paint after this window, at most one idle
 * interval (125 ms) later. */
export const GROWTH_MS = 150;

/** The physics substep: a frame's `dt` is integrated in equal steps of at most this, so a resumed frame (`.1` s, six of
 * them at most) can never hand an explicit-Euler spring a step it cannot take — the parting spring's rising branch
 * (k = 280, c = 33) is only stable to about 2/c ≈ 60 ms. */
export const FIXED_DT = 1 / 60;
/** Render scale (of device pixels) and the governor's budget: paint time averaged over SAMPLE frames above BUDGET_MS drops
 * to LOW_SCALE; it goes back up only after QUIET_MS of averages under half the budget. */
export const SCALE = .6, LOW_SCALE = .45, BUDGET_MS = 8, SAMPLE = 30, QUIET_MS = 60_000;
/** The live buffer's floor in buffer pixels per CSS pixel at SCALE (so a DPR 1 pane is drawn at 0.75, not 0.6); it drops
 * with the governor's scale (`renderRatio`). */
const FLOOR_RATIO = .75;
/** Live buffer pixels per CSS pixel at render `scale` on this display. */
export const renderRatio = (scale: number): number => liveRatio(devicePixelRatio, scale, FLOOR_RATIO * scale / SCALE);
/** The rate governor (#348, #351): on a CPU-composited renderer (WebKitGTK without GPU compositing, some Intel Macs) one
 * painted frame costs ~40 ms of main-thread work, so the 8 fps rest is ~32% of a core and a 6 fps idle ~24%. Quiet
 * frames (no run, wind or pointer) are measured in bursts (RESAMPLE_MS) — its `paint()` call plus the rendering update that composites it, timed
 * from a rAF callback to a message posted from it, with no GPU readback — and when the median of the last RATE_SAMPLE
 * stays above RATE_BUDGET_MS the rest and idle rates halve (never below RATE_FLOOR_FPS, or FAST_FLOOR_FPS for a scene whose
 * idle rate is the full rest rate: rain's drops would jump at 2), at the same REST_PACE; a median under half the budget
 * restores them. A GPU-composited frame costs well under a millisecond, so there nothing changes. */
export const RATE_SAMPLE = 8, RATE_BUDGET_MS = 16, RATE_FLOOR_FPS = 2, FAST_FLOOR_FPS = 4;
/** Costly paint (#348, #351): when the rolling median has stayed over RATE_BUDGET_MS for COSTLY_PAINT_MS, the main sky
 * sets `html[data-costly-paint]` and every glass takes its solid reduced-transparency fill (src/motion.css), since each
 * blur re-blurs its backdrop on every canvas frame. Recovery needs solid frames that stayed over budget for COSTLY_PAINT_MS
 * (at any point while solid) and then under half of it for CHEAP_PAINT_MS: cheap solid frames alone only show that the
 * fallback helped, and a short spike never sustains. Once the
 * verdict is settled (no change pending) the probe stops and takes RATE_SAMPLE fresh frames every RESAMPLE_MS, so a
 * GPU-composited machine pays one burst of 8 probes every 30 s and never sees the attribute. */
const COSTLY_PAINT_MS = 10_000, CHEAP_PAINT_MS = 30_000, RESAMPLE_MS = 30_000;
/** `__sky.gpuMs` (preview) is the mean of this many GPU timer results. */
const GPU_SAMPLE = 10;

/** What the governor reads from its sky. */
export interface GovernorHost {
  ctx(): Context | null | undefined;
  /** Whether a probed frame cost still counts (the sky is neither disposed nor a still sky). */
  measuring(): boolean;
}

/** One sky's governor (mountSky). Fields are read and, by the preview hooks (`__sky`), written by its sky. */
export class SkyGovernor {
  // The governor: recent paint times (GPU timer query where the driver has one, else the rAF interval past a 60 Hz frame).
  scale = SCALE; costs: number[] = []; droppedAt = 0; query: WebGLQuery | null = null; timing: 'gpu' | 'frame' = 'frame';
  // Preview only (`__sky.forcePaintMs`, `__sky.quietMs`, `__sky.fixedScale`): specs drive or lock the governor.
  forcePaintMs: number | null = null; fixedScale = false; quietMs = QUIET_MS; gpuMs: number | null = null; gpuCosts: number[] = [];
  queryMeta: { width: number; height: number; scale: number } | null = null;
  gpuBatchMeta: { width: number; height: number; scale: number } | null = null;
  gpuBuffer: [number, number] | null = null; gpuScale: number | null = null;
  // The rate governor (`rateSample`): the last RATE_SAMPLE quiet frames' costs, whether the rates are halved, whether a
  // probe is in flight (one at a time), and `__sky.forceFrameMs` (preview: specs feed it made-up frame costs).
  frameCosts: readonly number[] = []; costly = false; probing = false; probeFrame = 0; forceFrameMs: number | null = null;
  // Costly paint (`rateSample`): whether this instance set `html[data-costly-paint]` (only the main sky does, `ownsPaint`),
  // since when the median has read costly or cheap (0: not now), when the paused probe samples again, and the samples taken
  // so far (preview: specs check the probe goes quiet once settled).
  costlyPaint = false; costlySince = 0; cheapSince = 0; resampleAt = 0; samples = 0;
  solidPaintCost: number | null = null;
  costlyPaintMs = COSTLY_PAINT_MS; cheapPaintMs = CHEAP_PAINT_MS; resampleMs = RESAMPLE_MS;
  readonly probe = new MessageChannel();
  constructor(private host: GovernorHost, private ownsPaint: boolean) {}
  /** The quiet rate (fps): IDLE_FPS at rest, the scene's idle rate (`idleFps`) after the quiet stretch, each halved while
   * frames are costly (`rateSample`), down to the scene's floor and never above the ungoverned rate. */
  restRate(idle: boolean, idleFps: number): number {
    const base = idle ? idleFps : IDLE_FPS;
    if (!this.costly) return base;
    const floor = idleFps >= IDLE_FPS ? FAST_FLOOR_FPS : RATE_FLOOR_FPS;
    return Math.min(base, Math.max(floor, base / 2));
  }
  /** The last GPU timer query, once its result is in (a disjoint result is dropped). */
  readQuery(ext: TimerExt): void {
    const ctx = this.host.ctx();
    if (!this.query || !ctx || ctx.lost || !ext.getQueryObjectEXT(this.query, ext.QUERY_RESULT_AVAILABLE_EXT)) return;
    const disjoint = ctx.gl.getParameter(ext.GPU_DISJOINT_EXT) as boolean;
    if (!disjoint && this.forcePaintMs === null && this.queryMeta) {
      const ms = Number(ext.getQueryObjectEXT(this.query, ext.QUERY_RESULT_EXT)) / 1e6;
      this.timing = 'gpu'; this.sample(ms);
      if (!this.gpuBatchMeta || this.gpuBatchMeta.width !== this.queryMeta.width || this.gpuBatchMeta.height !== this.queryMeta.height || this.gpuBatchMeta.scale !== this.queryMeta.scale) {
        this.gpuCosts = [];
        this.gpuBatchMeta = this.queryMeta;
      }
      this.gpuCosts.push(ms);
      if (this.gpuCosts.length >= GPU_SAMPLE) {
        this.gpuMs = this.gpuCosts.reduce((sum, value) => sum + value, 0) / this.gpuCosts.length;
        this.gpuBuffer = [this.queryMeta.width, this.queryMeta.height];
        this.gpuScale = this.queryMeta.scale;
        this.gpuCosts = [];
        this.gpuBatchMeta = null;
      }
    }
    ext.deleteQueryEXT(this.query); this.query = null; this.queryMeta = null;
  }
  /** One paint-time sample: over budget on average drops the scale; a long quiet stretch restores it. */
  sample(ms: number): void {
    if (this.fixedScale) return;
    this.costs.push(ms);
    if (this.costs.length < SAMPLE) return;
    const mean = this.costs.reduce((sum, value) => sum + value, 0) / this.costs.length;
    this.costs = [];
    const now = performance.now();
    if (this.scale === SCALE && mean > BUDGET_MS) { this.scale = LOW_SCALE; this.droppedAt = now; }
    else if (this.scale === LOW_SCALE && mean < BUDGET_MS / 2 && now - this.droppedAt > this.quietMs) this.scale = SCALE;
    else if (this.scale === LOW_SCALE && mean >= BUDGET_MS / 2) this.droppedAt = now;
  }

  /** Measures one quiet frame for the rate governor: its synchronous `paint()` time plus the rendering update that
   * composites it — from a rAF callback (the start of that update) to a message posted from it (which runs once the update
   * is done). One probe at a time; the canvas has just changed, so the rAF asks for no frame that would not happen anyway. */
  measureFrame(paintMs: number): void {
    // Settled: no probe (no rAF callback, no message) until the next periodic burst.
    if (performance.now() < this.resampleAt) return;
    // Streaming swapped the glass for its solid fill (scenes/page-state.ts): a cheap frame then says nothing about the glass.
    if (!this.costlyPaint && streamingGlass()) return;
    if (this.forceFrameMs !== null) { this.rateSample(this.forceFrameMs); return; }
    if (this.probing) return;
    this.probing = true;
    this.probeFrame = requestAnimationFrame(() => {
      this.probeFrame = 0;
      const from = performance.now();
      this.probe.port1.onmessage = () => { this.probing = false; if (this.host.measuring()) this.rateSample(paintMs + performance.now() - from); };
      this.probe.port2.postMessage(0);
    });
  }
  /** One frame-cost sample: the median of the last RATE_SAMPLE above RATE_BUDGET_MS halves the quiet rates, under half of
   * it restores them (the hysteresis keeps a borderline machine from flapping). The next scheduled wait reads it. */
  rateSample(ms: number): void {
    this.samples++;
    this.frameCosts = [...this.frameCosts.slice(1 - RATE_SAMPLE), ms];
    if (this.frameCosts.length < RATE_SAMPLE) return;
    const sorted = [...this.frameCosts].sort((a, b) => a - b), mid = RATE_SAMPLE / 2;
    const median = (sorted[mid - 1] + sorted[mid]) / 2;
    if (!this.costly && median > RATE_BUDGET_MS) this.costly = true;
    else if (this.costly && median < RATE_BUDGET_MS / 2) this.costly = false;
    this.paintVerdict(median, performance.now());
  }
  /** Costly paint: sustained over-budget glass enables the solid fill. Only a costly-to-cheap improvement measured
   * entirely with solid fill can restore glass: cheap frames caused by removing blur are not recovery evidence. The
   * costly half is the same sustain as the glass verdict (`costlySince` over `costlyPaintMs`, every sample solid since
   * `setCostlyPaint` resets the window), recorded once in `solidPaintCost`; until it is proven, cheap solid frames are
   * settled and the probe stays quiet. While a change is pending the probe keeps sliding its window; otherwise it pauses
   * for `resampleMs` and starts over with a fresh burst. */
  paintVerdict(median: number, now: number): void {
    const dear = median > RATE_BUDGET_MS, cheap = median < RATE_BUDGET_MS / 2;
    this.costlySince = dear ? this.costlySince || now : 0;
    const sustainedDear = this.costlySince !== 0 && now - this.costlySince >= this.costlyPaintMs;
    if (this.costlyPaint && this.solidPaintCost === null && sustainedDear) this.solidPaintCost = median;
    this.cheapSince = cheap && this.solidPaintCost !== null ? this.cheapSince || now : 0;
    if (!this.costlyPaint && sustainedDear) { this.setCostlyPaint(true); return; }
    else if (this.costlyPaint && this.cheapSince && now - this.cheapSince >= this.cheapPaintMs) { this.setCostlyPaint(false); return; }
    // Solid and not yet proven costly: a dear median keeps sliding until it sustains or breaks.
    const pending = this.costlyPaint ? this.cheapSince !== 0 || (this.solidPaintCost === null && this.costlySince !== 0) : this.costlySince !== 0;
    if (pending) return;
    this.frameCosts = [];
    this.resampleAt = now + this.resampleMs;
  }
  setCostlyPaint(on: boolean): void {
    this.costlyPaint = on;
    this.solidPaintCost = null;
    this.resample(); // Never mix glass and solid frames in the recovery baseline.
    if (this.ownsPaint) document.documentElement.toggleAttribute('data-costly-paint', on);
  }
  /** Measurement starts over (a spec's made-up cost): a fresh burst now, with no verdict carried across. */
  resample(): void {
    this.frameCosts = []; this.resampleAt = 0; this.costlySince = 0; this.cheapSince = 0;
  }

}

/** The open scene's idle rate (fps) for the clock it last painted (`night`), kept within SLOW_FPS..IDLE_FPS. */
export function sceneIdleRate(scene: SceneMeta, night: number): number {
  const want = scene.idleFps?.(night) ?? SLOW_FPS;
  return Number.isFinite(want) ? Math.min(IDLE_FPS, Math.max(SLOW_FPS, want)) : SLOW_FPS;
}
/** The parting's pointer state (`__sky.ptrAmt`/`ptrVel`/`ptrTarget` read `amt`, `amtVelocity`, `target`). */
export type SkyPointer = { x: number; y: number; tx: number; ty: number; sx: number; sy: number; amt: number; amtVelocity: number; target: number; vx: number; vy: number; movedAt: number };
/** The springs of one frame (sky-window.ts `step`): the wind toward `windTarget` (`springs`, written in place) and the
 * pointer's parting (`pointer`, in place); `resumed` marks the frame that ends a reader hold (see `resumeIn`), the one
 * whose `dt` spans the wait. Returns whether the parting is still settling. */
export function stepSprings(springs: { wind: number; windVelocity: number }, pointer: SkyPointer, dt: number, resumed: boolean, windTarget: number): boolean {
  const spring = (value: number, velocity: number, target: number, response: number, h: number): [number, number] => {
    const k = (2 * Math.PI / response) ** 2, c = 2 * Math.sqrt(k);
    const v = velocity + (k * (target - value) - c * velocity) * h;
    return [value + v * h, v];
  };
  // Fixed-step integration. `dt` spans whatever the loop missed — up to .1 s across a reader hold, SLOW_DT × REST_PACE on an idle frame —
  // and that is past what explicit Euler can take on the parting spring's rising branch (k = 280, c = 33: stable to
  // about 2/c ≈ 60 ms; at .1 s a single step from rest drives `pointer.amt` to ~2.8 where the scene contract is 0..1,
  // and from mid-ramp it inverts the velocity). So the frame is split into equal substeps of at most 1/60 s — six at
  // .1 s, up to thirty-six at an idle frame's .6 s — which advances the scene by exactly `dt` (each substep is `dt / substeps`,
  // so no time is lost and none is counted twice). Everything that is per frame rather than per step (the `data-wind`
  // write, `drift`/`time`, the settling reset, `stirring`) stays below the loop and runs once.
  const substeps = Math.max(1, Math.ceil(dt / FIXED_DT - 1e-9));
  const h = dt / substeps;
  // `windTarget` is read once per frame, like the flags below: neither can change inside the substeps.
  if (performance.now() - pointer.movedAt > 350) pointer.target = 0;
  let settling = false;
  for (let i = 0; i < substeps; i++) {
    [springs.wind, springs.windVelocity] = spring(springs.wind, springs.windVelocity, windTarget, 1, h);
    if (Math.abs(springs.wind - Math.round(springs.wind)) < .002 && Math.abs(springs.windVelocity) < .002) { springs.wind = Math.round(springs.wind); springs.windVelocity = 0; }
  }
  // The pointer, in its own substeps. On every ordinary frame that is `h` each, so it advances by exactly the elapsed
  // time at whatever rate the loop is on — a 33 ms wind frame, a 125 ms churn frame or a 60 fps rAF one — and its
  // settle back keeps the documented ~0.5 s, with the 350 ms target release landing when it should. The exception is the
  // frame that ends a reader hold (`resumed`): it is the only frame whose `dt` spans a wait, and stepping the parting
  // over that .1 s would hand it .58 of the full parting in a single 16 ms paint, which reads as the clouds snapping. So
  // that one steps once, by one frame's worth at most (`ph`), and the parting resumes where it stopped — while the wind,
  // which has to look continuous, is what catches up, over every substep above.
  const pSteps = resumed ? 1 : substeps, ph = resumed ? Math.min(dt, FIXED_DT) : h;
  for (let i = 0; i < pSteps; i++) {
    // Nearly critically damped, so the clouds settle back softly and quickly (~0.5 s).
    // It answers within ~150 ms as the pointer arrives; the settle back stays as soft as before.
    const rising = pointer.target > pointer.amt, k = rising ? 280 : 90, c = rising ? 33 : 16;
    pointer.amtVelocity += (k * (pointer.target - pointer.amt) - c * pointer.amtVelocity) * ph;
    pointer.amt = Math.max(0, pointer.amt + pointer.amtVelocity * ph);
    // The parting follows the cursor on its own soft spring (damping 0.7), so the clouds trail it and settle with a
    // little overshoot; its velocity (clamped) drags a billow along the motion.
    const pk = 70, pc = 2 * .7 * Math.sqrt(pk);
    pointer.sx += (pk * (pointer.tx - pointer.x) - pc * pointer.sx) * ph; pointer.sy += (pk * (pointer.ty - pointer.y) - pc * pointer.sy) * ph;
    pointer.x += pointer.sx * ph; pointer.y += pointer.sy * ph;
    const speed = Math.hypot(pointer.sx, pointer.sy), drag = speed > 4 ? 4 / speed : 1;
    pointer.vx = pointer.sx * .07 * drag; pointer.vy = pointer.sy * .07 * drag;
    settling = pointer.amt > .02 || Math.abs(pointer.amtVelocity) > .02 || pointer.target > 0;
  }
  return settling;
}
