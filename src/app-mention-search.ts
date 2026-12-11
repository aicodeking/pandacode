import { call, subscribe } from './bridge';
import { launchComputerStatus, setAppsAvailable } from './app-mentions';
import type { MentionEntry } from './file-mentions';

type Status = { supported?: boolean; enabled?: boolean; accessibility?: boolean };
let listening = false;
/** The last status read. `off`: computer use is off (or unsupported), so only `computer-changed` can turn it on.
 *  `noAccess`: on, but Accessibility is missing. `changes` counts `computer-changed` events, so a cached app list can
 *  tell it is stale. */
const status = { off: false, supported: false, noAccess: false, changes: 0, available: false };

async function readStatus(pending = call<Status>('computer_status', {})): Promise<boolean> {
  const read = await pending;
  status.off = !read?.supported || !read.enabled;
  status.supported = Boolean(read?.supported);
  status.noAccess = Boolean(read?.supported && read.enabled && !read.accessibility);
  status.available = Boolean(read?.supported && read.enabled && read.accessibility);
  setAppsAvailable(status.available);
  return status.available;
}

function listen(): void {
  if (listening) return;
  listening = true;
  // Settings changed (enabled, permissions): re-read the status only; apps wait for the next `@`.
  void (subscribe as (name: string, callback: () => void) => Promise<unknown>)('computer-changed', () => { status.changes++; void readStatus().catch(() => {}); })
    .catch(() => { listening = false; });
}

/** app-mentions.ts's first `appsAvailable()`: keep the answer current, and read it once (a failed read is retried there). */
export function watchStatus(): Promise<boolean> {
  listen();
  return readStatus(launchComputerStatus<Status>());
}

/** Running Mac apps offered behind `@` while host computer use is on and Accessibility is granted (docs/computer-use.md).
 *  Choosing one inserts plain `@AppName` text, which tells the agent which app the pandacode_computer_* tools should drive. */
type App = { name: string; bundleId: string };
const TTL = 5000, LIMIT = 6;
/** `on`: apps may be offered. Off (supported but turned off) still lists the running apps, only to offer the hint. */
type Loaded = { apps: App[]; on: boolean; hint?: string };
/** Cleared by `computer-changed` (a new `status.changes`). */
let cached: { at: number; changes: number; apps: Promise<Loaded> } | undefined;
/** The muted row offered when computer use is off and the query starts a running app's name; it opens this page. */
export const TURN_ON_HINT = 'Turn on computer use in Settings → Tools → Computer use to let agents use apps';
/** The same row when computer use is on but Accessibility isn't granted: the page opens with Permissions near its top. */
export const GRANT_HINT = 'Grant Accessibility in Settings → Tools → Computer use to let agents use apps';
export const COMPUTER_SETTINGS_PAGE = 'computer';

/** Status, then the app list when apps can be offered, or when computer use is off or lacks Accessibility (for the
 *  hint; native lists running apps either way). */
async function load(): Promise<Loaded> {
  const on = await readStatus();
  const { off, supported, noAccess } = status;
  const hint = on ? undefined : off && supported ? TURN_ON_HINT : noAccess ? GRANT_HINT : undefined;
  if (!on && !hint) return { apps: [], on };
  const apps = await call<App[]>('computer_apps', {});
  return { on, hint, apps: Array.isArray(apps) ? apps.filter(app => typeof app?.name === 'string' && app.name && typeof app.bundleId === 'string') : [] };
}

/** Read only when the `@` picker asks, at most once per TTL. */
function runningApps(): Promise<Loaded> {
  listen();
  // Off is kept until `computer-changed` (which clears `cached`). Missing Accessibility is never reused: granting it in
  // System Settings sends no `computer-changed`, so each picker search re-reads the (cheap) status until apps can be offered.
  if (cached && cached.changes === status.changes && status.off) return cached.apps;
  if (!cached || cached.changes !== status.changes || !status.available || Date.now() - cached.at >= TTL) cached = { at: Date.now(), changes: status.changes, apps: load().catch(() => ({ apps: [], on: false })) };
  return cached.apps;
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

/** Labels: "Apps" over the apps, and "Files" (or "More files") over the files that follow them. A listbox holds only
 *  options, so the label is hidden from AT and each option of its run names it with aria-describedby instead. */
export function labelGroups(list: HTMLElement, files: readonly MentionEntry[], rows: ReadonlyMap<string, HTMLElement>): void {
  for (const row of rows.values()) row.removeAttribute('aria-describedby');
  const label = (text: string, from: number, to: number) => {
    const group = document.createElement('div'); group.className = 'file-mention-group'; group.setAttribute('aria-hidden', 'true');
    group.id = `${list.id}-group-${from}`; group.textContent = text;
    list.insertBefore(group, rows.get(files[from].path)!);
    for (const file of files.slice(from, to)) rows.get(file.path)!.setAttribute('aria-describedby', group.id);
  };
  const firstApp = files.findIndex(file => file.app);
  if (firstApp < 0) return;
  const after = files.findIndex((file, index) => index > firstApp && !file.app);
  if (after >= 0) label(firstApp ? 'More files' : 'Files', after, files.length);
  label('Apps', firstApp, after >= 0 ? after : files.length);
}
