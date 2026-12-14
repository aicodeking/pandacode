/* Design mode: structured multi-model design workflow — DESIGN.md & tokens first,
 * parallel multi-model variations, philosophy refinement rounds, then code implementation.
 * Pure, DOM-free snapshot interpretation and remembered defaults. */
import {
  teamActive,
  type DesignModeConfig,
  type DesignModeStage,
  type DesignModeStatus,
  type DesignPhase,
  type DesignSeat,
  type TeamSnapshot,
  type TeamWorker,
} from './architect-types.ts';

export type { DesignModeConfig, DesignModeStage, DesignModeStatus, DesignPhase, DesignSeat };

export const DESIGN_MODE_KEY = 'pandacode.designMode';
/** Native allows 2-6 variation agents per round; these are the offered presets. */
export const DESIGN_VARIATIONS = [2, 3, 4, 5] as const;
/** Native allows 1-5 exploration & philosophy refinement rounds; these are the offered presets. */
export const DESIGN_ROUNDS = [1, 2, 3, 4] as const;
const DEFAULTS: DesignModeConfig = { variations: 3, rounds: 2, implement: true };

const PHASE_ORDER: Record<DesignPhase, number> = {
  philosophy: 0,
  system: 1,
  variation: 2,
  critique: 3,
  implement: 4,
};

const PHASE_LABELS: Record<DesignPhase, string> = {
  philosophy: 'DESIGN.md',
  system: 'Tokens',
  variation: 'Variation',
  critique: 'Critique',
  implement: 'Implement',
};

export type DesignSeatWorker = TeamWorker & { design: NonNullable<TeamWorker['design']> };

export interface DesignWorkerGroup {
  round: number;
  phase: DesignPhase;
  workers: DesignSeatWorker[];
}

export interface DesignWorkersSummary {
  workers: DesignSeatWorker[];
  groups: DesignWorkerGroup[];
  byPhase: Record<DesignPhase, DesignSeatWorker[]>;
  distinctModels: number;
  models: string[];
}

export interface DesignModeProgress {
  config: DesignModeConfig;
  stage: DesignModeStage;
  status: DesignModeStatus;
  workers: DesignWorkersSummary;
  distinctModels: number;
}

export type DesignStepKey = 'philosophy' | 'exploring' | 'refining' | 'implementing';
export type DesignStepState = 'done' | 'active' | 'pending' | 'skipped';

export interface DesignStep {
  key: DesignStepKey;
  label: string;
  state: DesignStepState;
  detail: string | null;
}

type DesignModeTeam = Pick<TeamSnapshot, 'config' | 'designSince' | 'designStatus' | 'workers'>;

/** Human label for a worker's design phase. */
export const designPhaseLabel = (phase: DesignPhase): string => PHASE_LABELS[phase];

/** Filters current-cycle non-abandoned workers with `worker.design`, grouped by round & phase,
 *  and counts distinct `(provider, model)` pairs across completed diversified seats
 *  (`round >= 1`, excluding `philosophy` and `implement`) to match native `completed_design_models`. */
