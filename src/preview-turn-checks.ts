/* Browser preview harness for Turn checks (`window.__pandacodePreview.turnChecks`):
 * drives `run_turn_checks`, blocking sibling runs, team snapshots, message-load failures,
 * and transient checkout-operation send refusals without `page.route` source injection. */
import type { CouncilState, TeamSnapshot, TeamWorker } from './architect-types';
import type { AgentEvent, Session } from './types';

export interface PreviewTurnCheckResult {
  checked: boolean;
  name?: string;
  ok?: boolean;
  output?: string;
  reason?: string;
  skipped?: string;
}

export interface PreviewTurnCheckCall {
  sessionId: string;
  result: PreviewTurnCheckResult;
}

export interface PreviewTurnChecksHook {
  calls: PreviewTurnCheckCall[];
  queued: { sessionId: string; text: string }[];
  sendAttempts: { sessionId: string; text: string; ok: boolean }[];
  failIds: Set<string>;
  forceSkip: string | null;
  startBlocking(sessionId: string): void;
  finishBlocking(sessionId: string): void;
  failBlocking(sessionId: string): void;
  /** Ends the run as the host reports a stop this window never saw (Connect, the overlay, the tray, another window). */
  stopBlocking(sessionId: string): void;
  setRemote(sessionId: string, device: { id: string; name: string } | null): void;
  /** Starts an active team snapshot for `sessionId` without a lead stream. */
  startTeam(sessionId: string): void;
  /** Settles `sessionId`'s team snapshot with `status` and optional `councilState` (`onArchitect`). */
  finishTeam(sessionId: string, status: TeamSnapshot['status'], councilState?: CouncilState | null): void;
  /** Fails the next `get_messages` read for `sessionId` so `finishResponse` leaves an errored finishing entry. */
  failMessagesOnce(sessionId: string): void;
  /** Fails the next `count` `send_message` / `architect_start` calls for `sessionId` with `message`. */
  refuseNextSends(sessionId: string, count: number, message: string): void;
}

interface PreviewTurnChecksDeps {
  session: (id: unknown) => Session;
  sessions: () => Session[];
  ensureMessages: (sessionId: string) => void;
  finish: (sessionId: string, content: string) => void;
  syncMirror: (sessionId: string) => void;
  agent: (event: AgentEvent) => void;
  emit: (name: string, payload: unknown) => void;
}

export interface PreviewTurnChecksController extends PreviewTurnChecksHook {
  run(task: Session): PreviewTurnCheckResult;
  noteRunDone(sessionId: string): void;
  consumeMessagesFailure(sessionId: string): boolean;
  consumeSendRefusal(sessionId: string, text: string): string | null;
  noteSendAccepted(sessionId: string, text: string): void;
}

