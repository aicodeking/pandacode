import './local-monitor.css';
import { call, preview, subscribe } from './bridge';
import { escape, icon, isImeKey, morph } from './dom';
import { errorText } from './error-text';
import { glideIn } from './motion';
import { isOllamaCloudModel, localHostStatus, ollamaDispatchNotice } from './local-models-catalog';
import type { LocalHostInfo, LocalMonitorSnapshot } from './local-models-types';

export type { LocalMonitorSnapshot };
type Preferences = LocalMonitorSnapshot['preferences'];
type LoadedModel = LocalMonitorSnapshot['loadedModels'][number];
type TelemetryStatus = LocalMonitorSnapshot['telemetry']['status'];
type Snapshot = LocalMonitorSnapshot | null;

const defaults: Preferences = { enabled: false, pinned: false, expanded: false, keepOnScreen: true };
export function createMonitorPreferences() {
  let value = { ...defaults };
  let latestPreferencesRevision: number | undefined;
  let sequence = 0;
  function merge(next: Partial<Preferences>, revision = next.revision) {
    latestPreferencesRevision = revision ?? latestPreferencesRevision;
    value = { ...value, ...next, revision: latestPreferencesRevision };
  }
  return {
    get value() { return value; },
    get sequence() { return sequence; },
    snapshot(next: Pick<LocalMonitorSnapshot, 'preferences' | 'preferencesRevision'>) {
      const revision = next.preferencesRevision ?? next.preferences.revision;
      if (revision === undefined ? sequence > 0 || latestPreferencesRevision !== undefined
        : latestPreferencesRevision !== undefined && revision <= latestPreferencesRevision) return;
      merge(next.preferences, revision);
    },
    update(next: Partial<Preferences>, requested = sequence): boolean {
      const revision = next.revision;
      if (revision !== undefined && latestPreferencesRevision !== undefined && revision < latestPreferencesRevision) return false;
      if (requested !== sequence && (revision === undefined || revision <= (latestPreferencesRevision ?? -1))) return false;
      sequence++;
      merge(next);
      return true;
    },
  };
}
const pressure = {
  normal: { label: 'Normal', tone: 'ready' },
  warn: { label: 'Warm', tone: 'near' },
  critical: { label: 'High', tone: 'danger' },
} as const;
const statuses: Record<TelemetryStatus | 'loaded', [string, string]> = {
  idle: ['Idle', ''],
  loading: ['Loading', 'near'],
  prefilling: ['Prefilling', 'active'],
  generating: ['Generating', 'active'],
  tool_use: ['Tool use', 'active'],
  error: ['Error', 'danger'],
  loaded: ['Loaded', 'ready'],
};

const nonnegative = (value: number | null | undefined) => typeof value === 'number' && Number.isFinite(value) ? Math.max(0, value) : 0;
const positive = (value: number | null | undefined) => nonnegative(value) > 0;
const percent = (used: number | null | undefined, capacity: number | null | undefined) =>
  Math.min(100, Math.round(nonnegative(used) * 100 / (nonnegative(capacity) || 1)));
const wholeNumber = new Intl.NumberFormat();
const speed = (value: number | null | undefined, decimals = 1) => positive(value) ? nonnegative(value).toFixed(decimals) : '—';
const gb = (bytes: number | null | undefined) => (nonnegative(bytes) / 1024 ** 3).toFixed(1);
const tokens = (value: number) => value >= 1000 ? `${Number((value / 1000).toFixed(1))}k` : wholeNumber.format(value);
const runtimeLabels = { ollama: 'Ollama', mlx: 'MLX', openai: 'OpenAI-compatible' };
const runtimeName = (runtime: LocalMonitorSnapshot['telemetry']['runtime'] | undefined) => runtime && runtimeLabels[runtime];
const unloadKey = (hostId: string, modelId: string) => JSON.stringify([hostId, modelId]);

function throughput(telemetry: LocalMonitorSnapshot['telemetry']) {
  const stalled = telemetry.stalled === true;
  const measured = positive(telemetry.tokensPerSec);
  const sampling = !stalled && telemetry.status === 'generating' && !measured;
  const last = !stalled && telemetry.status === 'idle' && measured;
  const estimated = !stalled && measured && telemetry.tokensPerSecEstimated === true;
  return { stalled, sampling, last, estimated, value: stalled ? '0.0' : speed(telemetry.tokensPerSec) };
}

function lastBadge(last: boolean | undefined): string {
  return last ? '<span class="local-monitor-last local-monitor-chip" title="Throughput from the last turn">Last</span>' : '';
}

function statusOf(snapshot: LocalMonitorSnapshot): TelemetryStatus | 'loaded' {
  const { status } = snapshot.telemetry;
  return status === 'idle' && snapshot.loadedModels.length ? 'loaded' : status;
}

function dot(tone: string, pulse = false): string {
  return `<span class="local-monitor-dot${pulse ? ' is-generating' : ''}" data-state-tone="${tone}" aria-hidden="true"></span>`;
}

function meter(label: string, value: number, description: string): string {
  return `<div class="ds-meter local-monitor-meter" role="meter" aria-label="${escape(label)}" aria-valuenow="${value}" aria-valuemin="0" aria-valuemax="100" aria-valuetext="${escape(description)}"><span class="local-monitor-meter-fill" style="--ds-value:${value}%"></span></div>`;
}

