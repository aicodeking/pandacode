import { isImeKey } from './ime-key';
import { BOOT_SEND_QUEUED, launchComposition, removeBootQueuedStatus, stageLaunchSendQueued, watchLaunchComposition } from './startup/launch-input';
import { call, nativeDesktop } from './bridge';
import { catalogLocale, languagePref, registerBackendCatalog, registerCatalog, resolvedLocale, setAvailableLocales, setActiveLocale, notifyNativeLanguage } from './i18n.ts';

type Catalog = { default: Record<string, string>; backend?: Record<string, string> };

// The active catalog loads before any view module, so module-level t() calls resolve in the right language.
// Catalogs land one locale per PR, so src/locales/ is globbed rather than listed: each file there is its own
// lazy chunk, and which files exist decides the languages the Settings picker offers.
const catalogs = import.meta.glob<Catalog>('./locales/*.ts');
setAvailableLocales(Object.keys(catalogs).flatMap(path => catalogLocale(path) ?? []));

/** Injected only into the early macOS main window. Browser and other desktop boots use the HTML field directly. */
const nativeBootWindow = nativeDesktop && (window as Window & { __pandacodeNativeBoot?: boolean }).__pandacodeNativeBoot === true;

// Launch marks (epoch ms) for PANDACODE_BOOT_TRACE runs: main.ts sends them once its first frame is usable.
(window as Window & { __bootMarks?: [string, number][] }).__bootMarks = [['origin', performance.timeOrigin], ['entry', performance.timeOrigin + performance.now()]];
// Keep the launcher and menu bar popover isolated: importing main loads the full workspace and its listeners.
const view = new URLSearchParams(location.search).get('view');
let nativeHandoff: Promise<void> | undefined;
let newTaskQueued = false;
// index.html's launch composer (main.ts `bootPrompt`) belongs to the main window only; these windows start hidden.
if (view === 'launcher' || view === 'tray') {
  document.getElementById('boot-composer')?.remove();
  removeBootQueuedStatus();
}
// It is drawn beside an open inspector column; a saved choice to keep it closed (main.ts INSPECTOR_CHOSEN_KEY) widens it
// now, before main.ts loads, so the composer it becomes never moves sideways.
else {
  const bootComposer = document.getElementById('boot-composer');
  if (bootComposer) {
    const theme = savedBootPreference('pandacode.theme');
    if (nativeBootWindow) {
      const scheme = theme === 'light' ? 'light' : 'dark';
      document.documentElement.dataset.nativeBoot = scheme;
      bootComposer.style.colorScheme = scheme;
    } else if (theme === 'light' || theme === 'dark') bootComposer.style.colorScheme = theme;
  }
  let closed = false;
  try { closed = localStorage.getItem('pandacode.inspector.chosen') === 'false'; } catch (cause) { console.warn('Could not read the inspector choice', cause); }
  if (closed) bootComposer?.setAttribute('data-inspector', 'closed');
  if (bootComposer) {
    const collapsed = savedBootPreference('pandacode.sidebarCollapsed') === 'true';
    if (collapsed) bootComposer.dataset.sidebar = 'collapsed';
    const scale = Number(savedBootPreference('pandacode.uiScale'));
    if (scale >= .8 && scale <= 1.6) {
      // The native app applies the same preference as webview zoom. The browser scales only type (ui-size.ts).
      if (nativeDesktop) void import('./ui-size');
      else document.documentElement.style.setProperty('--ui-scale', String(Math.round(scale * 10) / 10));
    }
    placeBootComposer(bootComposer, closed, collapsed);
  }
  watchBootEnter();
  watchLaunchNewTask();
  const field = document.getElementById('boot-prompt');
  if (nativeBootWindow && bootComposer && field instanceof HTMLTextAreaElement) {
    const fit = (): void => placeBootComposer(bootComposer, closed, bootComposer.dataset.sidebar === 'collapsed');
    window.addEventListener('resize', fit);
    nativeHandoff = handOffNativeBoot(field)
      .catch(error => console.warn('Could not transfer the native launch composer:', error))
      .finally(() => window.removeEventListener('resize', fit));
  }
}

/** index.html draws the launch composer between the default columns. Saved sidebar and inspector widths move it now,
 *  before the first paint, to where main.ts's columns will be, clamped as src/sidebar-resize.ts clamps them (its
 *  minimums and maximums, and a conversation column of at least --conversation-min-width), so its text never jumps
 *  at takeover. The widths and steps mirror styles.css `.workspace` and index.html's #boot-composer. */
