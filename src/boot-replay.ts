import type { QueuedMessage } from './message-queue';
import type { OpenThreadPayload } from './thread-page-cache';
import type { AgentEvent, Project, Session } from './types';

/* Boot event replay: agent events that land while the startup read is in flight wait here until the first task list
 * says which owns them (task and worker events share one channel), and which threads they touched decides whether the
 * startup snapshot is still fresh enough to draw. */
const BOOT_LIFECYCLE_EVENTS = new Set<AgentEvent['kind']>(['done', 'error', 'status', 'turn_start', 'turn_changes', 'limited', 'approval', 'input_request', 'turn_complete']);
/** Held events past this count shed only superseded state events (an older status or usage of a thread that has a
 *  newer one); everything else is kept, so a slow boot never loses a turn start, an approval or an error. */
export const MAX_BOOT_AGENT_EVENTS = 1024;
/** Streamed deltas: consecutive ones of a thread join into one held event (the text appends either way). */
const BOOT_DELTA_KINDS = new Set<string>(['text', 'thinking']);
/** State a later event of the same kind and thread replaces whole, so an older one can go when the buffer is full. */
const BOOT_SUPERSEDED_KINDS = new Set<string>(['status', 'usage', 'commands_changed', 'task_settings', 'goal']);

/** Adds `event` to the held list (a new array): a delta joins the thread's previous held event when that is a delta of
 *  the same kind, and a full list drops its oldest superseded state event. Never drops anything else. */
export function holdBootEvent(held: readonly AgentEvent[], event: AgentEvent, max = MAX_BOOT_AGENT_EVENTS): AgentEvent[] {
  if (BOOT_DELTA_KINDS.has(event.kind) && event.data == null && !event.tool) {
    const last = findLastIndex(held, item => item.sessionId === event.sessionId);
    const previous = held[last];
    if (previous && previous.kind === event.kind && previous.data == null && !previous.tool &&
        previous.requestId === event.requestId && previous.liveMsgSeq === event.liveMsgSeq &&
        (previous.liveOffset == null ? event.liveOffset == null : previous.liveOffset + previous.text.length === event.liveOffset)) {
      return held.map((item, index) => index === last ? { ...item, text: item.text + event.text } : item);
    }
  }
  const next = [...held, event];
  if (next.length <= max) return next;
  const stale = oldestSuperseded(next);
  return stale < 0 ? next : next.filter((_, index) => index !== stale);
}
/** The oldest state event a later one of the same thread and kind replaces (-1 when none), in one backward pass. */
function oldestSuperseded(events: readonly AgentEvent[]): number {
  const seen = new Set<string>();
  let oldest = -1;
  for (let index = events.length - 1; index >= 0; index--) {
    const { kind, sessionId } = events[index]!;
    if (!BOOT_SUPERSEDED_KINDS.has(kind)) continue;
    const key = kind + '\u0000' + sessionId;
    if (seen.has(key)) oldest = index; else seen.add(key);
  }
  return oldest;
}
function findLastIndex<T>(items: readonly T[], match: (item: T) => boolean): number {
  for (let index = items.length - 1; index >= 0; index--) if (match(items[index]!)) return index;
  return -1;
}

export type BootstrapPayload = { projects: Project[]; sessions: Session[]; queues: QueuedMessage[]; activeSessionId: string | null; activeThread: OpenThreadPayload | null };

/** What hydrating the startup lists needs from the workspace (src/main.ts). */
export interface BootReplayDeps {
  /** Handles one agent event once boot no longer holds it (main.ts's onAgent). */
  deliver(event: AgentEvent): void;
  deleted(id: string): boolean;
  state: { projects: Project[]; sessions: Session[] };
  reloadSessions(): Promise<void>;
  report(error: unknown): void;
  setBootThread(thread: OpenThreadPayload | undefined): void;
}

