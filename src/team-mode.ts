/* How the Team button behaves, and named agent teams built in Settings. A named team is a
 * saved team profile whose lead may only orchestrate the models it lists (`rosterOnly`). */
import type { ModelSelection, TeamConfig, TeamLibrary, TeamProfile, TeamSetup, WorkerProfile } from './architect-types';
import type { ProviderId, ProviderModel } from './types';

const CLASSIC_KEY = 'pandacode.teamClassic';
export const TEAM_MODE_EVENT = 'pandacode:team-mode';
/** Named teams list at most this many models, like the automatic roster. */
export const TEAM_MODELS_MAX = 24;

/** True when Classic setup is offered alongside the Team menu's automatic choices. */
export function classicTeamSetup(): boolean {
  try { return localStorage.getItem(CLASSIC_KEY) === 'true'; } catch { return false; }
}
export function setClassicTeamSetup(on: boolean): void {
  try { localStorage.setItem(CLASSIC_KEY, String(on)); } catch { /* Kept for this window only. */ }
  window.dispatchEvent(new CustomEvent(TEAM_MODE_EVENT, { detail: on }));
}

export type TeamModel = { provider: ProviderId; harness: string; model: string; name: string; reasoningEffort?: string | null; efforts?: ProviderModel['reasoningEfforts'] };
export const modelKey = (model: Pick<TeamModel, 'provider' | 'model'>): string => `${model.provider}:${model.model}`;

/** A roster entry ID the native validator accepts: ASCII letters, digits, `_` and `-`. */
function rosterId(model: TeamModel, taken: ReadonlySet<string>): string {
  const base = `${model.provider}-${model.model || 'default'}`.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 72) || model.provider;
  let id = base;
  for (let n = 2; taken.has(id); n++) id = `${base}-${n}`;
  return id;
}

/** The saved setup for a named team: its lead plus every model it may orchestrate. */
export function namedTeamSetup(name: string, lead: TeamModel, models: readonly TeamModel[], limits?: TeamConfig | null): TeamSetup {
  const taken = new Set<string>();
  const workers: WorkerProfile[] = models.map(model => {
    const id = rosterId(model, taken); taken.add(id);
    return { id, name: `${model.name} · ${model.harness}`.slice(0, 80), provider: model.provider, model: model.model, reasoningEffort: model.reasoningEffort || null };
  });
  const architect: ModelSelection = { provider: lead.provider, model: lead.model, reasoningEffort: lead.reasoningEffort || null };
  const config: TeamConfig = { auto: true, rosterOnly: true, name: name.trim(), workers, maxParallel: limits?.maxParallel ?? 0, maxRounds: limits?.maxRounds ?? 8, maxAssignments: limits?.maxAssignments ?? 24, workspace: 'shared', summaryLimit: limits?.summaryLimit ?? 3072, ...(limits?.leadGuidance ? { leadGuidance: limits.leadGuidance } : {}) };
  return { architect, config };
}

/** Whether two setups are the same team, so a saved profile still describes the form. */
const selectionKey = (model: ModelSelection) => [model.provider, model.model, model.reasoningEffort ?? null];
export function sameTeamSetup(left: TeamSetup, right: TeamSetup): boolean {
  const key = (setup: TeamSetup) => JSON.stringify([selectionKey(setup.architect),
    setup.config.workers.map(worker => [worker.id, worker.name, ...selectionKey(worker)]),
    setup.config.maxParallel, setup.config.maxRounds, setup.config.maxAssignments, setup.config.workspace, setup.config.summaryLimit, setup.config.leadGuidance?.trim() || null]);
  return key(left) === key(right);
}

/** The Team menu's footer, which sets the team new conversations start with. */
export const TEAM_DEFAULT_LABEL = 'Start new conversations with this team';
/** A conversation with no team has nothing a new conversation could default to. */
export const TEAM_DEFAULT_NO_TEAM_TITLE = 'This conversation has no team yet. Turn one on here to start new conversations with it.';

/** Whether new conversations start with `setup`: the library keeps a default at all, and it is this team. */
export function isDefaultTeam(library: TeamLibrary | null, setup: TeamSetup | null): boolean {
  return Boolean(library?.enabled && setup && library.lastSetup && sameTeamSetup(library.lastSetup, setup));
}

export type TeamDefaultFooter = {
  label: string;
  checked: boolean;
  /** Disabled on a conversation with no team. */
  disabled: boolean;
  /** The footer control's tooltip, and why it is disabled. */
  title: string;
};

/** The footer control's state and copy, shared by the menu and its tests. */
export function teamDefaultFooter(library: TeamLibrary | null, setup: TeamSetup | null): TeamDefaultFooter {
  if (!setup) return { label: TEAM_DEFAULT_LABEL, checked: false, disabled: true, title: TEAM_DEFAULT_NO_TEAM_TITLE };
  return isDefaultTeam(library, setup)
    ? { label: TEAM_DEFAULT_LABEL, checked: true, disabled: false, title: 'New conversations start with this team. This conversation keeps its own.' }
    : { label: TEAM_DEFAULT_LABEL, checked: false, disabled: false, title: 'Turn on to start new conversations with this team. This conversation keeps its own.' };
}

export const namedTeams = (library: TeamLibrary): TeamProfile[] => library.profiles.filter(profile => profile.setup.config.rosterOnly);

export function teamDetail(profile: TeamProfile, harnessName: (id: ProviderId) => string): string {
  const { architect, config } = profile.setup;
  const lead = config.workers.find(worker => worker.provider === architect.provider && worker.model === architect.model);
  const count = config.workers.length;
  return `${count} model${count === 1 ? '' : 's'} · led by ${lead ? lead.name : `${architect.model || 'Default'} · ${harnessName(architect.provider)}`}`;
}

/** Whether a task's team is this named team. */
export function isTeam(config: TeamConfig | undefined, profile: TeamProfile): boolean {
  return Boolean(config?.rosterOnly && config.name === profile.setup.config.name
    && JSON.stringify(config.workers) === JSON.stringify(profile.setup.config.workers));
}
