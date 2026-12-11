/* The parked still (sky-window.ts `settle`): capturing the last frame as a JPEG for the layer's background, adopting a
 * kept one, showing and dropping it, giving WebGL back (`releaseGl`) and recovering it after a release or a real loss
 * (`restored`, `lost`). It shares the sky's state through `StillHost`, which mountSky backs with its own variables.
 * Parking (`settle`): PARK_AFTER_MS after the last run, wind, churn or pointer activity the sky paints one last frame at
 * STILL_RATIO per CSS pixel at any DPR (`fullBuffer`, scenes/gl.ts: ~1 MB decoded for a typical pane), reads it back and encodes it on a worker (scenes/gl.ts `encodeFrame`) as a
 * JPEG data URL for the layer's own
 * `background-image` (`captureStill`; the CSP allows `data:` images, never `blob:`), stretched over the pane.
 * On decode it shares the still across skies (scenes/gl.ts `cachedStill`, keyed by scene, theme, buffer size and clock
 * bucket, within a byte budget). A reduced recovery JPEG stays local to the sky. A parked resize stretches the still
 * until a live frame is available again. Its buffer is independent of DPR.
 * A matching still can be reused without a new paint (`STILL_DRIFT`). A still for the current scene and theme covers a
 * replacement after readback, so WebGL can be released before decoding. Once a still shows, both canvases are hidden
 * at zero size (`release` in scenes/gl.ts: a zero-size backing store
 * and `WEBGL_lose_context`), with no rAF, timeout or interval left but one clock refresh every CLOCK_MS
 * (`data-sky-state="parked"`). A parked sky is a plain background: no canvas, so no compositing layer under the pane and
 * nothing above it (header, transcript, composer, rail, dock) promoted to a layer of its own for overlapping one. Paused
 * (hidden, blurred, covered, off screen) starts the same process immediately. Reduced motion and Still sky use the
 * graded CSS or a cached still. The pointer over the sky or a thread switch wakes an animated sky on the same canvas,
 * the scene's program compiles without blocking (`programFor` with `wait` false), and the still stays up until the live
 * canvas has drawn. While parked, a theme, size or clock change can use the graded CSS or a compatible still. It stays
 * parked while two or more agents stream
 * (`crowded`: a thread switch adopts a cached still or keeps the outgoing still until the crowd thins) and while the
 * reader types or scrolls (`readerHeld`: the wake waits for the hold to lift). Nothing touches WebGL before the first
 * real activity opens the gate (`wake`, after html[data-ready]); until then the scene's graded CSS sky shows. */
import { minutesOf } from './sky-math';
import type { SceneMeta } from './scenes';
import { bufferSize, cachedStill, context, onEncodeCapacity, rememberStill, release, reserveEncode, STILL_QUALITY, STILL_RATIO,
  type Context, type Program, type Still } from './scenes/gl';
import { CAPTURE_HOLD_MS, CLOCK_MS, STILL_DECODE_TIMEOUT_MS, STILL_DRIFT } from './sky-still';

/** What the still needs from its sky: mountSky's state (read and written in place) and its loop. */
export interface StillHost {
  readonly canvas: HTMLCanvasElement;
  readonly layer: HTMLElement;
  /** The outgoing frame of a live crossfade (`holdFadeBlend`). */
  readonly fade: HTMLCanvasElement;
  readonly options: { fixedMinutes?: number | null };
  ctx: Context | null | undefined;
  bound: Program | undefined;
  query: WebGLQuery | null;
  queryMeta: { width: number; height: number; scale: number } | null;
  lossSeen: boolean;
  realLoss: boolean;
  generations: number;
  wantContext: boolean;
  drift: number;
  time: number;
  stillShown: boolean;
  stillKey: string;
  fadeFromStill: boolean;
  crowdRefreshPending: boolean;
  readonly scene: SceneMeta;
  readonly fading: Animation | null;
  readonly parked: boolean;
  readonly booted: boolean;
  readonly shown: boolean;
  readonly disposed: boolean;
  readonly paneWidth: number;
  readonly paneHeight: number;
  active(): boolean;
  looping(): boolean;
  wantsLive(): boolean;
  syncFallback(): void;
  paint(count?: boolean, show?: boolean, size?: { width: number; height: number }): boolean;
  cancelFade(keepFrame?: boolean): void;
  schedule(): void;
  hideFade(): void;
  /** The fade canvas now holds a blend of the current scene (`heldScene`, `heldBlend`). */
  holdBlend(): void;
  /** Reduced motion or Still sky. */
  readonly still: boolean;
  /** Ends a reader hold at once (`holdUntil`). */
  endHold(): void;
  settle(state: 'parked' | 'static', themeChanged?: boolean): void;
}

