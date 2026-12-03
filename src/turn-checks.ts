//! Optional turn-end project checks: Settings → Agents turns them on, and a
//! failing check queues one fix-it message through the ordinary message
//! queue, where the user sees and can edit or cancel it. One repair per run:
//! a repair turn's own failure waits for the user instead of looping.
//! When another run or checkout operation holds the folder, the skipped check
//! waits for that folder to free and runs at most one check per folder idle
//! window (plus a bounded ~20 s retry for non-agent blockers), sharing that
//! result across pending sessions without stacking toasts or repairs. A stopped
//! or failed run never starts that check against its possibly half-edited tree,
//! and schedules no retry: pending sessions wait for the next clean run end
//! there. A check whose folder saw a run start or end while it ran is discarded,
//! because the tree it describes was changing under it.

const KEY = 'pandacode.turnChecks';
/** Bounded retry cadence when a non-agent blocker (operation, shutting-down run, console) skipped a check. */
export const TIMED_RETRY_MS = 20_000;
/** Maximum timed retry attempts per idle folder window before giving up with one notice per folder. */
export const MAX_TIMED_RETRIES = 3;
/** The native skip reason for another agent run in the folder; also shown when a finish finds the folder busy. */
export const AGENT_RUN_SKIP = 'Wait for the agent to finish first.';

const repaired = new Set<string>();
/** Manual sends per task, so a check that started before one can tell it is stale. */
const manualSends = new Map<string, number>();
/** Run starts per task, so a new run cancels pending retries and marks in-flight checks stale. */
const runStarts = new Map<string, number>();
/** Folders currently running a turn-check window, so two windows never overlap for one folder. */
const inFlightFolders = new Set<string>();
/** Folders where a turn ended while an earlier check was in flight, needing one follow-up pass. */
const deferredFolders = new Set<string>();
/** Run generation per folder: bumped whenever a run starts or ends there, so a check that overlapped any run
 * in its folder can tell and discard its result. */
const folderRuns = new Map<string, number>();
/** Folders whose last run end was stopped or failed: the tree may be half edited, so nothing starts a check or a
 * timed retry there until a run in the folder ends cleanly again. */
const uncleanFolders = new Set<string>();
/** The folder each session's checks belong to, so a run start can bump that folder's generation. */
const sessionFolders = new Map<string, string>();

function bumpFolderRuns(folder: string | undefined): void {
  if (!folder) return;
  folderRuns.set(folder, (folderRuns.get(folder) ?? 0) + 1);
}

const folderRunsNow = (folder: string): number => (folder ? folderRuns.get(folder) ?? 0 : 0);

/** A value read now, or a getter read again after the check finishes. */
type Live<T> = T | (() => T);
const read = <T>(value: Live<T>): T => (typeof value === 'function' ? (value as () => T)() : value);

interface PendingCheck {
  sessionId: string;
  folder: string;
  sends: number;
  runs: number;
  retrying: boolean;
  /** True when queued behind an in-flight check window before its own first check ran. */
  deferred: boolean;
  context?: ChecksContext;
}
const pending = new Map<string, PendingCheck>();

interface FolderHooks {
  folderBusy: Live<boolean>;
  contextFor: (sessionId: string) => ChecksContext;
}
const folderHooks = new Map<string, FolderHooks>();

interface FolderTimerState {
  timer: ReturnType<typeof setTimeout> | null;
  attempts: number;
}
const folderTimers = new Map<string, FolderTimerState>();

function clearFolderTimer(folder: string): void {
  const state = folderTimers.get(folder);
  if (!state) return;
  if (state.timer != null) clearTimeout(state.timer);
  folderTimers.delete(folder);
}

function resetFolderTimedAttempts(folder: string): void {
  if (!folder) return;
  const state = folderTimers.get(folder);
  if (state) state.attempts = 0;
}

function clearAllPending(): void {
  pending.clear();
  deferredFolders.clear();
  for (const folder of [...folderTimers.keys()]) clearFolderTimer(folder);
  folderRuns.clear();
  uncleanFolders.clear();
  sessionFolders.clear();
  if (!inFlightFolders.size) folderHooks.clear();
}

export function enabled(): boolean {
  try { return localStorage.getItem(KEY) === 'true'; } catch { return false; }
}

export function setEnabled(on: boolean): void {
  if (!on) clearAllPending();
  try { localStorage.setItem(KEY, String(on)); } catch { /* Kept for this window only. */ }
}

