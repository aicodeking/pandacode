import type { ComputerStatus } from './computer-settings';
import type { ComputerActivity } from './computer-activity';

/** Browser preview of host computer use (docs/computer-use.md). Tests read `window.__computerCalls`, set
 *  `window.__computerFail = 'command'` to make that command throw once, and fire a prompt with
 *  `window.__previewComputerApproval({ app: 'Notes' })` and settle it natively with `window.__previewComputerApprovalDone(id)`.
 *  Handoffs likewise: `window.__previewComputerHandoff({ reason })` and `window.__previewComputerHandoffDone(id)`.
 *  `window.__previewComputerActivity({ summary })` appends a `computer-activity` entry.
 *  `window.__computerDelay = { command: ms }` holds that command's answer (e.g. a slow save).
 *  Pass `{ missed: true }` to either `…Done(id)` to settle it natively without the UI hearing (a missed event).
 *  Like native (`approval::answer_with`, `handoff::answer`): an answer to an unknown or already-settled id rejects with
 *  "… no longer pending."; otherwise the done event is emitted synchronously, before the command resolves. An "always"
 *  adds the app to `allowedApps` at its scope; a failed "always" save rejects and emits no done event (the allow applies).
 *  A "session" or "always" answer to an act request also settles the same task's open view request for that app first
 *  (`computer-approval-done` for it, then for the answered one). A decision other than once/session/always/deny rejects
 *  before anything else. `computer_set_settings` and `computer_request_permission` emit `computer-changed`; the
 *  latter grants nothing, like native (the grant happens later in System Settings).
 *  `window.__previewComputerStop()` is the stop hotkey / tray Stop: sets `stoppedSince` (later approvals carry
 *  `afterStop: true` until computer use is turned off and on), then `computer-stopped`, `computer-changed`, then each open
 *  prompt's done event. An "always" answer emits `computer-changed` before its own `computer-approval-done`.
 *  The stop hotkey is registered only while computer use is on (`sync_stop_hotkey`); a status patch that sets `enabled`
 *  without a `hotkey` follows that rule too.
 *  `window.__previewComputerBusy({ app, agent, busy })` emits `computer-busy` (native sends one per act-batch edge);
 *  `computer_status().busy` lists what runs now, kept in step with those events (contract-r15 item 5); a stop keeps
 *  each entry until its own `busy: false`. `computer_status` reads its answer when called, before any `__computerDelay`.
 *  `computer_stop` is the tray Stop: the same sequence as `__previewComputerStop`. `computer_take_over` (the chip's
 *  Take over) emits nothing and latches nothing, like native; it holds the busy apps (or `window.__computerTakeOverReply`) and answers their names. While an
 *  app is held, `__previewComputerBusy({ app, busy: true })` is refused like native's `run::permit` (no event, returns
 *  undefined) until `computer_hand_back`, a stop or turning computer use off. `__previewComputerApproval({ purpose })` carries the
 *  agent's stated purpose as native does (already cleaned: `approval::purpose`).
 *  `window.__previewComputerManaged(true)` is an organization's lock (native `managed`): native only reads it on
 *  `computer_status`, so the hook emits nothing. The next `computer_status` that sees it newly on settles each open
 *  approval and handoff (their done events), latches `stoppedSince` and emits `computer-changed`, then answers
 *  `managed: true` with `enabled: false`. `computer_set_settings` and `computer_request_permission` then reject with `Refused: Computer use is turned off by your organization.`
 *  `__previewComputerStatus({ settingsError, enabled: false, isolateAgents: true })` is native's unreadable settings file
 *  (`fail_closed`); `computer_set_settings` then rejects with that error. */
