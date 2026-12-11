import { escape, icon, morph } from './dom';
import { compatibilityBadge, formatBytes, formatContext, formatParams, formatSpeed, isOllamaCloudModel, ollamaDispatchNotice } from './local-models-catalog';
import type { LocalModelSort, LocalModelTab, LocalModelTagFilter } from './local-models-catalog';
import { localRuntimeLabels } from './local-models-hosts';
import type { LocalCatalogModel, LocalCatalogRuntime, LocalModelDownloadProgress, LocalModelsOverview } from './local-models-types';

const tabs = { all: 'All', mlx: 'MLX', ollama: 'Ollama', installed: 'Installed' } satisfies Record<LocalModelTab, string>;
export const PAGE_SIZE = 40;
const sorts = {
  popular: 'Popular', trending: 'Trending', fastest: 'Fastest for this system', size: 'Smallest download', context: 'Largest context',
} satisfies Record<LocalModelSort, string>;
const tags = {
  'sota-coding': 'SOTA Coding', agentic: 'Agentic', reasoning: 'Reasoning', fast: 'Fast',
} satisfies Record<Exclude<LocalModelTagFilter, 'all'>, string>;
export const setText = (element: Element, text: string) => { if (element.textContent !== text) element.textContent = text; };
export const setAttribute = (element: Element, name: string, value: string) => { if (element.getAttribute(name) !== value) element.setAttribute(name, value); };
const percentage = (value: number) => Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : 0;
export const supportsLifecycle = (model: LocalCatalogModel) => model.runtime === 'ollama' || (model.runtime === 'mlx' && model.hostId === 'local-mlx');
export const needsVerification = (model: LocalCatalogModel) => model.installed && model.runtime === 'mlx' && model.verificationState === 'unverified_cache';
export const isOllamaCloud = (model: LocalCatalogModel) => model.tags.includes('ollama-cloud') || isOllamaCloudModel(model.runtime, model.runtimeModelId, model.hostScope);

function localPrerequisite(runtime: LocalCatalogRuntime, { hardware, hosts, runtimes }: LocalModelsOverview): string {
  if (hosts.find(host => host.id === `local-${runtime}`)?.enabled === false) return `Enable Local ${localRuntimeLabels[runtime]} host to install`;
  const status = runtimes.find(item => item.runtime === runtime);
  if (runtime === 'mlx') {
    if (!hardware.mlxSupported) return hardware.mlxUnsupportedReason || 'MLX requires Apple Silicon.';
    return status?.available ? '' : 'Setup required · Install mlx-lm';
  }
  return status?.running ? '' : 'Start Ollama to install';
}

export function installBlocker(model: LocalCatalogModel, overview: LocalModelsOverview): string {
  const host = overview.hosts.find(item => item.id === model.hostId);
  const setup = model.runtime !== 'openai' && model.hostId === `local-${model.runtime}` ? localPrerequisite(model.runtime, overview)
    : !host?.enabled ? `Enable ${model.hostName} in Endpoints to install`
    : !host.reachable ? `Start ${localRuntimeLabels[model.runtime]} on ${model.hostName}, then test its connection to install` : '';
  return setup || (model.compatibility.tier === 'incompatible' ? model.compatibility.reason || 'This model does not fit this system.' : '');
}

