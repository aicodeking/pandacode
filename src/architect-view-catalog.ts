import { escape, icon } from './dom';
import { providerLogo } from './provider-logos';
import { fallbackModel } from './model-catalog';
import type { ModelSelection, TeamSnapshot } from './architect-types';
import type { Provider, ProviderId, ProviderModel } from './types';

/* Copy for the team setup and the Agents view (src/architect.ts): status names, a selection's model name and picker
 * label, the worker providers' catalogs folded into the view's own provider list, and the full-access note. Imported
 * only by architect.ts, so it loads with it, lazily. */

export const statusNames: Record<string, string> = { ready: 'Ready', running: 'Working', waiting: 'Waiting', paused: 'Paused', completed: 'Ready for review', failed: 'Needs attention', interrupted: 'Interrupted', queued: 'Queued', stopped: 'Stopped', parked: 'Waiting on sub-workers' };

export const modelName = (selection: ModelSelection, providers: readonly Provider[]): string =>
  providers.find(p => p.id === selection.provider)?.models.find(m => m.id === selection.model)?.name ?? fallbackModel(selection.provider, selection.model || 'default').name;

export const modelMarkup = (selection: ModelSelection, providers: readonly Provider[]): string =>
  `<span class="provider-small ${escape(selection.provider)}">${providerLogo(selection.provider)}</span><span>${escape(modelName(selection, providers))}${selection.reasoningEffort ? `<small> · ${escape(selection.reasoningEffort)}</small>` : ''}</span>${icon('down')}`;

/** Every provider the team's worker profiles and workers use, once each. */
export const teamProviderIds = (team: TeamSnapshot): ProviderId[] =>
  [...new Set([...team.config.workers, ...team.workers].map(worker => worker.provider))];

/** Loads each provider's catalog; a failed or empty load is left out. */
export async function loadCatalogs(ids: readonly ProviderId[], load: (provider: ProviderId) => Promise<ProviderModel[]>): Promise<ReadonlyMap<ProviderId, ProviderModel[]>> {
  const results = await Promise.allSettled(ids.map(load));
  return new Map(ids.flatMap((id, index) => { const result = results[index]; return result.status === 'fulfilled' && result.value.length ? [[id, result.value] as const] : []; }));
}

/** The provider list with each loaded catalog in place of the entry's own (a new copy per changed entry; the same list
 *  when nothing changed). */
export function withCatalogs(providers: Provider[], loaded: ReadonlyMap<ProviderId, ProviderModel[]>): Provider[] {
  if (!loaded.size) return providers;
  return providers.map(entry => { const models = loaded.get(entry.id); return models && entry.models !== models ? { ...entry, models } : entry; });
}

/** Whether the reader dismissed the full-access note for a team this session (session storage; unavailable counts as no). */
const accessKey = (taskId: string) => `pandacode.workers-access-dismissed.${taskId}`;
export const accessDismissed = (taskId: string): boolean => { try { return sessionStorage.getItem(accessKey(taskId)) === '1'; } catch { return false; } };
export const dismissAccess = (taskId: string): void => { try { sessionStorage.setItem(accessKey(taskId), '1'); } catch { /* storage off: the note stays */ } };

/** The full-access note's detail: the tip of its leading info mark (hover, focus, or pinned by a click or tap) and
 *  that mark's accessible description, so the note stays one line. */
export const ACCESS_EXCEPTION = "Approvals are granted under the lead's authority, whatever its own mode. Deploy and scheduling tools are the exception: they are declined, and the worker hands them back to the lead.";
