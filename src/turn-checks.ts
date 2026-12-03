//! Optional turn-end project checks: Settings → Agents turns them on, and a
//! failing check queues one fix-it message through the ordinary message
//! queue, where the user sees and can edit or cancel it. One repair per run:
//! a repair turn's own failure waits for the user instead of looping.
//! When another run or checkout operation holds the folder, the skipped check
//! waits once for that folder to free and runs at most one check per folder
//! idle window, sharing that result across pending sessions without stacking
//! toasts or repairs.

const KEY = 'pandacode.turnChecks';
const repaired = new Set<string>();
/** Manual sends per task, so a check that started before one can tell it is stale. */
const manualSends = new Map<string, number>();
/** Run starts per task, so a new run cancels pending retries and marks in-flight checks stale. */
const runStarts = new Map<string, number>();
/** Folders currently running a turn-check window, so two windows never overlap for one folder. */
const inFlightFolders = new Set<string>();

interface PendingCheck {
  sessionId: string;
  folder: string;
  sends: number;
  runs: number;
  retrying: boolean;
}
const pending = new Map<string, PendingCheck>();

export function enabled(): boolean {
  try { return localStorage.getItem(KEY) === 'true'; } catch { return false; }
}

export function setEnabled(on: boolean): void {
  if (!on) pending.clear();
  try { localStorage.setItem(KEY, String(on)); } catch { /* Kept for this window only. */ }
}

/** A message the user sent themselves restarts the repair budget for that task. */
export function noteManualSend(sessionId: string): void {
  repaired.delete(sessionId);
  pending.delete(sessionId);
  manualSends.set(sessionId, (manualSends.get(sessionId) ?? 0) + 1);
}

/** Starting a new run gives up any pending retry without clearing the repair budget. */
export function noteRunStart(sessionId: string): void {
  pending.delete(sessionId);
  runStarts.set(sessionId, (runStarts.get(sessionId) ?? 0) + 1);
}

/** Clears per-task state when a session is deleted. */
export function forgetSession(sessionId: string): void {
  repaired.delete(sessionId);
  pending.delete(sessionId);
  manualSends.delete(sessionId);
  runStarts.delete(sessionId);
}

/** Whether a skipped check is currently waiting for this session's folder to free. */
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

/** Pure decision: checks on, the check ran, it failed, and this run has no repair yet. */
export function shouldRepair(input: { on: boolean; report: CheckReport; alreadyRepaired: boolean }): boolean {
  return input.on && input.report.checked === true && input.report.ok === false && !input.alreadyRepaired;
}