export function designWorkers(team: Pick<TeamSnapshot, 'workers' | 'designSince'>): DesignWorkersSummary {
  const since = team.designSince ?? 0;
  const workers: DesignSeatWorker[] = [];
  const byPhase: Record<DesignPhase, DesignSeatWorker[]> = {
    philosophy: [],
    system: [],
    variation: [],
    critique: [],
    implement: [],
  };
  const groupMap = new Map<string, DesignWorkerGroup>();
  const modelMap = new Map<string, string>();

  for (const worker of team.workers) {
    if (!worker.design || worker.abandoned || worker.createdAt < since) continue;
    const seat = worker as DesignSeatWorker;
    workers.push(seat);
    byPhase[seat.design.phase].push(seat);
    const round = Number.isFinite(seat.design.round) ? seat.design.round : 0;
    const key = `${round}\0${seat.design.phase}`;
    const existing = groupMap.get(key);
    if (existing) existing.workers.push(seat);
    else groupMap.set(key, { round, phase: seat.design.phase, workers: [seat] });

    const diversified = seat.design.phase !== 'philosophy' && seat.design.phase !== 'implement';
    if (seat.status === 'completed' && round >= 1 && diversified) {
      const provider = String(seat.provider ?? '').trim();
      const model = String(seat.model ?? '').trim();
      if (provider || model) {
        const pairKey = `${provider.toLowerCase()}\0${model.toLowerCase()}`;
        if (!modelMap.has(pairKey)) modelMap.set(pairKey, model || provider);
      }
    }
  }

  // Implementation is recorded as round zero, but follows the exploration rounds.
  const groups = [...groupMap.values()].sort(
    (a, b) => Number(a.phase === 'implement') - Number(b.phase === 'implement')
      || a.round - b.round || PHASE_ORDER[a.phase] - PHASE_ORDER[b.phase],
  );

  for (const group of groups) group.workers.sort((a, b) => a.createdAt - b.createdAt);
  return {
    workers,
    groups,
    byPhase,
    distinctModels: modelMap.size,
    models: [...modelMap.values()],
  };
}

/** Design Mode progress for a team; null while Design Mode is off. Native's `designStatus` is
 *  authoritative when present; an older host without it reads as waiting while still showing workers. */
export function designModeProgress(team: DesignModeTeam): DesignModeProgress | null {
  const config = team.config.designMode;
  if (!config) return null;
  const workers = designWorkers(team);
  const status: DesignModeStatus = team.designStatus ?? {
    stage: 'waiting',
    hasDesignDoc: false,
    designDocValid: false,
    designDocRefined: false,
    hasTokens: false,
    artboardCount: 0,
    round: 0,
    roundsCompleted: 0,
    roundsTarget: config.rounds,
    variationsCompleted: 0,
    variationsTarget: config.variations,
    distinctModels: workers.distinctModels,
    implemented: false,
    implementRequired: config.implement,
    notice: null,
  };
  const distinctModels = team.designStatus ? status.distinctModels : workers.distinctModels;
  return { config, stage: status.stage, status, workers, distinctModels };
}

function variationCount(status: DesignModeProgress['status'], withUnit = false): string {
  const { round, variationsCompleted, variationsTarget } = status;
  if (round <= 1 && variationsTarget > 0 && variationsCompleted <= variationsTarget) {
    return `${variationsCompleted}/${variationsTarget}${withUnit ? ' variations' : ''}`;
  }
  return `${variationsCompleted} ${variationsCompleted === 1 ? 'variation' : 'variations'}`;
}

// Native reports the latest seat index separately from the number of completed rounds.
// After a target change or gaps in history, only the latter describes progress.
function completedRounds(status: DesignModeStatus): string {
  const { roundsCompleted, roundsTarget } = status;
  return roundsCompleted > roundsTarget
    ? `${roundsCompleted} rounds complete`
    : `${roundsCompleted} of ${roundsTarget} ${roundsTarget === 1 ? 'round' : 'rounds'} complete`;
}

/** Ordered steps for the composer progress strip:
 *  DESIGN.md → Explore → Refine (→ Implement when `implementRequired`). */
