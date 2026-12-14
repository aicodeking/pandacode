/* The sky's preview hooks (`SkyOptions.expose`, the Vite preview only): `window.__sky`, which specs read to watch the
 * loop, the parked still and the governor, and write to drive them (sky-window.ts mounts it on the main sky). */
import { SCENES, fragmentOf } from './scenes';
import { keptStills, setEncodeTimeout, setStillBudget } from './scenes/gl';
import type { StillHost, Stills } from './sky-capture';
import { SCALE, type SkyGovernor, type SkyPointer } from './sky-governor';

/** What the hooks read from a sky beyond its still's state, and the spans they set. */
export interface PreviewSky extends StillHost {
  readonly frames: number;
  readonly fades: number;
  readonly pointer: SkyPointer;
  readonly slow: boolean;
  readonly crowdSeen: boolean;
  idleRate(): number;
  setForceStreams(count: number | null): void;
  setParkAfterMs(ms: number): void;
  setIdleAfterMs(ms: number): void;
}

export function exposeSky(sky: PreviewSky, stills: Stills, gov: SkyGovernor): void {
Object.assign(window, { __sky: { get frames() { return sky.frames; }, get scene() { return sky.scene.id; }, get fades() { return sky.fades; }, get scale() { return gov.scale; }, get timing() { return gov.timing; }, get gpuMs() { return gov.gpuMs; },
  get gpuBuffer() { return gov.gpuBuffer ? [...gov.gpuBuffer] : null; }, get gpuScale() { return gov.gpuScale; },
  get drawingBufferWidth() { return sky.ctx && !sky.ctx.lost ? sky.ctx.gl.drawingBufferWidth : 0; },
  get drawingBufferHeight() { return sky.ctx && !sky.ctx.lost ? sky.ctx.gl.drawingBufferHeight : 0; },
  get targetBuffer() { return stills.fullBuffer(); },
  get fixedScale() { return gov.fixedScale; },
  set fixedScale(locked: boolean) {
    gov.fixedScale = locked; gov.costs = [];
    if (locked) { gov.scale = SCALE; gov.droppedAt = 0; gov.gpuMs = null; gov.gpuCosts = []; gov.gpuBatchMeta = null; gov.gpuBuffer = null; gov.gpuScale = null; gov.queryMeta = null; }
  },
  get scenes() { return SCENES.map(each => each.id); }, get compiled() { return sky.ctx ? [...sky.ctx.programs.keys()] : []; },
  // The parting spring: `amt` is the 0..1 presence the scenes take as `ptrAmt`, `vel` its Euler velocity and `target`
  // whether the pointer holds it (1 over the bare scene, 0 over a readable surface or after ~350 ms of rest).
  get ptrAmt() { return sky.pointer.amt; }, get ptrVel() { return sky.pointer.amtVelocity; }, get ptrTarget() { return sky.pointer.target; },
  // The idle rate: scene seconds integrated so far, whether the pending wake is at the idle rate, the open scene's idle
  // rate, and the quiet stretch before it (specs).
  get time() { return sky.time; }, get slow() { return sky.slow; }, get idleFps() { return sky.idleRate(); },
  // Parking: whether the loop rests on its still, whether a WebGL context is held right now (false while parked or
  // before the startup gate), contexts made or restored so far, the gate, and a shorter or longer rest before parking
  // (setting it counts as activity, so a parked sky wakes and parks again after the new span).
  get parked() { return sky.parked; }, get stillShown() { return sky.stillShown; }, get glLive() { return !!sky.ctx && !sky.ctx.lost && sky.canvas.width > 0; },
  get generations() { return sky.generations; }, get booted() { return sky.booted; },
  // The still as the layer shows it (the data URL's type prefix, '' for none), stills encoded so far, the live drawing
  // buffer, and a made-up stream count for the crowd (null: count the sidebar).
  get still() { return stills.stillUrl.slice(0, stills.stillUrl.indexOf(',') + 1); }, get captures() { return stills.captures; }, get kept() { return keptStills(); },
  get stillKey() { return sky.stillKey; }, get pendingCapture() { return stills.pendingCapture; }, set stillBudget(bytes: number | null) { setStillBudget(bytes); }, set encodeTimeoutMs(ms: number | null) { setEncodeTimeout(ms); }, get stillHits() { return stills.stillHits; },
  // Scenes whose shader module has loaded (src/scenes/index.ts `loadFragment`).
  get shaders() { return SCENES.filter(each => fragmentOf(each.id) !== undefined).map(each => each.id); },
  get buffer() { return [sky.canvas.width, sky.canvas.height]; }, get crowded() { return sky.crowdSeen; },
  set forceStreams(count: number | null) { sky.setForceStreams(count); },
  set parkAfterMs(ms: number) { sky.setParkAfterMs(ms); },
  set idleAfterMs(ms: number) { sky.setIdleAfterMs(ms); },
  // The rate governor: whether the quiet rates are halved, the costs it holds, and made-up frame costs (null: measure).
  get rateHalved() { return gov.costly; }, get frameCosts() { return [...gov.frameCosts]; },
  set forceFrameMs(ms: number | null) { gov.forceFrameMs = ms; gov.resample(); },
  // Costly paint: whether it is set, the samples taken (they stop while settled), when the next burst is due, and
  // shorter sustain/hysteresis/resample spans for specs.
  get costlyPaint() { return gov.costlyPaint; }, get solidPaintCost() { return gov.solidPaintCost; }, get samples() { return gov.samples; }, get resampleIn() { return Math.max(0, gov.resampleAt - performance.now()); },
  set costlyPaintMs(ms: number) { gov.costlyPaintMs = ms; }, set cheapPaintMs(ms: number) { gov.cheapPaintMs = ms; }, set resampleMs(ms: number) { gov.resampleMs = ms; },
  set forcePaintMs(ms: number | null) { gov.forcePaintMs = ms; gov.costs = []; }, set quietMs(ms: number) { gov.quietMs = ms; } } });
}