export function systemHtml(overview: LocalModelsOverview): string {
  const { hardware, runtimes } = overview;
  const { cpuName, arch, isAppleSilicon, unifiedMemory, totalRamBytes, usedRamBytes, memoryPressure, gpuName, gpuVramBytes, gpuVramUsedBytes } = hardware;
  const ram = totalRamBytes > 0 ? `${formatBytes(usedRamBytes)} / ${formatBytes(totalRamBytes)}` : 'Unavailable';
  const gpuMemoryLabel = unifiedMemory ? (isAppleSilicon ? 'Metal GPU budget' : 'GPU memory') : 'VRAM';
  const graphics = gpuVramBytes == null ? ''
    : gpuVramUsedBytes == null ? ` · ${formatBytes(gpuVramBytes)} ${gpuMemoryLabel}`
      : ` · ${formatBytes(gpuVramUsedBytes)} / ${formatBytes(gpuVramBytes)} ${gpuMemoryLabel}`;
  const pressure = memoryPressure === 'critical' ? 'Critical pressure' : memoryPressure === 'warn' ? 'Elevated pressure' : '';
  const ramLabel = unifiedMemory ? 'Unified memory' : 'System memory';
  return `<div class="ds-row lm-system-row">${icon('monitor')}<span class="ds-row-main"><strong class="ds-row-title">${escape(cpuName || arch || 'System hardware')}</strong>
    ${gpuName || graphics ? `<span class="ds-row-sub">${escape((gpuName || 'GPU') + graphics)}</span>` : ''}</span></div>
  <div class="ds-row lm-memory">
    <div class="lm-split"><span>${ramLabel}</span><span class="lm-meta">${ram}</span></div>
    ${totalRamBytes > 0 ? `<div class="ds-meter" role="meter" aria-label="${ramLabel}" aria-valuemin="0" aria-valuemax="100"
      aria-valuenow="${Math.round(percentage(usedRamBytes / totalRamBytes * 100))}" aria-valuetext="${ram}"><span style="--ds-value:${percentage(usedRamBytes / totalRamBytes * 100)}%"></span></div>` : ''}
    ${pressure ? `<span class="lm-meta ${memoryPressure === 'critical' ? 'lm-danger' : 'lm-warning'}">${pressure}</span>` : ''}
  </div>
  <div class="ds-row lm-runtime-row">${runtimes.map(runtime => {
    const supported = runtime.runtime !== 'mlx' || hardware.mlxSupported;
    const state = runtime.running ? 'Running' : !supported ? 'Unsupported' : runtime.available ? 'Stopped' : 'Unavailable';
    const detail = runtime.detail || (supported ? null : hardware.mlxUnsupportedReason) || runtime.endpoint;
    const prerequisite = localPrerequisite(runtime.runtime, overview);
    return `<div class="lm-inline"><span class="ds-chip ds-chip-text" title="${escape(detail)}"><span class="ds-dot ${runtime.running ? 'ds-success' : ''}" aria-hidden="true"></span>${localRuntimeLabels[runtime.runtime]} · ${state}${runtime.version ? ` · ${escape(runtime.version)}` : ''}</span>
      ${prerequisite ? `<span class="lm-meta lm-warning">${escape(prerequisite)}</span>` : ''}</div>`;
  }).join('')}</div>`;
}

export type ModelAction = 'install' | 'use' | 'load' | 'unload' | 'remove';
export type ConfirmationAction = Extract<ModelAction, 'remove' | 'load' | 'unload'>;

function actionButton(action: string, label: string, cls = 'ds-btn', busy = false): string {
  return `<button type="button" class="${cls}" data-lm-action="${action}" data-id="${action}" aria-disabled="${busy}">${label}</button>`;
}

