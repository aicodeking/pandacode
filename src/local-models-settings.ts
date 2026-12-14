import { call, preview } from './bridge';
import { escape, icon, isImeKey, morph } from './dom';
import { errorText } from './error-text';
import { trackSegment } from './motion';
import { filterAndSortLocalModels, hasSpeedEstimates, remoteModelCompatibility, uniqueCatalogModels } from './local-models-catalog';
import type { LocalModelFilters, LocalModelSort, LocalModelTab, LocalModelTagFilter } from './local-models-catalog';
import { mountLocalModelsHosts } from './local-models-hosts';
import { createMonitorPreferences } from './local-monitor-hud';
import type {
  LocalCatalogModel, LocalCatalogRefreshResult, LocalHostInfo, LocalHostTestResult, LocalModelDownloadProgress,
  LocalModelsOverview, LocalMonitorPreferences, LocalMonitorPreferencesPatch,
} from './local-models-types';
import {
  PAGE_SIZE, skeleton, systemHtml, focusRow, renderModelRow, setDownload, downloadPercent, phaseLabels,
  setText, setAttribute, installBlocker, isOllamaCloud, needsVerification, supportsLifecycle,
  type ModelAction, type ConfirmationAction, type ModelRow,
} from './local-models-rows';
import './local-models-settings.css';

interface LocalModelsEvents {
  'local-models-download': LocalModelDownloadProgress;
  'local-models-changed': { reason?: string } | undefined;
  'local-monitor-preferences-changed': Partial<LocalMonitorPreferences>;
}

type LocalModelsListen = <K extends keyof LocalModelsEvents>(
  name: K, callback: (payload: LocalModelsEvents[K]) => void,
) => Promise<() => void>;

type AfterUseSave = () => void | Promise<void>;

export interface LocalModelsSettingsOptions {
  invoke?: typeof call;
  listen?: LocalModelsListen;
  onUseModel?: (modelKey: string, modelName: string) => void | AfterUseSave | Promise<void | AfterUseSave>;
  onNotify?: (msg: string, tone?: 'info' | 'success' | 'error') => void;
  onMonitorToggle?: (pinned: boolean) => void;
}

export interface LocalModelsSettingsController {
  refresh(): Promise<void>;
  dispose(): void;
}

async function listenLocal<K extends keyof LocalModelsEvents>(name: K, callback: (payload: LocalModelsEvents[K]) => void) {
  if (preview) return (await import('./preview')).listen(name, callback);
  return (await import('@tauri-apps/api/event')).listen<LocalModelsEvents[K]>(name, event => callback(event.payload));
}

const message = (cause: unknown) => errorText(cause, 'An unexpected error occurred.');
const activePhase = (phase: LocalModelDownloadProgress['phase']) => phase === 'queued' || phase === 'resolving' || phase === 'downloading' || phase === 'verifying';
const isOllamaOffer = (model: LocalCatalogModel) => !model.installed && model.runtime === 'ollama' && !isOllamaCloud(model);

function retargetOllamaOffer(model: LocalCatalogModel, host: LocalHostInfo): LocalCatalogModel {
  const compatibility = host.scope === 'loopback' ? model.localCompatibility ?? model.compatibility : remoteModelCompatibility(model, host);
  // The catalog row keeps its ID while the operation follows the chosen endpoint.
  return {
    ...model, modelKey: `${host.id}/${model.runtimeModelId}`,
    hostId: host.id, hostName: host.name, hostScope: host.scope, compatibility,
  };
}

interface ModelError { action: ModelAction; message: string }

interface DownloadOutcome { model: LocalCatalogModel; signature: string; message: string; dismissed?: boolean }
// Model keys include the host ID. Keep terminal results (including dismissals) across Settings mounts.
const downloadOutcomes = new Map<string, DownloadOutcome>();
const downloadKey = ({ modelId, hostId }: LocalModelDownloadProgress) => modelId.startsWith(`${hostId}/`) ? modelId : `${hostId}/${modelId}`;
const visibleOutcome = (key: string) => {
  const outcome = downloadOutcomes.get(key);
  return outcome?.dismissed ? undefined : outcome;
};

const modelCommands: Record<ModelAction, string> = {
  install: 'local_models_install', use: 'local_models_set_default', load: 'local_models_load',
  unload: 'local_models_unload', remove: 'local_models_remove',
};

