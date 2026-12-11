import type { TeamEvent } from './architect-types';
import { bootThreadWanted, type BootstrapPayload, type createBootReplay } from './boot-replay';
import type { createBootSnapshot } from './boot-snapshot';
import { call, nativeDesktop, subscribe } from './bridge';
import type { CrashRecovery, WindowDeath } from './crash-recovery-model';
import { threadToReopen } from './launch-restore';
import type { QueuedMessage } from './message-queue';
import type { Project, Session } from './types';

/** Only explicit New-task destinations may send an Enter queued before the workspace appeared.
 * A named/board task can have no prompt or reply without being a New-task draft. */
export function canSendStartupPrompt(task: Session | undefined, pendingDraft: boolean, running: boolean): boolean {
  return !running && (pendingDraft || Boolean(task?.draft));
}

/** Records a launch mark (epoch ms) beside entry.ts's. `sendBootMarks` tells the app the first usable frame is drawn (it then builds the menu bar item) and hands the marks to PANDACODE_BOOT_TRACE runs. */
export function bootMark(name: string): void { (window as Window & { __bootMarks?: [string, number][] }).__bootMarks?.push([name, performance.timeOrigin + performance.now()]); }
function sendBootMarks(): void {
  const marks = (window as Window & { __bootMarks?: [string, number][] }).__bootMarks;
  if (!marks || !nativeDesktop) return;
  const nav = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
  if (nav) marks.push(['nav-response', performance.timeOrigin + nav.responseEnd], ['nav-dom-interactive', performance.timeOrigin + nav.domInteractive]);
  for (const { name, responseEnd } of performance.getEntriesByType('resource') as PerformanceResourceTiming[]) {
    const asset = /\/assets\/((?:main|index|streaming-markdown)-[^/]*\.(?:js|css))$/.exec(name);
    if (asset) marks.push([`res:${asset[1]}`, performance.timeOrigin + responseEnd]);
  }
  void call('boot_painted', { marks }).catch(() => undefined);
}

export function markStartupFrame(): void {
  bootMark('first-render');
  requestAnimationFrame(() => { bootMark('first-frame'); window.setTimeout(() => { bootMark('after-frame'); sendBootMarks(); }, 0); });
}

interface StartupHost {
  state: { projects: Project[]; sessions: Session[]; projectId: string };
  bootReplay: ReturnType<typeof createBootReplay>;
  bootSnapshot: ReturnType<typeof createBootSnapshot>;
  windowDied: boolean;
  messageLimit: number;
  messageMaxBytes: number;
  run(work: Promise<unknown>): void;
  onArchitect(event: TeamEvent): void;
  removeDeletedSessions(ids: string[]): void;
  reloadSessions(): Promise<void>;
  refreshCheckoutDesign(): void;
  mirrorMessages(event: { sessionId: string; older?: boolean }): Promise<void>;
  wireStartupFeatures(listening: Promise<unknown>[]): void;
  checkCrashRecovery(): Promise<CrashRecovery | null>;
  bootComposerReady: Promise<void>;
  restoreBootProviders(): void;
  readStartupLists(): Promise<void>;
  finishStartupHydration(queues: Promise<QueuedMessage[]>): Promise<void>;
  activateProject(id: string): void;
  setRestoreNotice(notice: { death?: WindowDeath; heldBack?: Session; notLast: boolean; openedNothing: boolean }): void;
  openStartupWorkspace(threadId: string | undefined, newTaskProject: string | undefined): Promise<void>;
}

export async function runStartup(host: StartupHost): Promise<void> {
  const { state, bootReplay, bootSnapshot, windowDied, run } = host;
  // Paused crash restarts skip reopening the last thread.
  const crashRecovery = host.checkCrashRecovery();
  // Names come from the last launch's list until the first paint, when native version probes start.
  host.restoreBootProviders();

  let sessionsChangedEpoch = 0;
  bootReplay.start();
  const listening: Promise<unknown>[] = [
    subscribe('agent-event', event => { bootReplay.receive(event); bootSnapshot.event(event.sessionId); }),
    subscribe('architect-event', host.onArchitect),
    subscribe('sessions-deleted', event => host.removeDeletedSessions(event.sessionIds)),
    subscribe('sessions-changed', () => {
      ++sessionsChangedEpoch;
      run((async () => {
        await Promise.all([
          call<Project[]>('list_projects').then(projects => { state.projects = projects; }),
          host.reloadSessions(),
        ]);
        host.refreshCheckoutDesign();
      })());
    }),
    subscribe('mirror-messages' as 'queue-changed', (event: { sessionId: string; older?: boolean }) => {
      bootSnapshot.event(event.sessionId);
      run(host.mirrorMessages(event));
    }),
  ];
  host.wireStartupFeatures(listening);
  await Promise.all(listening);
  bootMark('listening');
  const bootstrapEpoch = sessionsChangedEpoch;
  bootSnapshot.startRead();
  // One read gives the first paint its lists, queues and the last thread's page, task and team.
  const booted = await call<BootstrapPayload>('bootstrap_state', { initialSessionId: bootThreadWanted(), messageLimit: host.messageLimit, messageMaxBytes: host.messageMaxBytes })
    .catch((error: unknown) => { console.warn('Could not read the startup state in one request:', error); return null; });
  bootMark('bootstrap-state');
  // A failed combined read falls back to the separate reads, which throw on failure.
  const restartQueues = booted ? Promise.resolve(booted.queues) : call<QueuedMessage[]>('queue_list').catch(() => []);
  await bootReplay.hydrate(booted, () => sessionsChangedEpoch === bootstrapEpoch, host.readStartupLists);
  // Keep boot's choice stable while the remaining startup work settles.
  const bootSessions = state.sessions;
  await host.finishStartupHydration(restartQueues);
  const savedProject = localStorage.getItem('pandacode.project');
  // The lists can load while AppKit owns the launch editor. Only the first draw needs its committed draft.
  const [recovery] = await Promise.all([crashRecovery, host.bootComposerReady]);
  const { task: reopened, stuck, stuckNotLast, newTask: lastNewTask, fallback, windowDiedAgain } = threadToReopen(localStorage, bootSessions.filter(s => state.projects.some(p => p.id === s.projectId)), { crashed: Boolean(recovery), paused: recovery?.restartsPaused ?? false, windowDied });
  const candidates = bootSessions.filter(s => !s.archived && s.id !== stuck);
  // A New task open at exit comes back with its kept text, including after repeated crashes.
  const newTask = lastNewTask ? state.projects.find(p => p.id === savedProject)?.id : undefined;
  host.setRestoreNotice({
    death: windowDiedAgain ? windowDied ? 'again' : 'before' : windowDied ? 'reloaded' : undefined,
    heldBack: stuck ? bootSessions.find(s => s.id === stuck && !s.archived) : undefined,
    notLast: Boolean(stuckNotLast), openedNothing: !fallback && !newTask,
  });
  host.activateProject(reopened?.projectId ?? newTask ?? state.projects.find(p => p.id === savedProject)?.id ?? candidates[0]?.projectId ?? state.projects[0]?.id ?? '');
  // A remembered New task whose project is gone falls back like any launch.
  const first = reopened ?? (fallback && !newTask ? candidates.find(s => s.projectId === state.projectId) : undefined);
  await host.openStartupWorkspace(first?.id, newTask);
}
