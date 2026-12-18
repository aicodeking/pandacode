import './computer-use.css';
import { call, subscribe } from './bridge';
import { escape, icon, morph } from './dom';
import { errorText } from './error-text';
import { infoMark } from './tooltip';
import { mountComputerActivity } from './computer-activity';
import { STOP_LATCH_TEXT } from './computer-busy-text';

/** `computer_status` (docs/computer-use.md). */
/** `scope` "view" allows reading only; older entries without one are "act" (read and use). */
export type ComputerApp = { bundleId: string; name: string; scope?: 'view' | 'act' };
export type ComputerHotkey = { registered: boolean; label: string };
export type ComputerStatus = {
  supported: boolean; enabled: boolean; accessibility: boolean; screenRecording: boolean; allowTerminals: boolean; allowedApps: ComputerApp[];
  /** Older native builds send neither; screenshots default on. */
  allowScreenshots?: boolean; hotkey?: ComputerHotkey;
  /** Agent CLIs drop PandaCode's TCC grants (native `disclaim`); older builds omit it (off). */
  isolateAgents?: boolean;
  /** Isolation applies to agents started now (native: the setting is on, independent of computer use). */
  isolationActive?: boolean;
  /** Computer use is on (macOS): work not started at this Mac (schedule, bot, Connect, web tab, board Start, agent) launches isolated (native `disclaim::forced`). */
  forcedIsolation?: boolean;
  /** The user stopped computer actions since it was last turned on: "Always allow" entries ask again until then. */
  stoppedSince?: boolean;
  /** The organization turned computer use off (native `managed`): `enabled` is false and the switch is locked. */
  managed?: boolean;
  /** The settings file exists but could not be read (native names the file): computer use is off and isolation on until it is fixed or deleted. */
  settingsError?: string;
};
/** Native `managed::LOCKED`. */
export const MANAGED_TEXT = 'Computer use is turned off by your organization.';
/** Shown in the approval prompt (`afterStop`) and here (`stoppedSince`) while native pauses "Always allow" after a stop. */
type Permission = 'accessibility' | 'screenRecording';
type SettingsPatch = Partial<Pick<ComputerStatus, 'enabled' | 'allowTerminals' | 'allowScreenshots' | 'allowedApps' | 'isolateAgents'>>;

/** Names the stop hotkey unless it failed to register. Native holds it only while computer use is on, so with computer
 *  use off an unregistered hotkey is expected, not a failure. */
const about = (hotkey: ComputerHotkey | undefined, enabled: boolean) =>
  `Agents can read and act in Mac apps in the background. The pointer never moves${hotkey && (hotkey.registered || !enabled) ? `; ${hotkey.label || '⌃⌥⌘⎋'} stops them` : ''}.`;
const TERMINALS = 'Lets agents use apps that can run any command on this Mac: Terminal, Script Editor, Automator and Shortcuts, code editors (VS Code, Cursor, JetBrains), launchers (Raycast, Alfred), AI apps (Claude, ChatGPT, Codex) and remote desktop and VM clients.';
const PERMISSIONS: { kind: Permission; title: string; why: string }[] = [
  { kind: 'accessibility', title: 'Accessibility', why: 'Reads app windows and presses their controls.' },
  { kind: 'screenRecording', title: 'Screen Recording', why: 'Takes window screenshots. After granting it, PandaCode may need a relaunch.' },
];
const SCREENSHOTS = 'Lets agents take window screenshots. With it off they read apps as text only.';
const ISOLATE = 'Agent CLIs start without the Accessibility and Screen Recording access granted to PandaCode, so a script an agent runs cannot drive Mac apps on its own; it can still use apps through PandaCode’s computer tools. macOS then blocks them, and PandaCode’s own Git calls, from ~/Documents, ~/Desktop and ~/Downloads without asking, so the Git view can fail for projects there. Agents already running keep their access until they restart.';
const listen = subscribe as (name: string, callback: () => void) => Promise<() => void>;

/** A switch whose save is in flight stays focusable (aria-disabled, not disabled) so focus and its knob slide stay put. */
const toggle = (id: string, label: string, checked: boolean, disabled: boolean, pending = false, describedBy = '') =>
  `<input type="checkbox" role="switch" class="settings-switch" id="${id}" aria-label="${label}"${describedBy ? ` aria-describedby="${describedBy}"` : ''} ${checked ? 'checked' : ''}${disabled ? ' disabled' : ''}${pending ? ' aria-disabled="true"' : ''}>`;

