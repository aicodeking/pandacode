/** Settings → Git: the agent that writes commit messages, and what it reads. */
import { escape, icon } from './dom';
import { providerLogo } from './provider-logos';
import { includeUnstaged, readChoice, setIncludeUnstaged, supportsCommitMessages, writeChoice } from './commit-message';
import { settingRow, switchRow } from './settings';
import type { Provider, ProviderId, ProviderModel } from './types';

export interface CommitMessageSettingsHost {
  /** The harnesses Settings already lists, installed or not. */
  providers(): Provider[];
  /** The agent new tasks use, and the model it runs: what an unset preference follows. */
  fallback(): { provider: ProviderId; model: string };
  /** The app's remembered model for a harness. */
  defaultModel(provider: ProviderId): string;
  loadModels(provider: ProviderId): Promise<ProviderModel[]>;
}

type Picker = ReturnType<typeof import('./model-picker').openModelPicker>;

const DETAIL = 'The staged diff (or the whole working tree, if you turn that on), the changed file names and this repository’s recent commit subjects go to the agent you choose. It writes the message but never commits, and runs only when you ask for one.';

export function mountCommitMessageSettings(host: HTMLElement, deps: CommitMessageSettingsHost): () => void {
  let picker: Picker | undefined;
  let disposed = false;

  const offered = (): Provider[] => deps.providers().filter(provider => supportsCommitMessages(provider.id));
  const known = (id: ProviderId) => deps.providers().find(provider => provider.id === id);

  /** The saved agent, else the default agent when it can write one, else the first installed one. */
  function choice(): { provider: ProviderId; model: string } {
    const saved = readChoice();
    if (saved) return { provider: saved.provider, model: saved.model || deps.defaultModel(saved.provider) };
    const fallback = deps.fallback();
    if (supportsCommitMessages(fallback.provider)) return fallback;
    const first = offered().find(provider => provider.installed) ?? offered()[0];
    return first ? { provider: first.id, model: deps.defaultModel(first.id) } : { provider: 'claude', model: '' };
  }

  function modelName(provider: ProviderId, model: string): string {
    const models = known(provider)?.models ?? [];
    return models.find(item => item.id === model)?.name ?? (model || 'Default model');
  }

  function draw(): void {
    if (disposed) return;
    const current = choice();
    const missing = known(current.provider)?.installed === false;
    const name = known(current.provider)?.name ?? current.provider;
    host.innerHTML = `<div class="settings-group">
      ${settingRow('Write commit messages with', `<button type="button" class="settings-select" id="commit-message-agent" aria-haspopup="dialog" aria-expanded="false" aria-label="Agent that writes commit messages">${providerLogo(current.provider)}<span>${escape(name)} · ${escape(modelName(current.provider, current.model))}${missing ? ' · not installed' : ''}</span>${icon('down')}</button>`, DETAIL)}
      ${switchRow('commit-message-unstaged', 'Include unstaged changes', 'Read the whole working tree, not just the index. The commit itself still commits only staged files.', includeUnstaged())}
    </div>`;
  }

  const click = async (event: MouseEvent): Promise<void> => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>('#commit-message-agent') : null;
    if (!target) return;
    if (picker) { picker(); picker = undefined; return; }
    const { openModelPicker } = await import('./model-picker');
    if (disposed || !target.isConnected) return;
    picker = openModelPicker({
      anchor: target, providers: offered(), current: choice(), canSwitchProvider: true,
      loadModels: deps.loadModels, placement: 'below',
      onClose: () => { picker = undefined; },
      onSelect: async (provider, model) => {
        writeChoice({ provider, model });
        picker = undefined;
        draw();
      },
    });
  };

  const change = (event: Event): void => {
    const target = event.target;
    if (!(target instanceof HTMLInputElement) || target.id !== 'commit-message-unstaged') return;
    setIncludeUnstaged(target.checked);
  };

  host.addEventListener('click', click);
  host.addEventListener('change', change);
  draw();
  return () => {
    disposed = true;
    picker?.();
    picker = undefined;
    host.removeEventListener('click', click);
    host.removeEventListener('change', change);
    host.replaceChildren();
  };
}