let status: ComputerStatus = {
  supported: true, enabled: false, accessibility: true, screenRecording: false, allowTerminals: false,
  allowedApps: [{ bundleId: 'com.apple.TextEdit', name: 'TextEdit', scope: 'act' }], allowScreenshots: true, hotkey: { registered: false, label: '⌃⌥⌘⎋' }, stoppedSince: false,
  isolateAgents: false,
};
/** Like native `sync_stop_hotkey`: held only while computer use is on. */
const syncHotkey = (next: ComputerStatus): ComputerStatus => next.hotkey ? { ...next, hotkey: { ...next.hotkey, registered: next.enabled } } : next;
const DECISIONS = ['once', 'session', 'always', 'deny'];
let approvals = 0, handoffs = 0;
/** Unsettled requests, so turning computer use off can settle them as native does. */
let pendingApprovals: string[] = [], pendingHandoffs: string[] = [];
/** Shown approval requests by id, so an "always" answer can add its app and an act grant can settle a view request. */
let approvalRequests: Record<string, { app: string; bundleId: string; scope: 'view' | 'act'; sessionId: string }> = {};
let emitEvent: (name: string, payload: unknown) => void = () => {};
/** The organization's lock as the machine has it (`__previewComputerManaged`), and as native last read it. */
let managedSource = false, managedSeen = false;
const MANAGED_REFUSAL = 'Refused: Computer use is turned off by your organization.';
const MANAGED_COMMANDS = ['computer_set_settings', 'computer_request_permission'];
/** Like native `settings()`: the lock reads as off. */
/** Like native: isolation applies whenever the setting is on (`isolationActive`), computer use on or off; computer use
 *  on forces it for work not started at this Mac (`forcedIsolation`). */
const shown = (): ComputerStatus => ({ ...(managedSeen ? { ...status, enabled: false, managed: true, hotkey: status.hotkey && { ...status.hotkey, registered: false } } : { ...status, managed: false }), isolationActive: status.isolateAgents === true, forcedIsolation: !managedSeen && status.enabled === true });
/** Like native `computer_status`: reads the lock; newly on, it runs `turned_off` (done events), then `computer-changed`. */
function readManaged(): void {
  const newly = managedSource && !managedSeen;
  managedSeen = managedSource;
  if (!newly) return;
  status = { ...status, stoppedSince: true };
  held = [];
  pendingApprovals.forEach(id => settleApproval(id));
  pendingHandoffs.forEach(id => settleHandoff(id));
  emitEvent('computer-changed', null);
}
/** One entry per running batch, like native's busy list. */
/** `window.__previewComputerBusySeed` (set before load, e.g. by an init script) stands for batches already running
 *  when the page (re)loads, as native's list survives a webview reload. */
let busyIds = 0;
let busy: { app: string; agent: string; id: number }[] = (Array.isArray((globalThis as any).__previewComputerBusySeed) ? (globalThis as any).__previewComputerBusySeed as { app: string; agent: string; id?: number }[] : [])
  .map(entry => ({ ...entry, id: entry.id ?? ++busyIds }));
busyIds = Math.max(busyIds, ...busy.map(entry => entry.id));
/** Apps the user holds after Take over (native `takeover::HELD`), by name: the mock's batches carry names only.
 *  Native lists them in `computer_status().held`, which survives a webview reload; `window.__previewComputerHeldSeed`
 *  (set before load) stands for that. */
let held: string[] = Array.isArray((globalThis as any).__previewComputerHeldSeed) ? [...(globalThis as any).__previewComputerHeldSeed] : [];
type Settle = { missed?: boolean };
function settleApproval(id: string, how: Settle = {}): void { pendingApprovals = pendingApprovals.filter(other => other !== id); if (!how.missed) emitEvent('computer-approval-done', { id }); }
function settleHandoff(id: string, how: Settle = {}): void { pendingHandoffs = pendingHandoffs.filter(other => other !== id); if (!how.missed) emitEvent('computer-handoff-done', { id }); }
const minute = 60_000;
/** Like native `answer_with`: a session or always grant to act settles the same task's open view requests for the app. */
function settleCovered(id: string, decision: string): void {
  const asked = approvalRequests[id];
  if (!asked || asked.scope !== 'act' || (decision !== 'session' && decision !== 'always')) return;
  pendingApprovals.filter(other => other !== id).forEach(other => {
    const view = approvalRequests[other];
    if (view && view.scope === 'view' && view.sessionId === asked.sessionId && view.bundleId === asked.bundleId) settleApproval(other);
  });
}
/** Newest first, like native's ring. */
let activity: ComputerActivity[] = [
  { at: Date.now() - 2 * minute, sessionId: 'session-1', taskTitle: 'Make search feel instant', agent: 'Claude Code', app: 'TextEdit', summary: 'Typed “hello” and pressed cmd+s', ok: true, outcome: 'ok' },
  { at: Date.now() - 9 * minute, sessionId: 'session-1', agent: 'Codex', app: 'Safari', summary: 'Clicked Sign in: element e12 is gone', ok: false, outcome: 'failed' },
  { at: Date.now() - 15 * minute, sessionId: 'session-1', agent: 'Claude Code', app: 'Notes', summary: 'Denied by you', ok: false, outcome: 'denied' },
];

