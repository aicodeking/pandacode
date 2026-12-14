/* The still sky (sky-window.ts): the graded CSS sky a scene shows before WebGL and wherever none draws, the Still sky
 * setting, the timing of the parked still (`settle`, sky-capture.ts), and the crowd that keeps a sky parked on it (`mountCrowd`). */
import { DARK_CEILING, lightFloor, type Rgb } from './sky-math';

/** Must stay in sync with `.thread-sky::after` in `src/sky-window.css` (`.42` white in light, `.62` black in dark). */
const LIGHT_VEIL = .42, DARK_VEIL = .62;

export const css = (c: Rgb): string => `rgb(${c.map(v => Math.round(v * 255)).join(' ')})`;
const clamp01 = (v: number): number => Math.min(1, Math.max(0, v));
const toLinear = (c: number): number => c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4;
const toSrgb = (y: number): number => y <= .0031308 ? y * 12.92 : 1.055 * (y ** (1 / 2.4)) - .055;
const linLum = (c: Rgb): number => .2126 * c[0] + .7152 * c[1] + .0722 * c[2];
const mixRgb = (a: Rgb, b: Rgb, t: number): Rgb => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];

/** Theme-grades one CSS fallback stop with the same hue-preserving luminance bounds as the WebGL shaders
 * (`gradeLight`/`gradeDark` in `src/scenes/types.ts`), then compensates for `.thread-sky::after`'s veil so the
 * composited CSS sky stays on `[lightFloor(night), 1]` / `[0, DARK_CEILING]` and clears WCAG AA 4.5:1 across every
 * scene, hour and theme. */
export function gradeFallbackStop(stop: Rgb, dark: boolean, night: number): Rgb {
  const col: Rgb = [toLinear(clamp01(stop[0])), toLinear(clamp01(stop[1])), toLinear(clamp01(stop[2]))];
  const Y = linLum(col);
  if (dark) {
    const k = 1.6;
    const t = Math.min(DARK_CEILING * (1 - Math.exp(-k * Y)) / (1 - Math.exp(-k)), DARK_CEILING);
    let out: Rgb = Y > 1e-6 ? [col[0] * (t / Y), col[1] * (t / Y), col[2] * (t / Y)] : [t, t, t];
    const y2 = linLum(out);
    if (y2 > DARK_CEILING) out = [out[0] * (DARK_CEILING / y2), out[1] * (DARK_CEILING / y2), out[2] * (DARK_CEILING / y2)];
    return out.map(v => clamp01(toSrgb(clamp01(v)) / (1 - DARK_VEIL))) as unknown as Rgb;
  }
  const floor = lightFloor(night), t = Math.hypot(Y, floor);
  let kept: Rgb = Y > 1e-5 ? [col[0] * (t / Y), col[1] * (t / Y), col[2] * (t / Y)] : [t, t, t];
  const mx = Math.max(kept[0], kept[1], kept[2]);
  if (mx > 1) {
    kept = [kept[0] / mx, kept[1] / mx, kept[2] / mx];
    const y2 = linLum(kept);
    kept = mixRgb(kept, [1, 1, 1], clamp01((t - y2) / (1 - y2)));
  }
  const whiteMix = mixRgb(col, [1, 1, 1], clamp01((t - Y) / (1 - Y)));
  let out = mixRgb(kept, whiteMix, (.35 + .4 * clamp01((t - Y) / t)) * .5);
  const yo = linLum(out);
  if (yo < floor) out = mixRgb(out, [1, 1, 1], (floor - yo) / (1 - yo));
  return out.map(v => clamp01((toSrgb(clamp01(v)) - LIGHT_VEIL) / (1 - LIGHT_VEIL))) as unknown as Rgb;
}

/** Parking (`settle`): this long past the last activity the sky parks; the parked or static still is refreshed every
 * CLOCK_MS while it shows (the clock's colours move slowly), and a resize repaints it once it has rested RESIZE_SETTLE_MS. */
