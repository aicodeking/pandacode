import { PRELUDE, UNIFORMS, VERTEX, type Scene } from './types';

/** The sky's one WebGL context and its per-scene programs (src/sky-window.ts). No `scene` export: index.ts registers only
 * the modules that have one, so this file is a helper, not a scene.
 *
 * A context lives only while the sky animates, and it is lean: no alpha, depth, stencil, antialiasing or preserved
 * buffer, the low-power GPU, and a DPR-aware drawing buffer (`liveRatio`: 0.6 of device pixels, at least 0.75 per CSS
 * pixel, as shipped up to a5839505) within LIVE_LONG × LIVE_SHORT (`bufferSize`), which CSS stretches over the pane.
 * A parked sky (sky-window.ts `settle`) draws one frame at the live buffer for the pane at full scale, reads it back and
 * encodes it on a worker as a JPEG data URL (`encodeFrame`, STILL_QUALITY) for the layer's own background, shared between threads and instances
 * through an LRU bounded by MAX_STILL_BYTES and keyed by scene, theme, buffer size and clock
 * (`cachedStill`/`rememberStill`), zeroes this canvas's backing
 * store and loses the context (`WEBGL_lose_context`), which frees its programs, buffers and drawing buffer in the GPU
 * process; the next wake restores the same context on the same canvas (`restoreContext`, which answers asynchronously
 * with `webglcontextrestored`) and rebuilds it here with `context()`. A memory shed discards the canvas and its context,
 * so the next wake creates a fresh one. Programs compile without blocking the main thread
 * (`programFor` with `wait` false): the still stays up until the driver is done. */
export type TimerExt = { TIME_ELAPSED_EXT: number; QUERY_RESULT_EXT: number; QUERY_RESULT_AVAILABLE_EXT: number; GPU_DISJOINT_EXT: number;
  createQueryEXT(): WebGLQuery | null; beginQueryEXT(target: number, query: WebGLQuery): void; endQueryEXT(target: number): void;
  getQueryObjectEXT(query: WebGLQuery, name: number): number | boolean; deleteQueryEXT(query: WebGLQuery): void };
type LoseExt = { loseContext(): void; restoreContext(): void };
export type Program = { program: WebGLProgram; locations: Record<string, WebGLUniformLocation | null> };
/** What a program is built from: the scene's id and its fragment shader (loaded on demand, src/scenes/index.ts). */
export type SceneShader = Pick<Scene, 'id' | 'fragment'>;
/** `polled`: asked for once already. Without KHR_parallel_shader_compile there is no way to ask whether the driver is
 * done without waiting for it, so a non-blocking caller gets one frame's grace before the status query. */
type Pending = { program: WebGLProgram; shaders: WebGLShader[]; polled: boolean };
/** `lost`: this instance released it on purpose (`release`); its programs are gone and only a restore brings it back. */
export type Context = { gl: WebGLRenderingContext; timer: TimerExt | null; lose: LoseExt | null; parallel: boolean; lost: boolean;
  programs: Map<string, Program | null>; pending: Map<string, Pending> };
/** KHR_parallel_shader_compile's query: true once the driver has finished, so asking for the status never blocks. */
const COMPLETION_STATUS = 0x91B1;
/** The live drawing buffer's ceiling, in pixels along the pane's long and short side (`bufferSize`). It only guards huge
 * panes (a 5K display at DPR 2): a 1440 × 940 window's ~903 × 924 pane draws at 677 × 693 at DPR 1 and 1084 × 1109 at
 * DPR 2, well within it.
 * Tradeoff: the live buffer holds what the pane shows (the near clouds, the stars, Rain's drops stay crisp at any DPR)
 * and so costs more GPU time and memory than a fixed small buffer; the paint governor (`SCALE`/`LOW_SCALE` in
 * sky-window.ts) lowers the animating buffer to 0.45 of device pixels (floor ~0.56 per CSS pixel) when paints average
 * over ~8 ms, a parked still is drawn at full scale whatever it says, and the context is released whenever the sky parks. */
export const LIVE_LONG = 2560, LIVE_SHORT = 1600;
/** The parked still: drawn at STILL_RATIO buffer pixels per CSS pixel whatever the display's DPR (sky-window.ts
 * `fullBuffer`), so its decoded RGBA stays ~1 MB for a typical pane instead of the ~5 MB a DPR 2 live buffer costs, and
 * encoded at STILL_QUALITY. CSS stretches it with smooth filtering; the scenes are soft enough that a resting sky
 * reads the same, and the next wake draws the live buffer again. The encode is asynchronous (`encodeFrame`). */