/** Stops so far: a Take over whose reply trip a stop overtook (`__computerDelay`) answered before that stop. */
let stopCount = 0;
function stopAll(): void {
  stopCount++;
  // Like native: each stopped batch stays listed until its own `busy: false`.
  status = { ...status, stoppedSince: true };
  held = [];
  emitEvent('computer-stopped', null);
  emitEvent('computer-changed', null);
  pendingApprovals.forEach(id => settleApproval(id));
  pendingHandoffs.forEach(id => settleHandoff(id));
}

export function installPreviewComputer(emit: (name: string, payload: unknown) => void): void {
  emitEvent = emit;
  (window as any).__previewComputerApproval = (request: Record<string, unknown> = {}) => {
    const event = { id: `approval-${++approvals}`, sessionId: 'session-1', agent: 'Claude Code', app: 'TextEdit', bundleId: 'com.apple.TextEdit', scope: 'act' as string, expiresAt: Date.now() + 120_000, afterStop: status.stoppedSince === true, ...request };
    pendingApprovals = [...pendingApprovals, event.id];
    approvalRequests = { ...approvalRequests, [event.id]: { app: String(event.app), bundleId: String(event.bundleId), scope: event.scope === 'view' ? 'view' : 'act', sessionId: String(event.sessionId) } };
    emit('computer-approval', event);
    return event.id;
  };
  (window as any).__previewComputerApprovalDone = settleApproval;
  (window as any).__previewComputerHandoff = (request: Record<string, unknown> = {}) => {
    const event = { id: `handoff-${++handoffs}`, sessionId: 'session-1', app: 'Safari', reason: 'Sign in to your bank, then hand back.', agent: 'Claude Code', expiresAt: Date.now() + 280_000, ...request };
    pendingHandoffs = [...pendingHandoffs, event.id];
    emit('computer-handoff', event);
    return event.id;
  };
  (window as any).__previewComputerHandoffDone = settleHandoff;
  (window as any).__previewComputerActivity = (entry: Partial<ComputerActivity> = {}) => {
    // Native always sends `outcome` beside `ok`.
    const merged = { at: Date.now(), sessionId: 'session-1', agent: 'Claude Code', app: 'TextEdit', summary: 'Clicked Save', ok: true, ...entry };
    const event: ComputerActivity = { ...merged, outcome: merged.outcome ?? (merged.ok ? 'ok' : 'failed') };
    activity = [event, ...activity].slice(0, 200);
    emit('computer-activity', event);
  };
  // Like native `stop_all` from the stop hotkey or the tray's Stop computer actions: `computer-stopped`, then
  // `computer-changed`; the waiting calls then end as stopped, closing their prompts.
  (window as any).__previewComputerStop = stopAll;
  (window as any).__previewComputerManaged = (on = true) => { managedSource = on; };
  // Like native, each batch has an `id` on its `busy: true` and `busy: false` and in `computer_status().busy`; an end
  // without one ends the first batch of that app and agent.
  (window as any).__previewComputerBusy = (event: { app?: string; agent?: string; busy?: boolean; id?: number } = {}) => {
    const next = { app: 'TextEdit', agent: 'Claude Code', busy: true, ...event };
    if (next.busy) {
      // Like native `run::permit`: a held app refuses before its batch starts, so no `computer-busy`.
      if (held.includes(next.app)) return undefined;
      const entry = { app: next.app, agent: next.agent, id: next.id ?? ++busyIds };
      busy = [...busy, entry];
      emit('computer-busy', { ...next, id: entry.id });
      return entry.id;
    }
    const ended = busy.find(other => next.id !== undefined ? other.id === next.id : other.app === next.app && other.agent === next.agent);
    busy = busy.filter(other => other !== ended);
    emit('computer-busy', { ...next, id: ended?.id ?? next.id });
    return ended?.id;
  };
  // `{ silent: true }` is a change native never announces (Accessibility granted in System Settings).
  (window as any).__previewComputerStatus = (patch: Partial<ComputerStatus>, how: { silent?: boolean } = {}) => {
    status = { ...status, ...patch };
    if ('enabled' in patch && !('hotkey' in patch)) status = syncHotkey(status);
    if (!how.silent) emit('computer-changed', null);
  };
}