function modelInfoHtml(model: LocalCatalogModel, blocker: string, hardware?: LocalModelsOverview['hardware']): string {
  const { tone, text, detail } = compatibilityBadge(model.compatibility);
  const unknownVram = hardware && !hardware.unifiedMemory && hardware.gpuVramBytes == null
    && model.hostScope === 'loopback' && model.compatibility.tier === 'tight';
  const fitReason = unknownVram ? 'GPU VRAM undetected. Fit is estimated from system RAM.' : model.compatibility.reason;
  const metadata = [
    localRuntimeLabels[model.runtime],
    [model.paramsBillions > 0 ? formatParams(model.paramsBillions, model.activeParamsBillions) : '', model.quantization].filter(Boolean).join(' · '),
    model.contextWindow > 0 ? formatContext(model.contextWindow) : '',
    model.installed && model.hostScope !== 'loopback' ? model.hostName : '',
  ].filter(Boolean);
  const rank = model.trendingScore >= 75 ? 'Trending' : model.popularityRank > 0 && model.popularityRank <= 20 ? 'Popular' : '';
  const toolSupport = model.supportsTools === true ? '<span class="ds-chip ds-chip-text" title="Tool calling is available">Agentic</span>'
    : model.supportsTools === false ? '<span class="ds-chip ds-chip-text" title="Tool calling is unavailable">Chat only</span>'
    : '<span class="ds-chip ds-chip-text">Tool support unknown</span>';
  return `<div class="lm-inline"><strong class="ds-row-title">${escape(model.name)}</strong>
    ${rank ? `<span class="ds-chip ds-chip-text lm-rank">${rank}</span>` : ''}</div>
    ${model.description ? `<p class="lm-description lm-meta">${escape(model.description)}</p>` : ''}
    <div class="lm-inline lm-model-facts">
      ${metadata.map(value => `<span class="ds-chip">${escape(value)}</span>`).join('')}
      ${model.tags.includes('ollama-cloud') ? '<span class="ds-chip ds-chip-text" title="External inference through Ollama Cloud">Ollama Cloud</span>' : ''}
      ${needsVerification(model)
        ? '<span class="ds-chip ds-chip-text" title="Imported from the Hugging Face cache. Verify and install before loading in Settings. Running from this cache requires explicit consent.">Imported cache · consent on run</span>' : ''}
      ${toolSupport}
      ${model.downloadBytes > 0 && !model.installed ? `<span class="ds-chip" title="Download size">${formatBytes(model.downloadBytes)}</span>` : ''}
    </div>
    <div class="lm-inline lm-fit-line">
      <span class="ds-chip ds-chip-text lm-compat lm-compat-${tone}" title="${escape(detail)}">${escape(text)}</span>
      ${model.compatibility.requiredMemoryBytes > 0 ? `<span class="lm-meta">${formatBytes(model.compatibility.requiredMemoryBytes)} estimated memory</span>` : ''}
      ${model.loaded ? `<span class="lm-inline lm-status lm-meta"><span class="ds-dot ds-success" aria-hidden="true"></span>Loaded${model.loadedMemoryBytes != null ? ` · ${formatBytes(model.loadedMemoryBytes)}` : ''}</span>` : ''}
    </div>
    ${fitReason && fitReason !== blocker ? `<p class="lm-meta lm-fit-reason">${escape(fitReason)}</p>` : ''}`;
}

function modelActionsHtml(model: LocalCatalogModel, isDefault: boolean, blocker: string, selecting: boolean, pending?: ModelAction, confirming?: ConfirmationAction): string {
  const busy = pending !== undefined;
  const verify = needsVerification(model);
  const install = () => {
    if (!supportsLifecycle(model)) return '';
    const label = verify ? 'Verify &amp; Install'
      : model.runtime === 'ollama' && model.hostId !== 'local-ollama' ? `Install on ${escape(model.hostName)}` : 'Install';
    if (blocker) {
      const reason = escape(blocker);
      return `<span class="lm-meta lm-warning lm-install-blocker">${reason}</span>
        <button type="button" class="ds-btn-primary" data-lm-action="install" data-id="install" disabled aria-disabled="true" title="${reason}" aria-description="${reason}">${label}</button>`;
    }
    return actionButton('install', label, 'ds-btn-primary', busy);
  };
  if (!model.installed) return install();
  if (confirming === 'remove') return actionButton('confirm-remove', pending === 'remove' ? 'Removing…' : 'Confirm remove', 'ds-btn lm-danger', busy)
    + actionButton('cancel-remove', 'Cancel', 'ds-btn', busy);
  if (confirming) {
    const label = confirming === 'load' ? 'Load' : 'Unload';
    return `<span class="lm-meta lm-warning">${ollamaDispatchNotice}</span>`
      + actionButton(`confirm-${confirming}`, `Confirm &amp; ${label}`, 'ds-btn-primary', busy)
      + actionButton('cancel-dispatch', 'Cancel', 'ds-btn', busy);
  }
  const use = isDefault ? '<span class="ds-chip ds-chip-text" tabindex="-1" data-lm-active>Active</span>'
    : actionButton('use', pending === 'use' ? 'Selecting…' : 'Use', 'ds-btn-primary', busy || selecting);
  if (!supportsLifecycle(model)) return use;
  const residency = isOllamaCloud(model) ? '' : model.loaded
    ? actionButton('unload', pending === 'unload' ? 'Unloading…' : 'Unload', 'ds-btn', busy)
    : verify ? '' : actionButton('load', pending === 'load' ? 'Loading…' : 'Load', 'ds-btn', busy);
  const removal = verify ? '<span class="lm-meta">Managed in Hugging Face cache</span>' : actionButton('remove', 'Remove', 'ds-btn', busy);
  return use + (verify ? install() : '') + residency + removal;
}