function memoryLabel(hardware: LocalMonitorSnapshot['hardware']): string {
  return hardware.unifiedMemory ? 'Unified memory' : 'System RAM';
}

export function renderSparklineSvg(tpsHistory: readonly number[]): string {
  const history = tpsHistory.slice(-60).map(nonnegative);
  if (history.length === 1) history.push(history[0]);
  const peak = Math.max(1, ...history);
  const points = history.map((value, index) => {
    const x = 2 + 116 * index / (history.length - 1);
    const y = 30 - 26 * (value / peak);
    return `${x.toFixed(2)} ${y.toFixed(2)}`;
  });
  const line = points.length ? `M${points.join(' L')}` : 'M2 30H118';
  return `<svg class="local-monitor-sparkline" viewBox="0 0 120 32" preserveAspectRatio="none" aria-hidden="true">
    <path class="local-monitor-sparkline-base" d="M2 31H118"/>
    ${points.length ? `<path class="local-monitor-sparkline-fill" d="${line} L118 31 H2 Z"/>` : ''}
    <path class="local-monitor-sparkline-line" d="${line}" vector-effect="non-scaling-stroke"/>
  </svg>`;
}

function stat(label: string, value: string, unit: string, title = label): string {
  return `<div><dt title="${title}">${label}</dt><dd>${value}${value === '—' ? '' : ` <small>${unit}</small>`}</dd></div>`;
}

interface MonitorResidencyActions { unloading?: ReadonlySet<string>; confirming?: string | null }

function canUnloadModel(model: LoadedModel, host?: LocalHostInfo): boolean {
  return model.canUnload !== false && (model.runtime === 'ollama'
    ? !isOllamaCloudModel(model.runtime, model.modelId, host?.scope)
    : model.runtime === 'mlx' && model.hostId === 'local-mlx');
}

function modelRow(model: LoadedModel, actions: MonitorResidencyActions, host?: LocalHostInfo): string {
  const key = unloadKey(model.hostId, model.modelId);
  const unloading = actions.unloading?.has(key);
  const footprint = positive(model.memoryBytes) ? model.memoryBytes : model.vramBytes;
  const memory = positive(footprint) ? `${gb(footprint)} GB` : '—';
  const origin = [runtimeName(model.runtime), model.hostName].filter(Boolean).join(' · ');
  const canUnload = canUnloadModel(model, host);
  const target = `data-host-id="${escape(model.hostId)}" data-model-id="${escape(model.modelId)}"`;
  const confirming = canUnload && actions.confirming === key && !unloading;
  return `<li class="local-monitor-model${confirming ? ' is-confirming' : ''}" data-id="${escape(key)}">
    <span class="local-monitor-model-copy"><strong title="${escape(model.name)}">${escape(model.name)}</strong><span title="${escape(origin)}">${escape(origin)}</span></span>
    <span class="local-monitor-model-memory">${memory}</span>
    ${confirming ? `<div class="local-monitor-dispatch"><p>${ollamaDispatchNotice}</p><div>
      <button type="button" class="ds-btn-primary" data-monitor-action="confirm-unload" ${target}>Confirm &amp; Unload</button>
      <button type="button" class="ds-btn" data-monitor-action="cancel-unload" ${target}>Cancel</button>
    </div></div>`
      : canUnload ? `<button type="button" class="ds-btn local-monitor-unload" data-monitor-action="unload" ${target} aria-label="Unload ${escape(model.name)} from ${escape(model.hostName)}" aria-disabled="${Boolean(unloading)}">${unloading ? 'Unloading…' : 'Unload'}</button>`
      : '<span class="local-monitor-chip local-monitor-managed">Managed on host</span>'}
  </li>`;
}

function hostResidency(host: LocalHostInfo) {
  if (!(host.residencySupported ?? (host.runtime === 'ollama' || (host.runtime === 'mlx' && host.builtin)))) return 'unsupported';
  if (!host.reachable) return localHostStatus(host) === 'Offline' ? 'offline' : 'unchecked';
  if (host.residencyStale) return 'stale';
  return host.lastCheckedAtMs != null ? 'ready' : 'unchecked';
}

const residencyLabels = {
  unsupported: 'Residency unavailable', offline: 'Offline', unchecked: 'Residency unchecked', stale: 'Residency check failed',
};

function residencySummary(hosts: LocalHostInfo[], refreshIncomplete: boolean, hasLoadedModels: boolean): string {
  const states = hosts.map(hostResidency).filter(state => state !== 'unsupported');
  if (!states.length) return hasLoadedModels ? '' : hosts.length ? 'Loaded model residency unavailable' : 'No enabled hosts';
  if (states.every(state => state === 'ready') && !refreshIncomplete) {
    if (hasLoadedModels) return '';
    if (hosts.every(host => hostResidency(host) !== 'ready' || host.loadedModelCount === 0)) {
      return states.length === hosts.length ? 'No models loaded' : 'No loaded models reported · residency unavailable on other hosts';
    }
  }
  if (hasLoadedModels || states.includes('ready')) return 'Loaded model readings incomplete';
  if (states.includes('stale')) return 'Loaded models unavailable · residency check failed';
  if (states.every(state => state === 'offline')) return 'Loaded models unavailable · hosts offline';
  if (states.every(state => state === 'unchecked') && !refreshIncomplete) return 'Not checked yet · click Refresh';
  return 'Loaded models unavailable · host checks incomplete';
}

