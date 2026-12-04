//! Pure types, predicates, notice constants and prompt formatters for turn-end project checks
//! and transient checkout-operation launch refusals. Kept separate from `turn-checks.ts` so policy
//! decisions stay side-effect free and testable in isolation.

/** Bounded retry cadence when a non-agent blocker (operation, shutting-down run, console) skipped a check. */
export const TIMED_RETRY_MS = 20_000;
/** Maximum timed retry attempts per idle folder window before giving up with one notice per folder. */
export const MAX_TIMED_RETRIES = 3;
/** The native skip reason for another agent run in the folder; also shown when a finish finds the folder busy. */
export const AGENT_RUN_SKIP = 'Wait for the agent to finish first.';
/** Native checkout-operation refusal (`checkout_busy::OPERATION_RUNNING`). */
export const OPERATION_SKIP = 'Wait for the active operation in this folder to finish first.';
/** Legacy checkout-operation launch refusal (`lib.rs` / `task_controls.rs` `CHECKOUT_RESERVED`). */
export const LEGACY_OPERATION_REFUSAL = 'A worktree operation is in progress for this checkout. Try again once it finishes.';
/** The one neutral notice a folder gets when its bounded timed retries are exhausted. */
export const GIVE_UP_NOTICE = 'Project checks were skipped: the folder stayed busy.';

/** A value read now, or a getter read again after the check finishes. */
export type Live<T> = T | (() => T);
export const readLive = <T>(value: Live<T>): T => (typeof value === 'function' ? (value as () => T)() : value);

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

export interface FinishFolderInput {
  sessionId: string;
  folder: string;
  runOwn: boolean;
  folderBusy: Live<boolean>;
  contextFor: (sessionId: string) => ChecksContext;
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

const READ_ONLY = new Set(['plan', 'read-only', 'readonly']);

function idle(context: ChecksContext): boolean {
  return !readLive(context.isRunning) && readLive(context.queued) === 0 && !READ_ONLY.has(readLive(context.mode) ?? '');
}

/** Task states that never take a check or a repair: a repair queued there would not start. */
function unavailable(context: ChecksContext): boolean {
  return [context.archived, context.completed, context.queueHeld, context.limited].some(flag => flag ? readLive(flag) : false);
}

export function eligible(context: ChecksContext): boolean {
  const task = readLive(context.task);
  return Boolean(task) && !task?.remoteDevice && !context.webMode && !readLive(context.isTeam) && !readLive(context.isBot) && idle(context) && !unavailable(context);
}

export function contextFolder(context: ChecksContext): string {
  return readLive(context.folder) ?? checkoutKey(readLive(context.task));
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

/** Whether a team transitioning from active to idle ended cleanly (`ready` or `completed`, with Council not asking):
 * a pause, an interruption, a failure or Council asking for input may leave the tree half edited. */
export function teamEndedCleanly(status: string | undefined, councilState?: string | null): boolean {
  return (status === 'ready' || status === 'completed') && councilState !== 'asking';
}

/** Whether a send refusal is the transient folder-operation reservation that a queued follow-up should wait out and
 * retry without pausing the queue (matching both `OPERATION_RUNNING` and the earlier launch wording). */
export function isOperationBusyRefusal(message: string): boolean {
  const trimmed = message.replace(/^Error:\s*/i, '').trim();
  return trimmed === OPERATION_SKIP || trimmed === LEGACY_OPERATION_REFUSAL;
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