const progressMarkup = `<div class="lm-download-main">
  <div class="lm-split">
    <strong class="lm-download-phase"></strong>
    <span class="lm-download-percent lm-meta"></span>
  </div>
  <div class="ds-meter" role="progressbar" aria-valuemin="0" aria-valuemax="100"><span></span></div>
  <div class="lm-inline lm-meta lm-download-detail"></div>
</div>
<button type="button" class="ds-btn" data-lm-action="cancel-download">Cancel</button>`;

export const phaseLabels: Record<LocalModelDownloadProgress['phase'], string> = {
  queued: 'Queued', resolving: 'Resolving files', downloading: 'Downloading', verifying: 'Verifying',
  completed: 'Download complete', cancelled: 'Download cancelled', error: 'Download failed',
};

export function downloadPercent(progress: LocalModelDownloadProgress): number | null {
  const { percent, totalBytes, downloadedBytes, phase } = progress;
  if (phase === 'completed') return 100;
  if (percent != null) return percentage(percent);
  return totalBytes != null && totalBytes > 0 ? percentage(downloadedBytes / totalBytes * 100) : null;
}

export type ModelRow = {
  model: LocalCatalogModel;
  root: HTMLElement;
  info: HTMLElement;
  actions: HTMLElement;
  feedback: HTMLElement;
  progress: HTMLElement;
  download?: ReturnType<typeof mountDownload>;
  signature?: string;
};

function mountDownload(progress: HTMLElement) {
  progress.innerHTML = progressMarkup;
  const get = <T extends HTMLElement = HTMLElement>(selector: string) => progress.querySelector<T>(selector)!;
  return {
    phase: get('.lm-download-phase'), percent: get('.lm-download-percent'), detail: get('.lm-download-detail'),
    meter: get('.ds-meter'), bar: get('.ds-meter > span'), cancel: get<HTMLButtonElement>('[data-lm-action]'),
  };
}

function createRow(model: LocalCatalogModel, info: string, actions: string, feedback: string): ModelRow {
  const root = document.createElement('div');
  root.className = 'lm-model-row';
  root.dataset.modelId = model.id;
  root.setAttribute('role', 'listitem');
  root.tabIndex = -1;
  root.innerHTML = `<div class="ds-row lm-model-header"><div class="ds-row-main lm-model-info">${info}</div>
    <div class="lm-actions">${actions}</div></div><div class="lm-download" hidden></div><div class="lm-model-feedback">${feedback}</div>`;
  const get = (selector: string) => root.querySelector<HTMLElement>(selector)!;
  return {
    model, root, info: get('.lm-model-info'), actions: get('.lm-actions'), feedback: get('.lm-model-feedback'),
    progress: get('.lm-download'),
  };
}

export function setDownload(row: ModelRow, progress: LocalModelDownloadProgress | undefined, cancelling: boolean, model: LocalCatalogModel) {
  row.progress.toggleAttribute('hidden', !progress);
  row.actions.toggleAttribute('hidden', Boolean(progress));
  if (!progress) return;
  const download = row.download ??= mountDownload(row.progress);
  const { phase, statusText, downloadedBytes, totalBytes, speedBytesPerSec } = progress;
  const percent = downloadPercent(progress);
  const label = cancelling ? 'Cancelling…' : statusText || phaseLabels[phase];
  setText(download.phase, label);
  setText(download.percent, percent == null ? '' : `${Math.floor(percent)}%`);
  setText(download.detail, [
    model.hostName,
    totalBytes != null && totalBytes > 0 ? `${formatBytes(downloadedBytes)} / ${formatBytes(totalBytes)}`
      : downloadedBytes > 0 ? formatBytes(downloadedBytes) : '',
    speedBytesPerSec != null && speedBytesPerSec > 0 && phase === 'downloading' ? formatSpeed(speedBytesPerSec) : '',
  ].filter(Boolean).join(' · '));
  setAttribute(download.meter, 'aria-label', `Installing ${model.name}`);
  if (percent == null) download.meter.removeAttribute('aria-valuenow');
  else setAttribute(download.meter, 'aria-valuenow', String(Math.floor(percent)));
  setAttribute(download.meter, 'aria-valuetext', percent == null ? label : `${Math.floor(percent)}% · ${label}`);
  const value = `${percent ?? 0}%`;
  if (download.bar.style.getPropertyValue('--ds-value') !== value) download.bar.style.setProperty('--ds-value', value);
  download.cancel.toggleAttribute('hidden', phase === 'completed');
  setAttribute(download.cancel, 'aria-disabled', String(cancelling));
}

