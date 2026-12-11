import { call, subscribe } from './bridge';

/** Whether `@` would offer running Mac apps (host computer use on, Accessibility granted; docs/computer-use.md). Kept
 *  small because the composer reads it at startup; the search itself is in app-mention-search.ts, loaded on first `@`. */
type Status = { supported?: boolean; enabled?: boolean; accessibility?: boolean };
/** Fired on window when `appsAvailable()` flips, so the composer hint can follow. */
export const APPS_AVAILABLE_EVENT = 'pandacode-computer-apps';
let available = false, listening = false, statusRead = false;
/** The last status read. `off`: computer use is off (or unsupported), so only `computer-changed` can turn it on.
 *  `noAccess`: on, but Accessibility is missing. `changes` counts `computer-changed` events, so a cached app list can
 *  tell it is stale. */
export const status = { off: false, supported: false, noAccess: false, changes: 0, available: false };

function setAvailable(next: boolean): void {
  if (next === available) return;
  available = next;
  status.available = next;
  window.dispatchEvent(new Event(APPS_AVAILABLE_EVENT));
}

export async function readStatus(): Promise<boolean> {
  const read = await call<Status>('computer_status', {});
  status.off = !read?.supported || !read.enabled;
  status.supported = Boolean(read?.supported);
  status.noAccess = Boolean(read?.supported && read.enabled && !read.accessibility);
  setAvailable(Boolean(read?.supported && read.enabled && read.accessibility));
  return available;
}

export function listen(): void {
  if (listening) return;
  listening = true;
  // Settings changed (enabled, permissions): re-read the status only; apps wait for the next `@`.
  void (subscribe as (name: string, callback: () => void) => Promise<unknown>)('computer-changed', () => { status.changes++; void readStatus().catch(() => {}); })
    .catch(() => { listening = false; });
}

/** Last known answer to "would `@` offer apps?": one status read at first use, then kept current by `computer-changed`
 *  and by opening the picker. Cheap enough for every composer render. */
export function appsAvailable(): boolean {
  listen();
  if (!statusRead) { statusRead = true; void readStatus().catch(() => { statusRead = false; }); }
  return available;
}
