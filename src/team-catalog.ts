/* The model lists behind an automatic team and Settings → Model routing. */
import type { WorkerProfile } from './architect-types';
import type { ProviderId, ProviderModel } from './types';

/** Native validation counts UTF-8 bytes, so a long CJK name must be cut by bytes, not UTF-16 units. */
export function clipBytes(text: string, max: number): string {
  const encoder = new TextEncoder();
  let out = '';
  for (const char of text) {
    if (encoder.encode(out + char).length > max) break;
    out += char;
  }
  return out;
}

/** Native accepts up to this many catalog entries. */
export const CATALOG_MAX = 1000;
export const ROSTER_MAX = 24, ROSTER_PER_HARNESS = 6;
export interface CatalogHarness { id: ProviderId; name: string; models: readonly Pick<ProviderModel, 'id' | 'name'>[] }

/** Every model of every harness (deduped by provider + model), ordered round-robin across
 * harnesses so the cap never drops a harness entirely. `roster` is the short list the lead sees:
 * the first few models of each harness, with the same ids as the catalog. */
export function buildTeamCatalog(harnesses: readonly CatalogHarness[]): { roster: WorkerProfile[]; catalog: WorkerProfile[] } {
  const seen = new Set<string>(), taken = new Set<string>();
  const lists = harnesses.map(harness => harness.models.filter(model => {
    const key = `${harness.id}\u0000${model.id}`;
    if (!model.id || seen.has(key)) return false;
    seen.add(key); return true;
  }));
  const profiles = new Map<string, WorkerProfile>();
  const catalog: WorkerProfile[] = [];
  for (let position = 0; catalog.length < CATALOG_MAX && lists.some(list => position < list.length); position++) {
    harnesses.forEach((harness, index) => {
      const model = lists[index][position];
      if (!model || catalog.length >= CATALOG_MAX) return;
      const base = `${harness.id}-${model.id}`.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/-+$/, '').slice(0, 72) || harness.id;
      let id = base;
      for (let n = 2; taken.has(id); n++) id = `${base.slice(0, 72 - String(n).length - 1)}-${n}`;
      taken.add(id);
      const profile: WorkerProfile = { id, name: clipBytes(`${model.name} · ${harness.name}`, 80), provider: harness.id, model: model.id, reasoningEffort: null };
      profiles.set(`${harness.id}\u0000${model.id}`, profile);
      catalog.push(profile);
    });
  }
  const roster: WorkerProfile[] = [];
  harnesses.forEach((harness, index) => {
    for (const model of lists[index].slice(0, ROSTER_PER_HARNESS)) {
      const profile = profiles.get(`${harness.id}\u0000${model.id}`);
      if (profile && roster.length < ROSTER_MAX) roster.push(profile);
    }
  });
  return { roster, catalog };
}

/** A long catalog has this many automatic team slots, plus `default` and manually added models. */
export const TEAM_LIMIT = 10;
/** Models a user may add for teams per harness. */
export const ADDED_MAX = 50;
export interface TeamLimit { recent: readonly string[]; added: readonly string[]; excluded?: readonly string[]; unlimited?: boolean; preferred?: string }
export interface LimitedModels<M> { models: M[]; recent: Set<string>; total: number; limited: boolean }

/** A discovered preferred model takes one automatic slot. The remaining slots go to recent models
 * (newest first), with added models and `default` also kept. Short and unlimited catalogs pass through,
 * except for an explicit exclusion of the preferred model. */
export function limitTeamModels<M extends { id: string }>(models: readonly M[], { recent, added, excluded = [], unlimited = false, preferred }: TeamLimit): LimitedModels<M> {
  const ids = new Set(models.map(m => m.id).filter(id => id && id !== 'default'));
  const off = new Set(excluded);
  if (unlimited || ids.size <= TEAM_LIMIT) {
    return { models: models.filter(m => m.id !== preferred || !off.has(m.id)), recent: new Set(), total: ids.size, limited: false };
  }
  const preferredSlot = preferred && ids.has(preferred) && !off.has(preferred) ? [preferred] : [];
  const latest = new Set([...new Set(recent)].filter(id => ids.has(id) && !off.has(id) && id !== preferred).slice(0, TEAM_LIMIT - preferredSlot.length));
  if (preferredSlot.length && recent.includes(preferredSlot[0])) latest.add(preferredSlot[0]);
  const keep = new Set([...preferredSlot, ...latest, ...added.filter(id => !off.has(id))]);
  return { models: models.filter(m => m.id === 'default' || keep.has(m.id)), recent: latest, total: ids.size, limited: true };
}