export function focusRow(row: ModelRow, action?: string | null) {
  const matching = action ? row.root.querySelector<HTMLElement>(`[data-lm-action="${CSS.escape(action)}"]`) : null;
  const visible = (target: HTMLElement) => !target.closest('[hidden]') && !target.matches(':disabled,[aria-disabled="true"]');
  const target = matching && visible(matching) ? matching
    : [...row.root.querySelectorAll<HTMLElement>('[data-lm-action],[data-lm-active]')].find(visible) ?? row.root;
  target.focus({ preventScroll: true });
}

interface ModelRowOptions {
  overview?: LocalModelsOverview;
  action?: ModelAction;
  isDefault: boolean;
  selecting: boolean;
  confirmation?: ConfirmationAction;
  error?: { message: string };
  outcome?: { model: LocalCatalogModel; message: string };
  progress?: LocalModelDownloadProgress;
  cancelPending: boolean;
}

export function renderModelRow(model: LocalCatalogModel, row: ModelRow | undefined, {
  overview, action, isDefault, selecting, confirmation, error, outcome, progress, cancelPending,
}: ModelRowOptions): ModelRow {
  const blocker = (!model.installed || needsVerification(model)) && supportsLifecycle(model) && overview ? installBlocker(model, overview) : '';
  const host = overview?.hosts.find(item => item.id === model.hostId);
  const runtime = overview?.runtimes.find(item => item.runtime === model.runtime);
  const hardware = overview?.hardware;
  const { tier, label, reason, requiredMemoryBytes, estimatedTokPerSec } = model.compatibility;
  const signature = JSON.stringify([
    model.id, model.modelKey, model.name, model.description, model.runtime, model.hostId, model.hostScope, model.hostName,
    model.paramsBillions, model.activeParamsBillions, model.quantization, model.contextWindow, model.downloadBytes,
    model.trendingScore >= 75, model.popularityRank > 0 && model.popularityRank <= 20, model.tags, model.supportsTools,
    model.installed, model.verificationState, model.loaded, model.loadedMemoryBytes, tier, label, reason, requiredMemoryBytes, estimatedTokPerSec,
    host?.enabled, host?.reachable, runtime?.available, runtime?.running, hardware?.mlxSupported,
    hardware?.unifiedMemory, hardware?.gpuVramBytes == null, blocker,
    isDefault, selecting, action, confirmation, error?.message, outcome?.model.hostName, outcome?.message, cancelPending,
    progress && [progress.phase, progress.percent, progress.statusText, progress.downloadedBytes, progress.totalBytes, progress.speedBytesPerSec],
  ]);
  if (row) {
    row.model = model;
    if (row.signature === signature) return row;
  }

  const active = document.activeElement;
  const hadFocus = active && row?.root.contains(active);
  const activeAction = hadFocus ? active.getAttribute('data-lm-action') : null;
  const info = modelInfoHtml(model, blocker, hardware);
  const actions = modelActionsHtml(model, isDefault, blocker, selecting, action, confirmation);
  const feedback = outcome ? `<p class="lm-meta">${escape(outcome.model.hostName)} · ${escape(outcome.message)}</p>${actionButton('dismiss-download', 'Dismiss')}`
    : error ? `<p class="lm-meta lm-danger">${escape(error.message)}</p>${actionButton('retry', 'Retry', 'ds-btn', Boolean(action))}` : '';
  if (!row) row = createRow(model, info, actions, feedback);
  else {
    morph(row.info, info, 5);
    morph(row.actions, actions);
    morph(row.feedback, feedback);
  }
  row.signature = signature;
  if (progress || row.download) setDownload(row, progress, cancelPending, model);
  if (hadFocus && (!row.root.contains(active) || active.closest('[hidden]'))) focusRow(row, activeAction);
  return row;
}

