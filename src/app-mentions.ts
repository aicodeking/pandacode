/** Whether `@` would offer running Mac apps (host computer use on, Accessibility granted; docs/computer-use.md). Kept
 *  tiny because the composer reads it at startup: the status reads and the search are in app-mention-search.ts, loaded
 *  on first use. */
/** Fired on window when `appsAvailable()` flips, so the composer hint can follow. */
export const APPS_AVAILABLE_EVENT = 'pandacode-computer-apps';
let available = false, started = false;

/** Each status read's answer (app-mention-search.ts). */
export function setAppsAvailable(next: boolean): void {
  if (next === available) return;
  available = next;
  window.dispatchEvent(new Event(APPS_AVAILABLE_EVENT));
}

/** Last known answer to "would `@` offer apps?": one status read at first use, then kept current by `computer-changed`
 *  and by opening the picker. Cheap enough for every composer render. */
export function appsAvailable(): boolean {
  if (!started) {
    started = true;
    // A refusal (web mode: computer_status is desktop-only) is kept: `computer-changed` and opening the picker re-read
    // the status, so a render never retries it.
    void import('./app-mention-search').then(module => module.watchStatus()).catch(() => {});
  }
  return available;
}
