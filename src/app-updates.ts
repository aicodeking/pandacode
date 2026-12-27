/* Automatic updates from GitHub Releases. The app checks the latest release's
 * latest.json (tauri.conf.json `plugins.updater`) shortly after its first usable frame and every six
 * hours, downloads a newer version in the background, and installs it with a restart
 * once no agent is working and the window has been idle for a while, so a restart never
 * cuts a run short. Every download is verified against the public key built into the
 * app before it installs. Settings → About → Updates picks Automatic, Notify me (checks,
 * then asks with Install and restart / Later in the header) or Off (no checks of its own).
 * A Linux copy not started from an AppImage (unpacked, or a distro package) is never
 * installed over in place: it only reports the update. The request carries no personal
 * data. The browser preview never checks. A page that draws no usable frame leaves the update to the
 * native offer (app_updates/page_fallback.rs), so only one of the two acts on its own. */
import type { Update } from '@tauri-apps/plugin-updater';
import { call, nativeDesktop, preview } from './bridge';
import { CHECK_EVERY, downloadsOnItsOwn, newerVersion, parseUpdateMode, restartNow, updatePrompt, type UpdateMode, type UpdateState } from './app-updates-policy';
import { PROJECT_LINKS } from './project-links';
import { errorText } from './error-text';
export { describeUpdate, type UpdateMode, type UpdateState } from './app-updates-policy';

export interface UpdatesHost {
  /** Settles with the first usable frame; until then the page neither checks nor restarts by itself. */
  readonly firstFrame: Promise<void>;
  /** True while any agent is working; installing waits for it to finish. */
  busy(): boolean;
  notify(text: string): void;
  notifyError?(text: string): void;
}
export interface AppUpdates {
  readonly state: UpdateState;
  readonly mode: UpdateMode;
  readonly supported: boolean;
  /** False for a Linux run outside an AppImage: updates are reported, never installed. */
  readonly installable: boolean;
  subscribe(listener: () => void): () => void;
  setMode(mode: UpdateMode): void;
  check(): Promise<void>;
  /** Installs a downloaded update and restarts; refuses while an agent is working. */
  restart(): Promise<void>;
  /** Opens the release page for an update this copy can't install itself; a failure is reported through the host. */
  openReleases(): Promise<void>;
}

const KEY = 'pandacode.autoUpdate';
const FIRST_CHECK = 30_000;
type InstallOutcome = { kind: 'installing' } | { kind: 'busy'; reason: string } | { kind: 'held' };

let instance: AppUpdates | undefined;
export const appUpdates = (): AppUpdates | undefined => instance;

/** Browser preview and specs: ?update=available|downloading|ready seeds the updater, since
 * the preview never checks on its own and nothing else would ever show. */
function previewState(): UpdateState {
  const kind = new URLSearchParams(location.search).get('update');
  if (kind === 'available') return { kind: 'available', version: '0.4.0' };
  if (kind === 'downloading') return { kind: 'downloading', version: '0.4.0', percent: 42 };
  if (kind === 'ready') return { kind: 'ready', version: '0.4.0' };
  return { kind: 'off' };
}