export function mountLocalModelsSettings(container: HTMLElement, opts: LocalModelsSettingsOptions = {}): LocalModelsSettingsController {
  const invoke = opts.invoke ?? call;
  const listen = opts.listen ?? listenLocal;
  const view = document.createElement('div');
  view.className = 'local-models-settings';
  view.innerHTML = skeleton;
  container.replaceChildren(view);

  const get = <T extends HTMLElement = HTMLElement>(selector: string) => view.querySelector<T>(selector)!;
  const group = get('.lm-tabs');
  const tabButtons = [...group.querySelectorAll<HTMLButtonElement>('[data-lm-tab]')];
  const list = get('.lm-model-list');
  const speedNotice = get('[data-lm-speed-notice]');
  const pageFooter = get('.lm-catalog-page');
  const pageCount = get('[data-lm-page-count]');
  const more = get<HTMLButtonElement>('[data-lm-more]');
  const search = get<HTMLInputElement>('.lm-search-input');
  const clear = get<HTMLButtonElement>('[data-lm-clear]');
  const sort = get<HTMLSelectElement>('[data-lm-sort]');
  const hostFilter = get<HTMLSelectElement>('[data-lm-host-filter]');
  const installHost = get<HTMLSelectElement>('[data-lm-install-host]');
  const hud = get<HTMLInputElement>('[data-lm-hud]');
  const pin = get<HTMLButtonElement>('[data-lm-pin]');
  const refreshButton = get<HTMLButtonElement>('[data-lm-refresh]');
  const reload = get<HTMLButtonElement>('[data-lm-reload]');
  const notice = get('[data-lm-notice]');
  const announcer = get('[data-lm-download-status]');
  const filters: LocalModelFilters = { tab: 'all', sort: 'popular', tag: 'all', compatibleOnly: false, query: '' };
  const rows = new Map<string, ModelRow>();
  const models = new Map<string, LocalCatalogModel>();
  const ollamaOffers = new Map<string, LocalCatalogModel>();
  const downloads = new Map<string, LocalModelDownloadProgress>();
  const downloadVersions = new Map<string, number>();
  const announcementMarks = new Map<string, string>();
  const pending = new Map<string, ModelAction>();
  const cancelling = new Set<string>();
  const errors = new Map<string, ModelError>();
  const handlers = new AbortController();
  const { signal } = handlers;
  const cleanups: (() => void)[] = [];

  let overview: LocalModelsOverview | undefined;
  let ollamaTarget: LocalHostInfo | undefined;
  let preferredInstallHost: string | undefined;
  let installPress: { modelKey: string; hostId: string; hostRevision: number | undefined } | undefined;
  const prefs = createMonitorPreferences();
  let prefsReady = false;
  let pageLimit = PAGE_SIZE;
  let segmentLabels = '';
  let confirming: { key: string; action: ConfirmationAction; hostId: string; hostRevision: number; url: string } | undefined;
  let refreshing = false;
  let pendingPrefs: LocalMonitorPreferencesPatch | undefined;
  let refreshRequested = false;
  let probeLanRequested: boolean | undefined;
  const hostProbes = new Set<string>();
  let refreshJob: Promise<void> | undefined;
  let downloadVersion = 0;
  let selectingModelKey: string | undefined;
  let defaultVersion = 0;

  const hosts = mountLocalModelsHosts(get('[data-lm-hosts]'), {
    test: args => invoke<LocalHostTestResult>('local_models_test_host', args),
    save: input => invoke('local_models_save_host', { input }),
    remove: hostId => invoke('local_models_delete_host', { hostId }),
    refresh: hostId => hostId ? refresh(false, hostId) : refresh(),
  });

  function setNotice(text = '', failed = false, retry = false) {
    setText(notice, text);
    notice.classList.toggle('lm-danger', failed);
    reload.toggleAttribute('hidden', !retry);
  }

  function renderPrefs() {
    const enabled = pendingPrefs?.enabled ?? prefs.value.enabled;
    const pinned = pendingPrefs?.pinned ?? prefs.value.pinned;
    if (hud.checked !== enabled) hud.checked = enabled;
    const disabled = String(!prefsReady || Boolean(pendingPrefs));
    setAttribute(hud, 'aria-disabled', disabled);
    setAttribute(pin, 'aria-disabled', disabled);
    setText(pin.querySelector('span')!, pinned ? 'Unpin Monitor' : 'Pin Monitor');
  }

  function renderToolbar() {
    setAttribute(get('[data-lm-compatible]'), 'aria-pressed', String(filters.compatibleOnly));
    for (const chip of view.querySelectorAll<HTMLElement>('[data-lm-tag]')) {
      setAttribute(chip, 'aria-pressed', String(filters.tag === chip.dataset.lmTag));
    }
    const hostIds = new Set([...models.values()].map(model => model.hostId));
    const allHosts = overview?.hosts ?? [];
    const ollamaHosts = allHosts.filter(host => host.enabled && host.runtime === 'ollama');
    const endpoints = allHosts.filter(host => hostIds.has(host.id) || (host.enabled && host.runtime === 'ollama'));
    if (filters.hostId && !endpoints.some(host => host.id === filters.hostId)) {
      filters.hostId = undefined;
      pageLimit = PAGE_SIZE;
    }
    morph(hostFilter, '<option value="">All hosts</option>' + endpoints.map(host =>
      `<option value="${escape(host.id)}">${escape(host.name)}</option>`).join(''));
    if (hostFilter.value !== (filters.hostId ?? '')) hostFilter.value = filters.hostId ?? '';
    hostFilter.toggleAttribute('hidden', endpoints.length < 2);
    const localRunning = overview?.runtimes.some(runtime => runtime.runtime === 'ollama' && runtime.running);
    const reachable = ollamaHosts.filter(host => host.id === 'local-ollama' ? localRunning : host.reachable);
    const candidates = reachable.length ? reachable : ollamaHosts;
    const filteredHost = endpoints.find(host => host.id === filters.hostId);
    ollamaTarget = filteredHost
      ? filteredHost.runtime === 'ollama' ? filteredHost : undefined
      : ollamaHosts.find(host => host.id === preferredInstallHost)
        ?? candidates.find(host => host.id === 'local-ollama')
        ?? candidates.find(host => host.scope === 'lan')
        ?? candidates[0];
    const destinations = filteredHost && ollamaTarget ? [ollamaTarget] : ollamaHosts;
    morph(installHost, destinations.map(host => {
      const explicitOffline = host.id === preferredInstallHost && !reachable.includes(host);
      const label = explicitOffline ? `${host.name} · Offline` : host.name;
      return `<option value="${escape(host.id)}"${filteredHost || explicitOffline || candidates.includes(host) ? '' : ' disabled'}>${escape(label)}</option>`;
    }).join(''));
    if (installHost.value !== (ollamaTarget?.id ?? '')) installHost.value = ollamaTarget?.id ?? '';
    installHost.toggleAttribute('disabled', Boolean(filteredHost));
    installHost.parentElement!.toggleAttribute('hidden', filteredHost ? !ollamaTarget : ollamaHosts.length < 2);
    const catalog = uniqueCatalogModels(catalogForHost());
    const counts: Record<LocalModelTab, number> = { all: catalog.length, mlx: 0, ollama: 0, installed: 0 };
    for (const model of catalog) {
      if (model.runtime !== 'openai') counts[model.runtime]++;
      if (model.installed) counts.installed++;
    }
    for (const button of tabButtons) {
      const tab = button.dataset.lmTab as LocalModelTab;
      setAttribute(button, 'aria-pressed', String(filters.tab === tab));
      setText(button.querySelector('span')!, overview ? String(counts[tab]) : '');
    }
    const labels = JSON.stringify([filters.tab, counts]);
    if (labels !== segmentLabels) {
      segmentLabels = labels;
      trackSegment(group, group.querySelector<HTMLElement>('[aria-pressed="true"]'));
    }
    setAttribute(refreshButton, 'aria-disabled', String(!overview || refreshing));
    refreshButton.toggleAttribute('data-refreshing', refreshing);
    setText(refreshButton.querySelector('span')!, refreshing ? 'Refreshing…' : 'Refresh MLX trending');
  }

  function rowProgress(model: LocalCatalogModel): LocalModelDownloadProgress | undefined {
    const id = model.modelKey;
    const progress = downloads.get(id);
    if (progress && (activePhase(progress.phase)
      || (progress.phase === 'completed' && pending.get(id) === 'install' && !model.installed))) return progress;
    if (progress || pending.get(id) !== 'install' || model.runtime === 'openai') return undefined;
    return {
      modelId: id, runtime: model.runtime, hostId: model.hostId, phase: 'queued',
      downloadedBytes: 0, totalBytes: model.downloadBytes || null, percent: null,
      speedBytesPerSec: null, statusText: '', error: null,
    };
  }

  function renderRow(model: LocalCatalogModel, row?: ModelRow): ModelRow {
    return renderModelRow(model, row, {
      overview, action: pending.get(model.modelKey),
      isDefault: overview?.defaultModelKey === model.modelKey, selecting: Boolean(selectingModelKey),
      confirmation: confirming?.key === model.modelKey ? confirming.action : undefined,
      error: errors.get(model.modelKey), outcome: visibleOutcome(model.modelKey),
      progress: rowProgress(model), cancelPending: cancelling.has(model.modelKey),
    });
  }

  function catalogForHost(): LocalCatalogModel[] {
    const catalog: LocalCatalogModel[] = [];
    for (const model of models.values()) {
      const entry = isOllamaOffer(model) && ollamaTarget
        ? retargetOllamaOffer(model, ollamaTarget) : model;
      if (filters.hostId && entry.hostId !== filters.hostId) continue;
      if (!entry.installed && models.get(entry.modelKey)?.installed) continue;
      catalog.push(entry);
    }
    return catalog;
  }

  function activeDownloads(visible: LocalCatalogModel[]): LocalCatalogModel[] {
    const displayed = new Set(visible.map(model => model.modelKey));
    const active: LocalCatalogModel[] = [];
    for (const key of new Set([...downloads.keys(), ...pending.keys(), ...downloadOutcomes.keys()])) {
      if (displayed.has(key)) continue;
      const outcome = visibleOutcome(key);
      if (outcome) {
        active.push({ ...outcome.model, id: `download/${key}` });
        continue;
      }
      const progress = downloads.get(key);
      const hostId = progress?.hostId ?? key.slice(0, key.indexOf('/'));
      const host = overview?.hosts.find(item => item.id === hostId);
      const offer = ollamaOffers.get(key.slice(hostId.length + 1));
      const model = host && offer ? retargetOllamaOffer(offer, host) : models.get(key);
      if (model && rowProgress(model)) active.push({ ...model, id: `download/${key}` });
    }
    return active;
  }

  function downloadModel(progress: LocalModelDownloadProgress, key: string): LocalCatalogModel | undefined {
    const host = overview?.hosts.find(item => item.id === progress.hostId);
    const offer = progress.runtime === 'ollama' ? ollamaOffers.get(key.slice(progress.hostId.length + 1)) : undefined;
    return rowForOperation(key)?.model ?? models.get(key) ?? (host && offer ? retargetOllamaOffer(offer, host) : undefined);
  }

  function reconcileDownload(progress: LocalModelDownloadProgress, key: string, model = downloadModel(progress, key)) {
    const phase = progress.phase;
    if (activePhase(phase)) downloadOutcomes.delete(key);
    if (errors.get(key)?.action === 'install') errors.delete(key);
    if (progress.runtime === 'ollama' && (phase === 'cancelled' || phase === 'error')) {
      const signature = JSON.stringify([phase, progress.statusText, progress.error, progress.downloadedBytes, progress.totalBytes]);
      const previous = downloadOutcomes.get(key);
      if (model && !previous?.dismissed && previous?.signature !== signature) {
        downloadOutcomes.set(key, { model, signature, message: progress.error || progress.statusText || phaseLabels[phase] });
      }
    } else if (phase === 'error') {
      errors.set(key, { action: 'install', message: progress.error || progress.statusText || phaseLabels[phase] });
    }
  }

  function renderList(resetPage = false) {
    if (!overview) return;
    if (resetPage) pageLimit = PAGE_SIZE;
    const focused = list.contains(document.activeElement) ? document.activeElement as HTMLElement : null;
    const focusedId = focused?.closest<HTMLElement>('[data-model-id]')?.dataset.modelId;
    const focusedKey = focusedId ? rows.get(focusedId)?.model.modelKey : undefined;
    const matching = filterAndSortLocalModels(catalogForHost(), filters);
    speedNotice.toggleAttribute('hidden', filters.sort !== 'fastest' || !matching.length || hasSpeedEstimates(matching));
    setText(speedNotice, speedNotice.hidden ? '' : "Speed estimates aren't available for these models — ordered by popularity");
    const page = matching.slice(0, pageLimit);
    const extra = activeDownloads(page);
    const visible = [...extra, ...page];
    const remaining = matching.length - page.length;
    pageFooter.toggleAttribute('hidden', remaining === 0);
    if (remaining) {
      setText(pageCount, `Showing ${page.length} of ${matching.length}`);
      setText(more, `Show ${Math.min(PAGE_SIZE, remaining)} more`);
    }
    const ids = new Set(visible.map(model => model.id));
    for (const [id, row] of rows) {
      if (ids.has(id)) continue;
      row.root.remove();
      rows.delete(id);
    }
    const placeholder = list.querySelector('.lm-empty');
    if (!visible.length) {
      const emptyText = filters.query || filters.tag !== 'all' || filters.compatibleOnly || filters.hostId
        ? 'No models match these filters.' : filters.tab === 'installed' ? 'No models installed yet.' : 'No models available.';
      if (list.childNodes.length === 1 && placeholder?.classList.contains('local-models-empty')) {
        setText(placeholder, emptyText);
      } else {
        const empty = document.createElement('p');
        empty.className = 'lm-empty local-models-empty';
        empty.setAttribute('role', 'listitem');
        empty.textContent = emptyText;
        list.replaceChildren(empty);
      }
    } else {
      placeholder?.remove();
    }
    const target = list.firstChild ? list : document.createDocumentFragment();
    let next = target.firstChild;
    for (const model of visible) {
      const oldRow = rows.get(model.id);
      const row = renderRow(model, oldRow);
      if (!oldRow) rows.set(model.id, row);
      if (row.root !== next) target.insertBefore(row.root, next);
      next = row.root.nextSibling;
    }
    if (target !== list) list.append(target);
    if (focused && document.activeElement === document.body) {
      const row = focusedKey ? rowForOperation(focusedKey) : undefined;
      if (row) focusRow(row, focused.getAttribute('data-lm-action'));
      else search.focus({ preventScroll: true });
    }
  }

  function rowForOperation(id: string) {
    return [...rows.values()].find(row => row.model.modelKey === id);
  }

  function redrawModel(id: string) {
    const row = rowForOperation(id);
    if (row) renderRow(row.model, row);
  }

  function renderCatalog(resetPage = false) {
    renderToolbar();
    renderList(resetPage);
  }

  function applyOverview(next: LocalModelsOverview, downloadsAtRequest: number, prefsAtRequest: number, defaultAtRequest: number) {
    if (overview && defaultAtRequest !== defaultVersion) next.defaultModelKey = overview.defaultModelKey;
    overview = next;
    if (!pendingPrefs && prefsAtRequest === prefs.sequence) prefs.snapshot({ preferences: next.monitorPreferences });
    prefsReady = true;
    if (confirming) {
      const host = next.hosts.find(item => item.id === confirming?.hostId);
      if (!host || (!host.enabled && confirming.action !== 'remove')
        || host.hostRevision !== confirming.hostRevision || host.url !== confirming.url) confirming = undefined;
    }
    models.clear();
    ollamaOffers.clear();
    for (const model of next.models) {
      models.set(model.id, model);
      if (isOllamaOffer(model)) ollamaOffers.set(model.runtimeModelId, model);
    }
    const reported = new Set<string>();
    for (const progress of next.downloads) {
      const key = downloadKey(progress);
      reported.add(key);
      if ((downloadVersions.get(key) ?? 0) <= downloadsAtRequest) {
        reconcileDownload(progress, key);
        if (progress.phase !== 'completed' || pending.get(key) === 'install') downloads.set(key, progress);
      }
    }
    for (const [id, progress] of downloads) {
      const model = models.get(id);
      const catalogOffer = progress.runtime === 'ollama' && ollamaOffers.has(id.slice(id.indexOf('/') + 1))
        && next.hosts.some(host => host.id === progress.hostId);
      if ((!model && !catalogOffer) || (model?.installed && !needsVerification(model)) || (progress.phase === 'completed' && pending.get(id) !== 'install')) {
        downloads.delete(id);
        downloadVersions.delete(id);
        if (!models.has(id)) errors.delete(id);
      } else if (activePhase(progress.phase) && !reported.has(id) && !pending.has(id)
        && (downloadVersions.get(id) ?? 0) <= downloadsAtRequest) {
        downloads.delete(id);
      }
    }

    morph(get('.lm-system-stats'), systemHtml(next), 6);
    renderPrefs();
    hosts.update(next.hosts);
    renderCatalog();
  }

  function refresh(probeLan?: boolean, probeHostId?: string): Promise<void> {
    if (signal.aborted) return Promise.resolve();
    if (probeHostId) hostProbes.add(probeHostId);
    else {
      refreshRequested = true;
      if (probeLan !== undefined) probeLanRequested ||= probeLan;
    }
    if (!refreshJob) {
      refreshJob = (async () => {
        // Clear the job in the same step as the final loop check: a request that arrives
        // between them would otherwise join a finished job and never be sent.
        try {
          do {
            const hostId = hostProbes.values().next().value;
            const probe = hostId ? { probeHostId: hostId, probeLan: false }
              : probeLanRequested === undefined ? undefined : { probeLan: probeLanRequested };
            if (hostId) hostProbes.delete(hostId);
            else {
              refreshRequested = false;
              probeLanRequested = undefined;
            }
            const downloadsAtRequest = downloadVersion;
            const prefsAtRequest = prefs.sequence;
            const defaultAtRequest = defaultVersion;
            try {
              const next = await invoke<LocalModelsOverview>('local_models_overview', probe);
              if (signal.aborted) return;
              applyOverview(next, downloadsAtRequest, prefsAtRequest, defaultAtRequest);
              if (!reload.hidden) setNotice();
            } catch (cause) {
              if (signal.aborted) return;
              setNotice(`Could not load Local Models. ${message(cause)}`, true, true);
              if (!overview) setText(list.querySelector('.lm-empty')!, 'The model catalog is unavailable.');
            }
          } while ((refreshRequested || hostProbes.size) && !signal.aborted);
        } finally {
          refreshJob = undefined;
        }
      })();
    }
    return refreshJob;
  }

  function onDownload(progress: LocalModelDownloadProgress) {
    if (signal.aborted) return;
    const id = downloadKey(progress);
    const { phase } = progress;
    downloadVersions.set(id, ++downloadVersion);
    const previous = downloads.get(id);
    downloads.set(id, progress);
    const row = rowForOperation(id);
    const model = downloadModel(progress, id);
    reconcileDownload(progress, id, model);
    if (model) {
      const percent = downloadPercent(progress);
      const bucket = phase === 'downloading' && percent != null ? Math.floor(percent / 10) * 10 : null;
      const mark = `${phase}:${bucket ?? ''}`;
      if (announcementMarks.get(id) !== mark) {
        announcementMarks.set(id, mark);
        setText(announcer, `${model.name}: ${phaseLabels[phase]}${bucket == null ? '' : `, ${bucket}%`}`);
      }
      if (row && previous && activePhase(previous.phase) && activePhase(phase)) {
        setDownload(row, progress, cancelling.has(id), model);
        row.signature = undefined;
      } else if (row && !visibleOutcome(id)) redrawModel(id);
      else renderList();
    }
    if (!activePhase(phase)) void refresh();
  }

  function confirmModel(model: LocalCatalogModel, action: ConfirmationAction) {
    const host = overview?.hosts.find(item => item.id === model.hostId);
    if (!host || host.hostRevision == null || (!host.enabled && action !== 'remove')) {
      errors.set(model.modelKey, { action, message: 'Refresh the host before confirming this action.' });
      redrawModel(model.modelKey);
      return;
    }
    const previous = confirming;
    confirming = { key: model.modelKey, action, hostId: host.id, hostRevision: host.hostRevision, url: host.url };
    if (previous && previous.key !== model.modelKey) redrawModel(previous.key);
    redrawModel(model.modelKey);
    const row = rowForOperation(model.modelKey);
    if (row) focusRow(row, `confirm-${action}`);
  }

  async function runModel(model: LocalCatalogModel, action: ModelAction, confirmed = false) {
    const { modelKey: id, hostId } = model;
    if (signal.aborted || pending.has(id)) return;
    if (action === 'remove' && needsVerification(model)) return;
    if ((action === 'load' || action === 'unload') && isOllamaCloud(model)) return;
    const dispatch = (action === 'load' || action === 'unload') && model.runtime === 'ollama';
    const host = dispatch || action === 'remove' ? overview?.hosts.find(item => item.id === hostId) : undefined;
    if (action === 'remove' && !confirmed) { confirmModel(model, 'remove'); return; }
    if (confirmed && (confirming?.key !== id || confirming.action !== action)) return;
    const confirmedHostRevision = confirmed ? confirming?.hostRevision : undefined;
    if (confirmed && (!host || (dispatch && !host.enabled) || confirmedHostRevision !== host.hostRevision || confirming?.url !== host.url)) {
      confirming = undefined;
      redrawModel(id);
      return;
    }
    if (dispatch && !confirmed && host?.ollamaDispatchConsented !== true) {
      confirmModel(model, action);
      return;
    }
    if (action === 'install' && (!supportsLifecycle(model) || !overview || installBlocker(model, overview))) return;
    if (action === 'use' && selectingModelKey) return;
    pending.set(id, action);
    errors.delete(id);
    if (action === 'install') {
      downloads.delete(id);
      announcementMarks.delete(id);
    }
    if (action === 'use') selectingModelKey = id;
    redrawAction();
    try {
      if (action === 'use') {
        const afterSave = await opts.onUseModel?.(id, model.name);
        await invoke(modelCommands.use, { modelKey: id });
        defaultVersion++;
        if (overview) overview.defaultModelKey = id;
        if (afterSave) await afterSave();
        else if (!signal.aborted) setNotice(`Default local model set to ${model.name}`);
        return;
      }
      const modelId = action === 'install' && model.runtime === 'ollama' ? model.runtimeModelId : model.id;
      await invoke(modelCommands[action], {
        modelId, runtime: model.runtime, hostId,
        ...(confirmed ? { confirmedHostRevision } : {}), ...(dispatch && confirmed ? { confirmed } : {}),
      });
      if (signal.aborted) return;
      if (confirming?.key === id) confirming = undefined;
      await refresh();
    } catch (cause) {
      const progress = downloads.get(id);
      if (action === 'install' && model.runtime === 'ollama') {
        const outcome = downloadOutcomes.get(id);
        if (!outcome) downloadOutcomes.set(id, { model, signature: message(cause), message: message(cause) });
        else if (!outcome.dismissed && progress?.phase === 'cancelled' && !progress.error) outcome.message = message(cause);
        if (!signal.aborted) renderList();
      }
      if (signal.aborted) {
        if (action === 'use') opts.onNotify?.(`Could not save the Local Models default. ${message(cause)}`, 'error');
        return;
      }
      if (action !== 'install' || (model.runtime !== 'ollama' && progress?.phase !== 'cancelled')) {
        errors.set(id, { action, message: errors.get(id)?.message ?? message(cause) });
      }
      if (confirmed) {
        if (confirming?.key === id) confirming = undefined;
        void refresh();
      }
    } finally {
      pending.delete(id);
      if (action === 'use') selectingModelKey = undefined;
      if (!signal.aborted) redrawAction();
    }

    function redrawAction() {
      if (action === 'use') {
        for (const id of rows.keys()) if (models.get(id)?.installed) redrawModel(id);
      } else redrawModel(id);
    }
  }

  async function cancelDownload({ modelKey: id, hostId }: LocalCatalogModel) {
    if (cancelling.has(id)) return;
    cancelling.add(id);
    redrawModel(id);
    try {
      await invoke('local_models_cancel_install', { modelId: id, hostId });
      if (!signal.aborted) await refresh();
    } catch (cause) {
      if (!signal.aborted) setNotice(`Could not cancel download. ${message(cause)}`, true);
    } finally {
      cancelling.delete(id);
      if (!signal.aborted) redrawModel(id);
    }
  }

  async function savePrefs(patch: LocalMonitorPreferencesPatch) {
    if (!prefsReady || pendingPrefs) { renderPrefs(); return; }
    pendingPrefs = patch;
    const feedback = get('[data-lm-prefs-feedback]');
    setText(feedback, '');
    const requested = prefs.sequence;
    renderPrefs();
    try {
      const saved = patch.pinned === undefined
        ? await invoke<LocalMonitorPreferences | null>('local_monitor_save_preferences', { preferences: patch })
        : await invoke<LocalMonitorPreferences | null>('local_monitor_pin', { pinned: patch.pinned });
      if (signal.aborted) return;
      prefs.update(saved ?? patch, requested);
      if (patch.pinned != null) opts.onMonitorToggle?.(prefs.value.pinned);
    } catch (cause) {
      if (signal.aborted) return;
      const text = `Could not update the Live Monitor. ${message(cause)}`;
      opts.onNotify?.(text, 'error');
      setText(feedback, text);
    } finally {
      pendingPrefs = undefined;
      if (!signal.aborted) renderPrefs();
    }
  }

  async function refreshTrending() {
    if (refreshing || !overview) return;
    refreshing = true;
    renderToolbar();
    setNotice('Refreshing MLX rankings…');
    try {
      const result = await invoke<LocalCatalogRefreshResult>('local_models_refresh_catalog');
      if (signal.aborted) return;
      await refresh();
      if (!signal.aborted) {
        const count = result.updatedCount;
        const summary = count ? `Updated ${count} ${count === 1 ? 'model' : 'models'}.` : '';
        const feedback = [summary, ...result.sourceNotes].filter(Boolean).join(' ') || 'MLX rankings are up to date.';
        if (reload.hidden) setNotice(feedback);
        else setNotice(`${notice.textContent} ${feedback}`, true, true);
      }
    } catch (cause) {
      if (!signal.aborted) setNotice(`Could not refresh trending models. ${message(cause)}`, true);
    } finally {
      refreshing = false;
      if (!signal.aborted) renderToolbar();
    }
  }

  function applySearch() {
    clear.hidden = !search.value;
    if (filters.query === search.value) return;
    filters.query = search.value;
    renderList(true);
  }

  search.addEventListener('input', event => {
    if (!(event instanceof InputEvent && event.isComposing)) applySearch();
  }, { signal });
  search.addEventListener('compositionend', applySearch, { signal });
  search.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    if (event.key === 'Enter') { event.preventDefault(); applySearch(); }
    if (event.key === 'Escape' && search.value) {
      event.preventDefault();
      event.stopPropagation();
      search.value = '';
      applySearch();
    }
  }, { signal });
  hud.addEventListener('change', () => { void savePrefs({ enabled: hud.checked }); }, { signal });
  sort.addEventListener('change', () => { filters.sort = sort.value as LocalModelSort; renderList(true); }, { signal });
  hostFilter.addEventListener('change', () => {
    filters.hostId = hostFilter.value || undefined;
    renderCatalog(true);
  }, { signal });
  installHost.addEventListener('change', () => {
    preferredInstallHost = installHost.value;
    renderCatalog();
  }, { signal });
  function installTarget(button: HTMLButtonElement) {
    const id = button.closest<HTMLElement>('[data-model-id]')?.dataset.modelId;
    const model = id ? rows.get(id)?.model : undefined;
    if (!model || (button.dataset.lmAction !== 'install'
      && !(button.dataset.lmAction === 'retry' && errors.get(model.modelKey)?.action === 'install'))) return;
    const host = overview?.hosts.find(item => item.id === model.hostId);
    return { modelKey: model.modelKey, hostId: model.hostId, hostRevision: host?.hostRevision };
  }
  document.addEventListener('pointerdown', event => {
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button') : null;
    installPress = event.button === 0 && button && view.contains(button) ? installTarget(button) : undefined;
  }, { capture: true, signal });
  document.addEventListener('pointercancel', () => { installPress = undefined; }, { capture: true, signal });
  view.addEventListener('keydown', event => {
    if (event.key === 'Enter' || event.key === ' ') installPress = undefined;
  }, { signal });
  view.addEventListener('click', event => {
    const button = (event.target as Element).closest<HTMLButtonElement>('button');
    const pressed = installPress;
    installPress = undefined;
    if (!button || button.getAttribute('aria-disabled') === 'true') return;
    const target = installTarget(button);
    if (pressed && (!target || target.modelKey !== pressed.modelKey || target.hostId !== pressed.hostId || target.hostRevision !== pressed.hostRevision)) return;
    const { lmTab, lmTag, lmAction } = button.dataset;
    if (lmTab) { filters.tab = lmTab as LocalModelTab; renderCatalog(true); return; }
    if (lmTag) { filters.tag = filters.tag === lmTag ? 'all' : lmTag as LocalModelTagFilter; renderCatalog(true); return; }
    if (button.hasAttribute('data-lm-compatible')) {
      filters.compatibleOnly = !filters.compatibleOnly;
      renderCatalog(true);
      return;
    }
    if (button === more) {
      const firstNew = pageLimit;
      pageLimit += PAGE_SIZE;
      renderList();
      const extra = list.querySelectorAll(':scope > [data-model-id^="download/"]').length;
      (list.children[firstNew + extra] as HTMLElement | undefined)?.focus();
      return;
    }
    if (button === clear) { search.value = ''; applySearch(); search.focus(); return; }
    if (button === pin && prefsReady) { void savePrefs({ pinned: !prefs.value.pinned }); return; }
    if (button === refreshButton) { void refreshTrending(); return; }
    if (button === reload) { void refresh(); return; }
    const id = button.closest<HTMLElement>('[data-model-id]')?.dataset.modelId;
    if (!id) return;
    const row = rows.get(id);
    if (!row) return;
    const { model } = row;
    switch (lmAction) {
      case 'cancel-download': void cancelDownload(model); break;
      case 'dismiss-download': {
        const outcome = downloadOutcomes.get(model.modelKey);
        if (outcome) outcome.dismissed = true;
        if (errors.get(model.modelKey)?.action === 'install') errors.delete(model.modelKey);
        renderList();
        break;
      }
      case 'remove': confirmModel(model, 'remove'); break;
      case 'cancel-remove': case 'cancel-dispatch': {
        const action = confirming?.action;
        confirming = undefined;
        redrawModel(model.modelKey);
        focusRow(row, action);
        break;
      }
      case 'confirm-remove': void runModel(model, 'remove', true); break;
      case 'confirm-load': void runModel(model, 'load', true); break;
      case 'confirm-unload': void runModel(model, 'unload', true); break;
      case 'retry': {
        const failed = errors.get(model.modelKey);
        if (failed) void runModel(model, failed.action);
        break;
      }
      case 'install': case 'use': case 'load': case 'unload': void runModel(model, lmAction); break;
    }
  }, { signal });

  function bind<K extends keyof LocalModelsEvents>(name: K, fn: (payload: LocalModelsEvents[K]) => void) {
    return listen(name, payload => { if (!signal.aborted) fn(payload); }).then(stop => {
      if (signal.aborted) stop();
      else cleanups.push(stop);
    }).catch(cause => {
      if (!signal.aborted) opts.onNotify?.(`Live model updates are unavailable. ${message(cause)}`, 'error');
    });
  }

  void Promise.all([
    bind('local-models-download', onDownload),
    bind('local-models-changed', event => {
      if (confirming && (event?.reason === 'hostSaved' || event?.reason === 'hostDeleted')) {
        const { key } = confirming;
        confirming = undefined;
        redrawModel(key);
      }
      void refresh();
    }),
    bind('local-monitor-preferences-changed', next => {
      if (next && prefs.update(next)) renderPrefs();
      if (!next || !prefsReady) void refresh();
    }),
  ]).then(() => refresh(false));
  trackSegment(group, tabButtons[0]);

  return {
    refresh: () => refresh(true),
    dispose() {
      if (signal.aborted) return;
      handlers.abort();
      cleanups.splice(0).forEach(stop => stop());
      hosts.dispose();
      view.remove();
    },
  };
}