function permissionRow({ kind, title, why }: typeof PERMISSIONS[number], granted: boolean, busy: boolean): string {
  const tone = granted ? 'ready' : 'near';
  const state = granted ? 'Granted' : 'Not granted';
  return `<div class="setting-row computer-permission" data-permission="${kind}"><div><span class="computer-permission-icon" data-state-tone="${tone}" aria-hidden="true">${icon(granted ? 'check' : 'alert')}</span><strong>${title}</strong><small><span class="${granted ? 'ds-success' : 'ds-warn'}">${state}</span> · ${why}</small></div>${granted ? '' : `<button type="button" class="secondary-button" data-grant="${kind}"${busy ? ' disabled' : ''} aria-label="Grant ${title}">Grant</button>`}</div>`;
}

function appsHtml(apps: ComputerApp[], busy: boolean): string {
  if (!apps.length) return '<p class="computer-apps-empty">No apps yet. Choose Always allow when an agent asks to use one.</p>';
  return apps.map(app => `<div class="setting-row computer-app" data-scope="${app.scope === 'view' ? 'view' : 'act'}"><div><strong>${escape(app.name || app.bundleId)}${app.scope === 'view' ? ' <span class="ds-chip ds-chip-text computer-app-scope">Read only</span>' : ''}</strong><small>${escape(app.bundleId)}</small></div><button type="button" class="secondary-button" data-remove="${escape(app.bundleId)}"${busy ? ' disabled' : ''} aria-label="Remove ${escape(app.name || app.bundleId)}">Remove</button></div>`).join('');
}

/** The stop hotkey's state; a failed registration warns, since only a task stop then halts an agent. Native registers it
 *  only while computer use is on, so with it off the row says when it applies instead. */
function hotkeyRow(hotkey: ComputerHotkey | undefined, enabled: boolean): string {
  if (!hotkey) return '';
  const label = escape(hotkey.label || '⌃⌥⌘⎋');
  const line = !enabled ? `Active while computer use is on. Press ${label} to stop every agent’s computer actions.` : hotkey.registered ? `<span class="ds-success">Ready</span> · Press ${label} to stop every agent’s computer actions.` : `<span class="ds-warn">Not available</span> · Another app may own ${label}. Use Stop on the Computer use panel that shows while an agent works, or right-click PandaCode’s menu bar icon and choose Stop computer actions.`;
  return `<div class="setting-row computer-hotkey" data-registered="${hotkey.registered}"><div><strong>Stop hotkey</strong><small>${line}</small></div></div>`;
}

/** Who runs isolated while computer use is on, in the words the native refusal uses (“not started at this Mac”). */
export const FORCED_TEXT = 'While it’s on, work from schedules, bots, Connect, web tabs, agents and board Start runs isolated. Board Start counts because a task’s text may not be yours. Isolated work can’t open ~/Documents, ~/Desktop or ~/Downloads.';
type Project = { name?: unknown; path?: unknown };
/** Class and id of each protected-projects note; a switch's aria-describedby names it. */
const FORCED_PROJECTS = 'computer-forced-projects', ISOLATE_PROJECTS = 'computer-isolate-projects';
/** macOS's protected user folders: an isolated agent can't read a project inside them. */
const PROTECTED = /^(?:~|\/Users\/[^/]+)\/(?:Documents|Desktop|Downloads)(?:\/|$)/;
/** Names of the open projects inside a protected folder. */
export function protectedProjectNames(projects: unknown): string[] {
  return Array.isArray(projects) ? (projects as Project[]).filter(p => typeof p?.path === 'string' && PROTECTED.test(p.path))
    .map(p => typeof p.name === 'string' && p.name.trim() ? p.name : String(p.path)) : [];
}
/** Shown before turning Isolate (or computer use) on too, so the user learns which projects it would cut off before it
 *  does. `who` names the agents it cuts off: every agent for Isolate, unattended work for computer use (`forced`), shown only while Isolate is off. */
