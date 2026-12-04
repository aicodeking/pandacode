// Small pure helpers of the workers panel (`architect.ts`): model and token-saver markup, status names and the access note.
import { escape, icon } from './dom';
import { providerLogo } from './provider-logos';
import { fallbackModel } from './model-catalog';
import { PACKS } from './token-saver';
import type { ModelSelection, TeamSnapshot, TeamWorker } from './architect-types';
import type { Provider } from './types';

export const statusNames: Record<string, string> = { ready: 'Ready', running: 'Working', waiting: 'Waiting', paused: 'Paused', completed: 'Ready for review', failed: 'Needs attention', interrupted: 'Interrupted', queued: 'Queued', stopped: 'Stopped', parked: 'Waiting on sub-workers' };
export const modelName = (selection: ModelSelection, providers: Provider[]) => providers.find(p => p.id === selection.provider)?.models.find(m => m.id === selection.model)?.name ?? fallbackModel(selection.provider, selection.model || 'default').name;
/** `Caveman lite · Quiet tools` as chips, or nothing. */
export const saverChips = (saver: TeamWorker['tokenSaver']) => {
  const names = (saver?.packs ?? []).map(id => `${PACKS.find(pack => pack.id === id)?.title ?? id}${id === 'caveman' && saver?.level ? ` ${saver.level}` : ''}`);
  if (!names.length) return '';
  const label = `Token saver: ${names.join(' · ')}`;
  return `<span class="architect-saver" role="note" aria-label="${escape(label)}" data-tip="${escape(label)}">${names.map(name => `<span class="architect-saver-chip">${escape(name)}</span>`).join('')}</span>`;
};
export const modelMarkup = (selection: ModelSelection, providers: Provider[]) => `<span class="provider-small ${escape(selection.provider)}">${providerLogo(selection.provider)}</span><span>${escape(modelName(selection, providers))}${selection.reasoningEffort ? `<small> · ${escape(selection.reasoningEffort)}</small>` : ''}</span>${icon('down')}`;

/** Whether the reader dismissed the full-access note for a team this session (session storage; unavailable counts as no). */
export const accessKey = (taskId: string) => `pandacode.workers-access-dismissed.${taskId}`;
export const accessDismissed = (taskId: string): boolean => { try { return sessionStorage.getItem(accessKey(taskId)) === '1'; } catch { return false; } };
export const dismissAccess = (taskId: string): void => { try { sessionStorage.setItem(accessKey(taskId), '1'); } catch { /* storage off: the note stays */ } };
/** A mirror's host cut text, files or rows of its reply to fit. */
export const teamCut = (team: TeamSnapshot & { truncated?: boolean; workersTruncated?: boolean }) =>
  Boolean(team.truncated || team.workersTruncated || team.workers.some(worker => (worker as { filesTruncated?: boolean }).filesTruncated));