/** A message the user sent themselves restarts the repair budget for that task. */
export function noteManualSend(sessionId: string): void {
  repaired.delete(sessionId);
  const prev = pending.get(sessionId);
  pending.delete(sessionId);
  manualSends.set(sessionId, (manualSends.get(sessionId) ?? 0) + 1);
  if (prev?.folder) syncFolderTimer(prev.folder);
}

/** Starting a new run gives up any pending retry without clearing the repair budget, and bumps the folder's
 * run generation so a check in flight there is discarded. `folder` is the run's folder when known. */
export function noteRunStart(sessionId: string, folder?: string): void {
  const prev = pending.get(sessionId);
  pending.delete(sessionId);
  runStarts.set(sessionId, (runStarts.get(sessionId) ?? 0) + 1);
  const known = folder || prev?.folder || sessionFolders.get(sessionId);
  if (known) sessionFolders.set(sessionId, known);
  bumpFolderRuns(known);
  if (prev?.folder) syncFolderTimer(prev.folder);
}

/** Clears per-task state when a session is deleted. */
export function forgetSession(sessionId: string): void {
  repaired.delete(sessionId);
  const prev = pending.get(sessionId);
  pending.delete(sessionId);
  manualSends.delete(sessionId);
  runStarts.delete(sessionId);
  sessionFolders.delete(sessionId);
  if (prev?.folder) syncFolderTimer(prev.folder);
}

/** Whether a skipped or deferred check is currently waiting for this session's folder to free. */
export function hasPending(sessionId: string): boolean {
  return pending.has(sessionId);
}

export interface CheckReport {
  checked: boolean;
  name?: string;
  ok?: boolean;
  output?: string;
  reason?: string;
  skipped?: string;
}

export interface CheckoutTask {
  id: string;
  projectId?: string;
  worktreePath?: string | null;
  remoteDevice?: { id: string } | null;
}

/** Identifies the checkout folder a task shares with siblings; empty when unknown. */
export function checkoutKey(task: CheckoutTask | undefined, projectPath?: string): string {
  if (!task) return '';
  const path = (task.worktreePath || projectPath || '').replace(/[\\/]+$/, '');
  const scope = task.remoteDevice?.id ? `remote:${task.remoteDevice.id}:` : '';
  if (path) return `${scope}path:${path}`;
  if (task.projectId) return `${scope}project:${task.projectId}`;
  return `${scope}session:${task.id}`;
}

/** Pure decision: checks on, the check ran, it failed, and this session has no repair yet. */
export function shouldRepair(input: { on: boolean; report: CheckReport; alreadyRepaired: boolean }): boolean {
  return input.on && input.report.checked === true && input.report.ok === false && !input.alreadyRepaired;
}

/** Whether a finished run may be checked: not stopped, failed or limited as the window saw it (`ending`), and not
 * reported stopped or failed by the host (`outcome`), which covers stops from Connect, the overlay, the tray or
 * another window that this window never saw the start of. */
export function endedCleanly(ending: string | undefined, outcome: string | undefined): boolean {
  return !ending && (!outcome || outcome === 'successful');
}

export interface SkipDecision {
  /** Remember this session for retry once the folder frees. */
  rememberPending: boolean;
  /** Surface the neutral skip notice (suppressed when already pending or retrying). */
  notify: boolean;
}

/** Pure decision for a skipped report: remember once per turn and notify once while pending. */
export function decideSkip(input: { isRetry: boolean; alreadyPendingInFolder: boolean }): SkipDecision {
  if (input.isRetry) return { rememberPending: false, notify: false };
  return { rememberPending: true, notify: !input.alreadyPendingInFolder };
}

export interface PendingRetryEntry {
  sessionId: string;
  folder: string;
  retrying: boolean;
}

/** Pure selection: pending sessions in `folder` ready to retry now, none while the folder is busy. */
export function pendingRetriesForFolder(input: {
  on: boolean;
  folder: string;
  folderBusy: boolean;
  pending: Iterable<PendingRetryEntry>;
}): string[] {
  if (!input.on || !input.folder || input.folderBusy) return [];
  const ids: string[] = [];
  for (const entry of input.pending) {
    if (entry.folder === input.folder && !entry.retrying) ids.push(entry.sessionId);
  }
  return ids;
}