export const PARK_AFTER_MS = 2500, CLOCK_MS = 15 * 60_000, RESIZE_SETTLE_MS = 250;
/** A kept still (`cachedStill`) stands in for the frame a live sky would park on when their `drift` is within this (about
 * five seconds of the resting pace): the swap is not visible on a soft, stretched still. A sky with no live frame adopts a
 * kept still whatever its drift, and takes that drift and time on, so its next wake carries on from what the still shows. */
export const STILL_DRIFT = .05;
/** A capture whose scene program is still compiling polls it this often. */
export const COMPILE_POLL_MS = 100;
/** Crowded (`crowded`): with this many agents streaming at once the sky stays parked on its still (their transcripts relay
 * out on every chunk, and a live sky would add its GPU memory and frames to theirs). A live loop checks at most every
 * CROWD_CHECK_MS. Without `SkyOptions.streams` the count is the sidebar's running indicators (STREAMING). */
export const CROWD_STREAMS = 2, CROWD_CHECK_MS = 500;
export const STREAMING = '#navigation .task-indicator.running';
/** The startup gate (`armGate`): WebGL waits BOOT_DEFER_MS past html[data-ready] and then an idle slot (at most
 * BOOT_IDLE_MS), or BOOT_MAX_MS past mount if the ready mark never comes. */
export const BOOT_DEFER_MS = 1200, BOOT_IDLE_MS = 1000, BOOT_MAX_MS = 6000;
export const STILL_DECODE_TIMEOUT_MS = 3000;
export const CAPTURE_HOLD_MS = 5000;
const STILL_SKY_KEY = 'pandacode.sky.still';
export const STILL_SKY_EVENT = 'pandacode:still-sky';

export function stillSkyEnabled(): boolean {
  return localStorage.getItem(STILL_SKY_KEY) === '1';
}
export function setStillSkyEnabled(still: boolean): void {
  if (still) localStorage.setItem(STILL_SKY_KEY, '1');
  else localStorage.removeItem(STILL_SKY_KEY);
  window.dispatchEvent(new CustomEvent(STILL_SKY_EVENT));
}

/** What the crowd check needs from its sky (sky-window.ts). */
export interface CrowdHost {
  /** `SkyOptions.streams`: how many agents stream right now. */
  streams?(): number;
  running(): boolean;
  /** The crowd thinned while the sidebar was watched (`watch`). */
  thinned(): void;
}

/** Two or more agents streaming (CROWD_STREAMS): `SkyOptions.streams`, else the sidebar's running indicators, at least
 * this pane's own run. One selector query; a live loop asks at most every CROWD_CHECK_MS (`crowdedNow`). */
export function mountCrowd(host: CrowdHost) {
  // The last answer and its time, whether the sidebar is watched for the crowd to thin, and `__sky.forceStreams` (preview).
  let seen = false, at = -Infinity, watching = false, force: number | null = null;
  function crowded(): boolean {
    const count = force ?? host.streams?.() ?? Math.max(document.querySelectorAll(STREAMING).length, host.running() ? 1 : 0);
    seen = count >= CROWD_STREAMS; at = performance.now();
    return seen;
  }
  const crowdedNow = (now: number): boolean => now - at < CROWD_CHECK_MS ? seen : crowded();
  /** Watch the sidebar only while crowded, then wake for a deferred still refresh or animation. */
  const observer = new MutationObserver(() => recheck());
  function watch(): void {
    if (watching || host.streams) return;
    const nav = document.getElementById('navigation');
    if (!nav) return;
    watching = true;
    observer.observe(nav, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
  }
  function recheck(): void {
    if (crowded()) return;
    observer.disconnect(); watching = false;
    host.thinned();
  }
  return {
    crowded, crowdedNow, watch,
    get seen() { return seen; },
    setForce(count: number | null): void { force = count; if (!crowded()) recheck(); },
    disconnect: (): void => observer.disconnect(),
  };
}