function placeBootComposer(composer: HTMLElement, inspectorClosed: boolean, sidebarCollapsed: boolean): void {
  composer.style.left = '';
  composer.style.right = '';
  const viewport = window.innerWidth;
  if (viewport <= 650) return;
  const sidebarSaved = savedBootWidth('pandacode.sidebarWidth', 190, 440);
  const inspectorSaved = savedBootWidth('pandacode.inspectorWidth', 270, 10000);
  if (sidebarSaved === undefined && inspectorSaved === undefined) return;
  const conversationMinimum = viewport > 1100 ? 420 : viewport > 920 ? 365 : 330;
  const sidebarDefault = viewport >= 1450 ? 250 : viewport > 1100 ? 235 : viewport > 920 ? 205 : 195;
  const inspectorDefault = viewport >= 1450 ? 330 : viewport > 1100 ? 302 : 270;
  // At 920px and below the inspector floats over the conversation: the composer keeps index.html's right edge.
  const inspectorColumn = !inspectorClosed && viewport > 920;
  const fit = (value: number, low: number, high: number): number => Math.round(Math.min(high, Math.max(low, value)));
  const inspectorGuess = inspectorColumn ? inspectorSaved ?? inspectorDefault : 0;
  const sidebarRoom = Math.floor(viewport - inspectorGuess - conversationMinimum);
  const sidebar = sidebarCollapsed ? 0 : fit(sidebarSaved ?? sidebarDefault, 190, Math.max(190, Math.min(440, sidebarRoom)));
  composer.style.left = `${sidebar}px`;
  if (!inspectorColumn || inspectorSaved === undefined) return;
  const inspectorRoom = Math.floor(viewport - sidebar - conversationMinimum);
  const inspectorLow = Math.min(270, Math.max(1, inspectorRoom));
  composer.style.right = `${fit(inspectorSaved, inspectorLow, Math.max(inspectorLow, Math.min(10000, inspectorRoom)))}px`;
}

/** Enter (no Shift or other modifier, not an IME commit) in index.html's launch field queues its text from the first
 *  script run, long before main.ts loads: the field holds still (read-only, aria-busy), announces its polite queued
 *  status, and is marked `data-send-queued`; Escape cancels the queued send and keeps the text. boot-prompt.ts takes
 *  the field over through `window.__bootEnter` and sends it once a composer adopts it. index.html's CSP allows no
 *  inline script, so this module is the earliest place a handler can attach. */
function watchBootEnter(): void {
  const field = document.getElementById('boot-prompt');
  if (!(field instanceof HTMLTextAreaElement)) return;
  watchLaunchComposition(field);
  const onKeydown = (event: KeyboardEvent): void => {
    if (event.defaultPrevented || event.shiftKey || event.altKey || event.metaKey || event.ctrlKey || isImeKey(event) || launchComposition()) return;
    if (event.key === 'Escape') {
      if (!field.hasAttribute(BOOT_SEND_QUEUED)) return;
      event.preventDefault();
      stageLaunchSendQueued(field, false);
      return;
    }
    if (event.key !== 'Enter') return;
    event.preventDefault();
    if (!field.value.trim()) return;
    stageLaunchSendQueued(field, true);
  };
  field.addEventListener('keydown', onKeydown);
  (window as Window & { __bootEnter?: { detach(): void } }).__bootEnter = {
    detach: () => field.removeEventListener('keydown', onKeydown),
  };
}
function savedBootPreference(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}

/** A saved column width that sidebar-resize.ts would accept. */
function savedBootWidth(key: string, minimum: number, maximum: number): number | undefined {
  const raw = savedBootPreference(key);
  const width = raw === null ? NaN : Number(raw);
  return Number.isFinite(width) && width >= minimum && width <= maximum ? width : undefined;
}

function nativeBootPreferences() {
  const zoom = Number(savedBootPreference('pandacode.uiScale'));
  return {
    zoom: zoom >= .8 && zoom <= 1.6 ? Math.round(zoom * 10) / 10 : 1,
    light: savedBootPreference('pandacode.theme') === 'light',
    sidebarCollapsed: savedBootPreference('pandacode.sidebarCollapsed') === 'true',
    inspectorClosed: savedBootPreference('pandacode.inspector.chosen') === 'false',
    sidebar: savedBootWidth('pandacode.sidebarWidth', 190, 440),
    inspector: savedBootWidth('pandacode.inspectorWidth', 270, 10000),
  };
}

function queueNewTask(event: KeyboardEvent): void {
  if (event.defaultPrevented || event.altKey || !(event.metaKey || event.ctrlKey) || event.code !== 'KeyN' || isImeKey(event)) return;
  event.preventDefault();
  newTaskQueued = true;
}

function watchLaunchNewTask(): void {
  document.addEventListener('keydown', queueNewTask, true);
}

/** main.ts calls this immediately after setting bootPending, before any restore can adopt the draft. */
function takeLaunchNewTask(): boolean {
  document.removeEventListener('keydown', queueNewTask, true);
  const queued = newTaskQueued;
  newTaskQueued = false;
  return queued;
}

