import './styles.css';
import './motion.css';
import './design-system.css';
import './ui-size.css';
import './theme';
import { call, preview } from './bridge';
import { isImeKey } from './dom';
import { errorText } from './error-text';
import { restorePalette } from './palette';
import { createMonitorPreferences, createMonitorUnload, createPinnedMonitor, paintMonitorFreshness, refreshMonitorHosts, trackMonitorFreshness, watchLocalMonitor, type LocalMonitorSnapshot } from './local-monitor-hud';

function refreshTheme(): void {
  const root = document.documentElement;
  try { root.dataset.theme = localStorage.getItem('pandacode.theme') === 'light' ? 'light' : 'dark'; }
  catch { root.dataset.theme = 'dark'; }
  restorePalette();
  document.querySelector('meta[name="theme-color"]')?.setAttribute('content', root.dataset.theme === 'light' ? '#ffffff' : '#151515');
}
refreshTheme();

function refreshInterfaceSize(): void {
  let scale = 1;
  try {
    const saved = Number(localStorage.getItem('pandacode.uiScale'));
    if (Number.isFinite(saved) && saved >= .8 && saved <= 1.6) scale = Math.round(saved * 10) / 10;
  } catch { /* Use the default when storage is unavailable. */ }
  // Keep the fixed-size window chrome and scale the text within it.
  document.documentElement.style.setProperty('--ui-scale', String(scale));
}
refreshInterfaceSize();

const events = new AbortController();
const { signal } = events;
window.addEventListener('storage', event => {
  if (event.key === null || event.key === 'pandacode.theme' || event.key === 'pandacode.palette') refreshTheme();
  if (event.key === null || event.key === 'pandacode.uiScale') refreshInterfaceSize();
}, { signal });

const root = document.querySelector<HTMLElement>('#local-monitor-root')!;
const widget = createPinnedMonitor(root);
let current: LocalMonitorSnapshot | null = null;
const prefs = createMonitorPreferences();
let revision = 0;
let changing = false;
let wasPinned = false;
const syncFreshness = trackMonitorFreshness(() => !root.hidden, () => {
  if (prefs.value.expanded) paintMonitorFreshness(root);
}, signal);

function draw(): void {
  if (signal.aborted) return;
  if (preview && wasPinned !== prefs.value.pinned) root.hidden = !prefs.value.pinned;
  wasPinned = prefs.value.pinned;
  widget.draw(current, prefs.value.expanded, unload);
  syncFreshness();
}
function accept(next: LocalMonitorSnapshot, takePreferences = true): void {
  if (signal.aborted || (current && next.updatedAtMs < current.updatedAtMs)) return;
  revision++;
  current = next;
  unload.reconcile(next.hosts);
  if (takePreferences && !changing) prefs.snapshot(next);
  draw();
}
async function readSnapshot(): Promise<void> {
  const requested = revision;
  const requestedPreferences = prefs.sequence;
  const next = await call<LocalMonitorSnapshot>('local_monitor_snapshot');
  if (requested === revision) accept(next, requestedPreferences === prefs.sequence);
}
const unload = createMonitorUnload(draw, readSnapshot, () => current);
function acceptPreferences(next: Partial<LocalMonitorSnapshot['preferences']>): void {
  if (!signal.aborted && prefs.update(next)) draw();
}

type MonitorEvent = { kind: 'snapshot'; snapshot: LocalMonitorSnapshot }
  | { kind: 'preferences'; preferences: LocalMonitorSnapshot['preferences'] };

async function subscribeNative(): Promise<void> {
  const { Channel } = await import('@tauri-apps/api/core');
  if (signal.aborted) return;
  const channel = new Channel<MonitorEvent>(event => {
    if (event.kind === 'snapshot') accept(event.snapshot);
    else acceptPreferences(event.preferences);
  });
  await call('local_monitor_subscribe', { onEvent: channel });
}

const cleanup = preview ? watchLocalMonitor(accept, acceptPreferences) : undefined;
if (!preview) void subscribeNative().catch(error => {
  if (!signal.aborted) widget.say(errorText(error, 'Could not subscribe to monitor telemetry.'));
});

async function savePreferences(command: 'local_monitor_set_expanded' | 'local_monitor_unpin', changes: Partial<LocalMonitorSnapshot['preferences']>): Promise<boolean> {
  if (changing) return false;
  changing = true;
  const requested = prefs.sequence;
  widget.say();
  try {
    const saved = await call<LocalMonitorSnapshot['preferences'] | null>(command, command === 'local_monitor_set_expanded' ? changes : undefined);
    if (signal.aborted) return false;
    prefs.update(saved ?? changes, requested);
    draw();
    return true;
  } catch (error) {
    widget.say(errorText(error, 'Could not update the monitor.'));
    return false;
  } finally {
    changing = false;
  }
}
async function setExpanded(expanded: boolean): Promise<void> {
  if (expanded !== prefs.value.expanded && await savePreferences('local_monitor_set_expanded', { expanded })) {
    widget.focus(prefs.value.expanded);
  }
}

root.addEventListener('pointerdown', event => {
  const target = event.target instanceof Element ? event.target : null;
  if (preview || event.button !== 0 || !event.isPrimary || !target?.closest('[data-monitor-drag]') || target.closest('button')) return;
  void import('@tauri-apps/api/window').then(({ getCurrentWindow }) => getCurrentWindow().startDragging()).catch(() => undefined);
}, { signal });

root.addEventListener('click', async event => {
  const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button[data-monitor-action]') : null;
  try {
    switch (button?.dataset.monitorAction) {
      case 'refresh':
        if (button) await refreshMonitorHosts(button, widget.say, readSnapshot);
        break;
      case 'expand': await setExpanded(true); break;
      case 'collapse': await setExpanded(false); break;
      case 'unpin':
        if (await savePreferences('local_monitor_unpin', { pinned: false }) && preview && !prefs.value.pinned) {
          root.hidden = true;
          syncFreshness();
        }
        break;
      case 'settings':
        await call('local_monitor_open_settings');
        widget.say();
        break;
      case 'unload': case 'confirm-unload': case 'cancel-unload':
        if (button) await unload.run(button, widget.say);
        break;
    }
  } catch (error) {
    widget.say(errorText(error, 'Could not update the monitor.'));
  }
}, { signal });
document.addEventListener('keydown', event => {
  if (event.key !== 'Escape' || isImeKey(event) || !prefs.value.expanded) return;
  event.preventDefault();
  void setExpanded(false);
}, { signal });

const previewWindow = window as Window & { __localMonitorPush?: (snapshot: LocalMonitorSnapshot) => void };
if (preview) previewWindow.__localMonitorPush = snapshot => {
  // A fixture can start its own clock after the preview already returned a snapshot.
  current = null;
  accept(snapshot);
};
draw();
void readSnapshot().catch(() => undefined);
window.addEventListener('beforeunload', () => {
  events.abort();
  cleanup?.();
  if (preview) delete previewWindow.__localMonitorPush;
}, { once: true });
