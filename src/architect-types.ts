import type { ProviderId } from './types';

export interface WorkerProfile {
  id: string;
  name: string;
  provider: ProviderId;
  model: string;
  reasoningEffort?: string | null;
}
/** What a council must reach: every reviewer at `target`, within `maxRounds` completed rounds (1-100), with `reviewers` seats (0 = the lead decides). */
export interface CouncilConfig { target: number; maxRounds: number; reviewers: number }
/** A worker's seat on the council: the round it reviews, what it looks at, and its score once given. */
export interface CouncilSeat { round: number; lens: string; score?: number | null; /** First launch; a round begins with its earliest seat. */ startedAt?: number }
/** `dispatch`: the latest round is open but no seat is live, so it waits on the lead; `asking`: the team rests for the user. */
export type CouncilState = 'waiting' | 'reviewing' | 'dispatch' | 'fixing' | 'passed' | 'limit' | 'asking' | 'accepted';
/** Native's own reading of the council, which also sees edits the webview cannot (the lead's own). `stale`: the latest round passed, then the work changed. */
/** `accepted`: the user accepted this cycle's result (Council stays on). `notice`: a plain sentence for the user whenever `team.error`
 *  holds a Council refusal written for the lead (asking or paused), which is then never shown; null otherwise. */
export interface CouncilStatus { state: CouncilState; round: number; lowest: number | null; target: number; stale: boolean; notice?: string | null }
export type DesignPhase = 'philosophy' | 'system' | 'variation' | 'critique' | 'implement';
export interface DesignModeConfig {
  /** Distinct variation agents per exploration round (2-6, default 3). */
  variations: number;
  /** Multi-model exploration & philosophy refinement rounds before converging (1-5, default 2). */
  rounds: number;
  /** Implement the finalized design in project code before finishing (default true). */
  implement: boolean;
}
export interface DesignSeat {
  phase: DesignPhase;
  round: number;
  label?: string | null;
}
export type DesignModeStage = 'waiting' | 'philosophy' | 'exploring' | 'refining' | 'implementing' | 'complete' | 'accepted';
export interface DesignModeStatus {
  stage: DesignModeStage;
  hasDesignDoc: boolean;
  designDocValid: boolean;
  designDocRefined: boolean;
  hasTokens: boolean;
  artboardCount: number;
  hasCycleArtboards?: boolean;
  round: number;
  roundsCompleted: number;
  roundsTarget: number;
  variationsCompleted: number;
  variationsTarget: number;
  distinctModels: number;
  modelsReady?: boolean;
  implemented: boolean;
  implementRequired: boolean;
  skippedToImplement?: boolean;
  notice?: string | null;
}