export function createBootReplay(deps: BootReplayDeps) {
  let bootHydrating = false;
  let bootAgentEvents: AgentEvent[] | undefined;
  let agentEventsDuringBoot: Set<string> | undefined;
  let agentLifecycleDuringBoot: Set<string> | undefined;
  function receive(event: AgentEvent): void {
    if (deps.deleted(event.sessionId)) return;
    if (bootHydrating) {
      agentEventsDuringBoot?.add(event.sessionId);
      if (BOOT_LIFECYCLE_EVENTS.has(event.kind)) agentLifecycleDuringBoot?.add(event.sessionId);
    }
    if (!bootAgentEvents) { deps.deliver(event); return; }
    // Task and worker events share this channel. Wait for the first list before deciding which owns them.
    bootAgentEvents = holdBootEvent(bootAgentEvents, event);
  }
  function replay(): void {
    const pending = bootAgentEvents;
    bootAgentEvents = undefined;
    // One bad event must not strand the rest (finish() runs this from boot's finally).
    for (const event of pending ?? []) { try { deps.deliver(event); } catch (error) { deps.report(error); } }
  }
  /** Starts holding agent events (before the startup listeners are registered). */
  function start(): void {
    bootHydrating = true;
    bootAgentEvents = [];
    agentEventsDuringBoot = new Set();
    agentLifecycleDuringBoot = new Set();
  }
  const lifecycleListed = (): boolean => Boolean(agentLifecycleDuringBoot && [...agentLifecycleDuringBoot].some(id => deps.state.sessions.some(task => task.id === id)));
  /** Fills the lists from `bootstrap_state` (or the separate reads when it failed), replaying held events once their
   *  owners are known. `fresh` says no sessions-changed event landed since the read was asked for; `readLists` is the
   *  separate list reads (which throw on failure). */
  async function hydrate(booted: BootstrapPayload | null, fresh: () => boolean, readLists: () => Promise<void>): Promise<void> {
    const { state } = deps;
    if (booted) {
      state.projects = booted.projects;
      const activeId = booted.activeThread?.task.id;
      const listedIds = new Set(booted.sessions.map(task => task.id));
      const staleBootThread = Boolean(activeId && agentEventsDuringBoot?.has(activeId));
      const staleBootSessions = Boolean(agentLifecycleDuringBoot && [...agentLifecycleDuringBoot].some(id => listedIds.has(id) || id === activeId));
      if (fresh() && !staleBootSessions) {
        state.sessions = booted.sessions.filter(task => !deps.deleted(task.id));
        replay();
        bootHydrating = false;
        deps.setBootThread(staleBootThread ? undefined : (booted.activeThread ?? undefined));
      } else {
        deps.setBootThread(undefined);
        agentLifecycleDuringBoot?.clear();
        await deps.reloadSessions().catch(deps.report);
        if (bootAgentEvents) {
          // The fresher list failed to load. The bootstrap list still identifies the event owners.
          state.sessions = booted.sessions.filter(task => !deps.deleted(task.id));
          replay();
        }
        if (lifecycleListed()) await deps.reloadSessions().catch(deps.report);
        bootHydrating = false;
      }
    } else {
      await readLists();
      replay();
      if (lifecycleListed()) await deps.reloadSessions().catch(deps.report);
      bootHydrating = false;
    }
    agentEventsDuringBoot = undefined;
    agentLifecycleDuringBoot = undefined;
  }
  /** Ends holding (idempotent). A failed boot that never replayed delivers what it held rather than dropping it. */
  function finish(): void {
    bootHydrating = false;
    replay();
    agentEventsDuringBoot = undefined;
    agentLifecycleDuringBoot = undefined;
  }
  return { receive, replay, start, hydrate, finish };
}

/* Startup work waits for the workspace to paint. Jobs that affect the open thread run before background jobs.
 * Each group waits for the previous group's promise and gives input a turn before starting its own work. */
const BOOT_DEFER_MS = 50;
const BOOT_PAINT_FALLBACK_MS = 150;
const BOOT_INPUT_QUIET_MS = 50;
const BOOT_INPUT_MAX_WAIT_MS = 160;
const BOOT_INPUT_EVENTS = ['keydown', 'input', 'pointerdown', 'wheel'] as const;
type BootJob = () => void | Promise<unknown>;

