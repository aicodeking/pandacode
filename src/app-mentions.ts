import { call, subscribe } from './bridge';
import type { MentionEntry } from './file-mentions';

/** Running Mac apps offered behind `@` while host computer use is on and Accessibility is granted (docs/computer-use.md).
 *  Choosing one inserts plain `@AppName` text, which tells the agent which app the pandacode_computer_* tools should drive. */
type App = { name: string; bundleId: string };
type Status = { supported?: boolean; enabled?: boolean; accessibility?: boolean };
const TTL = 5000, LIMIT = 6;
/** Fired on window when `appsAvailable()` flips, so the composer hint can follow. */
export const APPS_AVAILABLE_EVENT = 'pandacode-computer-apps';
/** `on`: apps may be offered. Off (supported but turned off) still lists the running apps, only to offer the hint. */
type Loaded = { apps: App[]; on: boolean; hint?: string };
let cached: { at: number; apps: Promise<Loaded> } | undefined;
/** The muted row offered when computer use is off and the query starts a running app's name; it opens this page. */
export const TURN_ON_HINT = 'Turn on computer use in Settings → Tools → Computer use to let agents use apps';
/** The same row when computer use is on but Accessibility isn't granted: the page opens with Permissions near its top. */
export const GRANT_HINT = 'Grant Accessibility in Settings → Tools → Computer use to let agents use apps';
export const COMPUTER_SETTINGS_PAGE = 'computer';
let available = false, listening = false, statusRead = false;
/** The last status said computer use is off (or unsupported): only `computer-changed` can turn it on, so `@` skips the read. */
let off = false, supported = false;
/** On, but Accessibility is missing: apps are read only to offer `GRANT_HINT`. */
let noAccess = false;

function setAvailable(next: boolean): void {
  if (next === available) return;
  available = next;
  window.dispatchEvent(new Event(APPS_AVAILABLE_EVENT));
}

async function readStatus(): Promise<boolean> {
  const status = await call<Status>('computer_status', {});
  off = !status?.supported || !status.enabled;
  supported = Boolean(status?.supported);
  noAccess = Boolean(status?.supported && status.enabled && !status.accessibility);
  setAvailable(Boolean(status?.supported && status.enabled && status.accessibility));
  return available;
}

/** Status, then the app list when apps can be offered, or when computer use is off or lacks Accessibility (for the
 *  hint; native lists running apps either way). */
async function load(): Promise<Loaded> {
  const on = await readStatus();
  const hint = on ? undefined : off && supported ? TURN_ON_HINT : noAccess ? GRANT_HINT : undefined;
  if (!on && !hint) return { apps: [], on };
  const apps = await call<App[]>('computer_apps', {});
  return { on, hint, apps: Array.isArray(apps) ? apps.filter(app => typeof app?.name === 'string' && app.name && typeof app.bundleId === 'string') : [] };
}

function listen(): void {
  if (listening) return;
  listening = true;
  // Settings changed (enabled, permissions): re-read the status only; apps wait for the next `@`.
  void (subscribe as (name: string, callback: () => void) => Promise<unknown>)('computer-changed', () => { cached = undefined; void readStatus().catch(() => {}); })
    .catch(() => { listening = false; });
}

/** Read only when the `@` picker asks, at most once per TTL. */
function runningApps(): Promise<Loaded> {
  listen();
  // Off is kept until `computer-changed` (which clears `cached`). Missing Accessibility is never reused: granting it in
  // System Settings sends no `computer-changed`, so each picker search re-reads the (cheap) status until apps can be offered.
  if (cached && off) return cached.apps;
  if (!cached || !available || Date.now() - cached.at >= TTL) cached = { at: Date.now(), apps: load().catch(() => ({ apps: [], on: false })) };
  return cached.apps;
}

/** Last known answer to "would `@` offer apps?": one status read at first use, then kept current by `computer-changed`
 *  and by opening the picker. Cheap enough for every composer render. */
export function appsAvailable(): boolean {
  listen();
  if (!statusRead) { statusRead = true; void readStatus().catch(() => { statusRead = false; }); }
  return available;
}

/** Name prefix ranks first, then any word prefix ("code" finds "Visual Studio Code"). */
function rank(name: string, query: string): number {
  const lower = name.toLowerCase();
  if (lower.startsWith(query)) return 0;
  return lower.split(/[\s.\-_]+/).some(word => word.startsWith(query)) ? 1 : -1;
}

/** Matching apps, and whether they should lead the list: a query of two or more characters that starts an app's name.
 *  With computer use off no app is offered; `hint` is set when such a query starts a running app's name. */
export async function appMentions(query: string): Promise<{ apps: MentionEntry[]; lead: boolean; hint?: MentionEntry }> {
  const needle = query.trim().toLowerCase();
  const { apps: running, on, hint } = await runningApps();
  if (!on) {
    const matches = Boolean(hint) && needle.length >= 2 && running.some(app => rank(app.name, needle) === 0);
    return { apps: [], lead: false, hint: matches ? { path: 'hint:computer-use', name: hint!, isDir: false, detail: 'Opens Settings', icon: 'monitor', settings: COMPUTER_SETTINGS_PAGE } : undefined };
  }
  const ranked = running
    .map(app => ({ app, score: rank(app.name, needle) }))
    .filter(({ score }) => score >= 0)
    .sort((a, b) => a.score - b.score || a.app.name.localeCompare(b.app.name))
    .slice(0, LIMIT);
  return {
    lead: needle.length >= 2 && ranked[0]?.score === 0,
    apps: ranked.map(({ app }) => ({ path: `app:${app.bundleId}`, name: app.name, isDir: false, mention: `@${app.name}`, detail: 'Running app', icon: 'monitor', app: true })),
  };
}