function hostChipPart(content: string): string {
  return `<span class="local-monitor-chip-part"><span aria-hidden="true">·</span>${content}</span>`;
}

export function renderMonitorBody(snapshot: Snapshot, opts: MonitorResidencyActions = {}): string {
  if (!snapshot) return '<p class="local-monitor-empty">Waiting for telemetry…</p>';
  const { hardware, telemetry, loadedModels } = snapshot;
  const status = statusOf(snapshot);
  const { stalled, sampling, last, estimated, value } = throughput(telemetry);
  const [statusLabel, statusTone] = stalled ? ['Stalled', 'near'] : statuses[status];
  const { label: pressureLabel, tone: pressureTone } = pressure[hardware.memoryPressure];
  const hasRam = positive(hardware.totalRamBytes);
  const ramText = hasRam ? `${gb(hardware.usedRamBytes)} / ${gb(hardware.totalRamBytes)} GB` : '—';
  const gpuText = positive(hardware.gpuVramBytes)
    ? `${hardware.gpuVramUsedBytes == null ? '' : `${gb(hardware.gpuVramUsedBytes)} / `}${gb(hardware.gpuVramBytes)} GB` : '—';
  const context = nonnegative(telemetry.contextWindow);
  const contextUsed = nonnegative(telemetry.contextUsedTokens);
  const contextEstimate = telemetry.contextTokensEstimated ? ' (est.)' : '';
  const contextText = `${telemetry.contextTokensEstimated ? '~' : ''}${tokens(contextUsed)} / ${tokens(context)}`;
  const contextLabel = (telemetry.status === 'idle' ? 'Last turn context' : 'Context window') + contextEstimate;
  const resident = status === 'loaded' && !last ? loadedModels[0] : undefined;
  const model = telemetry.status === 'idle' && !last ? resident?.name : telemetry.modelName;
  const origin = [runtimeName(resident?.runtime ?? telemetry.runtime), resident?.hostName ?? telemetry.hostName].filter(Boolean).join(' · ');
  const hosts = snapshot.hosts.filter(host => host.enabled);
  const residency = residencySummary(hosts, Boolean(snapshot.refreshIncomplete), loadedModels.length > 0);
  const refreshNote = snapshot.refreshNote?.trim() || (snapshot.refreshIncomplete ? 'Refresh incomplete. Some hosts may show older readings.' : '');
  const now = Date.now();
  return `<section class="local-monitor-telemetry" aria-label="Inference telemetry">
    <div class="local-monitor-hero">
      <div class="local-monitor-speed">${sampling ? '<strong class="local-monitor-sampling">Sampling…</strong>'
        : `<strong>${value}</strong> <span>tok/s</span>${estimated ? ' <span title="Estimated generation speed">est.</span>' : ''}${lastBadge(last)}`}</div>
      <span class="local-monitor-status">${dot(statusTone, status === 'generating' && !stalled)}${statusLabel}</span>
      ${renderSparklineSvg(telemetry.tpsHistory)}
    </div>
    ${model ? `<div class="local-monitor-model-line">
      <strong title="${escape(model)}">${escape(model)}</strong>
      ${origin ? `<span class="local-monitor-chip" title="${escape(origin)}">${escape(origin)}</span>` : ''}
    </div>` : ''}
    <dl class="local-monitor-stats">
      ${stat('TTFT', speed(telemetry.ttftMs, 0), 'ms', 'Time to first token')}
      ${stat('Prompt', speed(telemetry.promptTokensPerSec, 0), 'tok/s')}
      ${stat('Peak', speed(telemetry.peakTokensPerSec), 'tok/s')}
    </dl>
    ${context && (telemetry.status !== 'idle' || contextUsed > 0) ? `<div class="local-monitor-context">
      <div class="local-monitor-row"><span>${contextLabel}</span><span class="local-monitor-number">${contextText}</span></div>
      ${meter(contextLabel, percent(contextUsed, context), `${wholeNumber.format(contextUsed)} of ${wholeNumber.format(context)} tokens`)}
    </div>` : !context && contextUsed > 0 ? `<p class="local-monitor-context-unknown">${wholeNumber.format(contextUsed)} tokens${contextEstimate} · server limit unknown</p>` : ''}
  </section>
  <section class="local-monitor-hardware ds-card" aria-label="Memory and hardware">
    <div class="local-monitor-row"><strong>${memoryLabel(hardware)}</strong><span class="local-monitor-pressure">${dot(pressureTone)}${pressureLabel}</span></div>
    <div class="local-monitor-hardware-detail ds-card-inner">
      <div class="local-monitor-row"><span title="${escape(hardware.cpuName)}">${escape(hardware.cpuName)}</span><span class="local-monitor-number">${ramText}</span></div>
      ${hasRam ? meter(memoryLabel(hardware), percent(hardware.usedRamBytes, hardware.totalRamBytes), ramText) : ''}
      ${positive(hardware.gpuVramBytes) ? `<div class="local-monitor-row local-monitor-gpu"><span title="${escape(hardware.gpuName)}">${hardware.unifiedMemory ? 'Metal GPU budget' : 'GPU / VRAM'}</span><span class="local-monitor-number">${gpuText}</span></div>
        ${hardware.gpuVramUsedBytes == null ? '' : meter('GPU memory', percent(hardware.gpuVramUsedBytes, hardware.gpuVramBytes), gpuText)}` : ''}
    </div>
  </section>
  <section class="local-monitor-residents" aria-label="Loaded models">
    <h3>Loaded models</h3>
    ${loadedModels.length ? `<ul>${loadedModels.map(model => modelRow(model, opts, snapshot.hosts.find(host => host.id === model.hostId))).join('')}</ul>` : ''}
    ${residency ? `<p class="local-monitor-empty">${residency}</p>` : ''}
  </section>
  <section class="local-monitor-connections" aria-label="Connected hosts">
    <h3>Hosts</h3>
    ${refreshNote ? `<p class="local-monitor-refresh-note" role="status">${dot('near')}${escape(refreshNote)}</p>` : ''}
    ${hosts.length ? `<ul>${hosts.map(host => {
      const latency = host.reachable && host.latencyMs != null ? `${wholeNumber.format(nonnegative(host.latencyMs))} ms` : '';
      const connection = localHostStatus(host);
      const tone = connection === 'Connected' ? 'ready' : connection === 'Offline' ? 'danger' : '';
      const state = hostResidency(host);
      const detail = state === 'ready' ? `${host.loadedModelCount} loaded` : state === 'offline' ? 'Residency unavailable' : residencyLabels[state];
      return `<li class="local-monitor-chip" data-id="${escape(host.id)}" title="${escape([host.name, connection, latency, detail].filter(Boolean).join(' · '))}">
        ${dot(tone)}
        <span class="local-monitor-host-name">${escape(host.name)}</span>
        ${latency ? hostChipPart(`<span class="local-monitor-number">${latency}</span>`) : ''}
        ${hostChipPart(`<span class="local-monitor-connection-status">${connection}</span>`)}
        ${connection === 'Unchecked' ? '' : hostChipPart(`<span class="local-monitor-freshness" data-checked-at-ms="${Number.isFinite(host.lastCheckedAtMs) ? host.lastCheckedAtMs : ''}">${freshnessLabel(host.lastCheckedAtMs, now)}</span>`)}
        ${hostChipPart(`<span class="local-monitor-host-residency">${detail}</span>`)}
      </li>`;
    }).join('')}</ul>` : '<p class="local-monitor-empty">No enabled hosts</p>'}
  </section>`;
}