/** Fired on `window` with the provider id when its added models change. */
export const TEAM_MODELS_EVENT = 'pandacode:team-models';
let recency: { used(id: ProviderId): readonly string[]; unlimited(id: ProviderId): boolean } = { used: () => [], unlimited: () => false };
/** main.ts hands over task recency (models by last prompt) and OpenCode's saved-selection flag. */
export function setTeamRecency(source: typeof recency): void { recency = source; }
function storedIds(key: string): string[] {
  try {
    const stored = JSON.parse(localStorage.getItem(key) || '[]');
    return Array.isArray(stored) ? stored.filter((id): id is string => typeof id === 'string' && id.length > 0 && id.length <= 200) : [];
  } catch { return []; }
}
const addedKey = (id: ProviderId) => `pandacode.team-models.added.${id}`;
const excludedKey = (id: ProviderId) => `pandacode.team-models.excluded.${id}`;
export const addedTeamModels = (id: ProviderId): string[] => storedIds(addedKey(id)).slice(0, ADDED_MAX);
/** Recently used models the user dropped from teams; they stay out until added again. */
export const excludedTeamModels = (id: ProviderId): string[] => storedIds(excludedKey(id));
/** A discovered model each harness keeps in its automatic pool even when it was never used recently. */
const PREFERRED_TEAM_MODEL: Partial<Record<ProviderId, string>> = { devin: 'swe-2-1-medium', codex: 'gpt-6.3-astra' };
function teamLimit(id: ProviderId): TeamLimit {
  return {
    recent: recentTeamModelIds(id),
    added: addedTeamModels(id),
    excluded: excludedTeamModels(id),
    unlimited: recency.unlimited(id),
    preferred: PREFERRED_TEAM_MODEL[id],
  };
}

/** The models of `id` teams may use. */
export function teamModels<M extends { id: string }>(id: ProviderId, models: readonly M[]): LimitedModels<M> {
  return limitTeamModels(models, teamLimit(id));
}

/** Models kept automatically use the exclusion list. Other models use the added list. */
export function toggleTeamModel<M extends { id: string }>(models: readonly M[], limit: TeamLimit, model: string, on: boolean): { added: string[]; excluded: string[] } {
  const added = limit.added.filter(id => id !== model), excluded = (limit.excluded ?? []).filter(id => id !== model);
  const automatic = model === limit.preferred || limitTeamModels(models, { ...limit, added, excluded }).recent.has(model);
  if (on) return { added: automatic ? added : [...added, model], excluded };
  return { added, excluded: automatic ? [...excluded, model] : excluded };
}

export function setTeamModelOn<M extends { id: string }>(id: ProviderId, models: readonly M[], model: string, on: boolean): void {
  const next = toggleTeamModel(models, teamLimit(id), model, on);
  localStorage.setItem(addedKey(id), JSON.stringify(next.added.slice(0, ADDED_MAX)));
  localStorage.setItem(excludedKey(id), JSON.stringify(next.excluded));
  window.dispatchEvent(new CustomEvent(TEAM_MODELS_EVENT, { detail: id }));
}

/** The ids of `id`'s recently used models, newest first, before any exclusion — what the dialogs badge. */
export function recentTeamModelIds(id: ProviderId): string[] {
  return [...new Set([...recency.used(id), ...storedIds(`pandacode.recent-models.${id}`)])].filter(model => model && model !== 'default');
}

/** The display names that `models` uses more than once: duplicate names hide which model (or endpoint)
 * a row is, so those rows show their id beside the name. */
export function dupModelNames(models: readonly { name: string }[]): Set<string> {
  const seen = new Set<string>(), dupes = new Set<string>();
  for (const m of models) {
    if (seen.has(m.name)) dupes.add(m.name);
    seen.add(m.name);
  }
  return dupes;
}

/** Installed harnesses with their discovered models (falling back to the built-in list), limited by `teamModels`. */
export async function installedCatalog(providers: readonly { id: ProviderId; name: string; installed: boolean; models: ProviderModel[] }[], loadModels: (id: ProviderId) => Promise<ProviderModel[]>) {
  const installed = providers.filter(p => p.installed);
  const loaded = await Promise.allSettled(installed.map(p => loadModels(p.id)));
  return buildTeamCatalog(installed.map((p, i) => ({ id: p.id, name: p.name, models: teamModels(p.id, loaded[i].status === 'fulfilled' ? loaded[i].value : p.models).models })));
}