export function createPreviewTurnChecks(deps: PreviewTurnChecksDeps): PreviewTurnChecksController {
  const initial = (window as any).__pandacodePreview?.turnChecks;
  const failMessages = new Map<string, 'after-done' | 'ready'>();
  const sendRefusals = new Map<string, { remaining: number; message: string }>();
  const teamRevisions = new Map<string, number>();

  const teamSnapshot = (
    sessionId: string,
    status: TeamSnapshot['status'],
    councilState?: CouncilState | null,
  ): TeamSnapshot => {
    const revision = (teamRevisions.get(sessionId) ?? 0) + 1;
    teamRevisions.set(sessionId, revision);
    const now = Date.now();
    const active = status === 'running' || status === 'waiting';
    const worker: TeamWorker = {
      id: 'worker-1',
      name: 'Builder',
      provider: 'claude',
      model: 'claude-sonnet-5',
      reasoningEffort: null,
      sessionId: `${sessionId}-worker-1`,
      profileId: 'worker-1',
      status: active ? 'running' : status === 'failed' ? 'failed' : status === 'paused' || status === 'interrupted' ? 'stopped' : 'completed',
      assignment: 'Update checkout',
      summary: active ? '' : 'Done.',
      dependsOn: [],
      files: [],
      attempt: 1,
      createdAt: now,
      updatedAt: now,
    };
    return {
      sessionId,
      config: {
        auto: true,
        workers: [{ id: 'worker-1', name: 'Builder', provider: 'claude', model: 'claude-sonnet-5', reasoningEffort: null }],
        maxParallel: 2,
        maxRounds: 4,
        maxAssignments: 8,
        workspace: 'shared',
        summaryLimit: 1800,
        ...(councilState ? { council: { target: 9, maxRounds: 3, reviewers: 2 } } : {}),
      },
      status,
      round: 1,
      revision,
      workers: [worker],
      error: status === 'failed' ? 'Worker failed.' : null,
      summary: status === 'completed' || status === 'ready' ? 'Team finished.' : null,
      councilStatus: councilState ? { state: councilState, round: 1, lowest: 7.5, target: 9, stale: false, notice: null } : null,
      updatedAt: now,
    };
  };

  const controller: PreviewTurnChecksController = {
    calls: [],
    queued: [],
    sendAttempts: [],
    failIds: new Set<string>(initial?.failIds ?? []),
    forceSkip: typeof initial?.forceSkip === 'string' ? initial.forceSkip : null,
    startBlocking(sessionId: string) {
      const task = deps.session(sessionId);
      deps.ensureMessages(sessionId);
      task.status = 'running';
      task.taskStage = 'in_progress';
      task.updatedAt = Date.now();
      deps.agent({ sessionId, kind: 'status', text: 'Working' });
    },
    finishBlocking(sessionId: string) {
      deps.ensureMessages(sessionId);
      deps.finish(sessionId, 'Blocking run finished.');
    },
    failBlocking(sessionId: string) {
      deps.ensureMessages(sessionId);
      const task = deps.session(sessionId);
      task.status = 'idle';
      task.updatedAt = Date.now();
      deps.syncMirror(sessionId);
      deps.agent({ sessionId, kind: 'error', text: 'Blocking run failed.' });
      deps.agent({ sessionId, kind: 'done', text: '' });
    },
    stopBlocking(sessionId: string) {
      deps.ensureMessages(sessionId);
      const task = deps.session(sessionId);
      task.status = 'idle';
      task.updatedAt = Date.now();
      deps.syncMirror(sessionId);
      deps.agent({ sessionId, kind: 'done', text: '', data: { outcome: 'stopped' } });
    },
    setRemote(sessionId: string, device: { id: string; name: string } | null) {
      const task = deps.session(sessionId);
      task.remoteDevice = device;
      deps.emit('sessions-changed', {});
    },
    startTeam(sessionId: string) {
      const task = deps.session(sessionId);
      deps.ensureMessages(sessionId);
      task.status = 'running';
      task.taskStage = 'in_progress';
      task.updatedAt = Date.now();
      deps.emit('architect-event', teamSnapshot(sessionId, 'running'));
    },
    finishTeam(sessionId: string, status: TeamSnapshot['status'], councilState?: CouncilState | null) {
      const task = deps.session(sessionId);
      deps.ensureMessages(sessionId);
      task.status = 'idle';
      task.updatedAt = Date.now();
      deps.emit('architect-event', teamSnapshot(sessionId, status, councilState));
    },
    failMessagesOnce(sessionId: string) {
      failMessages.set(sessionId, 'after-done');
    },
    noteRunDone(sessionId: string) {
      if (failMessages.get(sessionId) === 'after-done') failMessages.set(sessionId, 'ready');
    },
    refuseNextSends(sessionId: string, count: number, message: string) {
      if (count > 0) sendRefusals.set(sessionId, { remaining: count, message });
      else sendRefusals.delete(sessionId);
    },
    consumeMessagesFailure(sessionId: string): boolean {
      if (failMessages.get(sessionId) !== 'ready') return false;
      failMessages.delete(sessionId);
      return true;
    },
    consumeSendRefusal(sessionId: string, text: string): string | null {
      const entry = sendRefusals.get(sessionId);
      if (!entry || entry.remaining <= 0) return null;
      entry.remaining -= 1;
      if (entry.remaining <= 0) sendRefusals.delete(sessionId);
      controller.sendAttempts.push({ sessionId, text, ok: false });
      return entry.message;
    },
    noteSendAccepted(sessionId: string, text: string) {
      controller.sendAttempts.push({ sessionId, text, ok: true });
    },
    run(task: Session): PreviewTurnCheckResult {
      const blocker = new URLSearchParams(location.search).get('turn-checks');
      const busy = deps.sessions().some(other =>
        other.id !== task.id
        && other.projectId === task.projectId
        && (other.worktreePath ?? '') === (task.worktreePath ?? '')
        && (other.remoteDevice?.id ?? '') === (task.remoteDevice?.id ?? '')
        && (other.status === 'running' || other.status === 'waiting')
      );
      const skipped = controller.forceSkip
        || (blocker === 'operation' ? 'Wait for the active operation in this folder to finish first.'
          : blocker === 'exit' ? 'A previous run in this folder is still shutting down. Try again.'
            : busy ? 'Wait for the agent to finish first.' : undefined);
      const report: PreviewTurnCheckResult = skipped
        ? { checked: false, reason: skipped, skipped }
        : controller.failIds.has(task.id)
          ? { checked: true, name: 'npm test', ok: false, output: '1 test failed' }
          : { checked: true, name: 'npm test', ok: true, output: '' };
      controller.calls.push({ sessionId: task.id, result: report });
      return report;
    },
  };

  ((window as any).__pandacodePreview ??= {}).turnChecks = controller;
  return controller;
}