/** Snapshot returned by the document-only DESIGN.md IPC commands. */
export interface DesignDocPayload {
  checkoutId?: string;
  hasDesignDoc: boolean;
  designDoc?: string;
  designDocModified: number;
  designDocValid: boolean;
  designDocUnverified: boolean;
  designDocWarning?: string;
}
export interface TeamConfig {
  /** The task's own model leads and picks each worker's model (from `workers`, a roster of
   * installed models, or as the prompt asks). Configured teams name fixed worker profiles. */
  auto?: boolean;
  /** Named agent teams (Settings → Agent teams): the lead may only orchestrate `workers`. */
  rosterOnly?: boolean;
  /** The agent team's name, shown in the model picker and composer. */
  name?: string;
  workers: WorkerProfile[];
  /** Every model of every installed harness, up to 1000, round-robin across harnesses. `workers` stays the short
   * roster shown to the lead; Panda Router picks worker models from this wider list. */
  catalog?: WorkerProfile[];
  /** Zero means unlimited; positive values preserve a user-selected limit. */
  maxParallel: number;
  /** Ignored natively, like `maxAssignments` and `summaryLimit`; kept so old saves still parse. */
  maxRounds: number;
  maxAssignments: number;
  workspace: 'shared';
  summaryLimit: number;
  /** Extra instructions for the lead, added to the built-in team rules. Empty means the
   * built-in rules alone. */
  leadGuidance?: string | null;
  /** Independent reviewers score the work until they all reach the target. Off on each new thread. */
  council?: CouncilConfig | null;
  /** Structured multi-model design workflow: DESIGN.md & tokens, parallel variations, philosophy refinement, then code. */
  designMode?: DesignModeConfig | null;
  /** Queued workers that have not launched may change harness/model; absent means on. */
  allowWorkerModelOverride?: boolean;
}
export type ModelSelection = Pick<WorkerProfile, 'provider' | 'model' | 'reasoningEffort'>;
export interface TeamSetup { architect: ModelSelection; config: TeamConfig }
export interface TeamProfile { id: string; name: string; setup: TeamSetup; updatedAt: number }
export interface TeamLibrary {
  enabled: boolean;
  lastSetup: TeamSetup | null;
  activeProfileId: string | null;
  profiles: TeamProfile[];
  /** Lead guidance for every team that does not set its own (Settings → Agents). */
  leadGuidance?: string | null;
}
export interface WorkerCheckpoint {
  summary: string;
  nextSteps: string;
  blocker: string | null;
  updatedAt: number;
}
export interface TeamMessage {
  id: number;
  sender: string;
  recipient: string;
  message: string;
  createdAt: number;
}
export interface TeamMessagePage {
  messages: TeamMessage[];
  nextCursor: number;
  hasMore: boolean;
}
export interface TeamWorker extends WorkerProfile {
  sessionId: string;
  profileId: string;
  /** `parked`: its run ended while its sub-workers work; it resumes with their results. */
  status: 'queued' | 'running' | 'waiting' | 'parked' | 'completed' | 'failed' | 'stopped';
  /** The direct worker that dispatched this sub-worker. */
  parentWorker?: string;
  assignment: string;
  summary: string;
  error?: string | null;
  /** Information about the run, such as an effort the model could not take; never a failure. */
  note?: string | null;
  /** When the worker's current run started (a follow-up starts a new run); absent on older hosts. */
  startedAt?: number | null;
  dependsOn: string[];
  files: string[];
  filesTruncated?: boolean;
  /** Advisory no-edit assignment; legacy workers reserve their declared edit scope. */
  readOnly?: boolean;
  attempt: number;
  abandoned?: boolean;
  resultRevision?: number;
  effortRetried?: boolean;
  failovers?: number;
  checkpoint?: WorkerCheckpoint | null;
  council?: CouncilSeat | null;
  design?: DesignSeat | null;
  /** When a writing run last started or ended; 0 or absent for one that never ran. */
  wroteAt?: number;
  createdAt: number;
  updatedAt: number;
}
export const WORKER_MODEL_OVERRIDE_NOTE = 'Model override: Selected manually before launch.';

/** Requeued retries and follow-ups keep their first model's conversation.
 * Only native can also check the session's last prompt, resume ID and active status. */
export function canOverrideModel(worker: TeamWorker): boolean {
  return worker.status === 'queued' && !worker.abandoned && worker.attempt <= 1
    && worker.startedAt == null && !worker.wroteAt && !worker.resultRevision
    && !worker.effortRetried && !worker.failovers && !worker.council?.startedAt;
}

export interface TeamSnapshot {
  sessionId: string;
  config: TeamConfig;
  /** Selected during an architect turn; becomes effective at the next turn. */
  pendingSetup?: TeamSetup | null;
  status: 'ready' | 'running' | 'waiting' | 'paused' | 'completed' | 'failed' | 'interrupted';
  round: number;
  revision: number;
  coordinationRevision?: number;
  reviewedCoordinationRevision?: number;
  workers: TeamWorker[];
  error?: string | null;
  summary?: string | null;
  /** The lead's failed turn, while its retry waits; `heldUntil` is the reset of a usage limit holding it. */
  leadFailure?: { error: string; heldUntil?: number | null } | null;
  /** When the user's latest objective began: reviewers created before it belong to an earlier cycle. */
  councilSince?: number;
  /** Native's reading, the only source of the council's state: the webview never derives it (a host that sends none reads as waiting). */
  councilStatus?: CouncilStatus | null;
  /** When the user's latest design cycle began: design workers created before it belong to an earlier cycle. */
  designSince?: number;
  /** Native's reading of Design Mode progress; the webview never derives gate state. */
  designStatus?: DesignModeStatus | null;
  updatedAt: number;
}
/** The note on a team whose failed lead turn PandaCode is retrying. */
export const LEAD_RETRY = /^The lead's turn failed:/;
export const teamActive = (team?: TeamSnapshot | null): boolean => team?.status === 'running' || team?.status === 'waiting';
/** One definition of a worker still at work (unknown counts as active): only such a worker can need the user. */
export const workerActive = (worker?: TeamWorker | null): boolean => !worker || (!worker.abandoned && ['running', 'waiting', 'parked', 'queued'].includes(worker.status));
/** The reset a working team's retry is waiting for, while it is still ahead. A paused or stopped team retries nothing. */
export const teamHeldUntil = (team?: TeamSnapshot | null, now = Date.now()): number | null => {
  const until = team?.leadFailure?.heldUntil;
  return teamActive(team) && until && until > now ? until : null;
};

export type TeamEvent = TeamSnapshot | { sessionId: string; removed: true };
