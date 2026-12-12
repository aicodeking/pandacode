/** Whether `@` would offer running Mac apps (host computer use on, Accessibility granted; docs/computer-use.md). Kept
 *  tiny because the composer reads it at startup: the status reads and the search are in app-mention-search.ts, loaded
 *  on first use. */
import { call, webMode } from './bridge';
import { isMac } from './platform';

/** Fired on window when `appsAvailable()` flips, so the composer hint can follow. */
export const APPS_AVAILABLE_EVENT = 'pandacode-computer-apps';
/** Computer use runs on the macOS desktop only; a web-access tab's host never answers `computer_status`. */
export const computerUseHost = !webMode && isMac;
let available = false, started = false, on = false;

/** Whether the computer-use switch is on (Accessibility aside): computer-busy.ts sets it from its launch and
 *  `computer-changed` status reads. Cheap enough for every composer render. */
export const computerUseOn = (): boolean => on || available;
export function setComputerUseOn(next: boolean): void { on = next; }

/** Each status read's answer (app-mention-search.ts). */
export function setAppsAvailable(next: boolean): void {
  if (next === available) return;
  available = next;
  window.dispatchEvent(new Event(APPS_AVAILABLE_EVENT));
}

/** Last known answer to "would `@` offer apps?". False until main.ts calls `startAppsAvailable()` after first paint;
 *  then kept current by `computer-changed` and by opening the picker. Cheap enough for every composer render. */
export function appsAvailable(): boolean {
  return available;
}

/** One status read after first paint (shared with the prompt installers), then `computer-changed` keeps it current. */
export function startAppsAvailable(): void {
  if (started || !computerUseHost) return;
  started = true;
  // A refusal is kept: `computer-changed` and opening the picker re-read the status.
  void import('./app-mention-search').then(module => module.watchStatus()).catch(() => {});
}

let gates: Promise<unknown>[] = [];
let launchRead: Promise<unknown> | undefined;
/** The launch's one `computer_status` read, shared by the approval, handoff and busy installers and the `@` hint. Each
 *  caller passes its event subscriptions; the read starts once every caller registered in the same task has subscribed,
 *  so each can replay what it held on top of the snapshot. */
export function launchComputerStatus<T>(listening: Promise<unknown> = Promise.resolve()): Promise<T> {
  gates.push(listening);
  launchRead ??= Promise.resolve().then(() => { const all = gates; gates = []; return Promise.all(all); })
    .then(() => call<T>('computer_status', {}));
  return launchRead as Promise<T>;
}
/** The next `launchComputerStatus` makes a fresh read: for installers that load after the launch read answered. */
export function resetLaunchComputerStatus(): void { launchRead = undefined; gates = []; }
