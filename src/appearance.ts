import { call, nativeDesktop, webMode } from './bridge';
import { isMac } from './platform';
import { SOLID_SURFACES_CHANGE, solidSurfacesEnabled } from './solid-surfaces';

/** `solidSurfaces` is the Settings choice alone, which the app keeps so the next launch starts solid (#556). */
type AppearancePreferences = { reducedTransparency: boolean; increasedContrast: boolean; darkMode: boolean; solidSurfaces: boolean; translucent?: boolean };
type NativeAppearance = { platform: 'macos' | 'other'; material: 'liquidGlass' | 'vibrancy' | 'solid'; windowGlass?: boolean };
type ConfigureAppearance = (preferences: AppearancePreferences) => Promise<NativeAppearance>;

/** Opt-in translucent window (Liquid Glass, or vibrancy before macOS 26). The default is a solid window: a
 *  full-window glass makes WindowServer blur and filter the whole window on every composite, and AppKit's
 *  synchronous WindowServer calls wait for it, which delays drawing (a new thread, typing). The key holds 'on' or
 *  'off' once decided; absent means undecided (see `migrateWindowGlass`). */
export const WINDOW_GLASS_KEY = 'pandacode.windowGlass';
export const WINDOW_GLASS_EVENT = 'pandacode-window-glass-change';
/** Evidence of a prior install: the provider list main.ts saves on every launch once the harnesses are known
 *  (`keepProviderCatalog`). It is written only from main.ts functions, never at module load, so read here, before
 *  main.ts runs, it can only come from an earlier launch. */
export const PRIOR_INSTALL_KEY = 'pandacode.providerCatalog';
/** Evidence that the earlier install was worked in: the project main.ts remembers whenever one is opened
 *  (`activateProject`, every version since the first). A launch that never opened a project leaves it absent or empty. */
export const PRIOR_PROJECT_KEY = 'pandacode.project';

/** Versions before the switch always drew the glass, so an install that was worked in under one (it opened a
 *  project) keeps the look its user knows. Anything else starts solid, the default: a fresh install, and an earlier
 *  install that only launched (a catalog and no project), whose user never worked in the glass window. Decided once
 *  and stored, so later launches (which do find the catalog and a project) never re-decide. */
export function migrateWindowGlass(storage: Pick<Storage, 'getItem' | 'setItem'> = localStorage): void {
  try {
    if (storage.getItem(WINDOW_GLASS_KEY) !== null) return;
    const workedIn = storage.getItem(PRIOR_INSTALL_KEY) !== null && Boolean(storage.getItem(PRIOR_PROJECT_KEY));
    storage.setItem(WINDOW_GLASS_KEY, workedIn ? 'on' : 'off');
  } catch (error) {
    console.warn('Could not save the window material preference.', error);
  }
}
// Native macOS waits for Rust's seeded decision (`seed_window_glass_default`), which the first
// `configure_window_appearance` reply returns; the browser preview decides here.
if (!(nativeDesktop && isMac)) migrateWindowGlass();

function windowGlassStored(): 'on' | 'off' | null {
  try {
    const stored = localStorage.getItem(WINDOW_GLASS_KEY);
    return stored === 'on' || stored === 'off' ? stored : null;
  } catch { return null; }
}

/** True when the user turned the translucent window on (Settings → Appearance → Window glass). */
export function windowGlassOn(): boolean {
  try { return localStorage.getItem(WINDOW_GLASS_KEY) === 'on'; } catch { return false; }
}

/** Turns the translucent window on or off and applies it to the window now. 'off' is stored, not removed, so the
 *  choice is never mistaken for an undecided install. */
export function setWindowGlass(on: boolean): void {
  try {
    localStorage.setItem(WINDOW_GLASS_KEY, on ? 'on' : 'off');
  } catch (error) {
    console.warn('Could not save the window material preference.', error);
  }
  window.dispatchEvent(new Event(WINDOW_GLASS_EVENT));
}

let nativeAppearanceFailed = false;
/** True when the last native window appearance call failed, so a relaunch may not bring glass. */
export const windowAppearanceFailed = (): boolean => nativeAppearanceFailed;
/** Fired when `windowAppearanceFailed()` or `windowAppearancePending()` flips: a failure on an already-solid window changes no attribute. */
export const APPEARANCE_CHANGE_EVENT = 'pandacode:appearance-change';
let nativeAppearancePending = false;
/** True while a native window appearance call is in flight, so `nativeMaterial` has not settled yet. */
export const windowAppearancePending = (): boolean => nativeAppearancePending;
function setNativeAppearancePending(pending: boolean): void {
  if (nativeAppearancePending === pending) return;
  nativeAppearancePending = pending;
  window.dispatchEvent(new CustomEvent(APPEARANCE_CHANGE_EVENT));
}
function setNativeAppearanceFailed(failed: boolean): void {
  if (nativeAppearanceFailed === failed) return;
  nativeAppearanceFailed = failed;
  window.dispatchEvent(new CustomEvent(APPEARANCE_CHANGE_EVENT));
}