/** Formats the neutral skip toast for a check that will retry automatically once the folder frees. */
export function skipNotice(reason: string): string {
  const cleaned = reason.trim().replace(/\s*Try again\.?$/i, '').trim();
  return cleaned
    ? `Project checks will run when the folder is free. ${cleaned}`
    : 'Project checks will run when the folder is free.';
}

export interface RepairPromptOptions {
  /** True when the repair goes to a session other than the one whose turn just ended. */
  shared?: boolean;
}

const OWN_LEAD = 'Project checks failed after your last turn';
const SHARED_LEAD = 'Project checks are failing in this folder';
/** A sibling recipient did not just end the turn that was checked: the failures may be someone else's edits. */
const SHARED_NOTE = "The failures may come from another session's edits in this folder.";

/** The queued repair text; the failure output is already bounded natively. */
export function repairPrompt(report: CheckReport, options?: RepairPromptOptions): string {
  const name = report.name ?? 'project checks';
  const output = (report.output ?? '').trim();
  const lead = options?.shared ? `${SHARED_LEAD} (${name}). ${SHARED_NOTE}` : `${OWN_LEAD} (${name}).`;
  return `${lead} Fix the failures before anything else; do not start new work.${output ? `\n\n\`\`\`\n${output}\n\`\`\`` : ''}`;
}

/** Whether queued text is the checker's own repair prompt, as a queued message may outlive the window that queued it. */
export function isRepairPrompt(text: string): boolean {
  return text.startsWith(`${OWN_LEAD} (`) || text.startsWith(`${SHARED_LEAD} (`);
}

/** The one neutral notice a folder gets when its bounded timed retries are exhausted. */
export const GIVE_UP_NOTICE = 'Project checks were skipped: the folder stayed busy.';

export interface ChecksContext {
  call: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  /** The finished task, when it is an ordinary project task. */
  task: Live<CheckoutTask | undefined>;
  /** Shared folder/checkout identifier; defaults to `checkoutKey(task)`. */
  folder?: Live<string | undefined>;
  isTeam: Live<boolean>;
  isBot: Live<boolean>;
  /** True in connected browser tabs (`webMode`); only the desktop window runs checks. */
  webMode?: boolean;
  /** Pass getters: they are read again after the check, which can take two minutes. */
  isRunning: Live<boolean>;
  queued: Live<number>;
  /** Permission mode; plan and read-only tasks are never checked. */
  mode?: Live<string | undefined>;
  /** Archived tasks, tasks at the completed stage, tasks whose queue is held and tasks at a usage limit are
   * neither checked nor repaired: a repair queued there could not start. */
  archived?: Live<boolean>;
  completed?: Live<boolean>;
  queueHeld?: Live<boolean>;
  limited?: Live<boolean>;
  /** Called after the repair joins the queue, so the idle task starts on it. */
  onQueued(sessionId: string, entry?: unknown): void;
  onSkipped?(reason: string): void;
  /** Called once per folder when the bounded timed retries give up, with `GIVE_UP_NOTICE`. */
  onGivenUp?(notice: string): void;
  onError(error: unknown): void;
}

export interface AfterRunOptions {
  /** True when retrying a previously skipped check after the folder freed. */
  retry?: boolean;
}

const READ_ONLY = new Set(['plan', 'read-only', 'readonly']);

function idle(context: ChecksContext): boolean {
  return !read(context.isRunning) && read(context.queued) === 0 && !READ_ONLY.has(read(context.mode) ?? '');
}

/** Task states that never take a check or a repair: a repair queued there would not start. */
function unavailable(context: ChecksContext): boolean {
  return [context.archived, context.completed, context.queueHeld, context.limited].some(flag => flag ? read(flag) : false);
}

function eligible(context: ChecksContext): boolean {
  const task = read(context.task);
  return Boolean(task) && !task?.remoteDevice && !context.webMode && !read(context.isTeam) && !read(context.isBot) && idle(context) && !unavailable(context);
}

function contextFolder(context: ChecksContext): string {
  return read(context.folder) ?? checkoutKey(read(context.task));
}

function hasPendingInFolder(folder: string): boolean {
  if (!folder) return false;
  for (const entry of pending.values()) {
    if (entry.folder === folder) return true;
  }
  return false;
}

function hasSkippedPendingInFolder(folder: string): boolean {
  if (!folder) return false;
  for (const entry of pending.values()) {
    if (entry.folder === folder && !entry.deferred) return true;
  }
  return false;
}

function pendingEntriesInFolder(folder: string): PendingCheck[] {
  if (!folder) return [];
  const entries: PendingCheck[] = [];
  for (const entry of pending.values()) {
    if (entry.folder === folder) entries.push(entry);
  }
  return entries;
}

/** One neutral notice per folder when its timed retries are exhausted: the first context that listens gets it. */
function notifyGivenUp(contexts: Iterable<ChecksContext | undefined>): void {
  for (const context of contexts) {
    if (context?.onGivenUp) {
      context.onGivenUp(GIVE_UP_NOTICE);
      return;
    }
  }
}

const contextsFor = (folder: string, entries: PendingCheck[]): Array<ChecksContext | undefined> =>
  entries.map(entry => resolveContext(folder, entry.sessionId, entry.context));

function resolveContext(folder: string, sessionId: string, fallback?: ChecksContext): ChecksContext | undefined {
  const hooks = folder ? folderHooks.get(folder) : undefined;
  if (hooks) return hooks.contextFor(sessionId);
  return fallback;
}

function isFolderBusy(folder: string): boolean {
  if (!folder) return false;
  const hooks = folderHooks.get(folder);
  if (hooks && read(hooks.folderBusy)) return true;
  for (const entry of pending.values()) {
    if (entry.folder === folder && entry.context && read(entry.context.isRunning)) return true;
  }
  return false;
}

function syncFolderTimer(folder: string): void {
  if (!enabled()) {
    clearAllPending();
    return;
  }
  if (!folder || !hasPendingInFolder(folder)) {
    clearFolderTimer(folder);
    if (folder && !inFlightFolders.has(folder)) folderHooks.delete(folder);
    return;
  }
  // A stopped or failed run leaves the tree half edited: its pending sessions wait for the next clean run end,
  // so no timed retry is armed for that folder meanwhile.
  if (uncleanFolders.has(folder)) {
    clearFolderTimer(folder);
    return;
  }
  if (inFlightFolders.has(folder)) {
    const existing = folderTimers.get(folder);
    if (existing?.timer != null) {
      clearTimeout(existing.timer);
      existing.timer = null;
    }
    return;
  }
  const state = folderTimers.get(folder) ?? { timer: null, attempts: 0 };
  if (state.attempts >= MAX_TIMED_RETRIES) {
    const entries = pendingEntriesInFolder(folder);
    for (const entry of entries) pending.delete(entry.sessionId);
    clearFolderTimer(folder);
    // The live contexts are resolved before the folder's hooks go, so the notice reaches the window's listener.
    const contexts = contextsFor(folder, entries);
    folderHooks.delete(folder);
    notifyGivenUp(contexts);
    return;
  }
  if (state.timer != null) return;
  const timer = setTimeout(() => {
    const current = folderTimers.get(folder);
    if (current) current.timer = null;
    void runTimedRetry(folder);
  }, TIMED_RETRY_MS);
  (timer as { unref?: () => void })?.unref?.();
  state.timer = timer;
  folderTimers.set(folder, state);
}

interface FolderCheckExecution {
  sessionId: string;
  context: ChecksContext;
  folder: string;
  isRetry: boolean;
  isTimedRetry: boolean;
  giveUpOnSkip: boolean;
  justEndedId: string | undefined;
  folderPending: PendingCheck[];
}

interface PassOutcome {
  followUp: boolean;
  preserveTimedRetry: boolean;
  staleSessionRunning: boolean;
}

async function executeSinglePass(exec: FolderCheckExecution): Promise<PassOutcome> {
  const { sessionId, context, folder, isRetry, isTimedRetry, giveUpOnSkip, justEndedId, folderPending } = exec;
  const sends = manualSends.get(sessionId) ?? 0;
  const runs = runStarts.get(sessionId) ?? 0;
  const hadSkippedAtStart = folderPending.some(entry => !entry.deferred);
  const clearSnapshot = () => {
    for (const entry of folderPending) {
      if (pending.get(entry.sessionId) === entry) pending.delete(entry.sessionId);
    }
  };
  const clearOwnIfSame = () => {
    const current = pending.get(sessionId);
    if (current && current.sends === sends && current.runs === runs) pending.delete(sessionId);
  };
  const releaseSiblings = () => {
    for (const entry of folderPending) {
      if (entry.sessionId === sessionId) continue;
      if (pending.get(entry.sessionId) !== entry) continue;
      if ((manualSends.get(entry.sessionId) ?? 0) !== entry.sends || (runStarts.get(entry.sessionId) ?? 0) !== entry.runs) {
        pending.delete(entry.sessionId);
      } else {
        entry.retrying = false;
      }
    }
  };
  if (folder) inFlightFolders.add(folder);
  if (isRetry) {
    for (const entry of folderPending) entry.retrying = true;
  }
  const stale = () =>
    !enabled()
    || !eligible(context)
    || (manualSends.get(sessionId) ?? 0) !== sends
    || (runStarts.get(sessionId) ?? 0) !== runs;
  try {
    let report: CheckReport;
    // The folder's run generation now: a run that starts or ends in the folder while the check runs changes the
    // tree under it, even if it is over before the check returns.
    const runsAtStart = folderRunsNow(folder);
    try {
      report = await context.call<CheckReport>('run_turn_checks', { sessionId });
    } catch (error) {
      clearOwnIfSame();
      if (!enabled()) clearAllPending();
      else releaseSiblings();
      const staleRunning = Boolean(read(context.isRunning));
      context.onError(error);
      return {
        followUp: enabled() && hasPendingInFolder(folder),
        preserveTimedRetry: isTimedRetry && !giveUpOnSkip,
        staleSessionRunning: staleRunning,
      };
    }
    if (stale()) {
      if (!enabled()) {
        clearAllPending();
        return { followUp: false, preserveTimedRetry: false, staleSessionRunning: false };
      }
      const staleRunning = Boolean(read(context.isRunning));
      clearOwnIfSame();
      releaseSiblings();
      return {
        followUp: hasPendingInFolder(folder),
        preserveTimedRetry: isTimedRetry && !giveUpOnSkip,
        staleSessionRunning: staleRunning,
      };
    }
    if (!report.checked && report.skipped) {
      const decision = decideSkip({
        isRetry,
        alreadyPendingInFolder: hadSkippedAtStart || hasSkippedPendingInFolder(folder),
      });
      if (isRetry) {
        if (giveUpOnSkip) {
          clearSnapshot();
          clearOwnIfSame();
          if (isTimedRetry) notifyGivenUp([context, ...contextsFor(folder, folderPending)]);
        } else {
          releaseSiblings();
          const own = pending.get(sessionId);
          if (own && own.sends === sends && own.runs === runs) own.retrying = false;
        }
      } else if (decision.rememberPending) {
        pending.set(sessionId, { sessionId, folder, sends, runs, retrying: false, deferred: false, context });
        resetFolderTimedAttempts(folder);
      }
      for (const entry of pendingEntriesInFolder(folder)) {
        if (entry.deferred) {
          entry.deferred = false;
          resetFolderTimedAttempts(folder);
        }
      }
      if (folder) deferredFolders.delete(folder);
      if (decision.notify) context.onSkipped?.(report.skipped);
      return { followUp: false, preserveTimedRetry: false, staleSessionRunning: false };
    }
    if (folder && (folderRunsNow(folder) !== runsAtStart || isFolderBusy(folder))) {
      // A run started or ended in this folder while the check ran, or one is active now, so the result describes
      // a tree that was changing: it is neither shared nor repaired. Every session of this pass stays pending for
      // the next clean run end in this folder; a clean end that already happened during the check deferred its
      // follow-up pass to now, and the folder being busy holds that pass until the run is over.
      for (const entry of folderPending) {
        if (pending.get(entry.sessionId) === entry) entry.retrying = false;
      }
      if (!pending.has(sessionId)) {
        pending.set(sessionId, { sessionId, folder, sends, runs, retrying: false, deferred: false, context });
      }
      resetFolderTimedAttempts(folder);
      return { followUp: deferredFolders.has(folder), preserveTimedRetry: false, staleSessionRunning: false };
    }
    const validSiblings: Array<{ id: string; context: ChecksContext }> = [];
    for (const entry of folderPending) {
      if (entry.sessionId === sessionId) continue;
      if (pending.get(entry.sessionId) !== entry) continue;
      if ((manualSends.get(entry.sessionId) ?? 0) !== entry.sends || (runStarts.get(entry.sessionId) ?? 0) !== entry.runs) continue;
      const siblingContext = resolveContext(folder, entry.sessionId, entry.context);
      if (!siblingContext || !eligible(siblingContext)) continue;
      const siblingFolder = contextFolder(siblingContext);
      if (folder && siblingFolder && siblingFolder !== folder) continue;
      validSiblings.push({ id: entry.sessionId, context: siblingContext });
    }
    // Share this single result across every pending session captured in this pass.
    clearSnapshot();
    clearOwnIfSame();
    if (report.checked && report.ok) {
      repaired.delete(sessionId);
      for (const entry of folderPending) repaired.delete(entry.sessionId);
    }
    if (enabled() && report.checked === true && report.ok === false) {
      const candidates: Array<{ id: string; context: ChecksContext }> = [
        { id: sessionId, context },
        ...validSiblings,
      ];
      const recipient = candidates.find(candidate =>
        shouldRepair({ on: enabled(), report, alreadyRepaired: repaired.has(candidate.id) })
      );
      if (recipient) {
        const shared = recipient.id !== justEndedId;
        repaired.add(recipient.id);
        try {
          const entry = await recipient.context.call('queue_add', {
            sessionId: recipient.id,
            text: repairPrompt(report, { shared }),
            attachments: [],
          });
          recipient.context.onQueued(recipient.id, entry);
          // The repair is about to start a run in this folder: a check still in flight elsewhere must not use it.
          bumpFolderRuns(folder);
        } catch (error) {
          repaired.delete(recipient.id);
          recipient.context.onError(error);
        }
      }
    }
    return {
      followUp: enabled() && Boolean(folder && (deferredFolders.has(folder) || hasPendingInFolder(folder))),
      preserveTimedRetry: false,
      staleSessionRunning: false,
    };
  } finally {
    if (folder) inFlightFolders.delete(folder);
  }
}

function selectFirstEligiblePending(folder: string): { entry: PendingCheck; context: ChecksContext } | undefined {
  const ids = pendingRetriesForFolder({ on: true, folder, folderBusy: false, pending: pending.values() });
  for (const id of ids) {
    const entry = pending.get(id);
    if (!entry) continue;
    const sends = manualSends.get(id) ?? 0;
    const runs = runStarts.get(id) ?? 0;
    const context = resolveContext(folder, id, entry.context);
    if (!context || !eligible(context) || entry.sends !== sends || entry.runs !== runs) {
      if (pending.get(id) === entry) pending.delete(id);
      continue;
    }
    return { entry, context };
  }
  return undefined;
}

function nextFollowUpPass(
  folder: string,
  preserveTimedRetry: boolean,
  staleSessionRunning: boolean,
): FolderCheckExecution | undefined {
  if (!enabled()) {
    clearAllPending();
    return undefined;
  }
  if (!folder || inFlightFolders.has(folder)) return undefined;
  if (staleSessionRunning || isFolderBusy(folder)) {
    for (const entry of pendingEntriesInFolder(folder)) {
      if (entry.deferred) entry.deferred = false;
    }
    return undefined;
  }
  const chosen = selectFirstEligiblePending(folder);
  if (!chosen) return undefined;
  if (chosen.entry.deferred) {
    if (pending.get(chosen.entry.sessionId) === chosen.entry) {
      pending.delete(chosen.entry.sessionId);
    }
    const remaining = pendingEntriesInFolder(folder);
    const hasOtherDeferred = remaining.some(item => item.deferred);
    for (const item of remaining) item.deferred = false;
    return {
      sessionId: chosen.entry.sessionId,
      context: chosen.context,
      folder,
      isRetry: false,
      isTimedRetry: false,
      giveUpOnSkip: false,
      justEndedId: hasOtherDeferred ? undefined : chosen.entry.sessionId,
      folderPending: remaining,
    };
  }
  const attempts = folderTimers.get(folder)?.attempts ?? 1;
  return {
    sessionId: chosen.entry.sessionId,
    context: chosen.context,
    folder,
    isRetry: true,
    isTimedRetry: preserveTimedRetry,
    giveUpOnSkip: preserveTimedRetry ? attempts >= MAX_TIMED_RETRIES : true,
    justEndedId: undefined,
    folderPending: pendingEntriesInFolder(folder),
  };
}

async function runFolderCoordinator(initial: FolderCheckExecution): Promise<void> {
  let current: FolderCheckExecution | undefined = initial;
  try {
    while (current) {
      const { folder } = current;
      if (folder) deferredFolders.delete(folder);
      const outcome = await executeSinglePass(current);
      if (!outcome.followUp || !folder) break;
      current = nextFollowUpPass(folder, outcome.preserveTimedRetry, outcome.staleSessionRunning);
    }
  } finally {
    if (initial.folder) syncFolderTimer(initial.folder);
  }
}

async function runTimedRetry(folder: string): Promise<void> {
  if (!enabled()) {
    clearAllPending();
    return;
  }
  if (!folder || !hasPendingInFolder(folder) || uncleanFolders.has(folder)) {
    clearFolderTimer(folder);
    return;
  }
  if (inFlightFolders.has(folder) || isFolderBusy(folder)) {
    syncFolderTimer(folder);
    return;
  }
  const state = folderTimers.get(folder) ?? { timer: null, attempts: 0 };
  state.attempts += 1;
  folderTimers.set(folder, state);
  const giveUpOnSkip = state.attempts >= MAX_TIMED_RETRIES;
  const chosen = selectFirstEligiblePending(folder);
  if (!chosen) {
    syncFolderTimer(folder);
    return;
  }
  const wasDeferred = chosen.entry.deferred;
  if (wasDeferred && pending.get(chosen.entry.sessionId) === chosen.entry) {
    pending.delete(chosen.entry.sessionId);
  }
  await runFolderCoordinator({
    sessionId: chosen.entry.sessionId,
    context: chosen.context,
    folder,
    isRetry: !wasDeferred,
    isTimedRetry: !wasDeferred,
    giveUpOnSkip: wasDeferred ? false : giveUpOnSkip,
    justEndedId: undefined,
    folderPending: pendingEntriesInFolder(folder),
  });
}

/** Runs the checkout's fast check after a clean turn, sharing the result with pending sessions in the folder
 * and queuing at most one repair on failure. */
export async function afterRun(sessionId: string, context: ChecksContext, options: AfterRunOptions = {}): Promise<void> {
  const isRetry = Boolean(options.retry);
  const pendingEntry = isRetry ? pending.get(sessionId) : undefined;
  const clearOwnPending = () => {
    if (isRetry && pendingEntry && pending.get(sessionId) === pendingEntry) {
      pending.delete(sessionId);
      if (pendingEntry.folder) syncFolderTimer(pendingEntry.folder);
    }
  };
  if (!enabled()) {
    clearAllPending();
    return;
  }
  if (!eligible(context)) {
    clearOwnPending();
    return;
  }
  const sends = manualSends.get(sessionId) ?? 0;
  const runs = runStarts.get(sessionId) ?? 0;
  if (isRetry && pendingEntry && (pendingEntry.sends !== sends || pendingEntry.runs !== runs)) {
    clearOwnPending();
    return;
  }
  const folder = contextFolder(context);
  if (folder) {
    // A clean turn ended in this folder: a check in flight there overlapped a run, and the folder is safe to check.
    sessionFolders.set(sessionId, folder);
    bumpFolderRuns(folder);
    uncleanFolders.delete(folder);
  }
  if (folder && inFlightFolders.has(folder)) {
    if (!isRetry) {
      pending.set(sessionId, { sessionId, folder, sends, runs, retrying: false, deferred: true, context });
      deferredFolders.add(folder);
    }
    return;
  }
  await runFolderCoordinator({
    sessionId,
    context,
    folder,
    isRetry,
    isTimedRetry: false,
    giveUpOnSkip: isRetry,
    justEndedId: isRetry ? undefined : sessionId,
    folderPending: pendingEntriesInFolder(folder),
  });
}

/** Runs at most one check for the first eligible pending session in `folder` once no agent run holds it,
 * sharing that single result with every pending session of that folder. Never runs while the folder's last run
 * end was stopped or failed: its tree may be half edited until a run there ends cleanly. */
export async function retryFolder(
  folder: string,
  folderBusy: Live<boolean>,
  contextFor: (sessionId: string) => ChecksContext,
): Promise<void> {
  if (!enabled()) {
    clearAllPending();
    return;
  }
  if (folder) folderHooks.set(folder, { folderBusy, contextFor });
  if (!folder || read(folderBusy) || uncleanFolders.has(folder)) {
    if (folder) syncFolderTimer(folder);
    return;
  }
  if (inFlightFolders.has(folder)) {
    if (hasPendingInFolder(folder)) deferredFolders.add(folder);
    return;
  }
  const chosen = selectFirstEligiblePending(folder);
  if (!chosen) {
    syncFolderTimer(folder);
    return;
  }
  const wasDeferred = chosen.entry.deferred;
  if (wasDeferred && pending.get(chosen.entry.sessionId) === chosen.entry) {
    pending.delete(chosen.entry.sessionId);
  }
  await runFolderCoordinator({
    sessionId: chosen.entry.sessionId,
    context: chosen.context,
    folder,
    isRetry: !wasDeferred,
    isTimedRetry: false,
    giveUpOnSkip: !wasDeferred,
    justEndedId: undefined,
    folderPending: pendingEntriesInFolder(folder),
  });
}

export interface FinishFolderInput {
  sessionId: string;
  folder: string;
  runOwn: boolean;
  folderBusy: Live<boolean>;
  contextFor: (sessionId: string) => ChecksContext;
}

/** Handles a run ending in `folder`: a clean finish (`runOwn`) runs at most one check per idle window (the ended
 * task's own check when due, otherwise the first eligible pending session) and shares the result across the
 * folder; a stopped or failed run runs nothing, schedules no follow-up or timed retry, and leaves pending
 * sessions for the next clean run end there. */
export async function finishFolder(input: FinishFolderInput): Promise<void> {
  if (!enabled()) {
    clearAllPending();
    return;
  }
  const ownContext = input.runOwn ? input.contextFor(input.sessionId) : undefined;
  const ownEligible = Boolean(ownContext && eligible(ownContext));
  const ownTask = ownContext ? read(ownContext.task) : undefined;
  const folder = input.folder || (ownContext && ownTask ? contextFolder(ownContext) : '');
  if (folder) {
    folderHooks.set(folder, { folderBusy: input.folderBusy, contextFor: input.contextFor });
    sessionFolders.set(input.sessionId, folder);
    // A run just ended here, so a check in flight in this folder overlapped it and must drop its result.
    bumpFolderRuns(folder);
    if (input.runOwn) uncleanFolders.delete(folder);
    else uncleanFolders.add(folder);
  }
  if (!input.runOwn) {
    // A stopped or failed run may leave the tree half edited, so its finish never checks the folder, queues no
    // repair to an idle sibling and defers no follow-up to a check in flight: pending sessions wait for the next
    // clean run end here, so the timed retry is cleared rather than armed.
    if (folder) clearFolderTimer(folder);
    return;
  }
  if (folder && inFlightFolders.has(folder)) {
    if (ownEligible && ownContext) {
      const sends = manualSends.get(input.sessionId) ?? 0;
      const runs = runStarts.get(input.sessionId) ?? 0;
      pending.set(input.sessionId, {
        sessionId: input.sessionId,
        folder,
        sends,
        runs,
        retrying: false,
        deferred: true,
        context: ownContext,
      });
      deferredFolders.add(folder);
    } else if (hasPendingInFolder(folder)) {
      deferredFolders.add(folder);
    }
    return;
  }
  if (ownEligible && ownContext) {
    const sends = manualSends.get(input.sessionId) ?? 0;
    const runs = runStarts.get(input.sessionId) ?? 0;
    if (folder && read(input.folderBusy)) {
      // Another run holds the folder (or the ended task's own queued message is about to start): a check now could
      // only be skipped or overlap that run, so the session waits as pending, with the same single notice, for
      // that run's end.
      const decision = decideSkip({ isRetry: false, alreadyPendingInFolder: hasSkippedPendingInFolder(folder) });
      pending.set(input.sessionId, { sessionId: input.sessionId, folder, sends, runs, retrying: false, deferred: false, context: ownContext });
      resetFolderTimedAttempts(folder);
      if (decision.notify) ownContext.onSkipped?.(AGENT_RUN_SKIP);
      syncFolderTimer(folder);
      return;
    }
    await runFolderCoordinator({
      sessionId: input.sessionId,
      context: ownContext,
      folder,
      isRetry: false,
      isTimedRetry: false,
      giveUpOnSkip: false,
      justEndedId: input.sessionId,
      folderPending: pendingEntriesInFolder(folder),
    });
    return;
  }
  // The run ended cleanly but the ended task takes no check of its own (a team, plan mode, a held queue...):
  // the first eligible pending session in the folder is checked instead.
  await retryFolder(folder, input.folderBusy, input.contextFor);
}