export interface SkipDecision {
  /** Remember this session for one retry once the folder frees. */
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

/** The queued repair text; the failure output is already bounded natively. */
export function repairPrompt(report: CheckReport): string {
  const name = report.name ?? 'project checks';
  const output = (report.output ?? '').trim();
  return `Project checks failed after your last turn (${name}). Fix the failures before anything else; do not start new work.${output ? `\n\n\`\`\`\n${output}\n\`\`\`` : ''}`;
}

/** A value read now, or a getter read again after the check finishes. */
type Live<T> = T | (() => T);
const read = <T>(value: Live<T>): T => (typeof value === 'function' ? (value as () => T)() : value);

export interface ChecksContext {
  call: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  /** The finished task, when it is an ordinary project task. */
  task: CheckoutTask | undefined;
  /** Shared folder/checkout identifier; defaults to `checkoutKey(task)`. */
  folder?: string;
  isTeam: boolean;
  isBot: boolean;
  /** Pass getters: they are read again after the check, which can take two minutes. */
  isRunning: Live<boolean>;
  queued: Live<number>;
  /** Permission mode; plan and read-only tasks are never checked. */
  mode?: Live<string | undefined>;
  /** Called after the repair joins the queue, so the idle task starts on it. */
  onQueued(sessionId: string): void;
  onSkipped(reason: string): void;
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

function eligible(context: ChecksContext): boolean {
  return Boolean(context.task) && !context.isTeam && !context.isBot && idle(context);
}

function hasPendingInFolder(folder: string): boolean {
  if (!folder) return false;
  for (const entry of pending.values()) {
    if (entry.folder === folder) return true;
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

interface FolderCheckExecution {
  sessionId: string;
  context: ChecksContext;
  folder: string;
  isRetry: boolean;
  folderPending: PendingCheck[];
}

async function executeFolderCheck(exec: FolderCheckExecution): Promise<void> {
  const { sessionId, context, folder, isRetry, folderPending } = exec;
  const sends = manualSends.get(sessionId) ?? 0;
  const runs = runStarts.get(sessionId) ?? 0;
  const hadPendingAtStart = folderPending.length > 0;
  const clearSnapshot = () => {
    for (const entry of folderPending) {
      if (pending.get(entry.sessionId) === entry) pending.delete(entry.sessionId);
    }
  };
  const clearOwnIfSame = () => {
    const current = pending.get(sessionId);
    if (current && current.sends === sends && current.runs === runs) pending.delete(sessionId);
  };
  if (folder) inFlightFolders.add(folder);
  if (isRetry) {
    for (const entry of folderPending) entry.retrying = true;
  }
  const stale = () =>
    !enabled()
    || !idle(context)
    || (manualSends.get(sessionId) ?? 0) !== sends
    || (runStarts.get(sessionId) ?? 0) !== runs;
  try {
    let report: CheckReport;
    try {
      report = await context.call<CheckReport>('run_turn_checks', { sessionId });
    } catch (error) {
      if (isRetry) clearSnapshot();
      else clearOwnIfSame();
      context.onError(error);
      return;
    }
    if (stale()) {
      if (!enabled()) pending.clear();
      else if (isRetry) clearSnapshot();
      else clearOwnIfSame();
      return; // The task moved on while the check ran: drop the late result.
    }
    if (!report.checked && report.skipped) {
      const decision = decideSkip({
        isRetry,
        alreadyPendingInFolder: hadPendingAtStart || hasPendingInFolder(folder),
      });
      if (isRetry) {
        clearSnapshot();
      } else if (decision.rememberPending) {
        pending.set(sessionId, { sessionId, folder, sends, runs, retrying: false });
      }
      if (decision.notify) context.onSkipped?.(report.skipped);
      return;
    }
    // Share this single result across every pending session in the folder.
    clearSnapshot();
    clearOwnIfSame();
    if (report.checked && report.ok) {
      repaired.delete(sessionId);
      for (const entry of folderPending) repaired.delete(entry.sessionId);
    }
    if (!shouldRepair({ on: enabled(), report, alreadyRepaired: repaired.has(sessionId) })) return;
    repaired.add(sessionId);
    try {
      await context.call('queue_add', { sessionId, text: repairPrompt(report), attachments: [] });
      context.onQueued(sessionId);
    } catch (error) {
      repaired.delete(sessionId);
      context.onError(error);
    }
  } finally {
    if (folder) inFlightFolders.delete(folder);
  }
}

/** Runs the checkout's fast check after a clean turn, sharing the result with pending sessions in the folder
 * and queuing at most one repair on failure. */
export async function afterRun(sessionId: string, context: ChecksContext, options: AfterRunOptions = {}): Promise<void> {
  const isRetry = Boolean(options.retry);
  const pendingEntry = isRetry ? pending.get(sessionId) : undefined;
  const clearOwnPending = () => {
    if (isRetry && pendingEntry && pending.get(sessionId) === pendingEntry) pending.delete(sessionId);
  };
  if (!enabled() || !eligible(context)) {
    clearOwnPending();
    return;
  }
  const sends = manualSends.get(sessionId) ?? 0;
  const runs = runStarts.get(sessionId) ?? 0;
  if (isRetry && pendingEntry && (pendingEntry.sends !== sends || pendingEntry.runs !== runs)) {
    clearOwnPending();
    return;
  }
  const folder = context.folder ?? checkoutKey(context.task);
  if (folder && inFlightFolders.has(folder)) return;
  await executeFolderCheck({
    sessionId,
    context,
    folder,
    isRetry,
    folderPending: pendingEntriesInFolder(folder),
  });
}

/** Runs at most one check for the first eligible pending session in `folder` once no agent run holds it,
 * sharing that single result with every pending session of that folder. */
export async function retryFolder(
  folder: string,
  folderBusy: boolean,
  contextFor: (sessionId: string) => ChecksContext,
): Promise<void> {
  if (!enabled()) {
    pending.clear();
    return;
  }
  if (!folder || folderBusy || inFlightFolders.has(folder)) return;
  const ids = pendingRetriesForFolder({ on: true, folder, folderBusy, pending: pending.values() });
  if (!ids.length) return;
  let chosenId: string | undefined;
  let chosenContext: ChecksContext | undefined;
  for (const id of ids) {
    const entry = pending.get(id);
    if (!entry) continue;
    const sends = manualSends.get(id) ?? 0;
    const runs = runStarts.get(id) ?? 0;
    const context = contextFor(id);
    if (!eligible(context) || entry.sends !== sends || entry.runs !== runs) {
      pending.delete(id);
      continue;
    }
    chosenId = id;
    chosenContext = context;
    break;
  }
  if (!chosenId || !chosenContext) return;
  await executeFolderCheck({
    sessionId: chosenId,
    context: chosenContext,
    folder,
    isRetry: true,
    folderPending: pendingEntriesInFolder(folder),
  });
}

export interface FinishFolderInput {
  sessionId: string;
  folder: string;
  runOwn: boolean;
  folderBusy: boolean;
  contextFor: (sessionId: string) => ChecksContext;
}

/** Handles a turn finishing in `folder`: runs at most one check per idle window (the ended task's own
 * check when due, otherwise the first eligible pending session) and shares the result across the folder. */
export async function finishFolder(input: FinishFolderInput): Promise<void> {
  if (!enabled()) {
    pending.clear();
    return;
  }
  const ownContext = input.runOwn ? input.contextFor(input.sessionId) : undefined;
  const ownEligible = Boolean(ownContext && eligible(ownContext));
  const folder = input.folder || (ownContext?.task ? (ownContext.folder ?? checkoutKey(ownContext.task)) : '');
  if (folder && inFlightFolders.has(folder)) return;
  if (ownEligible && ownContext) {
    await executeFolderCheck({
      sessionId: input.sessionId,
      context: ownContext,
      folder,
      isRetry: false,
      folderPending: pendingEntriesInFolder(folder),
    });
    return;
  }
  await retryFolder(folder, input.folderBusy, input.contextFor);
}