const protectedNote = (names: readonly string[], on: boolean, forced = false) => {
  if (!names.length) return '';
  const many = names.length > 1, list = escape(names.join(', ')), cls = forced ? FORCED_PROJECTS : ISOLATE_PROJECTS;
  const read = `${many ? 'their folders' : 'its folder'}`;
  const lead = forced ? (on ? `Isolated work can’t open ${list} while this is on.` : `Turning this on would stop isolated work from opening ${list}.`)
    : on ? `Agents in ${list} can’t read ${read} while this is on.` : `Turning this on would stop agents in ${list} from reading ${read}.`;
  return `<small class="ds-warn ${cls}" id="${cls}" role="note">${lead} Move ${many ? 'them' : 'it'} out of ~/Documents, ~/Desktop or ~/Downloads${on ? ', or turn this off' : ' first'}.</small>`;
};

function statusHtml(status: ComputerStatus, busy: boolean, protectedProjects: readonly string[], pending: ReadonlySet<string> = new Set()): string {
  if (!status.supported) return '<p class="computer-unsupported">Computer use works on macOS only.</p>';
  const ABOUT = about(status.hotkey, status.enabled);
  // Native refuses every change while the organization has it off, so all controls lock with the switch. A Grant or
  // Remove call (busy) locks only the buttons; each switch saves on its own.
  const managed = status.managed === true, locked = busy || managed;
  const sw = (id: string, label: string, checked: boolean, describedBy = '') => toggle(id, label, checked, managed, pending.has(id), describedBy);
  const forcedNote = status.managed || status.isolateAgents === true ? '' : protectedNote(protectedProjects, status.enabled === true, true);
  const isolateNote = protectedNote(protectedProjects, status.isolateAgents === true);
  // Each switch is described by its visible warning (and the protected-projects note when one shows).
  const enabledDesc = status.managed ? '' : `computer-forced-isolation${forcedNote ? ` ${FORCED_PROJECTS}` : ''}`;
  const isolateDesc = `computer-isolate-warn${isolateNote ? ` ${ISOLATE_PROJECTS}` : ''}`;
  const fileError = status.settingsError
    ? `<p class="settings-embed-error computer-settings-file-error" role="note">${escape(status.settingsError)} Until then computer use stays off and agents stay isolated.</p>` : '';
  return `<div class="settings-group">
      ${fileError}
      <div class="setting-row"><div><strong>Computer use</strong><small${status.managed ? ' class="computer-managed"' : ''}>${status.managed ? MANAGED_TEXT : 'Agents work in Mac apps in the background.'}</small>${status.managed ? '' : `<small class="computer-forced-isolation" id="computer-forced-isolation">${FORCED_TEXT}</small>${forcedNote}`}</div>${sw('computer-enabled', 'Enable computer use', status.enabled, enabledDesc)}${infoMark(ABOUT, 'About Computer use')}</div>
      ${hotkeyRow(status.hotkey, status.enabled)}
    </div>
    <h3 class="settings-heading" id="computer-permissions-heading" tabindex="-1">Permissions</h3>
    <div class="settings-group">${PERMISSIONS.map(item => permissionRow(item, status[item.kind], locked)).join('')}</div>
    <h3 class="settings-heading">Safety</h3>
    <div class="settings-group">
      <div class="setting-row"><div><strong>Allow terminal apps</strong><small class="ds-warn" id="computer-terminals-warn">Terminals, code editors, launchers, AI apps and remote desktops. Agents could run any command.</small></div>${sw('computer-terminals', 'Allow terminal apps', status.allowTerminals, 'computer-terminals-warn')}${infoMark(TERMINALS, 'About Allow terminal apps')}</div>
      <div class="setting-row"><div><strong>Isolate agents from PandaCode’s permissions</strong><small>Agent CLIs stop inheriting Accessibility and Screen Recording, so their scripts can’t drive apps. <span class="ds-warn" id="computer-isolate-warn">macOS then blocks them and PandaCode’s Git view from ~/Documents, ~/Desktop and ~/Downloads.</span> Applies to agents started after you turn it on.</small>${isolateNote}</div>${sw('computer-isolate', 'Isolate agents from PandaCode’s permissions', status.isolateAgents === true, isolateDesc)}${infoMark(ISOLATE, 'About Isolate agents')}</div>
      <div class="setting-row"><div><strong>Allow screenshots</strong><small>Agents can see app windows as images.</small></div>${sw('computer-screenshots', 'Allow screenshots', status.allowScreenshots !== false)}${infoMark(SCREENSHOTS, 'About Allow screenshots')}</div>
    </div>
    <h3 class="settings-heading" id="computer-apps-heading" tabindex="-1">Always-allowed apps</h3>
    <div class="settings-group computer-apps">${status.enabled && status.stoppedSince ? `<p class="computer-apps-paused">${STOP_LATCH_TEXT}</p>` : ''}${appsHtml(status.allowedApps, locked)}</div>`;
}