export function startAppUpdates(host: UpdatesHost): AppUpdates {
  const listeners = new Set<() => void>();
  let state: UpdateState = nativeDesktop ? { kind: 'idle' } : preview ? previewState() : { kind: 'off' };
  let mode: UpdateMode = (() => { try { return parseUpdateMode(localStorage.getItem(KEY)); } catch { return 'automatic' as const; } })();
  // Until the native answer arrives nothing has been checked, so nothing can install.
  let installable = preview && state.kind !== 'off', running = '', drawn = false;
  /** The version the user asked to install. Ends when its download or install fails. */
  let approved: string | null = null;
  /** Tells the Rust side (app_updates.rs, shared with a paired phone's host.updateStatus) what this
   * updater knows, so a phone sees a check the desktop already made without a second request. Only
   * the fields a phone reads are published; a failure here must never break the updater. */
  const publish = () => {
    // Native owns the installing phase, even if the page goes away: it then takes only the setting.
    if (!nativeDesktop) return;
    const update = state.kind === 'available' || state.kind === 'downloading' || state.kind === 'ready' ? state.version : null;
    void call('app_update_publish', { current: running, pending: update, error: state.kind === 'error' ? state.message : null, phase: state.kind, mode }).catch(() => { /* A phone's view, and the setting for a launch whose page never starts. */ });
  };
  // The running version is the phone's "PandaCode x.y.z" line; empty until read, and Rust falls back
  // to its own package version for the gap.
  const known = !nativeDesktop ? Promise.resolve() : Promise.all([
    call<boolean>('app_update_install_supported').then(value => { installable = value; }, cause => { console.warn('Could not tell how PandaCode was installed:', cause); }),
    import('@tauri-apps/api/app').then(app => app.getVersion()).then(value => { running = value; }, cause => { console.warn('Could not read the PandaCode version:', cause); }),
  ]).then(publish);
  /** The complete download that can install, kept until a newer one is complete. */
  let ready: { state: Extract<UpdateState, { kind: 'ready' }>; rid: number } | null = null;
  /** The found update while it is offered or downloads. */
  let pending: Update | null = null;
  let lastCheck = 0, lastInput = Date.now(), checking: Promise<void> | null = null;
  let checkTimer: number | undefined, restartTimer: number | undefined;
  function syncTimers(): void {
    if (!nativeDesktop) return;
    const mayCheck = drawn && mode !== 'off' && state.kind !== 'checking' && state.kind !== 'downloading' && state.kind !== 'installing' && !(state.kind === 'ready' && approved !== null);
    if (mayCheck && checkTimer === undefined) {
      checkTimer = window.setTimeout(() => {
        checkTimer = undefined;
        void check();
      }, lastCheck === 0 ? FIRST_CHECK : Math.max(0, lastCheck + CHECK_EVERY - Date.now()));
    } else if (!mayCheck && checkTimer !== undefined) {
      window.clearTimeout(checkTimer);
      checkTimer = undefined;
    }
    const mayRestart = state.kind === 'ready' && (!state.manualRestart || approved === state.version);
    if (mayRestart && restartTimer === undefined) {
      restartTimer = window.setInterval(() => {
        const asked = approved !== null;
        if ((drawn || asked) && restartNow(mode, asked, host.busy(), lastInput)) void restart(false);
      }, 30_000);
    } else if (!mayRestart && restartTimer !== undefined) {
      window.clearInterval(restartTimer);
      restartTimer = undefined;
    }
  }
  const set = (next: UpdateState) => { state = next; syncTimers(); listeners.forEach(listener => listener()); publish(); };
  const message = (cause: unknown) => errorText(cause, 'An unexpected error occurred.');

  /** Frees the native side of an update that is no longer needed. */
  const release = (update: Update | null) => {
    void update?.close().catch(cause => { console.warn('Could not close an unused PandaCode update:', cause); });
  };
  /** A newer version could not be found or downloaded: the one that is ready stays, else About says why. */
  const failed = (what: string, cause: unknown) => {
    if (!ready) { set({ kind: 'error', message: message(cause) }); return; }
    console.warn(what, cause);
    set(ready.state);
  };

  /** Whether the update is complete and ready. */
  async function download(update: Update): Promise<boolean> {
    set({ kind: 'downloading', version: update.version, percent: null });
    try {
      const { Channel } = await import('@tauri-apps/api/core');
      const progress = new Channel<number>(percent => {
        if (state.kind === 'downloading' && pending === update) set({ ...state, percent });
      });
      const rid = await call<number>('app_update_download', { rid: update.rid, replaces: ready?.rid ?? null, progress });
      ready = { state: { kind: 'ready', version: update.version }, rid };
    } catch (cause) {
      approved = null;
      failed('Could not download a newer PandaCode version:', cause);
      return false;
    } finally {
      pending = null;
      release(update);
    }
    set(ready.state);
    return true;
  }

  async function run(): Promise<void> {
    // A download can wait for days, or for good once refused in the native dialog: keep it ready and
    // look for a newer one behind it, unless the user already asked to install it.
    if (!nativeDesktop || state.kind === 'downloading' || state.kind === 'installing' || (state.kind === 'ready' && approved !== null)) return;
    lastCheck = Date.now();
    if (state.kind !== 'ready') {
      release(pending);
      pending = null;
      set({ kind: 'checking' });
    }
    await known;
    let update: Update | null;
    try {
      const { check } = await import('@tauri-apps/plugin-updater');
      update = await check();
    } catch (cause) {
      // Offline, rate-limited or a release without a manifest: say so in About, never interrupt. The
      // user may have started an install of the ready version meanwhile: that one speaks for itself.
      if (state.kind === 'checking' || state.kind === 'ready') failed('Could not look for a newer PandaCode version:', cause);
      return;
    }
    // Asked to install, or installing, since the check began: nothing may replace that version.
    const taken = approved !== null || (state.kind !== 'checking' && state.kind !== 'ready');
    if (taken || !update || (ready && !newerVersion(update.version, ready.state.version))) {
      release(update);
      if (state.kind !== 'checking') syncTimers();
      else set(ready?.state ?? { kind: 'current', checkedAt: Date.now() });
      return;
    }
    pending = update;
    if (downloadsOnItsOwn(mode, installable)) await download(update); else set({ kind: 'available', version: update.version });
  }
  const check = () => (checking ??= run().finally(() => { checking = null; }));

  async function openReleases(): Promise<void> {
    try { await call('open_external_url', { url: PROJECT_LINKS.releases }); }
    catch (cause) { (host.notifyError ?? host.notify)(`Couldn’t open the release page: ${message(cause)}`); }
  }

  async function restart(requested = true): Promise<void> {
    if (!installable || (state.kind !== 'available' && state.kind !== 'ready') || !(state.kind === 'available' ? pending : ready)) return;
    // The user asked for it: restart as soon as no agent is working, idle or not.
    if (requested) {
      approved = state.version;
      syncTimers();
    }
    const busy = host.busy();
    if (state.kind === 'available' && pending && !await download(pending)) return;
    if (busy || host.busy()) {
      if (requested) host.notify('PandaCode will restart to update when your agents finish.');
      return;
    }
    if (!ready) return;
    const { state: { version }, rid } = ready;
    set({ kind: 'installing', version });
    try {
      const automatic = approved !== version;
      const outcome = await call<InstallOutcome>('app_update_install', { rid, automatic });
      if (outcome.kind === 'installing') return;
      if (outcome.kind === 'held') approved = null;
      ready.state = outcome.kind === 'held' ? { kind: 'ready', version, manualRestart: true } : { kind: 'ready', version };
      set(ready.state);
      if (requested && outcome.kind === 'busy') host.notify(outcome.reason);
    } catch (cause) {
      // Native used the download up.
      ready = null;
      approved = null;
      set({ kind: 'error', message: message(cause) });
    }
  }

  if (nativeDesktop) {
    const input = () => { lastInput = Date.now(); };
    for (const name of ['pointerdown', 'keydown', 'wheel']) addEventListener(name, input, { passive: true, capture: true });
    void host.firstFrame.then(() => { drawn = true; syncTimers(); });
  }

  instance = {
    get state() { return state; },
    get mode() { return mode; },
    get installable() { return installable; },
    supported: nativeDesktop,
    subscribe: listener => { listeners.add(listener); return () => listeners.delete(listener); },
    setMode(next) {
      mode = next;
      try { localStorage.setItem(KEY, next); } catch { /* A per-device preference only. */ }
      if (next !== 'off' && state.kind !== 'ready') void check();
      syncTimers();
      publish();
      listeners.forEach(listener => listener());
    },
    check,
    restart,
    openReleases,
  };
  return instance;
}

/** The header prompt (`#update-status`): Install and restart / Later for a found update,
 * Restart to update once downloaded. Later hides it until a newer version turns up. */
export function mountUpdatePill(pill: HTMLButtonElement, updates: AppUpdates): void {
  const label = pill.querySelector('span')!;
  const later = document.createElement('button');
  later.type = 'button';
  later.className = 'update-status update-later';
  later.textContent = 'Later';
  later.hidden = true;
  pill.after(later);
  let dismissed: string | null = null;
  const paint = () => {
    const state = updates.state;
    const prompt = updatePrompt(state, updates.installable, dismissed);
    pill.hidden = !prompt;
    later.hidden = !prompt?.later;
    if (!prompt) return;
    label.textContent = prompt.label;
    pill.title = prompt.title;
    pill.disabled = state.kind === 'installing';
  };
  updates.subscribe(paint);
  pill.addEventListener('click', () => {
    if (updates.state.kind === 'available' && !updates.installable) void updates.openReleases();
    else void updates.restart();
  });
  later.addEventListener('click', () => { if (updates.state.kind === 'available') dismissed = updates.state.version; paint(); });
  paint();
}