export function mountStill(h: StillHost) {
  // The still itself (`applyStill`): the data URL and theme on the layer's background, the capture whose encode or decode
  // is pending (`pendingCapture`, its key: a newer capture, a live frame, a scene or theme change or hiding bumps the
  // token and drops it, `cancelCapture`).
  let stillUrl = '', stillToken = 0, captures = 0, stillHits = 0, pendingCapture = '', pendingToken = 0;
  let captureAbort: AbortController | undefined;
  let captureCoverPixels: ImageData | undefined;
  let captureCover: HTMLCanvasElement | undefined;
  let frameRetention = 0;
  let waitingForEncode = false, stillScene: SceneMeta | undefined;
  let stillTheme: string | null = null;
  let stillImage: HTMLImageElement | undefined;
  /** What the still shows, and its key in the shared stills (`cachedStill`): a still with another key is stale (a scene,
   * theme, pane size or clock change) and is painted again. The still buffer size (`fullBuffer`) carries the pane's
   * geometry; the display's DPR is not part of it, so a DPR change keeps the still. */
  /** A still's buffer (STILL_RATIO per CSS pixel at any DPR, scenes/gl.ts), and part of its key. */
  const fullBuffer = (): [number, number] => {
    if (h.paneWidth <= 0 || h.paneHeight <= 0) return [0, 0];
    const { width, height } = bufferSize(h.paneWidth, h.paneHeight, STILL_RATIO);
    return [width, height];
  };
  const currentStillTheme = (): string => document.documentElement.dataset.theme ?? '';
  const currentStillKey = (): string => [h.scene.id, currentStillTheme(), fullBuffer().join('x'),
    h.options.fixedMinutes ?? Math.floor(minutesOf(new Date()) * 60_000 / CLOCK_MS)].join();
  /** Shows a ready cached still and takes on its scene clock. If a live frame is showing, the cached drift must be within
   * STILL_DRIFT of it. Theme changes skip that check. Returns whether the still was reused. */
  function adoptStill(key: string, hasFrame: boolean, immediate: boolean): boolean {
    const kept = cachedStill(key);
    if (!kept || (!immediate && hasFrame && Math.abs(kept.drift - h.drift) > STILL_DRIFT)) return false;
    h.drift = kept.drift; h.time = kept.time; stillHits++;
    cancelCapture();
    applyStill(kept, key);
    return true;
  }
  /** Drops a capture in flight: it never lands. */
  function cancelCapture(): void {
    clearFrameRetention();
    stillToken++; pendingCapture = ''; pendingToken = 0;
    waitingForEncode = false;
    clearCaptureCover();
    captureAbort?.abort();
    captureAbort = undefined;
  }
  function clearFrameRetention(): void {
    window.clearTimeout(frameRetention); frameRetention = 0;
  }
  /** A capture ended (landed, failed, or was no longer wanted): its pending state goes, unless a newer capture owns it.
   * Every end clears it, or a repark would find the key still in flight and never capture again. */
  function endCapture(token: number): void {
    if (pendingToken !== token) return;
    pendingCapture = ''; pendingToken = 0; captureAbort = undefined; waitingForEncode = false;
    clearCaptureCover();
  }
  /** A still for the current scene and theme can cover a resize or clock refresh while its replacement lands. */
  const hasStillCover = (): boolean => h.stillShown && stillScene === h.scene && stillTheme === currentStillTheme();

  /** Capture only an already-drawn WebGL scene. Without a live frame, reuse a compatible still or show CSS. */
  function captureStill(themeChanged = false, holdDeadline = performance.now() + CAPTURE_HOLD_MS): void {
    const key = currentStillKey();
    if (pendingCapture === key) return;
    cancelCapture();
    const live = h.ctx;
    const hasFrame = !themeChanged && !h.still && live && !live.lost && !h.canvas.hidden &&
      h.canvas.width > 0 && !!h.bound && live.programs.get(h.scene.id) === h.bound;
    if (adoptStill(key, !!hasFrame, themeChanged)) return;
    if (!hasFrame) {
      // The outgoing still also covers an explicit scene switch deferred by a crowd.
      if (!hasStillCover() && !h.fadeFromStill) dropStill();
      releaseGl();
      return;
    }
    h.fadeFromStill = false;
    const [width, height] = fullBuffer();
    const token = stillToken;
    const remaining = holdDeadline - performance.now();
    if (!width || !height || remaining <= 0) { failCapture(token); return; }
    const signal = beginCapture(key, token);
    const wanted = (): boolean => current(token, key);
    const expire = (): void => {
      cancelCapture();
      failCapture(token);
    };
    waitingForEncode = true;
    frameRetention = window.setTimeout(() => {
      if (waitingForEncode) expire(); else releaseGl();
    }, remaining);
    const encode = reserveEncode(width, height, signal);
    if (!encode) {
      if (hasStillCover()) { cancelCapture(); releaseGl(); return; }
      onEncodeCapacity(width, height, signal, () => {
        const retry = wanted();
        endCapture(token);
        if (retry) captureStill(themeChanged, holdDeadline);
      });
      return;
    }
    waitingForEncode = false;
    const frame = { width, height, drift: h.drift, time: h.time };
    const keepCover = hasStillCover() ? undefined : (image: ImageData) => { captureCoverPixels = image; };
    const result = encode(STILL_QUALITY, (width, height) => {
      if (!h.paint(false, false, { width, height }) || performance.now() >= holdDeadline) return null;
      captures++;
      return live.gl;
    }, wanted, keepCover);
    if (hasStillCover() || performance.now() >= holdDeadline) releaseGl();
    void result.then(url => {
      if (!wanted()) { endCapture(token); return; }
      if (url) { showStill({ url, ...frame }, key, token, signal); return; }
      failCapture(token);
    });
  }
  function beginCapture(key: string, token: number): AbortSignal {
    captureAbort = new AbortController();
    pendingCapture = key; pendingToken = token;
    return captureAbort.signal;
  }
  /** A capture can land while the sky rests, provided its scene, theme, size and clock still match. */
  const current = (token: number, key: string): boolean =>
    token === stillToken && !h.disposed && h.shown && (h.parked || !h.active()) && key === currentStillKey();

  /** Bound decode separately from the outgoing frame, so a valid result can land after WebGL is released. */
  function showStill(captured: Still, key: string, token: number, signal: AbortSignal): void {
    const image = new Image();
    const deadline = window.setTimeout(() => finish(false), STILL_DECODE_TIMEOUT_MS);
    let settled = false;
    const abort = (): void => finish(false);
    function finish(decoded: boolean): void {
      if (settled) return;
      settled = true;
      window.clearTimeout(deadline);
      signal.removeEventListener('abort', abort);
      const wanted = !signal.aborted && current(token, key);
      if (!decoded || !wanted) {
        image.removeAttribute('src');
        if (wanted) failCapture(token); else endCapture(token);
        return;
      }
      endCapture(token);
      if (image.naturalWidth === captured.width && image.naturalHeight === captured.height) rememberStill(key, captured);
      applyStill(captured, key, image);
    }
    signal.addEventListener('abort', abort, { once: true });
    image.src = captured.url;
    void image.decode().then(() => finish(true), () => finish(false));
  }
  function failCapture(token: number): void {
    endCapture(token);
    if (!hasStillCover()) dropStill();
    if (!h.looping()) releaseGl();
  }
  /** The CSS background owns the applied still. Only an active fade keeps the decoded image for `holdFadeBlend`. */
  function applyStill(captured: Still, key: string, image?: HTMLImageElement): void {
    const { url } = captured;
    if (url !== stillUrl) { stillUrl = url; h.layer.style.backgroundImage = `url("${url}")`; }
    if (image || url !== stillImage?.src) stillImage = h.fading ? image : undefined;
    if (stillImage && h.fading) {
      const held = stillImage;
      const drop = (): void => { if (stillImage === held) stillImage = undefined; };
      void h.fading.finished.then(drop, drop);
    }
    stillScene = h.scene; stillTheme = currentStillTheme(); h.stillKey = key;
    h.stillShown = true; h.fadeFromStill = false;
    h.layer.setAttribute('data-gl', '');
    if (!h.fading) h.hideFade();
    if (!h.looping()) releaseGl();
  }
  /** The still image comes off the layer (the CSS sky is its background again). */
  function clearStill(): void {
    if (!stillUrl) return;
    stillUrl = ''; stillScene = undefined; stillTheme = null; stillImage = undefined;
    h.layer.style.removeProperty('background-image');
  }
  /** Gives the context's GPU memory back (scenes/gl.ts `release`) and hides the live canvas; a still keeps showing its
   * last frame. */
  function releaseGl(): void {
    // A capacity wait keeps its original deadline.
    if (!waitingForEncode) clearFrameRetention();
    h.wantContext = false;
    h.canvas.hidden = true;
    // A context the browser lost keeps its canvas size: zero it too, so nothing is left to composite.
    if (h.ctx?.lost && h.canvas.width) { h.canvas.width = 0; h.canvas.height = 0; }
    if (h.ctx && !h.ctx.lost) {
      if (h.query && h.ctx.timer) h.ctx.timer.deleteQueryEXT(h.query);
      h.query = null; h.queryMeta = null; h.bound = undefined; h.lossSeen = false;
      release(h.ctx, h.canvas);
    }
    // Creating the 2D context can be slow on its first use. Give WebGL back before doing it.
    if (showCaptureCover()) { h.layer.setAttribute('data-gl', ''); return; }
    clearCaptureCover();
    if (!h.stillShown && !h.fading) h.layer.removeAttribute('data-gl');
  }
  function showCaptureCover(): boolean {
    if ((!captureCover && !captureCoverPixels) || hasStillCover() || !current(pendingToken, pendingCapture)) return false;
    if (captureCover) return true;
    const image = captureCoverPixels;
    if (!image) return false;
    captureCoverPixels = undefined;
    const cover = document.createElement('canvas');
    try {
      cover.width = image.width; cover.height = image.height;
      cover.setAttribute('data-capture-cover', '');
      const g = cover.getContext('2d', { alpha: false });
      if (!g) return false;
      g.putImageData(image, 0, 0);
      h.layer.append(cover);
      captureCover = cover;
      return true;
    } catch {
      return false;
    } finally {
      if (!captureCover) { cover.width = 0; cover.height = 0; }
    }
  }
  function clearCaptureCover(): void {
    captureCoverPixels = undefined;
    if (!captureCover) return;
    captureCover.remove();
    captureCover.width = 0; captureCover.height = 0;
    captureCover = undefined;
    if (!h.stillShown && !h.fading && h.canvas.hidden) h.layer.removeAttribute('data-gl');
  }
  /** The still is wrong for what shows now (another scene, WebGL gone): the CSS fallback shows until the next paint. */
  function dropStill(): void {
    h.stillKey = ''; h.fadeFromStill = false;
    if (!h.fading) clearStill();
    if (!h.stillShown) return;
    h.stillShown = false;
    if (!h.fading) h.hideFade();
    if (!h.ctx || h.ctx.lost || !h.canvas.width || h.canvas.hidden) h.layer.removeAttribute('data-gl');
  }
  /** Only a live sky rebuilds its GL state after the browser restores the context. */
  function restored(): void {
    if (h.disposed) return;
    h.lossSeen = false; h.realLoss = false;
    h.wantContext = false;
    if (!h.wantsLive()) {
      // Relinquish the restored context through its existing handle, without getContext or rebuilding buffers.
      const live = h.ctx;
      if (live && !live.gl.isContextLost()) {
        live.lost = false;
        live.lose ??= live.gl.getExtension('WEBGL_lose_context');
      }
      releaseGl();
      // A browser without the extension still needs its buffers rebuilt at the next explicit wake.
      if (live && !live.lost) h.ctx = undefined;
      return;
    }
    h.ctx = context(h.canvas); h.bound = undefined; h.query = null; h.queryMeta = null;
    if (h.ctx) h.generations++;
    h.schedule();
  }
  function lost(event: Event): void {
    event.preventDefault();
    h.lossSeen = true;
    // A real loss (the GPU reset, or the engine reclaiming a context — the canvas may be parked at zero size, or holding
    // the frame a capture in flight already snapshotted): the context is lost until the browser restores it (`restored`;
    // asking for it with `restoreContext` would be refused). A still on screen stays; otherwise the graded CSS fallback
    // takes over immediately, and a snapshotted JPEG can replace it once decoded.
    if (h.ctx && !h.ctx.lost) {
      h.ctx.lost = true; h.ctx.programs.clear(); h.ctx.pending.clear(); h.realLoss = true;
      h.bound = undefined; h.query = null; h.queryMeta = null;
      h.cancelFade();
      if (!h.stillShown && !pendingCapture) dropStill();
      releaseGl();
      return;
    }
    if (h.wantContext && h.wantsLive()) h.ctx?.lose?.restoreContext();
    else h.wantContext = false;
  }

  /** Hold the blend the reader sees while the next shader loads. The fade canvas sits above the live canvas, so its
   * fading-out opacity is the complement of the live frame's contribution. */
  function holdFadeBlend(): boolean {
    if (!h.fading) return false;
    const fromStill = h.fade.hidden;
    const opacity = fromStill ? parseFloat(getComputedStyle(h.canvas).opacity) : 1 - parseFloat(getComputedStyle(h.fade).opacity);
    const alpha = Math.min(1, Math.max(0, opacity));
    const image = fromStill ? stillImage : undefined;
    if (fromStill && !image?.naturalWidth) return false;
    const blend = h.fade.getContext('2d', { alpha: false });
    // The WebGL drawing buffer can be empty after presentation. Redraw the current scene without changing its clock.
    if (!blend || (alpha > .01 && !h.paint(false, false))) return false;
    if (image) {
      h.fade.width = alpha > .01 ? h.canvas.width : image.naturalWidth;
      h.fade.height = alpha > .01 ? h.canvas.height : image.naturalHeight;
      blend.drawImage(image, 0, 0, h.fade.width, h.fade.height);
    }
    if (alpha > .01) {
      blend.globalAlpha = alpha;
      blend.drawImage(h.canvas, 0, 0, h.fade.width, h.fade.height);
      blend.globalAlpha = 1;
    }
    h.cancelFade(true);
    h.holdBlend();
    h.fade.hidden = false;
    return true;
  }

  /** The theme changed: a pending capture can outlive the theme, even if the user switches back before it decodes. */
  function themeChanged(): void {
    cancelCapture();
    if (!h.shown) return;
    // Keep the ink readable even during a reader hold or a live/parked crossfade. On a cache miss or pending
    // shader, the CSS grade takes over in this same mutation delivery while the new frame loads.
    h.cancelFade();
    h.endHold();
    h.canvas.hidden = true;
    if (stillUrl && stillTheme !== currentStillTheme()) dropStill();
    if (!h.stillShown) h.layer.removeAttribute('data-gl');
    h.syncFallback();
    if (!h.active()) {
      if (adoptStill(currentStillKey(), false, true)) h.crowdRefreshPending = false;
      releaseGl();
    } else if (h.parked && !h.stillShown) h.settle(h.still ? 'static' : 'parked', true);
    else if (h.looping()) h.paint();
  }
  return {
    fullBuffer, currentStillTheme, currentStillKey, adoptStill, cancelCapture, clearFrameRetention, captureStill, clearStill, releaseGl, dropStill, restored, lost, holdFadeBlend, themeChanged,
    /** A live frame has drawn over the still: a capture or decode still landing for it is stale. */
    invalidate(): void {
      stillToken++;
      // A parked image is not retained between switches; reacquire it only for the live fade about to start.
      if (!h.fadeFromStill || !stillUrl) return;
      const image = new Image();
      image.src = stillUrl; stillImage = image;
      queueMicrotask(() => {
        const drop = (): void => { if (stillImage === image) stillImage = undefined; };
        if (h.fading) void h.fading.finished.then(drop, drop); else drop();
      });
    },
    get stillUrl() { return stillUrl; }, get stillTheme() { return stillTheme; }, get stillImage() { return stillImage; },
    get pendingCapture() { return pendingCapture; }, get waitingForEncode() { return waitingForEncode; },
    get captures() { return captures; }, get stillHits() { return stillHits; },
  };
}
export type Stills = ReturnType<typeof mountStill>;