/** Settings → Tools → Computer use. Reloads on `computer-changed` and when the window regains focus
 *  (permissions are granted in System Settings, outside the app). */
export function mountComputerSettings(host: HTMLElement): () => void {
  host.classList.add('computer-settings');
  host.innerHTML = '<div class="computer-settings-body"><p class="dialog-loading">Loading…</p></div><p class="settings-embed-error computer-settings-error" role="alert" hidden></p><div class="computer-activity"></div>';
  const body = host.querySelector<HTMLElement>('.computer-settings-body')!;
  const error = host.querySelector<HTMLElement>('.computer-settings-error')!;
  const stopActivity = mountComputerActivity(host.querySelector<HTMLElement>('.computer-activity')!);
  let status: ComputerStatus | null = null, busy = false, disposed = false, focusKey = '';
  /** Open projects inside ~/Documents, ~/Desktop or ~/Downloads, read when the page opens and on each Isolate change. */
  let protectedProjects: string[] = [];
  /** Switch saves in flight, by switch id: shown over the native status until each settles. */
  const pending = new Map<string, SettingsPatch>();
  const loadProjects = () => call<unknown>('list_projects').then(list => { protectedProjects = protectedProjectNames(list); render(); })
    .catch(err => console.error('computer settings: projects', err));
  /** Where focus goes when its control is gone (a granted permission, a removed app): the button now at the same
   *  position in that list, else the list's heading. */
  let fallback: { buttons: string; index: number; heading: string } | null = null;
  /** Native errors carry the agent-facing prefix ("Refused: …"); people read the plain sentence. */
  const fail = (message = '') => { error.textContent = message.replace(/^(Refused|Denied|Not done):\s*/, ''); error.hidden = !message; };
  /** Re-renders in place; the focused control (switch, Grant or Remove) keeps focus when it is still there. */
  const render = () => {
    if (disposed) return;
    // The first read failed: Retry next to the alert instead of a Loading… that never ends.
    if (!status) { if (!error.hidden && !busy) body.innerHTML = '<button type="button" class="ds-btn computer-settings-retry">Retry</button>'; return; }
    const focused = body.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
    if (focused) focusKey = focused.id ? `#${focused.id}` : focused.dataset.grant ? `[data-grant="${focused.dataset.grant}"]` : focused.dataset.remove ? `[data-remove="${CSS.escape(focused.dataset.remove)}"]` : '';
    // A focused Grant or Remove can go on any refresh (a grant made in System Settings is only seen on window focus).
    if (focused?.matches('button[data-grant],button[data-remove]')) fallback = fallbackFor(focused);
    // Morphed, not rebuilt: a toggled switch keeps its node, so its knob slides and keyboard focus stays on it.
    morph(body, statusHtml(Object.assign({}, status, ...pending.values()), busy, protectedProjects, new Set(pending.keys())), 8);
    // The checked attribute stops driving a switch once it was clicked; set the property so a failed save reverts.
    body.querySelectorAll<HTMLInputElement>('input[role="switch"]').forEach(input => { input.checked = input.hasAttribute('checked'); });
    // Controls are disabled while a call runs, so focus comes back once it settles.
    if (focusKey && !busy) { (body.querySelector<HTMLElement>(focusKey) ?? neighbor())?.focus({ preventScroll: true }); focusKey = ''; fallback = null; }
  };
  const fallbackFor = (button: HTMLElement) => {
    const kind = button.dataset.grant ? 'data-grant' : 'data-remove';
    const buttons = `button[${kind}]`;
    return { buttons, index: [...body.querySelectorAll(buttons)].indexOf(button), heading: kind === 'data-grant' ? '#computer-permissions-heading' : '#computer-apps-heading' };
  };
  const neighbor = () => {
    if (!fallback) return null;
    const buttons = body.querySelectorAll<HTMLElement>(fallback.buttons);
    return buttons[Math.min(fallback.index, buttons.length - 1)] ?? body.querySelector<HTMLElement>(fallback.heading);
  };

  /** `optimistic` is shown while the call runs (so a switch does not bounce back) and dropped if it fails. */
  async function run(command: string, args?: Record<string, unknown>, optimistic?: ComputerStatus): Promise<void> {
    const before = status;
    if (optimistic) status = optimistic;
    busy = true; render();
    try {
      const next = await call<ComputerStatus>(command, args);
      if (disposed) return;
      status = next; fail();
    } catch (err) {
      if (disposed) return;
      if (optimistic) status = before;
      fail(errorText(err, command === 'computer_status' ? 'Computer use settings couldn’t be loaded.' : 'Computer use settings couldn’t be saved.'));
    } finally {
      busy = false; render();
    }
  }
  const refresh = () => { if (!busy) void run('computer_status'); };
  /** Window focus and `computer-changed`: re-read without `busy`, so no control is disabled and focus stays put. A user
   *  action that starts meanwhile wins: its result is newer. */
  const background = () => {
    if (busy || !status) { refresh(); return; }
    call<ComputerStatus>('computer_status').then(next => { if (!busy) { status = next; fail(); } },
      err => { if (!busy) fail(errorText(err, 'Computer use settings couldn’t be loaded.')); }).finally(render);
  };
  /** Only the toggled switch shows pending; on failure it reverts to the native value and the error shows. */
  async function save(id: string, patch: SettingsPatch): Promise<void> {
    pending.set(id, patch); render();
    try {
      const next = await call<ComputerStatus>('computer_set_settings', { settings: patch });
      if (disposed) return;
      status = next; fail();
    } catch (err) {
      if (disposed) return;
      fail(errorText(err, 'Computer use settings couldn’t be saved.'));
    } finally {
      pending.delete(id); render();
    }
  }

  /** Native drops `bundleId` from its current list (contract-r14): sending a whole list would overwrite a concurrent
   *  "Always allow". The row goes at once and comes back if the call fails. */
  const remove = (bundleId: string) => run('computer_set_settings', { settings: { removeApp: bundleId } },
    status && !status.managed ? { ...status, allowedApps: status.allowedApps.filter(app => app.bundleId !== bundleId) } : undefined);
  function change(event: Event): void {
    const input = event.target as HTMLInputElement;
    if (input.id === 'computer-enabled') void save(input.id, { enabled: input.checked });
    if (input.id === 'computer-terminals') void save(input.id, { allowTerminals: input.checked });
    if (input.id === 'computer-isolate') { if (input.checked) void loadProjects(); void save(input.id, { isolateAgents: input.checked }); }
    if (input.id === 'computer-screenshots') void save(input.id, { allowScreenshots: input.checked });
  }
  function click(event: Event): void {
    // A switch whose save is still running ignores clicks and Space until it settles.
    if ((event.target as Element).matches('input[role="switch"][aria-disabled="true"]')) { event.preventDefault(); return; }
    if ((event.target as Element).closest('.computer-settings-retry')) { refresh(); return; }
    const button = (event.target as Element).closest<HTMLButtonElement>('button[data-grant],button[data-remove]');
    if (!button || !status) return;
    const kind = button.dataset.grant ? 'data-grant' : 'data-remove';
    focusKey = `[${kind}="${CSS.escape(button.getAttribute(kind)!)}"]`;
    fallback = fallbackFor(button);
    if (button.dataset.grant) void run('computer_request_permission', { kind: button.dataset.grant });
    if (button.dataset.remove) void remove(button.dataset.remove);
  }
  body.addEventListener('change', change);
  body.addEventListener('click', click);
  window.addEventListener('focus', background);
  let unlisten: (() => void) | undefined;
  void listen('computer-changed', background).then(stop => { if (disposed) stop(); else unlisten = stop; }).catch(err => fail(errorText(err)));
  refresh();
  void loadProjects();
  return () => {
    disposed = true;
    unlisten?.(); stopActivity();
    window.removeEventListener('focus', background);
    body.removeEventListener('change', change);
    body.removeEventListener('click', click);
  };
}