export const STILL_RATIO = .6;
export const STILL_QUALITY = .92;
/** The shared stills' budget (`rememberStill`): decoded RGBA plus the data URL, least recently used first out. A 1440 ×
 * 940 window's still costs ~1.2 MB at any DPR (STILL_RATIO), so about three are kept. A still over the whole budget is never admitted (its
 * sky still shows it). This bounds the shared cache only: each sky also holds the still it shows (its data URL and the
 * decoded layer background), cached or not, so the total is this plus one still per sky on screen. */
export const MAX_STILL_BYTES = 4 * 1024 * 1024;
let stillBudget = MAX_STILL_BYTES;
/** Preview only: specs lower the budget to exercise eviction and oversize stills; null restores MAX_STILL_BYTES. */
export function setStillBudget(bytes: number | null): void {
  stillBudget = bytes ?? MAX_STILL_BYTES;
  for (const [oldest, each] of stills) { if (keptBytes <= stillBudget) break; stills.delete(oldest); keptBytes -= stillBytes(each); }
}
/** Live buffer pixels per CSS pixel at `dpr` and render `scale` (of device pixels, DPR capped at 2), never below
 * `floor` per CSS pixel. The caller scales the floor with the governor, so a DPR 1 display gives up detail too. */
export function liveRatio(dpr: number, scale: number, floor: number): number {
  return Math.max(floor, Math.min(dpr || 1, 2) * scale);
}

/** The drawing buffer for a pane of `width` × `height` CSS pixels at `ratio` buffer pixels per CSS pixel, clamped so the
 * long side stays within `long` and the short one within `short` (the live cap by default; aspect kept), and never
 * below 1 × 1. */
export function bufferSize(width: number, height: number, ratio: number, long = LIVE_LONG, short = LIVE_SHORT): { width: number; height: number } {
  const w = Math.max(1, width * ratio), h = Math.max(1, height * ratio);
  const fit = Math.min(1, long / Math.max(w, h), short / Math.min(w, h));
  return { width: Math.max(1, Math.round(w * fit)), height: Math.max(1, Math.round(h * fit)) };
}

/** An encoded still, its pixel size, and the scene clock it was drawn at (`drift`, `time`), so a sky that adopts it
 * carries on from it. */
export type Still = { readonly url: string; readonly width: number; readonly height: number; readonly drift: number; readonly time: number };
/** What a kept still costs: its data URL, plus the decoded RGBA it costs whenever a sky shows it (counted up front, so
 * the budget also bounds what adopting the kept stills can decode; the cache itself holds no decoded image). */
export const stillBytes = (still: Still): number => still.width * still.height * 4 + still.url.length;
/** Ready stills by key (scene, theme, buffer size, clock bucket), shared by every sky on the page. Threads showing the
 * same scene in panes of the same size reuse one data URL instead of each encoding its own; the buffer size carries the
 * pane's geometry and the display's DPR, so a resize or a move to another display paints a new one. */
const stills = new Map<string, Still>();
let keptBytes = 0;
/** The still for `key`, if one is kept (it becomes the most recently used). */
export function cachedStill(key: string): Still | undefined {
  const hit = stills.get(key);
  if (hit) { stills.delete(key); stills.set(key, hit); }
  return hit;
}
/** Keeps a still for `key`, replacing an older one for it and dropping the least recently used past the budget. A still
 * larger than the whole budget is not admitted (and evicts nothing); returns whether it was kept. */
export function rememberStill(key: string, still: Still): boolean {
  const old = stills.get(key);
  if (old) { stills.delete(key); keptBytes -= stillBytes(old); }
  if (stillBytes(still) > stillBudget) return false;
  stills.set(key, still); keptBytes += stillBytes(still);
  for (const [oldest, each] of stills) { if (keptBytes <= stillBudget) break; stills.delete(oldest); keptBytes -= stillBytes(each); }
  return true;
}
/** The kept stills' count, bytes and budget (specs). */
export const keptStills = (): { count: number; bytes: number; budget: number } => ({ count: stills.size, bytes: keptBytes, budget: stillBudget });