function compactReadout(snapshot: Snapshot): { value: string; tone: string; generating: boolean; last?: boolean } {
  if (!snapshot) return { value: '—', tone: '', generating: false };
  const { hardware, telemetry } = snapshot;
  const tone = pressure[hardware.memoryPressure].tone;
  const ram = positive(hardware.totalRamBytes) ? `${percent(hardware.usedRamBytes, hardware.totalRamBytes)}% RAM` : '—';
  const { stalled, sampling, last, estimated, value } = throughput(telemetry);
  if (stalled) return { value: 'Stalled · 0.0 tok/s', tone: 'near', generating: false };
  if (telemetry.status !== 'generating' && !last) return { value: ram, tone, generating: false };
  return { value: sampling ? 'Sampling…' : `${value} tok/s${estimated ? ' est.' : ''}`, tone, generating: !last, last };
}

export function paintMonitorBody(body: HTMLElement, snapshot: Snapshot, actions: MonitorResidencyActions): void {
  const active = document.activeElement;
  const containedFocus = active && body.contains(active);
  morph(body, renderMonitorBody(snapshot, actions), 8);
  if (containedFocus && !body.contains(active)) body.focus({ preventScroll: true });
}

export function monitorBody(): string {
  return '<div class="local-monitor-body" role="region" aria-label="Local model telemetry" tabindex="0"></div>';
}

export function monitorActionButton(action: string, label: string, symbol: string, extra = ''): string {
  return `<button type="button" class="ds-btn ds-btn-icon local-monitor-icon-button" data-monitor-action="${action}" aria-label="${label}" title="${label}" ${extra}>${icon(symbol)}</button>`;
}