const bootDelay = (ms: number): Promise<void> => new Promise(resolve => window.setTimeout(resolve, ms));
/** Gives the event loop a turn: input and paint go before the next job (scheduler.yield where the engine has it). */
const yieldToInput = (): Promise<void> => (globalThis as { scheduler?: { yield?: () => Promise<void> } }).scheduler?.yield?.()
  ?? bootDelay(0);

export function createBootWork(report: (error: unknown) => void) {
  let bootWork: BootJob[] | undefined = [];
  const lateBootWork: BootJob[] = [];
  let paintGate: Promise<void> | undefined;
  const now = () => window.performance.now();
  let lastInput = -Infinity;
  const noteInput = () => { lastInput = now(); };
  for (const event of BOOT_INPUT_EVENTS) window.addEventListener(event, noteInput, { capture: true, passive: true });

  async function waitForInputQuiet(): Promise<void> {
    const deadline = now() + BOOT_INPUT_MAX_WAIT_MS;
    for (;;) {
      const wait = Math.min(deadline, lastInput + BOOT_INPUT_QUIET_MS) - now();
      if (wait <= 0) return;
      await bootDelay(wait);
    }
  }
  async function runJob(work: BootJob): Promise<void> {
    try { await work(); } catch (error) { report(error); }
  }
  function afterBootPaint(work: BootJob, late = false): void {
    // Work requested during the drain remains immediately usable, including a job reentering from another job.
    if (!bootWork) void runJob(work);
    else (late ? lateBootWork : bootWork).push(work);
  }
  async function flushBootWork(): Promise<void> {
    if (paintGate) await paintGate;
    if (!bootWork) return;
    const queued = [...bootWork, ...lateBootWork]; bootWork = undefined; lateBootWork.length = 0;
    try {
      for (const [index, work] of queued.entries()) {
        if (index) await yieldToInput();
        if (now() - lastInput < BOOT_INPUT_QUIET_MS) await waitForInputQuiet();
        await runJob(work);
      }
    } finally {
      for (const event of BOOT_INPUT_EVENTS) window.removeEventListener(event, noteInput, true);
    }
  }
  function flushBootWorkAfterPaint(): void {
    if (!bootWork || paintGate) return;
    // Startup's finally can also call flushBootWork. Both paths wait for the same paint, with a timer for hidden windows.
    paintGate = new Promise(resolve => {
      let afterFrame: number | undefined;
      const frame = window.requestAnimationFrame(() => { afterFrame = window.setTimeout(finish, BOOT_DEFER_MS); });
      const fallback = window.setTimeout(finish, BOOT_PAINT_FALLBACK_MS);
      function finish(): void {
        window.cancelAnimationFrame(frame);
        window.clearTimeout(fallback);
        window.clearTimeout(afterFrame);
        resolve();
      }
    });
    void flushBootWork();
  }
  return { afterBootPaint, flushBootWork, flushBootWorkAfterPaint };
}

/** On launch the composer takes the keyboard once a thread or New task is drawn, unless something else already has it
 *  (a dialog, a menu, a field the user clicked). */
export function focusPromptOnBoot(): void {
  const active = document.activeElement;
  if (active && active !== document.body && active !== document.documentElement) return;
  if (document.querySelector('dialog[open], .floating-menu')) return;
  const prompt = document.querySelector<HTMLTextAreaElement>('#prompt');
  if (prompt && !prompt.disabled && prompt.getClientRects().length) prompt.focus({ preventScroll: true });
}
/** The thread boot will most likely reopen (the one open at the last exit), for bootstrap_state to read with the lists.
 *  None after a crash that may be its fault (still marked as restoring): boot decides that itself (threadToReopen). */
export function bootThreadWanted(): string | null {
  try {
    const id = localStorage.getItem('pandacode.openThread');
    return id && id !== localStorage.getItem('pandacode.restoringThread') ? id : null;
  } catch { return null; }
}