export const skeleton = `<section class="ds-card" aria-label="System and telemetry">
  <header class="ds-section-head lm-section-head"><h3>System &amp; Telemetry</h3>
    <button type="button" class="ds-btn" data-lm-pin aria-disabled="true">${icon('pin')} <span>Pin Monitor</span></button>
  </header>
  <div class="ds-card-inner lm-system-stats"><p class="lm-empty">Reading system information…</p></div>
  <div class="ds-row lm-split"><label class="lm-split lm-switch-label">
    <span>Show HUD in header</span><input type="checkbox" class="ds-toggle" role="switch" data-lm-hud aria-disabled="true">
  </label></div>
  <p class="lm-system-feedback lm-meta lm-danger" role="status" data-lm-prefs-feedback></p>
</section>
<section class="ds-card" aria-label="Local and LAN endpoints" data-lm-hosts></section>
<section class="ds-card" aria-label="Model catalog">
  <header class="ds-section-head lm-section-head"><h3>Model Catalog</h3>
    <button type="button" class="ds-btn" data-lm-refresh title="Refresh live MLX trending &amp; download ranks from Hugging Face" aria-disabled="true">${icon('refresh')} <span>Refresh MLX trending</span></button>
  </header>
  <div class="lm-catalog-controls">
    <div class="ds-seg lm-tabs" role="group" aria-label="Model catalog views">
      ${Object.entries(tabs).map(([id, label]) => `<button type="button" data-lm-tab="${id}" aria-pressed="${id === 'all'}">${label} <span></span></button>`).join('')}
    </div>
    <div class="lm-toolbar">
      <div class="lm-search">
        ${icon('search')}<input type="text" class="lm-search-input" aria-label="Search models" placeholder="Search models" autocomplete="off" spellcheck="false">
        <button type="button" class="icon-button" aria-label="Clear search" data-lm-clear hidden>${icon('close')}</button>
      </div>
      <select class="lm-field" aria-label="Sort models" data-lm-sort>${Object.entries(sorts).map(([id, label]) => `<option value="${id}">${label}</option>`).join('')}</select>
      <select class="lm-field" aria-label="Filter by host" data-lm-host-filter hidden><option value="">All hosts</option></select>
      <label class="lm-install-target lm-meta" hidden>Install Ollama models on
        <select class="lm-field" data-lm-install-host></select>
      </label>
    </div>
    <div class="lm-inline lm-filters" role="group" aria-label="Model filters">
      <button type="button" class="ds-btn" data-lm-compatible aria-pressed="false">Compatible only</button>
      ${Object.entries(tags).map(([id, label]) => `<button type="button" class="ds-btn" data-lm-tag="${id}" aria-pressed="false">${label}</button>`).join('')}
    </div>
    <div class="lm-catalog-status lm-meta" role="status"><span data-lm-notice></span><button type="button" class="ds-btn" data-lm-reload hidden>Retry</button></div>
    <p class="lm-meta" data-lm-speed-notice role="status" hidden></p>
  </div>
  <div class="ds-card-inner lm-model-list" role="list" aria-label="Models">
    <p class="lm-empty" role="listitem">Loading models…</p>
  </div>
  <footer class="lm-catalog-page" hidden>
    <span class="lm-meta" data-lm-page-count role="status"></span>
    <span class="lm-meta" aria-hidden="true">·</span>
    <button type="button" class="ds-btn" data-lm-more>Show 40 more</button>
  </footer>
  <p class="sr-only" data-lm-download-status role="status" aria-live="polite" aria-atomic="true"></p>
</section>`;