export function designSteps(progress: DesignModeProgress): DesignStep[] {
  const { status, distinctModels } = progress;
  const { stage } = status;
  const hasCycleArtboards = status.hasCycleArtboards ?? status.artboardCount > 0;
  const accepted = stage === 'accepted';
  const afterRefine = stage === 'implementing' || stage === 'complete';
  const bypassedState = status.skippedToImplement ? 'skipped' : 'done';

  const philosophyDone = status.hasDesignDoc && status.designDocValid && status.hasTokens;
  const philosophyState: DesignStepState = stage === 'philosophy' ? 'active'
    : afterRefine ? (philosophyDone ? 'done' : bypassedState)
    : stage === 'exploring' || stage === 'refining' || (accepted && philosophyDone) ? 'done'
    : 'pending';
  const philosophyDetail =
    philosophyState === 'done' || philosophyState === 'skipped' || stage === 'waiting'
      ? null
      : status.hasDesignDoc && !status.designDocValid
        ? 'Draft'
        : status.hasDesignDoc && !status.hasTokens
          ? 'Tokens needed'
          : null;

  const exploreDone = hasCycleArtboards && status.roundsCompleted >= 1;
  const exploreState: DesignStepState = stage === 'exploring' ? 'active'
    : afterRefine ? (exploreDone ? 'done' : bypassedState)
    : stage === 'refining' || (accepted && exploreDone) ? 'done'
    : 'pending';
  let exploreDetail: string | null = null;
  if (status.variationsTarget > 0 && (status.variationsCompleted > 0 || exploreState === 'active' || exploreState === 'done')) {
    const counts = variationCount(status);
    exploreDetail =
      distinctModels > 0
        ? `${counts} · ${distinctModels} ${distinctModels === 1 ? 'model' : 'models'}`
        : counts;
  }

  const modelsReady = status.modelsReady ?? distinctModels >= 1;
  const refineDone = exploreDone
    && status.roundsCompleted >= status.roundsTarget
    && ((!status.implementRequired && status.roundsTarget < 2) || status.designDocRefined)
    && modelsReady;
  const refineState: DesignStepState = stage === 'refining' ? 'active'
    : afterRefine ? (refineDone ? 'done' : bypassedState)
    : accepted && refineDone ? 'done'
    : 'pending';
  const shownRound = Math.max(status.round, status.roundsCompleted);
  const refineDetail = status.roundsTarget <= 0 || (refineState !== 'active' && refineState !== 'done')
    ? null
    : shownRound > status.roundsTarget || !shownRound
      ? completedRounds(status)
      : `Round ${shownRound}/${status.roundsTarget}`;

  const steps: DesignStep[] = [
    {
      key: 'philosophy',
      label: 'DESIGN.md',
      state: philosophyState,
      detail: philosophyDetail,
    },
    {
      key: 'exploring',
      label: 'Explore',
      state: exploreState,
      detail: exploreDetail,
    },
    {
      key: 'refining',
      label: 'Refine',
      state: refineState,
      detail: refineDetail,
    },
  ];

  if (status.implementRequired || stage === 'implementing') {
    steps.push({
      key: 'implementing',
      label: 'Implement',
      state: stage === 'implementing' ? 'active' : stage === 'complete' || (accepted && status.implemented) ? 'done' : 'pending',
      detail: null,
    });
  }

  return steps;
}

/** How a team that is not running reads: Failed, Stopped, Paused or Interrupted. */
const runWord = (run: Pick<TeamSnapshot, 'status' | 'error'>): string =>
  run.status === 'failed'
    ? 'Failed'
    : run.status === 'paused'
      ? /^Team stopped/.test(run.error ?? '')
        ? 'Stopped'
        : 'Paused'
      : run.status === 'interrupted'
        ? 'Interrupted'
        : 'Stopped';

/** Concise human-readable status line. When `run` is given and the team is not active,
 *  it never claims to be actively authoring, exploring, refining, or implementing. */