interface NativeSnapshot {
  token: string;
  revision: number;
  text: string;
  start: number;
  end: number;
  direction: 'forward' | 'backward' | 'none';
  focused: boolean;
  sendQueued: boolean;
  newTaskQueued: boolean;
  composing: boolean;
  detached: boolean;
}

type NativeCommit = true | { committed: boolean; snapshot: NativeSnapshot | null };

function painted(): Promise<void> {
  return new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
}

async function handOffNativeBoot(field: HTMLTextAreaElement): Promise<void> {
  const current = nativeBootPreferences();
  let snapshot = await call<NativeSnapshot | null>('native_boot_read', { preferences: current });
  savedAppearance = JSON.stringify(current);
  let staged: NativeSnapshot | undefined;
  while (snapshot) {
    newTaskQueued ||= snapshot.newTaskQueued;
    if (snapshot.composing && !snapshot.detached) {
      // AppKit still owns the marked text. Ask for a fresh snapshot once it has had time to settle.
      await painted();
      snapshot = await call('native_boot_read');
      continue;
    }
    if (snapshot.detached) await launchComposition();
    const domEdited = field.value !== (staged?.text ?? '') || (staged &&
      (field.selectionStart !== staged.start || field.selectionEnd !== staged.end ||
        field.hasAttribute(BOOT_SEND_QUEUED) !== staged.sendQueued));
    if (snapshot.detached && domEdited) {
      // The safety timeout gave WebKit the keyboard. Keep edits already made there.
      // When they are an append, include the last AppKit edits before the appended text.
      const prefix = staged?.text ?? '';
      if (field.value.startsWith(prefix) && snapshot.text !== prefix) {
        const { selectionStart, selectionEnd, selectionDirection } = field;
        const text = snapshot.text;
        field.value = text + field.value.slice(prefix.length);
        const shift = (position: number): number => position >= prefix.length ? position + text.length - prefix.length : position;
        field.setSelectionRange(shift(selectionStart), shift(selectionEnd), selectionDirection ?? 'none');
      }
    } else {
      if (field.value !== snapshot.text) field.value = snapshot.text;
      stageLaunchSendQueued(field, snapshot.sendQueued);
      if (snapshot.focused) field.focus({ preventScroll: true });
      else if (document.activeElement === field) field.blur();
      field.setSelectionRange(snapshot.start, snapshot.end, snapshot.direction);
    }
    staged = snapshot;
    await painted();
    const reply: NativeCommit = await call('native_boot_commit', { token: snapshot.token, revision: snapshot.revision });
    if (reply === true || reply.committed) return;
    snapshot = reply.snapshot;
  }
}

let savedAppearance = '';
let preferenceWrite = Promise.resolve();

/** Supplies the next native window's first frame with the webview's last saved appearance. */
function syncNativeBootPreferences(): void {
  if (!nativeBootWindow) return;
  const current = nativeBootPreferences();
  const key = JSON.stringify(current);
  if (key === savedAppearance) return;
  savedAppearance = key;
  preferenceWrite = preferenceWrite.then(async () => {
    await call('native_boot_read', { preferences: current });
  }).catch(() => { if (savedAppearance === key) savedAppearance = ''; });
}

function watchNativeBootPreferences(): void {
  if (!nativeBootWindow) return;
  for (const change of ['resize', 'pandacode-theme-change', 'pandacode-ui-scale-change', 'pagehide']) {
    window.addEventListener(change, syncNativeBootPreferences);
  }
  // A column drag can save a width on pointerup without changing its already-painted position.
  const columnChanged = (event: Event): void => {
    if ((event.target as Element | null)?.closest?.('.sidebar-resize-handle, .inspector-resize-handle')) {
      queueMicrotask(syncNativeBootPreferences);
    }
  };
  for (const change of ['pointerup', 'lostpointercapture', 'keydown', 'dblclick']) {
    document.addEventListener(change, columnChanged, true);
  }
}

void (async () => {
  const locale = resolvedLocale(languagePref());
  setActiveLocale(locale);
  try {
    const load = catalogs[`./locales/${locale}.ts`];
    if (load) {
      const module = await load();
      registerCatalog(locale, module.default);
      if (module.backend) registerBackendCatalog(locale, module.backend);
    }
  } catch { /* a missing catalog falls back to the source English strings */ }
  notifyNativeLanguage(locale);
  if (view === 'launcher') await import('./overlay');
  else if (view === 'tray') await import('./tray-popover');
  else {
    window.__bootHandoff = { pending: nativeHandoff, takeLaunchNewTask, syncNativeBootPreferences, watchNativeBootPreferences };
    await import('./main');
  }
})();