function freshnessLabel(checked: number | null | undefined, now: number): string {
  if (checked == null || !Number.isFinite(checked)) return 'Not checked';
  const seconds = Math.max(0, Math.floor((now - checked) / 1000));
  if (seconds < 5) return 'just now';
  const age = seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m`;
  return `${age} ago`;
}

export function paintMonitorFreshness(root: HTMLElement): void {
  const now = Date.now();
  for (const element of root.querySelectorAll<HTMLElement>('[data-checked-at-ms]')) {
    const checked = element.dataset.checkedAtMs;
    const label = freshnessLabel(checked ? Number(checked) : null, now);
    if (element.textContent !== label) element.textContent = label;
  }
}

export function trackMonitorFreshness(isVisible: () => boolean, paint: () => void, signal: AbortSignal): () => void {
  let timer: number | undefined;
  function stop() {
    if (timer === undefined) return;
    window.clearInterval(timer);
    timer = undefined;
  }
  function sync() {
    if (signal.aborted || document.hidden || !isVisible()) stop();
    else if (timer === undefined) {
      paint();
      timer = window.setInterval(paint, 1000);
    }
  }
  document.addEventListener('visibilitychange', sync, { signal });
  signal.addEventListener('abort', stop, { once: true });
  return sync;
}

export async function refreshMonitorHosts(button: HTMLButtonElement, say: (message?: string) => void, readSnapshot: () => Promise<void>): Promise<void> {
  if (button.getAttribute('aria-disabled') === 'true') return;
  button.setAttribute('aria-disabled', 'true');
  say();
  try {
    await call('local_monitor_refresh');
    await readSnapshot();
  } catch (error) {
    say(errorText(error, 'Could not refresh the monitor.'));
  } finally {
    button.removeAttribute('aria-disabled');
  }
}

/** Shared shell for both pinned windows. Controls stay mounted as telemetry updates. */
export function createPinnedMonitor(root: HTMLElement) {
  root.classList.add('local-monitor-widget');
  root.innerHTML = `<section class="local-monitor-surface local-monitor-compact" aria-label="Pinned Local Models monitor">
    <div class="local-monitor-compact-info" data-monitor-drag></div>
    ${monitorActionButton('refresh', 'Refresh', 'refresh')}
    ${monitorActionButton('expand', 'Expand monitor', 'down', 'aria-expanded="false" aria-controls="local-monitor-expanded"')}
    ${monitorActionButton('unpin', 'Unpin popup', 'close')}
  </section>
  <section class="local-monitor-surface local-monitor-expanded" id="local-monitor-expanded" role="dialog" aria-label="Pinned Local Models monitor" hidden>
    <header class="local-monitor-top" data-monitor-drag>
      <h2>Local Models</h2>
      ${monitorActionButton('refresh', 'Refresh', 'refresh')}
      ${monitorActionButton('collapse', 'Collapse monitor', 'minimize')}
      ${monitorActionButton('settings', 'Open Local Models Settings', 'settings')}
      ${monitorActionButton('unpin', 'Unpin popup', 'close')}
    </header>
    ${monitorBody()}
  </section>
  <p class="local-monitor-feedback" role="alert"></p>`;
  const compact = root.querySelector<HTMLElement>('.local-monitor-compact')!;
  const info = root.querySelector<HTMLElement>('.local-monitor-compact-info')!;
  const panel = root.querySelector<HTMLElement>('.local-monitor-expanded')!;
  const body = panel.querySelector<HTMLElement>('.local-monitor-body')!;
  const expand = root.querySelector<HTMLButtonElement>('[data-monitor-action="expand"]')!;
  const collapse = root.querySelector<HTMLButtonElement>('[data-monitor-action="collapse"]')!;
  const error = root.querySelector<HTMLElement>('.local-monitor-feedback')!;
  return {
    draw(snapshot: Snapshot, expanded: boolean, actions: MonitorResidencyActions) {
      root.classList.toggle('is-expanded', expanded);
      compact.hidden = expanded;
      panel.hidden = !expanded;
      expand.setAttribute('aria-expanded', String(expanded));
      if (expanded) {
        paintMonitorBody(body, snapshot, actions);
      } else {
        const { value, tone, generating, last } = compactReadout(snapshot);
        const model = snapshot?.telemetry.status === 'idle' && !last ? snapshot.loadedModels[0]?.name : snapshot?.telemetry.modelName;
        const hardware = snapshot?.hardware;
        const status = snapshot ? statuses[statusOf(snapshot)][0] : 'Waiting for telemetry';
        const memory = hardware && positive(hardware.totalRamBytes)
          ? meter(memoryLabel(hardware), percent(hardware.usedRamBytes, hardware.totalRamBytes), `${gb(hardware.usedRamBytes)} / ${gb(hardware.totalRamBytes)} GB`)
          : '';
        const stalled = snapshot && throughput(snapshot.telemetry).stalled;
        morph(info, `<div class="local-monitor-compact-line">${dot(generating ? 'active' : tone, generating)}${stalled ? '' : `<span class="sr-only">${status}</span>`}<strong class="local-monitor-number">${value}</strong>${lastBadge(last)}</div>
          <div class="local-monitor-compact-line"><span class="local-monitor-compact-model" title="${escape(model)}">${escape(model ?? 'Local Models')}</span>${memory}</div>`);
      }
    },
    focus(expanded: boolean) { (expanded ? collapse : expand).focus({ preventScroll: true }); },
    say(message = '') { error.textContent = message; },
  };
}

export function createMonitorUnload(redraw: () => void, refresh: () => Promise<void>, snapshot: () => Snapshot) {
  const unloading = new Set<string>();
  let confirmation: { key: string; hostId: string; hostRevision: number } | null = null;
  const matchingConfirmation = (host: LocalHostInfo | undefined, key: string) => confirmation?.key === key
    && host?.enabled && host.hostRevision === confirmation.hostRevision;
  return {
    unloading,
    get confirming() { return confirmation?.key ?? null; },
    reconcile(hosts: LocalHostInfo[]) {
      if (!confirmation) return;
      const host = hosts.find(item => item.id === confirmation?.hostId);
      if (!matchingConfirmation(host, confirmation.key)) confirmation = null;
    },
    async run(button: HTMLButtonElement, say: (message?: string) => void) {
      const { hostId, modelId, monitorAction } = button.dataset;
      if (!hostId || !modelId) return;
      const key = unloadKey(hostId, modelId);
      if (unloading.has(key)) return;
      const current = snapshot();
      const host = current?.hosts.find(item => item.id === hostId);
      const model = current?.loadedModels.find(item => item.hostId === hostId && item.modelId === modelId);
      if (!model || !canUnloadModel(model, host)) return;
      const confirmed = monitorAction === 'confirm-unload';
      let confirmedHostRevision: number | undefined;
      const row = button.closest('.local-monitor-model');
      if (confirmed || monitorAction === 'cancel-unload') {
        if (!confirmation || !matchingConfirmation(host, key)) return;
        confirmedHostRevision = confirmation.hostRevision;
        confirmation = null;
        if (!confirmed) {
          redraw();
          row?.querySelector<HTMLElement>('[data-monitor-action="unload"]')?.focus({ preventScroll: true });
          return;
        }
      } else if (model.runtime === 'ollama' && host?.ollamaDispatchConsented !== true) {
        if (!host?.enabled || host.hostRevision == null) {
          say('Refresh the host before confirming Ollama dispatch.');
          return;
        }
        confirmation = { key, hostId, hostRevision: host.hostRevision };
        redraw();
        row?.querySelector<HTMLElement>('[data-monitor-action="confirm-unload"]')?.focus({ preventScroll: true });
        return;
      }
      unloading.add(key);
      say();
      redraw();
      try {
        await call('local_models_unload', { hostId, modelId, ...(confirmed ? { confirmed, confirmedHostRevision } : {}) });
        await refresh();
      } catch (error) {
        say(errorText(error, 'Could not unload the model.'));
      } finally {
        unloading.delete(key);
        redraw();
      }
    },
  };
}

export function watchLocalMonitor(
  accept: (snapshot: LocalMonitorSnapshot) => void,
  acceptPreferences: (preferences: Partial<Preferences>) => void,
): () => void {
  const listeners = [
    subscribe('local-monitor-changed', accept),
    subscribe('local-monitor-preferences-changed', acceptPreferences),
  ];
  listeners.forEach(listener => { void listener.catch(() => undefined); });
  return () => listeners.forEach(listener => { void listener.then(unlisten => unlisten()).catch(() => undefined); });
}

const POSITION_KEY = 'pandacode.localMonitorPos';
const INSET = 8;

function draggablePopup(root: HTMLElement, signal: AbortSignal): () => void {
  let position: { x: number; y: number } | null = null;
  let drag: { id: number; dx: number; dy: number } | null = null;
  try {
    const saved = JSON.parse(localStorage.getItem(POSITION_KEY) ?? 'null');
    if (saved && Number.isFinite(saved.x) && Number.isFinite(saved.y)) position = saved;
  } catch { /* The corner is the default position. */ }
  const place = () => {
    if (!position || root.hidden) return;
    const x = Math.max(INSET, Math.min(position.x, window.innerWidth - root.offsetWidth - INSET));
    const y = Math.max(INSET, Math.min(position.y, window.innerHeight - root.offsetHeight - INSET));
    Object.assign(root.style, { left: `${x}px`, top: `${y}px`, right: 'auto', bottom: 'auto' });
  };
  root.addEventListener('pointerdown', event => {
    if (event.button !== 0 || !event.isPrimary || !(event.target instanceof Element) ||
        !event.target.closest('[data-monitor-drag]') || event.target.closest('button')) return;
    const bounds = root.getBoundingClientRect();
    drag = { id: event.pointerId, dx: event.clientX - bounds.left, dy: event.clientY - bounds.top };
    root.setPointerCapture(event.pointerId);
  }, { signal });
  root.addEventListener('pointermove', event => {
    if (drag?.id !== event.pointerId) return;
    position = { x: event.clientX - drag.dx, y: event.clientY - drag.dy };
    place();
  }, { signal });
  const finish = (event: PointerEvent) => {
    if (drag?.id !== event.pointerId) return;
    drag = null;
    if (!position) return;
    const { x, y } = root.getBoundingClientRect();
    position = { x, y };
    try { localStorage.setItem(POSITION_KEY, JSON.stringify(position)); } catch { /* Dragging still works. */ }
  };
  root.addEventListener('lostpointercapture', finish, { signal });
  window.addEventListener('resize', place, { signal });
  return place;
}

export interface LocalMonitorHudOptions { openSettings(): void | Promise<void> }

export function mountLocalMonitorHud(host: HTMLElement, opts: LocalMonitorHudOptions): () => void {
  const events = new AbortController();
  const { signal } = events;
  const wasHidden = host.hidden;
  host.classList.add('local-monitor-host');
  host.innerHTML = '<button type="button" class="ds-btn local-hud-trigger" data-tauri-drag-region="false" aria-label="Local models monitor" aria-haspopup="dialog" aria-controls="local-monitor-popover" aria-expanded="false" hidden></button>';
  const trigger = host.querySelector<HTMLButtonElement>('button')!;
  const panel = document.createElement('section');
  panel.className = 'local-monitor-surface local-monitor-popover';
  panel.id = 'local-monitor-popover';
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Local Models telemetry');
  panel.innerHTML = `<header class="local-monitor-top"><h2>Local Models</h2></header>
    ${monitorBody()}
    <p class="local-monitor-popover-error" role="alert"></p>
    <footer class="local-monitor-footer">
      ${monitorActionButton('refresh', 'Refresh', 'refresh')}
      <button type="button" class="ds-btn" data-monitor-action="pin">${icon('pin')}<span>Pin popup</span></button>
      <button type="button" class="ds-btn" data-monitor-action="settings">Settings</button>
      <button type="button" class="ds-btn" data-monitor-action="hide">Hide header HUD</button>
    </footer>`;
  const body = panel.querySelector<HTMLElement>('.local-monitor-body')!;
  const error = panel.querySelector<HTMLElement>('.local-monitor-popover-error')!;
  const pin = panel.querySelector<HTMLButtonElement>('[data-monitor-action="pin"]')!;
  const say = (message = '') => { error.textContent = message; };

  const popup = preview ? document.createElement('div') : null;
  const widget = popup ? createPinnedMonitor(popup) : null;
  if (popup) {
    popup.classList.add('local-monitor-floating');
    popup.hidden = true;
    document.body.append(popup);
  }
  const placePopup = popup ? draggablePopup(popup, signal) : () => {};

  const prefs = createMonitorPreferences();
  let snapshot: Snapshot = null;
  let revision = 0;
  let pendingPreference = false;
  let openedByHover = false;
  let timer = 0;
  const syncFreshness = trackMonitorFreshness(
    () => panel.isConnected || Boolean(popup && !popup.hidden),
    () => {
      if (panel.isConnected) paintMonitorFreshness(panel);
      if (popup && !popup.hidden && prefs.value.expanded) paintMonitorFreshness(popup);
    },
    signal,
  );

  function draw() {
    const preferences = prefs.value;
    host.hidden = trigger.hidden = !preferences.enabled;
    const { value, tone, generating, last } = compactReadout(snapshot);
    const title = snapshot ? `${last ? 'Last turn · ' : ''}${value}` : 'Local models monitor';
    if (trigger.title !== title) trigger.title = title;
    morph(trigger, `${dot(tone, generating)}<span class="local-monitor-number local-hud-label" aria-hidden="true">${value}</span>${lastBadge(last)}`);
    if (!preferences.enabled) close();
    if (panel.isConnected) {
      pin.querySelector('span')!.textContent = preferences.pinned ? 'Unpin popup' : 'Pin popup';
      paintMonitorBody(body, snapshot, unload);
    }
    if (popup && widget) {
      const wasPopupHidden = popup.hidden;
      popup.hidden = !preferences.pinned;
      if (!popup.hidden) {
        const resized = popup.classList.contains('is-expanded') !== preferences.expanded;
        widget.draw(snapshot, preferences.expanded, unload);
        if (wasPopupHidden || resized) placePopup();
      }
    }
    syncFreshness();
  }
  function accept(next: LocalMonitorSnapshot, takePreferences = true) {
    if (signal.aborted || (snapshot && next.updatedAtMs < snapshot.updatedAtMs)) return;
    revision++;
    snapshot = next;
    unload.reconcile(next.hosts);
    if (takePreferences && !pendingPreference) prefs.snapshot(next);
    draw();
  }
  async function readSnapshot() {
    const requested = revision;
    const requestedPreferences = prefs.sequence;
    const current = await call<LocalMonitorSnapshot>('local_monitor_snapshot');
    if (requested === revision) accept(current, requestedPreferences === prefs.sequence);
  }
  const unload = createMonitorUnload(draw, readSnapshot, () => snapshot);
  const cleanup = watchLocalMonitor(accept, next => {
    if (signal.aborted) return;
    const previous = prefs.value;
    if (!prefs.update(next)) return;
    const revealing = (prefs.value.enabled && !previous.enabled) || (popup && prefs.value.pinned && !previous.pinned);
    draw();
    if (revealing) void readSnapshot().catch(() => undefined);
  });

  const initialPreferences = prefs.sequence;
  void call<Preferences>('local_monitor_preferences').then(saved => {
    if (signal.aborted || (snapshot && saved.revision == null) || !prefs.update(saved, initialPreferences)) return;
    draw();
    if (prefs.value.enabled || (popup && prefs.value.pinned)) void readSnapshot().catch(() => undefined);
  }).catch(() => undefined);

  function positionPanel() {
    const bounds = trigger.getBoundingClientRect();
    const top = bounds.bottom + 6;
    const left = Math.max(INSET, Math.min(bounds.right - panel.offsetWidth, window.innerWidth - panel.offsetWidth - INSET));
    Object.assign(panel.style, { top: `${top}px`, left: `${left}px`, maxHeight: `${Math.max(0, window.innerHeight - top - INSET)}px` });
  }
  function open(byHover: boolean) {
    if (!prefs.value.enabled || panel.isConnected) return;
    openedByHover = byHover;
    document.body.append(panel);
    draw();
    positionPanel();
    glideIn(panel, 'top', 3, { fade: false, spring: { response: 0.2 } });
    trigger.setAttribute('aria-expanded', 'true');
  }
  function close(restoreFocus = false) {
    window.clearTimeout(timer);
    openedByHover = false;
    if (!panel.isConnected) return;
    panel.getAnimations().forEach(animation => animation.cancel());
    panel.remove();
    trigger.setAttribute('aria-expanded', 'false');
    syncFreshness();
    if (restoreFocus) focusTrigger();
  }
  function focusTrigger() {
    if (prefs.value.enabled) trigger.focus({ preventScroll: true });
  }
  function intentOpen() {
    window.clearTimeout(timer);
    timer = window.setTimeout(() => open(true), 150);
  }
  function intentClose() {
    window.clearTimeout(timer);
    timer = window.setTimeout(() => {
      if (openedByHover && !trigger.matches(':hover') && !panel.matches(':hover, :focus-within')) close();
    }, 160);
  }

  async function savePreferences(changes: Partial<Preferences>, report: (text?: string) => void): Promise<boolean> {
    if (pendingPreference) return false;
    pendingPreference = true;
    const requested = prefs.sequence;
    report();
    try {
      const saved = changes.pinned !== undefined ? await call<Preferences | null>('local_monitor_pin', { pinned: changes.pinned })
        : await call<Preferences | null>('local_monitor_save_preferences', { preferences: changes });
      if (signal.aborted) return false;
      prefs.update(saved ?? changes, requested);
      draw();
      return true;
    } catch (error) {
      report(errorText(error, 'Could not update the monitor.'));
      return false;
    } finally {
      pendingPreference = false;
    }
  }

  trigger.addEventListener('pointerenter', event => { if (event.pointerType !== 'touch') intentOpen(); }, { signal });
  trigger.addEventListener('pointerleave', intentClose, { signal });
  trigger.addEventListener('focusout', intentClose, { signal });
  // A native button synthesizes click for Enter and Space.
  trigger.addEventListener('click', () => {
    window.clearTimeout(timer);
    if (!panel.isConnected) open(false);
    else if (openedByHover) openedByHover = false;
    else close();
  }, { signal });
  panel.addEventListener('pointerenter', () => window.clearTimeout(timer), { signal });
  panel.addEventListener('pointerleave', intentClose, { signal });
  panel.addEventListener('focusout', intentClose, { signal });
  async function openSettings(report: (message?: string) => void): Promise<boolean> {
    report();
    try {
      await opts.openSettings();
      return true;
    } catch (error) {
      report(errorText(error, 'Could not open Local Models settings.'));
      return false;
    }
  }
  panel.addEventListener('click', async event => {
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button[data-monitor-action]') : null;
    switch (button?.dataset.monitorAction) {
      case 'refresh': if (button) await refreshMonitorHosts(button, say, readSnapshot); break;
      case 'pin':
        if (await savePreferences({ pinned: !prefs.value.pinned }, say)) close(true);
        break;
      case 'hide':
        await savePreferences({ enabled: false }, say);
        break;
      case 'settings':
        if (await openSettings(say)) close();
        break;
      case 'unload': case 'confirm-unload': case 'cancel-unload':
        if (button) await unload.run(button, say);
        break;
    }
  }, { signal });

  const popupExpanded = async (expanded: boolean) => {
    if (widget && await savePreferences({ expanded }, widget.say)) widget.focus(expanded);
  };
  popup?.addEventListener('click', async event => {
    const button = event.target instanceof Element ? event.target.closest<HTMLButtonElement>('button[data-monitor-action]') : null;
    switch (button?.dataset.monitorAction) {
      case 'refresh': if (button && widget) await refreshMonitorHosts(button, widget.say, readSnapshot); break;
      case 'expand': await popupExpanded(true); break;
      case 'collapse': await popupExpanded(false); break;
      case 'unpin':
        if (widget && await savePreferences({ pinned: false }, widget.say)) focusTrigger();
        break;
      case 'settings': if (widget) await openSettings(widget.say); break;
      case 'unload': case 'confirm-unload': case 'cancel-unload': if (button && widget) await unload.run(button, widget.say); break;
    }
  }, { signal });

  document.addEventListener('click', event => {
    // A monitor action can detach its button before the click reaches document.
    const path = typeof event.composedPath === 'function' ? event.composedPath() : [];
    if (path.includes(panel) || path.includes(trigger)) return;
    if (event.target instanceof Node && !host.contains(event.target) && !panel.contains(event.target)) close();
  }, { signal });
  document.addEventListener('keydown', event => {
    if (isImeKey(event)) return;
    if (event.key === 'Escape') {
      if (panel.isConnected) {
        event.preventDefault();
        event.stopPropagation();
        close(panel.contains(document.activeElement));
      } else if (popup && !popup.hidden && prefs.value.expanded && popup.contains(document.activeElement)) {
        event.preventDefault();
        event.stopPropagation();
        void popupExpanded(false);
      } else {
        window.clearTimeout(timer);
      }
    }
    // The popover is portaled past the workspace clipping. Join it to the trigger's tab order.
    if (event.key !== 'Tab' || !panel.isConnected) return;
    const active = document.activeElement;
    const last = panel.querySelector('[data-monitor-action="hide"]');
    if (active === trigger && !event.shiftKey) {
      event.preventDefault();
      body.focus();
    } else if (active === body && event.shiftKey) {
      event.preventDefault();
      close(true);
    } else if (active === last && !event.shiftKey) {
      close(true);
    } else if (active === trigger && event.shiftKey) {
      close();
    }
  }, { capture: true, signal });
  window.addEventListener('resize', () => { if (panel.isConnected) positionPanel(); }, { signal });
  draw();
  return () => {
    events.abort();
    cleanup();
    close();
    popup?.remove();
    host.replaceChildren();
    host.classList.remove('local-monitor-host');
    host.hidden = wasHidden;
  };
}