/** One native material, refreshed only for preferences or window activation. */
export function initializeNativeAppearance(
  configure?: ConfigureAppearance,
): () => void {
  const root = document.documentElement;
  // Reserve native window controls before appearance IPC, including its solid fallback.
  root.dataset.nativePlatform = nativeDesktop && isMac ? 'macos' : 'other';
  // Browser tabs have no native window to configure: an opaque surface, no traffic-light gutter.
  // The preview still runs the sync so specs can drive it with an injected `configure`.
  if (webMode || (!nativeDesktop && !configure)) { root.dataset.nativeMaterial = 'solid'; return () => { delete root.dataset.nativeMaterial; delete root.dataset.nativePlatform; }; }
  const apply: ConfigureAppearance = configure ?? (preferences => call('configure_window_appearance', preferences));
  const transparency = matchMedia('(prefers-reduced-transparency: reduce)');
  const contrast = matchMedia('(prefers-contrast: more)');
  let disposed = false, busy = false, dirty = false, adopting = false, pendingMaterial = false;

  function preferences(): AppearancePreferences {
    const stored = windowGlassStored();
    return {
      reducedTransparency: transparency.matches || solidSurfacesEnabled(),
      increasedContrast: contrast.matches,
      darkMode: root.dataset.theme === 'dark',
      // A decided choice is always sent; undecided omits it so Rust keeps and returns its seeded marker.
      ...(stored === null ? {} : { translucent: stored === 'on' }),
      solidSurfaces: solidSurfacesEnabled(),
    };
  }
  async function synchronize(): Promise<void> {
    busy = true;
    try {
      // Coalesce changes while IPC is pending so an older native request cannot
      // restore glass after a newer request has made the interface opaque.
      while (!disposed && dirty) {
        dirty = false;
        // Only a material change hides the relaunch note; focus and theme refreshes leave it alone.
        if (pendingMaterial) { pendingMaterial = false; setNativeAppearancePending(true); }
        const requested = preferences();
        try {
          const result = await apply(requested);
          // Mirror Rust's first-launch decision, unless the user chose in Settings while the call was in flight.
          if (typeof result.windowGlass === 'boolean' && windowGlassStored() === null) {
            try {
              localStorage.setItem(WINDOW_GLASS_KEY, result.windowGlass ? 'on' : 'off');
              // Settings mirrors it now; this reply already applied it, so no second native call.
              adopting = true;
              try { window.dispatchEvent(new Event(WINDOW_GLASS_EVENT)); } finally { adopting = false; }
            } catch (error) { console.warn('Could not save the window material preference.', error); }
          }
          setNativeAppearanceFailed(false);
          if (disposed || dirty) continue;
          root.dataset.nativePlatform = result.platform;
          root.dataset.nativeMaterial = result.platform === 'macos'
            && !requested.reducedTransparency && !requested.increasedContrast
            ? result.material : 'solid';
        } catch (error) {
          setNativeAppearanceFailed(true);
          if (!disposed) root.dataset.nativeMaterial = 'solid';
          console.warn('Native window material unavailable; using an opaque surface.', error);
        }
      }
    } finally {
      busy = false;
      // After `nativeMaterial` settles, so listeners read the final material.
      setNativeAppearancePending(false);
    }
  }
  function refresh(materialChanging = true): void {
    if (disposed) return;
    dirty = true;
    if (materialChanging) pendingMaterial = true;
    if (transparency.matches || contrast.matches || solidSurfacesEnabled()) root.dataset.nativeMaterial = 'solid';
    if (!busy) void synchronize();
  }
  const refreshMaterial = (): void => refresh(true);
  const refreshStyle = (): void => refresh(false);
  const onWindowGlass = (): void => { if (!adopting) refresh(); };
  function dispose(): void {
    disposed = true;
    transparency.removeEventListener('change', refreshMaterial);
    contrast.removeEventListener('change', refreshMaterial);
    window.removeEventListener('focus', refreshStyle);
    window.removeEventListener('pandacode-theme-change', refreshStyle);
    window.removeEventListener(WINDOW_GLASS_EVENT, onWindowGlass);
    window.removeEventListener(SOLID_SURFACES_CHANGE, refreshMaterial);
    window.removeEventListener('pagehide', dispose);
    setNativeAppearancePending(false);
    delete root.dataset.nativeMaterial;
    delete root.dataset.nativePlatform;
  }

  transparency.addEventListener('change', refreshMaterial);
  contrast.addEventListener('change', refreshMaterial);
  window.addEventListener('focus', refreshStyle);
  window.addEventListener('pandacode-theme-change', refreshStyle);
  window.addEventListener(WINDOW_GLASS_EVENT, onWindowGlass);
  window.addEventListener(SOLID_SURFACES_CHANGE, refreshMaterial);
  window.addEventListener('pagehide', dispose, { once: true });
  refresh();
  return dispose;
}