// Repeated here to keep the encoder worker independent of the streaming renderer and its DOM imports.
if (typeof window !== 'undefined') window.addEventListener('pandacode:memory-shed', () => {
  const displayed = new Set<string>();
  for (const layer of document.querySelectorAll<HTMLElement>('.thread-sky')) {
    const match = layer.style?.backgroundImage?.match(/^url\((["']?)(data:[^"')]+)\1\)$/);
    if (match) displayed.add(match[2]);
  }
  for (const [key, still] of stills) if (!displayed.has(still.url)) {
    stills.delete(key); keptBytes -= stillBytes(still);
  }
});

/** Creates the context on first use, or rebuilds it after a restore (the same `gl`, with every object it held gone). Null
 * when WebGL is unavailable or the context is lost right now. */
export function context(canvas: HTMLCanvasElement): Context | null {
  const gl = canvas.getContext('webgl', { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: 'low-power', preserveDrawingBuffer: false });
  if (!gl || gl.isContextLost()) return null;
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0); gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  return { gl, timer: gl.getExtension('EXT_disjoint_timer_query') as TimerExt | null, lose: gl.getExtension('WEBGL_lose_context') as LoseExt | null,
    parallel: !!gl.getExtension('KHR_parallel_shader_compile'), lost: false, programs: new Map(), pending: new Map() };
}
/** Releases the context's GPU memory: the drawing buffer first (a zero-size canvas, which also clears the frame it held),
 * then the context itself where the driver offers `WEBGL_lose_context`. Without it the context stays, with no backing
 * store, and the next paint sizes it again. Returns whether the context is now lost (a restore is needed). */
export function release(ctx: Context, canvas: HTMLCanvasElement): boolean {
  canvas.width = 0; canvas.height = 0;
  if (!ctx.lose || ctx.lost) return ctx.lost;
  ctx.lost = true; ctx.programs.clear(); ctx.pending.clear();
  ctx.lose.loseContext();
  return true;
}
type EncodeRequest = { id: number; pixels: Uint8ClampedArray<ArrayBuffer>; width: number; height: number; quality: number };
type EncodeReply = { id: number; url: string; error?: string };
type EncodeJob = { bytes: number; frameBytes: number; onAbort?: () => void; capture?: { request?: EncodeRequest; wanted: () => boolean; done: (url: string) => void } };
type WorkerJob = { job: EncodeJob; timer: ReturnType<typeof setTimeout>; emergency?: EncodeRequest };
// Charge four RGBA frames because the retained readback, transferred worker pixels, offscreen
// canvas and browser snapshot may overlap. This is admission accounting, not a browser RSS cap.
const MAX_ENCODES = 4, RGBA_FRAMES_PER_ENCODE = 4, MAX_ENCODE_BYTES = 4 * LIVE_LONG * LIVE_SHORT * 4;
/** How long a worker encode may take before the worker is given up on (`setEncodeTimeout`: preview specs shorten it). */
const ENCODE_TIMEOUT_MS = 5000;
let encoder: Worker | null | undefined, encodeId = 0, encodeTimeoutMs = ENCODE_TIMEOUT_MS;
let activeCount = 0, activeBytes = 0, retireTimer: ReturnType<typeof setTimeout> | undefined;
/** An idle encoder worker is a whole JS VM (heap, JIT, thread) kept for nothing: it ends this long after its last
 * reservation settles, and the next still starts a fresh one (`encoderWorker`). */
const RETIRE_WORKER_MS = 1500;
/** Set once the page starts to unload. A reload's `visibilitychange` still settles a still, and WebKit refuses a worker
 * started by a document that is unloading (reported as an uncaught "access control checks" error, with no error event),
 * so those last encodes stay on this thread. A page restored from the back/forward cache starts workers again. */
let unloading = false;
if (typeof addEventListener === 'function') {
  addEventListener('beforeunload', () => { unloading = true; });
  addEventListener('pageshow', () => { unloading = false; });
}
function scheduleRetire(): void {
  if (retireTimer !== undefined) clearTimeout(retireTimer);
  retireTimer = setTimeout(() => {
    retireTimer = undefined;
    if (activeCount || encodes.size || !encoder) return;
    encoder.terminate(); encoder = undefined;
  }, RETIRE_WORKER_MS);
}
export function setEncodeTimeout(ms: number | null): void { encodeTimeoutMs = ms ?? ENCODE_TIMEOUT_MS; }
const encodes = new Map<number, WorkerJob>();
const fallback = new Set<EncodeJob>();
let fallbackScheduled = false, stalledSnapshots = 0, workerTimedOut = false, triedWorkerRecovery = false;
const capacityWaiters = new Set<() => void>();
const failed = (error: unknown): string => { console.warn('Sky still:', error); return ''; };

function cappedSize(width: number, height: number): { width: number; height: number } {
  return bufferSize(width, height, 1, 512, 512);
}

function encodePlan(width: number, height: number) {
  const fullBytes = width * height * 4 * RGBA_FRAMES_PER_ENCODE;
  const useWorker = (!!encoder || encoder === undefined && !unloading) && (!stalledSnapshots || activeBytes + fullBytes <= MAX_ENCODE_BYTES);
  const size = useWorker ? { width, height } : cappedSize(width, height);
  const frameBytes = size.width * size.height * 4;
  const bytes = useWorker ? fullBytes : frameBytes * 3;
  return { ...size, bytes, frameBytes, useWorker };
}

function hasEncodeCapacity(width: number, height: number): boolean {
  return activeCount < MAX_ENCODES && activeBytes + encodePlan(width, height).bytes <= MAX_ENCODE_BYTES;
}

/** One notification when a reservation of this size could fit. The caller rechecks its current capture and reserves
 * synchronously on retry. Abort removes the waiter even when the encoder never sends a reply. */
export function onEncodeCapacity(width: number, height: number, signal: AbortSignal, retry: () => void): void {
  const remove = (): void => { capacityWaiters.delete(check); signal.removeEventListener('abort', remove); };
  const check = (): void => {
    if (!hasEncodeCapacity(width, height)) return;
    remove();
    retry();
  };
  if (signal.aborted) return;
  capacityWaiters.add(check);
  signal.addEventListener('abort', remove, { once: true });
}

/** Reserve before shader preparation or context restoration, so waiters cannot race for the same opening.
 * Abort releases unused preparation space. Once readback begins, the encoder owns the reservation. */
export function reserveEncode(width: number, height: number, signal: AbortSignal):
  ((quality: number, draw: (width: number, height: number) => WebGLRenderingContext | null,
    wanted: () => boolean, onCover?: (image: ImageData) => void) => Promise<string>) | undefined {
  if (signal.aborted) return undefined;
  encoderWorker();
  if (!hasEncodeCapacity(width, height)) return undefined;
  const plan = encodePlan(width, height);
  const job: EncodeJob = { bytes: plan.bytes, frameBytes: plan.frameBytes };
  activeCount++;
  activeBytes += job.bytes;
  const abort = (): void => releaseEncode(job);
  signal.addEventListener('abort', abort, { once: true });
  return (quality, draw, wanted, onCover) => {
    if (signal.aborted) return Promise.resolve('');
    signal.removeEventListener('abort', abort);
    const worker = plan.useWorker ? encoder : null;
    if (plan.useWorker && !worker) {
      // The worker can fail while this reservation waits on shader compilation or context restore.
      const size = cappedSize(width, height);
      job.frameBytes = size.width * size.height * 4;
      resizeCharge(job, job.frameBytes * 3);
      return encodeFrame(job, size.width, size.height, quality, draw, wanted, signal, null, onCover);
    }
    return encodeFrame(job, plan.width, plan.height, quality, draw, wanted, signal, worker, onCover);
  };
}

/** Draw and read back in the same task, before presentation clears WebGL's buffer. */
function encodeFrame(job: EncodeJob, width: number, height: number, quality: number,
  draw: (width: number, height: number) => WebGLRenderingContext | null,
  wanted: () => boolean, signal: AbortSignal, worker: Worker | null | undefined, onCover?: (image: ImageData) => void): Promise<string> {
  const result = waitForCapture(job, wanted, signal);
  try {
    const gl = draw(width, height);
    if (!gl || !job.capture || gl.isContextLost() || !wanted()) {
      releaseEncode(job);
      finishCapture(job, '');
      return result;
    }
    const pixels = new Uint8ClampedArray(width * height * 4);
    gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    if (!job.capture || gl.isContextLost()) {
      releaseEncode(job);
      finishCapture(job, '');
      return result;
    }
    const request = { id: ++encodeId, pixels, width, height, quality };
    if (onCover) {
      try { onCover(sampleCaptureCover(request)); }
      catch (error) { failed(error); }
    }
    job.capture.request = request;
    if (worker) postEncode(worker, request, job);
    else enqueueFallback(job);
  } catch (error) {
    releaseEncode(job);
    finishCapture(job, failed(error));
  }
  return result;
}

/** Prepare a small, top-down cover from the encoder's readback without another GPU read or full-size copy. */
function sampleCaptureCover({ pixels, width, height }: EncodeRequest): ImageData {
  const { width: w, height: h } = bufferSize(width, height, 1, 256, 256);
  const image = new ImageData(w, h);
  const source = new Uint32Array(pixels.buffer, pixels.byteOffset, width * height);
  const target = new Uint32Array(image.data.buffer);
  for (let y = 0; y < h; y++) {
    const row = (height - 1 - Math.floor((y + 0.5) * height / h)) * width;
    for (let x = 0; x < w; x++) target[y * w + x] = source[row + Math.floor((x + 0.5) * width / w)];
  }
  return image;
}

function waitForCapture(job: EncodeJob, wanted: () => boolean, signal?: AbortSignal): Promise<string> {
  return new Promise<string>(resolve => {
    const abort = (): void => {
      finishCapture(job, '');
      if (fallback.delete(job)) releaseEncode(job);
      else job.onAbort?.();
    };
    job.capture = { wanted, done: url => { signal?.removeEventListener('abort', abort); resolve(url); } };
    signal?.addEventListener('abort', abort, { once: true });
    if (signal?.aborted) abort();
  });
}

/** Drop the original pixels and settle immediately on abort. The reservation stays with the underlying encode. */
function finishCapture(job: EncodeJob, url: string): void {
  const capture = job.capture;
  job.capture = undefined;
  capture?.done(url && capture.wanted() ? url : '');
}

function releaseEncode(job: EncodeJob): void {
  activeCount--;
  resizeCharge(job, 0);
  if (activeCount === 0 && encoder) scheduleRetire();
}

function resizeCharge(job: EncodeJob, bytes: number): void {
  activeBytes += bytes - job.bytes;
  job.bytes = bytes;
  notifyEncodeCapacity();
}

function notifyEncodeCapacity(): void {
  if (capacityWaiters.size) queueMicrotask(() => {
    for (const check of [...capacityWaiters]) if (capacityWaiters.has(check)) check();
  });
}

function postEncode(worker: Worker, { id, pixels, width, height, quality }: EncodeRequest, job: EncodeJob, emergency?: EncodeRequest): boolean {
  const timer = setTimeout(() => {
    workerTimedOut = true;
    failed('encoder timed out');
    stopEncoder();
  }, encodeTimeoutMs);
  encodes.set(id, { job, timer, emergency });
  try {
    // Retain the original on the first attempt. A retry already has a separate capped source.
    const buffer = emergency ? pixels.buffer : pixels.buffer.slice(0);
    worker.postMessage({ id, width, height, quality, pixels: buffer }, [buffer]);
    job.onAbort = () => {
      const waiting = encodes.get(id);
      if (!waiting) return;
      const reclaimable = waiting.emergency?.pixels.byteLength ?? job.frameBytes;
      waiting.emergency = undefined;
      resizeCharge(job, job.bytes - reclaimable);
    };
    return true;
  } catch (error) {
    failed(error);
    // A refused retry has not transferred the full readback. Leave it available for legacy recovery.
    if (emergency) { encodes.delete(id); clearTimeout(timer); }
    stopEncoder();
    return false;
  }
}

function enqueueFallback(job: EncodeJob): void {
  if (job.capture?.request && job.capture.wanted()) {
    fallback.add(job);
    scheduleFallback();
  } else {
    releaseEncode(job);
    finishCapture(job, '');
  }
}

/** WebKit can encode synchronously inside toBlob. Run at most one fallback at a time, starting each in its own task. */
function scheduleFallback(): void {
  if (fallbackScheduled || !fallback.size) return;
  fallbackScheduled = true;
  setTimeout(() => {
    const job = fallback.values().next().value;
    if (!job) { fallbackScheduled = false; return; }
    fallback.delete(job);
    let request = job.capture?.request;
    if (job.capture) job.capture.request = undefined;
    const wanted = (): boolean => job.capture?.wanted() ?? false;
    const preserveFull = !stalledSnapshots && request && workerTimedOut && !triedWorkerRecovery &&
      job.bytes === job.frameBytes * RGBA_FRAMES_PER_ENCODE;
    let capped: EncodeRequest | undefined;
    let filter: Generator<void, EncodeRequest> | undefined;
    let snapshotBytes = 0, detached = false, settled = false, deadline = 0, workTimer = 0;

    const snapshotDone = (): void => {
      if (!snapshotBytes) return;
      snapshotBytes = 0;
      if (detached) {
        stalledSnapshots--;
        releaseEncode(job);
      }
    };
    const finish = (url: string, retry?: EncodeJob): void => {
      if (settled) return;
      settled = true;
      window.clearTimeout(deadline);
      window.clearTimeout(workTimer);
      filter = undefined;
      request = capped = undefined;
      job.onAbort = undefined;
      if (snapshotBytes) {
        detached = true;
        stalledSnapshots++;
        resizeCharge(job, snapshotBytes);
      } else releaseEncode(job);
      if (retry) job.onAbort = () => { finishCapture(retry, ''); retry.onAbort?.(); };
      else finishCapture(job, url);
      fallbackScheduled = false;
      scheduleFallback();
    };
    job.onAbort = () => finish('');
    const recover = (): string => capped && wanted() ? encodeRecoveryJpeg(capped) : '';
    const startEncode = (): void => {
      if (!capped || !wanted()) { finish(''); return; }
      if (!preserveFull) {
        request = undefined;
        resizeCharge(job, capped.pixels.byteLength * 3);
      }
      if (stalledSnapshots) { finish(recover()); return; }
      snapshotBytes = capped.pixels.byteLength;
      deadline = window.setTimeout(() => {
        failed('main-thread encoder timed out');
        const retryBytes = job.frameBytes * 3 + (capped?.pixels.byteLength ?? 0);
        if (request && capped && wanted() && !triedWorkerRecovery && activeCount < MAX_ENCODES &&
            activeBytes - job.bytes + snapshotBytes + retryBytes <= MAX_ENCODE_BYTES) {
          triedWorkerRecovery = true;
          encoder = undefined;
          const worker = encoderWorker();
          if (worker) {
            const retry: EncodeJob = {
              bytes: retryBytes, frameBytes: job.frameBytes,
              capture: { wanted, done: url => { job.onAbort = undefined; finishCapture(job, url); } },
            };
            if (postEncode(worker, request, retry, capped)) {
              activeBytes += retryBytes;
              activeCount++;
              finish('', retry);
              return;
            }
          }
        }
        finish(recover());
      }, encodeTimeoutMs);
      try {
        const pending = fallbackBlob(capped, snapshotDone);
        void readJpeg(pending, () => !settled && wanted()).then(
          url => { if (!settled) finish(url || recover()); },
          error => { if (!settled) { failed(error); finish(recover()); } },
        );
      } catch (error) {
        failed(error);
        snapshotDone();
        finish(recover());
      }
    };
    const resumeFilter = (): void => {
      if (!filter || !wanted()) { finish(''); return; }
      try {
        const step = filter.next();
        if (!step.done) { workTimer = window.setTimeout(resumeFilter, 0); return; }
        filter = undefined;
        capped = step.value;
        workTimer = window.setTimeout(startEncode, 0);
      } catch (error) { finish(failed(error)); }
    };
    if (!request || !wanted()) { finish(''); return; }
    filter = capFrame(request, !!preserveFull);
    workTimer = window.setTimeout(resumeFilter, 0);
  }, 0);
}

/** The encoder worker, started on first use; null where it cannot run, or after it failed (main-thread encodes then). */
function encoderWorker(): Worker | null {
  if (retireTimer !== undefined) { clearTimeout(retireTimer); retireTimer = undefined; }
  if (encoder !== undefined) return encoder;
  if (unloading) return null;
  try {
    encoder = typeof OffscreenCanvas === 'function' && typeof Worker === 'function' ? new Worker(new URL('./gl.ts', import.meta.url), { type: 'module' }) : null;
  } catch (error) { failed(error); encoder = null; }
  const worker = encoder;
  worker?.addEventListener('message', (event: MessageEvent<EncodeReply>) => {
    if (encoder !== worker) return;
    const { id, url, error } = event.data ?? {}, waiting = encodes.get(id);
    if (!waiting) return;
    // The worker could not encode (no OffscreenCanvas 2D there): this and every later still encode here.
    if (!url) { failed(error ?? 'no worker JPEG'); stopEncoder(); return; }
    encodes.delete(id);
    clearTimeout(waiting.timer);
    releaseEncode(waiting.job);
    finishCapture(waiting.job, typeof url === 'string' ? url : '');
  });
  worker?.addEventListener('error', event => {
    if (encoder !== worker) return;
    event.preventDefault();
    failed(event.message);
    stopEncoder();
  });
  return encoder;
}

/** Ends the worker and encodes on the main thread whatever it still held and its caller still wants. */
function stopEncoder(): void {
  encoder?.terminate(); encoder = null;
  const left = [...encodes.values()];
  encodes.clear();
  for (const { job, timer, emergency } of left) {
    clearTimeout(timer);
    if (emergency) {
      const url = job.capture?.wanted() ? encodeRecoveryJpeg(emergency) : '';
      releaseEncode(job);
      finishCapture(job, url);
    } else enqueueFallback(job);
  }
}
/** Flip WebGL readback in place without another RGBA copy. */
function flipFrame({ pixels, width, height }: EncodeRequest): void {
  const row = width * 4, scratch = new Uint8ClampedArray(row);
  for (let top = 0, bottom = (height - 1) * row; top < bottom; top += row, bottom -= row) {
    scratch.set(pixels.subarray(top, top + row));
    pixels.copyWithin(top, bottom, bottom + row);
    pixels.set(scratch, bottom);
  }
}

function fallbackCanvas(image: ImageData): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  canvas.width = image.width; canvas.height = image.height;
  canvas.getContext('2d')!.putImageData(image, 0, 0);
  return canvas;
}

/** Keep WebKit canvas copies capped and yield between rows before filtering monopolizes a task. */
function* capFrame(request: EncodeRequest, preserveFull: boolean): Generator<void, EncodeRequest> {
  const { pixels, width, height } = request;
  const { width: w, height: h } = cappedSize(width, height);
  const resized = w !== width || h !== height;
  const small = resized ? new Uint8ClampedArray(w * h * 4) : preserveFull ? pixels.slice() : pixels;
  if (resized) {
    // Average every source pixel covered by each output pixel. Measure overlap in integer units
    // (w per source column, h per source row), so thin features contribute even between sample centers.
    const area = width * height;
    let sliceStart = performance.now();
    for (let y = 0; y < h; y++) {
      const top = y * height, bottom = top + height;
      for (let x = 0; x < w; x++) {
        const left = x * width, right = left + width;
        let red = 0, green = 0, blue = 0, alpha = 0;
        for (let sy = Math.floor(top / h); sy * h < bottom; sy++) {
          const rowWeight = Math.min(bottom, (sy + 1) * h) - Math.max(top, sy * h);
          for (let sx = Math.floor(left / w); sx * w < right; sx++) {
            const weight = rowWeight * (Math.min(right, (sx + 1) * w) - Math.max(left, sx * w));
            const source = (sy * width + sx) * 4;
            red += pixels[source] * weight;
            green += pixels[source + 1] * weight;
            blue += pixels[source + 2] * weight;
            alpha += pixels[source + 3] * weight;
          }
        }
        const target = (y * w + x) * 4;
        small[target] = red / area;
        small[target + 1] = green / area;
        small[target + 2] = blue / area;
        small[target + 3] = alpha / area;
      }
      if (y + 1 < h && performance.now() - sliceStart >= 4) {
        yield;
        sliceStart = performance.now();
      }
    }
  }
  const capped = { ...request, pixels: small, width: w, height: h };
  flipFrame(capped);
  return capped;
}

function encodeRecoveryJpeg({ pixels, width, height, quality }: EncodeRequest): string {
  try {
    const canvas = fallbackCanvas(new ImageData(pixels, width, height));
    try { return canvas.toDataURL('image/jpeg', quality); }
    finally { canvas.width = 0; canvas.height = 0; }
  } catch (error) { return failed(error); }
}

function fallbackBlob({ pixels, width, height, quality }: EncodeRequest, snapshotDone: () => void): Promise<Blob | null> {
  const canvas = fallbackCanvas(new ImageData(pixels, width, height));
  try {
    return new Promise<Blob | null>((done, reject) => {
      try { canvas.toBlob(blob => { snapshotDone(); done(blob); }, 'image/jpeg', quality); }
      catch (error) { snapshotDone(); reject(error); }
    });
  }
  finally { canvas.width = 0; canvas.height = 0; }
}

async function workerJpeg(request: EncodeRequest): Promise<string> {
  const { pixels, width, height, quality } = request;
  const canvas = new OffscreenCanvas(width, height), g = canvas.getContext('2d');
  if (!g) throw new Error('no OffscreenCanvas 2D');
  flipFrame(request);
  g.putImageData(new ImageData(pixels, width, height), 0, 0);
  const blob = canvas.convertToBlob({ type: 'image/jpeg', quality });
  canvas.width = 0; canvas.height = 0;
  return readJpeg(blob, () => true);
}

async function readJpeg(pending: Promise<Blob | null>, wanted: () => boolean): Promise<string> {
  const blob = await pending;
  if (!wanted()) return '';
  if (!blob) throw new Error('no blob');
  const url = await new Promise<string>((done, fail) => {
    const reader = new FileReader();
    reader.onload = () => done(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => fail(reader.error);
    reader.readAsDataURL(blob);
  });
  return url.startsWith('data:image/') ? url : '';
}
/** The worker side (this module loaded by `encoderWorker`): one encode per message, answered with its data URL. */
if (typeof document === 'undefined' && 'WorkerGlobalScope' in globalThis) {
  const reply = (answer: EncodeReply): void => (self as unknown as { postMessage(answer: EncodeReply): void }).postMessage(answer);
  self.onmessage = (event: MessageEvent<Omit<EncodeRequest, 'pixels'> & { pixels: ArrayBuffer }>) => {
    const { id, pixels } = event.data;
    workerJpeg({ ...event.data, pixels: new Uint8ClampedArray(pixels) }).then(url => reply({ id, url }), error => reply({ id, url: '', error: String(error) }));
  };
}
/** Copies a canvas (the WebGL frame just drawn, within the same task) to a 2D canvas, sized to match: the outgoing frame
 * of a live crossfade. */
export function copyFrame(from: HTMLCanvasElement, to: HTMLCanvasElement): boolean {
  if (!from.width || !from.height) return false;
  const g = to.getContext('2d', { alpha: false });
  if (!g) return false;
  if (to.width !== from.width || to.height !== from.height) { to.width = from.width; to.height = from.height; }
  g.drawImage(from, 0, 0);
  return true;
}
/** Hands a scene's shaders to the driver and starts the link without waiting for either; `programFor` collects the
 * result (at once, or a frame later when it is not asked to wait). Does nothing when the program is cached or pending. */
export function startProgram(ctx: Context, scene: SceneShader): void {
  if (ctx.lost || ctx.programs.has(scene.id) || ctx.pending.has(scene.id)) return;
  const { gl } = ctx, program = gl.createProgram(), shaders: WebGLShader[] = [];
  for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, PRELUDE + scene.fragment]] as const) {
    const s = gl.createShader(type);
    if (!s || !program) { ctx.programs.set(scene.id, null); return; }
    gl.shaderSource(s, source); gl.compileShader(s); gl.attachShader(program, s); shaders.push(s);
  }
  gl.bindAttribLocation(program!, 0, 'p'); gl.linkProgram(program!);
  ctx.pending.set(scene.id, { program: program!, shaders, polled: false });
}
/** A scene's program, compiled on first use and cached (null when it fails to compile: the CSS
 * fallback shows). With `wait` false it returns undefined while the driver is still compiling: with
 * KHR_parallel_shader_compile until the driver says it is done, without it on the first ask (the compile was only just
 * handed over), so the status query that would block comes a frame later, once the driver has most likely finished. */
export function programFor(ctx: Context, scene: SceneShader, wait = true): Program | null | undefined {
  if (ctx.lost) return null;
  const cached = ctx.programs.get(scene.id);
  if (cached !== undefined) return cached;
  startProgram(ctx, scene);
  const pending = ctx.pending.get(scene.id);
  if (!pending) return ctx.programs.get(scene.id);
  const { gl } = ctx;
  if (!wait && ctx.parallel && !gl.getProgramParameter(pending.program, COMPLETION_STATUS)) return undefined;
  if (!wait && !ctx.parallel && !pending.polled) { pending.polled = true; return undefined; }
  ctx.pending.delete(scene.id);
  let result: Program | null = null;
  if (gl.getProgramParameter(pending.program, gl.LINK_STATUS))
    result = { program: pending.program, locations: Object.fromEntries(UNIFORMS.map(name => [name, gl.getUniformLocation(pending.program, name)])) };
  else for (const s of pending.shaders) if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) console.warn(`Scene ${scene.id}:`, gl.getShaderInfoLog(s));
  for (const s of pending.shaders) { gl.detachShader(pending.program, s); gl.deleteShader(s); }
  if (!result) gl.deleteProgram(pending.program);
  ctx.programs.set(scene.id, result);
  return result;
}