export function designModeStateText(
  progress: DesignModeProgress,
  run?: Pick<TeamSnapshot, 'status' | 'error'>,
): string {
  const { status } = progress;
  if (status.stage === 'complete') return status.implementRequired ? 'Design implemented' : 'Design complete';
  if (status.stage === 'accepted') return 'Design accepted';

  const overshoot = status.roundsTarget > 0 && status.round > status.roundsTarget;
  const idle = Boolean(run && !teamActive(run as TeamSnapshot));
  if (idle && run) {
    if (status.stage === 'waiting') {
      return run.status === 'completed' || run.status === 'ready'
        ? 'Ready for design brief'
        : `${runWord(run)} before design started`;
    }
    if (run.status === 'completed' || run.status === 'ready') {
      switch (status.stage) {
        case 'philosophy': return 'Finished before DESIGN.md';
        case 'exploring': return 'Finished during exploration';
        case 'refining': return 'Finished during refinement';
        case 'implementing': return 'Finished before implementation';
      }
    }
    const rounds = overshoot ? completedRounds(status) : status.round > 0 && status.roundsTarget > 0 ? `round ${status.round} of ${status.roundsTarget}` : '';
    const where =
      status.stage === 'philosophy'
        ? 'DESIGN.md'
        : status.stage === 'exploring'
          ? rounds || 'exploration'
          : status.stage === 'refining'
            ? rounds || 'refinement'
            : 'implementation';
    return `${runWord(run)} · ${where}`;
  }

  switch (status.stage) {
    case 'waiting':
      return 'Waiting to start design';
    case 'philosophy':
      return status.hasDesignDoc && !status.hasTokens ? 'Authoring design tokens' : 'Authoring DESIGN.md & tokens';
    case 'exploring': {
      if (overshoot) return `Exploring ${variationCount(status, true)} · ${completedRounds(status)}`;
      const roundPrefix =
        status.round > 0 && status.roundsTarget > 0 ? `Round ${status.round} of ${status.roundsTarget} · ` : '';
      const count = variationCount(status, true);
      return roundPrefix ? `${roundPrefix}exploring ${count}` : `Exploring ${count}`;
    }
    case 'refining':
      if (overshoot) return `Refining design philosophy · ${completedRounds(status)}`;
      return status.round > 0 && status.roundsTarget > 0
        ? `Round ${status.round} of ${status.roundsTarget} · refining philosophy`
        : 'Refining design philosophy';
    case 'implementing':
      return 'Implementing finalized design';
  }
}

/** Native's pause/refusal notice for Design Mode, or null. */
export function designModeNotice(team: Pick<TeamSnapshot, 'designStatus'>): string | null {
  return team.designStatus?.notice || null;
}

/** Compact summary string such as `"3 variations · 2 rounds · Implement"`. */
export function designModeSummary(config: DesignModeConfig): string {
  const variations = `${config.variations} ${config.variations === 1 ? 'variation' : 'variations'}`;
  const rounds = `${config.rounds} ${config.rounds === 1 ? 'round' : 'rounds'}`;
  return `${variations} · ${rounds} · ${config.implement ? 'Implement' : 'Design only'}`;
}

const pick = <T extends number>(value: unknown, options: readonly T[], fallback: T): T =>
  options.includes(value as T) ? (value as T) : fallback;

function savedDefaults(): Record<string, unknown> {
  if (typeof localStorage === 'undefined') return {};
  try {
    const saved = JSON.parse(localStorage.getItem(DESIGN_MODE_KEY) ?? 'null');
    return saved && typeof saved === 'object' && !Array.isArray(saved) ? (saved as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

/** Remembered Design Mode defaults, validated field by field with safe fallbacks. */
export function designModeDefaults(): DesignModeConfig {
  const saved = savedDefaults();
  return {
    variations: pick(saved.variations, DESIGN_VARIATIONS, DEFAULTS.variations),
    rounds: pick(saved.rounds, DESIGN_ROUNDS, DEFAULTS.rounds),
    implement: typeof saved.implement === 'boolean' ? saved.implement : DEFAULTS.implement,
  };
}

export function saveDesignModeDefaults(config: DesignModeConfig): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(
      DESIGN_MODE_KEY,
      JSON.stringify({
        ...savedDefaults(),
        variations: config.variations,
        rounds: config.rounds,
        implement: config.implement,
      }),
    );
  } catch {
    /* Kept for this window only. */
  }
}

/** Whether new threads start with Design Mode on. Stored alongside the defaults. */
export const designModeForNewThreads = (): boolean => savedDefaults().newThreads === true;

export function setDesignModeForNewThreads(on: boolean): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(DESIGN_MODE_KEY, JSON.stringify({ ...savedDefaults(), newThreads: on }));
  } catch {
    /* Kept for this window only. */
  }
}