/** Like native `SettingsPatch` (deny_unknown_fields) and `apply`: typed keys only, a bundle-id check, at most 200 apps,
 *  deduped by bundle id, scope `act` when missing. `removeApp` drops one app from the current list (contract-r14), so a
 *  concurrent "always" is never overwritten. */
const PATCH_KEYS = ['enabled', 'allowTerminals', 'allowScreenshots', 'isolateAgents', 'allowedApps', 'removeApp'];
const MAX_ALLOWED = 200;
const validBundle = (id: unknown): id is string => typeof id === 'string' && id.length > 0 && id.length <= 255 && /^[A-Za-z0-9._-]+$/.test(id);
const patchError = (detail: string) => new Error(`invalid args \`settings\` for command \`computer_set_settings\`: ${detail}`);
function patchedSettings(current: ComputerStatus, patch: Record<string, unknown>): Partial<ComputerStatus> {
  const unknown = Object.keys(patch).find(key => !PATCH_KEYS.includes(key));
  if (unknown) throw patchError(`unknown field \`${unknown}\`, expected one of ${PATCH_KEYS.map(key => `\`${key}\``).join(', ')}`);
  const next: Partial<ComputerStatus> = {};
  for (const key of ['enabled', 'allowTerminals', 'allowScreenshots', 'isolateAgents'] as const) {
    const value = patch[key];
    if (value === undefined || value === null) continue;
    if (typeof value !== 'boolean') throw patchError(`invalid type for \`${key}\`, expected a boolean`);
    next[key] = value;
  }
  let apps = current.allowedApps;
  if (patch.allowedApps !== undefined && patch.allowedApps !== null) {
    if (!Array.isArray(patch.allowedApps)) throw patchError('invalid type for `allowedApps`, expected a sequence');
    const given = patch.allowedApps.map(app => {
      if (!app || typeof app !== 'object' || typeof app.bundleId !== 'string' || typeof app.name !== 'string') throw patchError('invalid app entry');
      if (app.scope !== undefined && app.scope !== 'view' && app.scope !== 'act') throw patchError(`unknown scope \`${app.scope}\``);
      return { bundleId: app.bundleId, name: app.name, scope: app.scope ?? 'act' };
    });
    if (given.length > MAX_ALLOWED) throw new Error(`At most ${MAX_ALLOWED} always-allowed apps.`);
    const bad = given.find(app => !validBundle(app.bundleId) || [...app.name].length > 200);
    if (bad) throw new Error(`Invalid app ${JSON.stringify(bad.bundleId)}.`);
    apps = given.filter((app, index) => given.findIndex(other => other.bundleId === app.bundleId) === index);
  }
  if (patch.removeApp !== undefined && patch.removeApp !== null) {
    if (!validBundle(patch.removeApp)) throw new Error(`Invalid app ${JSON.stringify(patch.removeApp)}.`);
    apps = apps.filter(app => app.bundleId !== patch.removeApp);
  }
  return apps === current.allowedApps ? next : { ...next, allowedApps: apps };
}

export function invokeComputer<T>(command: string, args: Record<string, any>): Promise<T> {
  const w = window as any;
  (w.__computerCalls ??= []).push({ command, args: structuredClone(args) });
  const delay = Number(w.__computerDelay?.[command]) || 0;
  if (command === 'computer_status') readManaged();
  // Native reads the status when the command runs; the delay stands for the reply's trip back.
  const snapshot = { ...shown(), busy: [...busy], held: [...held] };
  const stopsAtCall = stopCount;
  return (delay ? new Promise(resolve => setTimeout(resolve, delay)) : Promise.resolve()).then(() => {
    if (w.__computerFail === command) {
      w.__computerFail = undefined;
      // Native's failed "always" save still applies the allow (the request is no longer pending, and an act grant has
      // already settled the task's view request) but rejects with this prefix and sends no `computer-approval-done`.
      if (command === 'computer_approval_answer' && args.decision === 'always' && pendingApprovals.includes(args.id)) {
        settleCovered(args.id, 'always');
        pendingApprovals = pendingApprovals.filter(id => id !== args.id);
        throw new Error('Allowed for this task, but not remembered: Couldn’t write settings.');
      }
      throw new Error('Computer use isn’t responding.');
    }
    if (managedSeen && MANAGED_COMMANDS.includes(command)) throw new Error(MANAGED_REFUSAL);
    // Like native `set_settings_in`: a save re-reads the broken file and refuses with its error while it stays broken.
    if (status.settingsError && command === 'computer_set_settings') throw new Error(status.settingsError);
    switch (command) {
      case 'computer_status': return snapshot as T;
      case 'computer_set_settings': {
        // Like Tauri: the patch is the `settings` argument, and a missing one is an error.
        if (!args.settings || typeof args.settings !== 'object') throw new Error('invalid args `settings` for command `computer_set_settings`: missing required key settings');
        const wasEnabled = status.enabled;
        status = { ...status, ...patchedSettings(status, args.settings) };
        // Like native: turning it off closes every open approval and handoff as stopped (event sequence unchanged).
        // Like native: turning off runs `stop_all` (latches the stop); turning on clears the latch.
        if (wasEnabled !== status.enabled) status = { ...status, stoppedSince: !status.enabled };
        if (wasEnabled && !status.enabled) { stopCount++; held = []; pendingApprovals.forEach(id => settleApproval(id)); pendingHandoffs.forEach(id => settleHandoff(id)); }
        status = syncHotkey(status);
        emitEvent('computer-changed', null);
        return shown() as T;
      }
      case 'computer_request_permission':
        if (args.kind !== 'accessibility' && args.kind !== 'screenRecording') throw new Error('kind is accessibility or screenRecording');
        // Like native: opens System Settings and announces `computer-changed`, but grants nothing; the user's grant
        // there sends no event (tests grant with `__previewComputerStatus(patch, { silent: true })`).
        emitEvent('computer-changed', null);
        return shown() as T;
      case 'computer_approval_answer': {
        if (!DECISIONS.includes(args.decision)) throw new Error('decision is once, session, always or deny');
        if (!pendingApprovals.includes(args.id)) throw new Error('This approval request is no longer pending.');
        const asked = approvalRequests[args.id];
        settleCovered(args.id, args.decision);
        if (args.decision === 'always' && asked) {
          // An act grant covers view; a view grant never narrows an act one.
          const old = status.allowedApps.find(app => app.bundleId === asked.bundleId);
          const scope = old && old.scope !== 'view' ? 'act' : asked.scope;
          status = { ...status, allowedApps: [...status.allowedApps.filter(app => app.bundleId !== asked.bundleId), { bundleId: asked.bundleId, name: asked.app, scope }] };
          // Like native `allow_always`: the saved list is announced before the answered request settles.
          emitEvent('computer-changed', null);
        }
        settleApproval(args.id);
        return null as T;
      }
      case 'computer_stop': stopAll(); return null as T;
      // Like native `takeover::take_over`: running batches end (each still sends its own `busy: false`); no event,
      // no `stoppedSince`, open prompts stay.
      // `window.__computerTakeOverReply = ['Safari']` holds just those apps (a batch elsewhere keeps running).
      // Like native `takeover::hold`, it adds to what is already held and returns every held app. A stop during the
      // reply's trip came after native held: the reply still names the apps, but the stop already ended the hold.
      case 'computer_take_over': {
        const only = (window as any).__computerTakeOverReply;
        const targets: string[] = Array.isArray(only) ? only : busy.map(entry => entry.app);
        if (stopCount !== stopsAtCall) return [...new Set([...snapshot.held, ...targets])] as T;
        held = [...new Set([...held, ...targets])];
        return [...held] as T;
      }
      case 'computer_hand_back': held = []; return null as T;
      case 'computer_activity': return activity as T;
      case 'computer_apps': return [{ name: 'TextEdit', bundleId: 'com.apple.TextEdit' }, { name: 'Notes', bundleId: 'com.apple.Notes' }, { name: 'Safari', bundleId: 'com.apple.Safari' }] as T;
      case 'computer_handoff_answer':
        if (typeof args.id !== 'string' || typeof args.done !== 'boolean') throw new Error('Invalid handoff answer.');
        if (!pendingHandoffs.includes(args.id)) throw new Error('This handoff is no longer pending.');
        settleHandoff(args.id);
        return null as T;
      default: throw new Error(`Unknown computer command ${command}`);
    }
  });
}
