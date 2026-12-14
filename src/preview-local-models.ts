import { externalHostApiKeyError, isOllamaCloudModel, localHostCapacity, localHostVramMaxGb, remoteModelCompatibility, remoteOllamaCompatibility, validLocalHostCapacity, validLocalHostVram, validateHostUrlInput } from './local-models-catalog';
import type {
  LocalCatalogModel, LocalHostInfo, LocalHostInput, LocalHostTestResult, LocalModelDownloadProgress,
  LocalModelsOverview, LocalMonitorPreferences, LocalMonitorPreferencesPatch, LocalMonitorSnapshot,
  LocalRuntime, ModelCompatibility, SystemHardware,
} from './local-models-types';
import type { ProviderModel } from './types';

const gib = (value: number) => Math.round(value * 1024 ** 3);
const hardware: SystemHardware = {
  os: 'macos', arch: 'aarch64', cpuName: 'Apple M4 Max', isAppleSilicon: true,
  totalRamBytes: gib(64), usedRamBytes: gib(26.4), availableRamBytes: gib(37.6), memoryPressure: 'normal',
  gpuName: 'Apple M4 Max GPU', gpuVramBytes: gib(48), gpuVramUsedBytes: null,
  unifiedMemory: true, mlxSupported: true, mlxUnsupportedReason: null, bandwidthGbs: 546, diskFreeBytes: gib(512),
};
const runtimeLabels: Record<LocalRuntime, string> = { mlx: 'MLX', ollama: 'Ollama', openai: 'OpenAI-compatible' };
const versions: Record<LocalRuntime, string | null> = { mlx: '0.28.3', ollama: '0.12.3', openai: null };
const scenario = new URLSearchParams(location.search).get('localModels');
const preferencesKey = 'pandacode.previewLocalMonitor';
const preferences: LocalMonitorPreferences = { enabled: false, pinned: false, expanded: false, keepOnScreen: true, revision: 0 };
try { Object.assign(preferences, JSON.parse(localStorage.getItem(preferencesKey) ?? '{}')); } catch { /* Defaults. */ }

let hostRevisionCounter = 0;
function makeHost(id: string, name: string, runtime: LocalRuntime, url: string, latencyMs: number, builtin = false, hostRevision = ++hostRevisionCounter): LocalHostInfo {
  const address = validateHostUrlInput(url, runtime);
  if (!address.ok) throw new Error(address.error);
  return {
    id, hostRevision, name, runtime, url: address.url, scope: address.scope, warning: address.warning, enabled: true, builtin,
    reachable: true, latencyMs, lastCheckedAtMs: Date.now(), version: versions[runtime], hasApiKey: false, lastError: null,
    installedModelCount: 0, loadedModelCount: 0, residencySupported: runtime === 'ollama' || (runtime === 'mlx' && builtin), residencyStale: false,
    ollamaDispatchConsented: false,
  };
}
const ollama = makeHost('local-ollama', 'Local Ollama', 'ollama', 'http://127.0.0.1:11434', 1.2, true);
const mlx = makeHost('local-mlx', 'Local MLX', 'mlx', 'http://127.0.0.1:8080', 0.8, true);
const office = makeHost('office-studio', 'Mac Studio · Office', 'ollama', 'http://192.168.1.42:11434', 2.4);
office.lastCheckedAtMs = Date.now() - 3 * 60_000;
const hosts = new Map([ollama, mlx, office].map(host => [host.id, host]));
const labels = { great: 'Great', good: 'Good', tight: 'Tight fit', incompatible: 'Incompatible' };
const reasons = {
  great: 'Fits comfortably in available memory.',
  good: 'Fits in available memory with room for context.',
  tight: 'Long contexts can strain available memory.',
  incompatible: 'Exceeds the unified memory budget.',
};

function sampleModel(
  host: LocalHostInfo, runtimeModelId: string, name: string, family: string, paramsBillions: number,
  size: number, memory: number, contextWindow: number, description: string,
  tags: string[], license: string, supportsTools: boolean | null,
  installed = false, loaded = false, activeParamsBillions: number | null = null,
): LocalCatalogModel {
  const id = `${host.id}/${runtimeModelId}`;
  const tier = memory > 64 ? 'incompatible' : memory > 31 ? 'tight' : memory > 16 ? 'good' : 'great';
  const localCompatibility: ModelCompatibility = {
    tier, label: labels[tier], reason: reasons[tier], requiredMemoryBytes: gib(memory),
    estimatedTokPerSec: tier === 'incompatible' ? null : Math.round(540 / (activeParamsBillions ?? paramsBillions) ** 0.78),
    fitsInGpu: memory <= 48,
  };
  const model: LocalCatalogModel = {
    id, modelKey: id, name, family, runtime: host.runtime, hostId: host.id, hostName: host.name, hostScope: host.scope,
    runtimeModelId, description, paramsBillions, activeParamsBillions, quantization: host.runtime === 'mlx' ? '4-bit' : 'Q4_K_M',
    downloadBytes: gib(size), ramRequiredBytes: gib(memory), contextWindow, popularityRank: 0,
    trendingScore: 0, downloadsCount: null, supportsTools, tags, license, installed, loaded, customInstalled: !host.builtin,
    loadedMemoryBytes: loaded ? gib(size) : null,
    compatibility: localCompatibility, localCompatibility,
  };
  if (host.scope === 'lan') model.compatibility = remoteModelCompatibility(model, host);
  return model;
}

const coding = ['sota-coding', 'agentic'];
const fast = ['sota-coding', 'fast'];
const sampleModels = [
  sampleModel(mlx, 'mlx-community/Qwen3-Coder-30B-A3B-Instruct-4bit', 'Qwen3-Coder 30B A3B', 'Qwen', 30, 16.3, 23, 262144, 'Mixture-of-experts model for coding and tool use.', coding, 'Apache 2.0', true, true, true, 3.3),
  sampleModel(ollama, 'qwen3-coder:30b', 'Qwen3-Coder 30B A3B', 'Qwen', 30, 18, 25, 262144, 'Long-context coding model with tool calling.', coding, 'Apache 2.0', true, false, false, 3.3),
  sampleModel(ollama, 'qwen2.5-coder:32b', 'Qwen2.5-Coder 32B', 'Qwen', 32, 18.7, 26, 32768, 'Dense coding model for generation and repair.', ['sota-coding'], 'Apache 2.0', null),
  sampleModel(mlx, 'mlx-community/Qwen2.5-Coder-14B-Instruct-4bit', 'Qwen2.5-Coder 14B', 'Qwen', 14, 8.1, 12, 32768, 'Mid-size code generation and refactoring.', fast, 'Apache 2.0', null, true),
  sampleModel(ollama, 'qwen2.5-coder:7b', 'Qwen2.5-Coder 7B', 'Qwen', 7, 4.4, 7, 32768, 'Small coding model for quick edits.', fast, 'Apache 2.0', null, true, true),
  sampleModel(mlx, 'mlx-community/Qwen2.5-Coder-32B-Instruct-4bit', 'Qwen2.5-Coder 32B', 'Qwen', 32, 17.6, 25, 32768, '4-bit MLX quantization for Apple silicon.', ['sota-coding'], 'Apache 2.0', null),
  sampleModel(ollama, 'deepseek-r1:32b', 'DeepSeek-R1 32B', 'DeepSeek', 32, 18.7, 28, 131072, 'Distilled reasoning model for debugging and planning.', ['reasoning'], 'MIT', null),
  sampleModel(ollama, 'devstral:24b', 'Devstral Small 24B', 'Mistral', 24, 13.5, 20, 131072, 'Software engineering and repository navigation.', coding, 'Apache 2.0', true),
  sampleModel(mlx, 'mlx-community/Devstral-Small-2505-4bit', 'Devstral Small 24B', 'Mistral', 24, 13, 19, 131072, 'Agentic coding model quantized for MLX.', coding, 'Apache 2.0', true),
  sampleModel(ollama, 'codestral:22b', 'Codestral 22B', 'Mistral', 22, 12.7, 19, 32768, 'Fill-in-the-middle and multilingual code generation.', ['sota-coding'], 'MNPL', false),
  sampleModel(mlx, 'mlx-community/gemma-3-27b-it-4bit', 'Gemma 3 27B', 'Gemma', 27, 15.6, 22, 131072, 'Long-context general model with image input.', [], 'Gemma Terms', false),
  sampleModel(ollama, 'llama3.3:70b', 'Llama 3.3 70B', 'Llama', 70, 39.6, 49, 131072, 'Large instruction model for complex planning.', ['agentic'], 'Llama 3.3 Community', true),
  sampleModel(ollama, 'gpt-oss:120b', 'GPT-OSS 120B', 'GPT-OSS', 117, 60.4, 74, 131072, 'Open-weight mixture-of-experts reasoning model.', ['reasoning', 'agentic'], 'Apache 2.0', true, false, false, 5.1),
  sampleModel(office, 'devstral:24b', 'Devstral Small 24B', 'Mistral', 24, 13.5, 20, 131072, 'Installed on the office Mac Studio.', coding, 'Apache 2.0', true, true),
  {
    ...sampleModel(ollama, 'gpt-oss:120b-cloud', 'GPT-OSS 120B Cloud', 'GPT-OSS', 117, 0, 0, 131072, 'Hosted inference through Ollama Cloud.', ['reasoning', 'agentic', 'ollama-cloud'], 'Apache 2.0', true, scenario === 'ollama-cloud', scenario === 'ollama-cloud'),
    hostScope: 'external' as const,
    compatibility: { tier: 'good' as const, label: 'Runs on remote host', reason: 'Ollama Cloud supplies memory and compute.', requiredMemoryBytes: 0, estimatedTokPerSec: null, fitsInGpu: false },
  },
  sampleModel(ollama, 'qwen3-coder-next', 'Qwen3-Coder-Next', 'Qwen', 80, 46, 58, 262144, 'Long-context mixture-of-experts model for coding.', coding, 'Apache 2.0', true, false, false, 3),
  sampleModel(ollama, 'devstral-small-2:24b', 'Devstral Small 2', 'Mistral', 24, 15, 20, 262144, 'Agentic coding model for navigating and editing repositories.', coding, 'Apache 2.0', true),
  sampleModel(mlx, 'mlx-community/Qwen3-Coder-Next-4bit', 'Qwen3-Coder-Next', 'Qwen', 80, 41.82, 49.36, 262144, 'Software engineering model with long-context tool calling.', coding, 'Apache 2.0', true, false, false, 3),
  sampleModel(mlx, 'mlx-community/Devstral-Small-2-24B-Instruct-2512-4bit', 'Devstral Small 2', 'Mistral', 24, 14.11, 17.23, 262144, 'Software engineering model with long-context tool calling.', coding, 'Apache 2.0', true),
];
const bundledTrendingScores: Record<string, number> = {
  'mlx-community/Qwen3-Coder-Next-4bit': 100,
  'qwen3-coder-next': 99,
  'devstral-small-2:24b': 98.5,
  'mlx-community/Devstral-Small-2-24B-Instruct-2512-4bit': 97,
  'mlx-community/Qwen3-Coder-30B-A3B-Instruct-4bit': 96,
  'qwen3-coder:30b': 95,
  'deepseek-r1:32b': 82,
  'qwen2.5-coder:7b': 73,
  'qwen2.5-coder:32b': 69,
};
const models = new Map(sampleModels.map((model, index) => {
  model.popularityRank = index + 1;
  model.trendingScore = bundledTrendingScores[model.runtimeModelId] ?? 68;
  return [model.id, model];
}));
if (scenario === 'imported-cache') Object.assign(sampleModels[0], {
  verificationState: 'unverified_cache', loaded: false, loadedMemoryBytes: null,
});
const mlxModels = sampleModels.filter(model => model.runtime === 'mlx' && model.runtimeModelId.startsWith('mlx-community/'));
const discoveredMlx = sampleModel(mlx, 'mlx-community/Qwen2.5-Coder-7B-Instruct-4bit', 'Qwen2.5-Coder 7B (MLX)', 'Qwen', 7, 4.2, 7, 32768, 'Coding model discovered through Hugging Face trending.', fast, 'Apache 2.0', null);
discoveredMlx.popularityRank = sampleModels.length + 1;
if (scenario === 'lan-install') {
  ollama.reachable = false;
  ollama.latencyMs = null;
} else if (scenario === 'local-only') {
  office.enabled = false;
}
if (scenario === 'lan-mlx') {
  const remote = makeHost('studio-mlx', 'Mac Studio · MLX', 'mlx', 'http://192.168.1.43:8080', 2.6);
  const model = sampleModel(remote, 'mlx-community/Qwen2.5-Coder-14B-Instruct-4bit', 'LAN Qwen2.5-Coder 14B', 'Qwen', 14, 8.1, 12, 32768, 'Served by the office Mac Studio.', fast, 'Apache 2.0', null, true, true);
  model.compatibility = { tier: 'good', label: 'Runs on remote host', reason: 'The configured host supplies memory and compute.', requiredMemoryBytes: 0, estimatedTokPerSec: null, fitsInGpu: false };
  hosts.set(remote.id, remote);
  models.set(model.id, model);
} else if (scenario === 'tool-support') {
  const phi = sampleModel(ollama, 'phi4:14b', 'Phi-4 14B', 'Phi', 14, 9, 13, 16384, 'Dense reasoning model for mathematics and code.', ['reasoning'], 'MIT', false);
  const custom = sampleModel(office, 'custom-assistant:latest', 'Custom Assistant', 'Discovered', 8, 5, 8, 32768, 'Discovered on this endpoint.', [], '', null, true);
  models.set(phi.id, phi);
  models.set(custom.id, custom);
} else if (scenario === 'multi-lan' || scenario === 'long-lan-names') {
  if (scenario === 'long-lan-names') office.name = 'Engineering GPU Cluster · East Rack';
  const linuxName = scenario === 'long-lan-names' ? 'Engineering GPU Cluster · West Rack' : 'Linux 4090 Box';
  const linux = makeHost('linux-4090', linuxName, 'ollama', '192.168.1.43', 2.6);
  hosts.set(linux.id, linux);
  const offer = models.get('local-ollama/qwen3-coder:30b')!;
  for (const host of [office, linux]) {
    const id = `${host.id}/qwen3-coder:30b`;
    models.set(id, {
      ...offer, id, modelKey: id, name: 'Qwen3-Coder 30B',
      hostId: host.id, hostName: host.name, hostScope: host.scope, installed: true, customInstalled: true,
      compatibility: remoteModelCompatibility(offer, host),
    });
  }
  if (scenario === 'long-lan-names') models.get('office-studio/devstral:24b')!.hostName = office.name;
  if (scenario === 'multi-lan') {
    for (let index = 1; index <= 4; index++) {
      const host = makeHost(`lan-ollama-${index}`, `LAN Ollama ${index}`, 'ollama', `192.168.1.${49 + index}`, 3);
      hosts.set(host.id, host);
    }
  }
}
const ollamaOffers = new Map([...models.values()]
  .filter(model => model.hostId === ollama.id && !model.tags.includes('ollama-cloud'))
  .map(model => [model.runtimeModelId, { ...model, installed: false, loaded: false, loadedMemoryBytes: null }]));
let failHostCredentialCleanup = scenario === 'host-delete-cleanup-failure';
let warnHostSaveCleanup = scenario === 'host-save-cleanup-warning';
if (failHostCredentialCleanup || warnHostSaveCleanup) office.hasApiKey = true;
const trendingMaxAgeMs = 24 * 60 * 60 * 1000;
type MlxStat = { score: number; fetchedAtMs: number; downloadsCount: number };
const mlxStats = new Map<string, MlxStat>();
let defaultModelKey: string | null = sampleModels[0].modelKey;
let refreshedAtMs: number | null = null;
let lastCheckedAtMs: number | null = null;
let catalogRefreshes = 0;
let nextHost = 1;
let testedDraft: { host: LocalHostInfo; originHostId?: string; originHostRevision?: number } | undefined;

type Emit = (name: string, payload: unknown) => void;
type Download = { progress: LocalModelDownloadProgress; timer: number; finish: (error: string | null) => void };
const downloads = new Map<string, Download>();
const finishedDownloads = new Map<string, LocalModelDownloadProgress>();
const installedOn = (hostId: string) => [...models.values()].filter(model => model.hostId === hostId && model.installed);
const hostInfo = (host: LocalHostInfo): LocalHostInfo => ({
  ...host, installedModelCount: installedOn(host.id).length, loadedModelCount: installedOn(host.id).filter(model => model.loaded).length,
});
const visibleHosts = () => [...hosts.values()].map(hostInfo);
const supportsLifecycle = (model: LocalCatalogModel) => model.runtime === 'ollama' || model.hostId === mlx.id;
const canUnload = (model: LocalCatalogModel) => supportsLifecycle(model)
  && !model.tags.includes('ollama-cloud') && !isOllamaCloudModel(model.runtime, model.runtimeModelId, model.hostScope);

export function previewLocalProviderModels(): ProviderModel[] {
  return [...models.values()].filter(model => model.installed && hosts.get(model.hostId)?.enabled).map(model => ({
    id: model.modelKey, name: model.name, contextWindow: model.contextWindow,
    localRuntime: model.runtime, localHostName: model.hostName, localHostScope: model.hostScope,
    localHostBuiltin: hosts.get(model.hostId)?.builtin,
    description: [runtimeLabels[model.runtime], model.hostScope === 'external' ? 'External' : model.hostScope === 'lan' ? 'LAN' : 'Local',
      ...(hosts.get(model.hostId)?.builtin ? [] : [model.hostName]), model.description].join(' · '),
  }));
}

function snapshot(): LocalMonitorSnapshot {
  const active = models.get(sampleModels[0].id);
  const measured = active?.loaded && hosts.get(active.hostId)?.enabled ? active : undefined;
  const updatedAtMs = Date.now();
  return {
    hardware, hosts: visibleHosts(), preferences, preferencesRevision: preferences.revision,
    lastCheckedAtMs, refreshIncomplete: false, refreshNote: null, updatedAtMs,
    loadedModels: [...models.values()].filter(model => model.loaded && hosts.get(model.hostId)?.enabled).map(model => ({
      modelId: model.id, name: model.name, hostId: model.hostId, hostName: model.hostName, runtime: model.runtime,
      memoryBytes: model.loadedMemoryBytes ?? 0, vramBytes: model.loadedMemoryBytes, contextWindow: model.contextWindow, expiresAtMs: null, canUnload: canUnload(model),
    })),
    telemetry: {
      status: measured && scenario !== 'last-turn' ? 'generating' : 'idle', sessionId: null,
      modelName: measured?.name ?? null, modelKey: measured?.id ?? null,
      runtime: measured?.runtime ?? null, hostName: measured?.hostName ?? null, hostScope: measured?.hostScope ?? null,
      tokensPerSec: measured ? 68.4 : 0, tokensPerSecEstimated: Boolean(measured), stalled: false, peakTokensPerSec: measured ? 74.8 : 0,
      ttftMs: measured ? 142 : null, promptTokensPerSec: measured ? 910 : null,
      generatedTokens: measured ? 408 : 0, promptTokens: measured ? 8192 : 0,
      contextUsedTokens: measured ? 8600 : 0, contextTokensEstimated: Boolean(measured && scenario !== 'last-turn'),
      contextWindow: measured?.contextWindow ?? null, elapsedMs: measured ? 6120 : 0,
      tpsHistory: measured ? [41, 46, 54, 56, 63, 61, 71, 73, 69, 70, 74.8, 72, 65, 67, 72, 69, 71, 68.4] : [],
      updatedAtMs,
    },
  };
}

function changed(emit: Emit, reason: string): void {
  emit('local-models-changed', { reason });
  emit('local-monitor-changed', structuredClone(snapshot()));
}

function preferenceChange(patch: LocalMonitorPreferencesPatch, emit: Emit): LocalMonitorPreferences {
  try {
    const latest: LocalMonitorPreferences | null = JSON.parse(localStorage.getItem(preferencesKey) ?? 'null');
    if (latest && (latest.revision ?? 0) > (preferences.revision ?? 0)) Object.assign(preferences, latest);
  } catch { /* This preview still has in-memory preferences. */ }
  Object.assign(preferences, patch, { revision: (preferences.revision ?? 0) + 1 });
  try { localStorage.setItem(preferencesKey, JSON.stringify(preferences)); } catch { /* This preview still has in-memory preferences. */ }
  emit('local-monitor-preferences-changed', { ...preferences });
  emit('local-monitor-changed', structuredClone(snapshot()));
  return preferences;
}

function finishDownload(job: Download, phase: 'completed' | 'cancelled', emit: Emit): void {
  window.clearTimeout(job.timer);
  downloads.delete(job.progress.modelId);
  const error = phase === 'cancelled' && scenario === 'cancel-reconciliation' && job.progress.hostId === office.id
    ? 'Cancellation could not reconcile inventory on this host.' : null;
  const result = {
    ...job.progress, phase, speedBytesPerSec: null, error, statusText: phase === 'completed' ? 'Installed' : 'Download cancelled',
  };
  if (finishedDownloads.size >= 64) {
    const oldest = finishedDownloads.keys().next().value;
    if (oldest !== undefined) finishedDownloads.delete(oldest);
  }
  finishedDownloads.set(result.modelId, result);
  emit('local-models-download', result);
  job.finish(error);
}

function cancelHostDownloads(hostId: string, emit: Emit): void {
  for (const job of downloads.values()) {
    if (job.progress.hostId === hostId) finishDownload(job, 'cancelled', emit);
  }
}

function install(model: LocalCatalogModel, emit: Emit): Promise<void> {
  if ((model.installed && model.verificationState !== 'unverified_cache') || downloads.has(model.id)) return Promise.resolve();
  const host = hosts.get(model.hostId);
  if (!host?.enabled) throw new Error(`Enable ${model.hostName} host to install.`);
  if (model.runtime === 'ollama' && !host.reachable) throw new Error(`${model.hostName} is offline.`);
  const runtime = model.runtime;
  if (runtime === 'openai' || !supportsLifecycle(model) || model.compatibility.tier === 'incompatible') {
    throw new Error('This model cannot be installed on the selected host.');
  }
  const progress: LocalModelDownloadProgress = {
    modelId: model.id, hostId: model.hostId, runtime, phase: 'resolving', downloadedBytes: 0,
    totalBytes: model.downloadBytes, percent: null, speedBytesPerSec: null, statusText: 'Resolving model…', error: null,
  };
  return new Promise((resolve, reject) => {
    let tick = 0;
    const job: Download = { progress, timer: window.setTimeout(advance, 240), finish: error => error ? reject(new Error(error)) : resolve() };
    finishedDownloads.delete(model.id);
    downloads.set(model.id, job);
    emit('local-models-download', { ...progress });
    function advance() {
      if (tick === 10) {
        model.installed = true;
        if (model.runtime === 'mlx') model.verificationState = 'verified';
        models.set(model.id, model);
        finishDownload(job, 'completed', emit);
        changed(emit, 'installed');
        return;
      }
      tick++;
      const percent = tick * 10;
      Object.assign(progress, {
        phase: 'downloading', downloadedBytes: Math.round(model.downloadBytes * percent / 100), percent,
        speedBytesPerSec: (82 + tick * 7 % 31) * 1024 ** 2, statusText: 'Downloading model…',
      });
      emit('local-models-download', { ...progress });
      job.timer = window.setTimeout(advance, 200);
    }
  });
}

function probeHost(host: LocalHostInfo): void {
  if (scenario === 'lan-install' && host.id === ollama.id) return;
  host.reachable = true;
  host.latencyMs ??= 3.1;
  host.lastCheckedAtMs = Date.now();
}
function testHost(host: LocalHostInfo): LocalHostTestResult {
  probeHost(host);
  const installed = installedOn(host.id);
  return {
    ok: host.reachable, scope: host.scope, latencyMs: host.latencyMs, version: host.version,
    installedModels: installed.map(model => model.runtimeModelId),
    loadedModels: installed.filter(model => model.loaded).map(model => model.runtimeModelId),
    warning: host.warning, error: host.lastError,
  };
}

function validateManagedMlxEndpoint(endpoint: string): void {
  const raw = endpoint.trim();
  const url = new URL(/^[a-z][a-z\d+.-]*:\/\//i.test(raw) ? raw : `http://${raw}`);
  if (url.protocol !== 'http:' || !['127.0.0.1', 'localhost'].includes(url.hostname) || !['/', '/v1', '/v1/'].includes(url.pathname)) {
    throw new Error('Managed MLX needs a built-in HTTP endpoint on 127.0.0.1.');
  }
}

function hostFromInput(input: LocalHostInput, id: string, reuseSavedKey = true): LocalHostInfo {
  const previous = hosts.get(id);
  const builtin = previous?.builtin === true;
  const endpoint = builtin && !input.url.trim() ? previous.url : input.url;
  const host = makeHost(id, builtin ? previous.name : input.name, builtin ? previous.runtime : input.runtime,
    endpoint, previous?.latencyMs ?? 3.1, builtin, previous?.hostRevision ?? 0);
  if (id === mlx.id) validateManagedMlxEndpoint(endpoint);
  if (builtin && host.scope !== 'loopback') throw new Error('Built-in endpoints must use a loopback address. Add a separate host for LAN or external endpoints.');
  const sameEndpoint = previous?.url === host.url && previous.runtime === host.runtime;
  const hasApiKey = Boolean(input.apiKey?.trim() || (!input.clearApiKey && reuseSavedKey && sameEndpoint && previous.hasApiKey));
  const keyError = externalHostApiKeyError(host.scope, host.url, hasApiKey);
  if (keyError) throw new Error(keyError);
  const hardware = !builtin && host.scope === 'lan';
  const { hardwareRamGb, hardwareVramGb, hardwareBandwidthGbs } = input;
  if ([hardwareRamGb, hardwareBandwidthGbs].some(value => value != null && !validLocalHostCapacity(value))) {
    throw new Error(`Host RAM and bandwidth must each be between ${localHostCapacity.min} and ${localHostCapacity.max}.`);
  }
  if (hardwareVramGb != null && !validLocalHostVram(hardwareVramGb)) {
    throw new Error(`Host GPU VRAM must be a whole number between 1 and ${localHostVramMaxGb} GB.`);
  }
  return {
    ...host, enabled: input.enabled, hasApiKey,
    hardwareRamGb: hardware ? hardwareRamGb ?? null : null, hardwareBandwidthGbs: hardware ? hardwareBandwidthGbs ?? null : null,
    hardwareVramGb: hardware ? hardwareVramGb ?? null : null,
    allowUnattendedOllama: host.runtime === 'ollama' && (!previous || sameEndpoint) && input.allowUnattendedOllama === true,
    reachable: sameEndpoint ? previous.reachable : false,
    latencyMs: sameEndpoint ? previous.latencyMs : null,
    lastCheckedAtMs: sameEndpoint ? previous.lastCheckedAtMs : null,
    ollamaDispatchConsented: Boolean(sameEndpoint && previous.name === input.name && previous.enabled === input.enabled
      && !input.apiKey && !input.clearApiKey && previous.ollamaDispatchConsented),
  };
}

function mutateModels(command: string, model: LocalCatalogModel, emit: Emit, { confirmed, confirmedHostRevision }: LocalArgs): void {
  if (command === 'local_models_remove' ? !supportsLifecycle(model) : !canUnload(model)) throw new Error('Manage this model on its host.');
  if (!model.installed) throw new Error('Install this model first.');
  if (command === 'local_models_load' && model.runtime === 'mlx' && model.verificationState === 'unverified_cache') {
    throw new Error('Verify and install this imported cache model before loading it.');
  }
  const host = hosts.get(model.hostId);
  if (command !== 'local_models_remove' && model.runtime === 'ollama') {
    if (!host?.enabled) throw new Error('This host is disabled.');
    if (confirmed && confirmedHostRevision !== host.hostRevision) throw new Error('Ollama host settings changed. Review and confirm dispatch again.');
    if (!host.ollamaDispatchConsented && !confirmed) throw new Error('Confirm Ollama dispatch on this host first.');
    if (confirmed) host.ollamaDispatchConsented = true;
  }
  if (command === 'local_models_remove') {
    if (!host || confirmedHostRevision == null || confirmedHostRevision !== host.hostRevision) {
      throw new Error('Host settings changed or removal was not confirmed. Review and confirm removal again.');
    }
    if (model.runtime === 'mlx' && model.verificationState === 'unverified_cache') {
      throw new Error('This model lives in your Hugging Face cache. Remove it through your Hugging Face cache manager.');
    }
    model.installed = false;
    if (!host.builtin) models.delete(model.id);
    if (defaultModelKey === model.id) defaultModelKey = null;
  }
  model.loaded = command === 'local_models_load';
  model.loadedMemoryBytes = model.loaded ? model.downloadBytes : null;
  changed(emit, command === 'local_models_remove' ? 'removed' : model.loaded ? 'loaded' : 'unloaded');
}

interface LocalArgs {
  modelId?: string;
  modelKey?: string | null;
  hostId?: string;
  originHostId?: string;
  runtime?: LocalRuntime;
  input?: LocalHostInput;
  probeLan?: boolean;
  probeHostId?: string;
  confirmed?: boolean;
  confirmedHostRevision?: number;
  preferences?: LocalMonitorPreferencesPatch;
  pinned?: boolean;
  expanded?: boolean;
}
export async function invokeLocalModels<T>(command: string, args: LocalArgs, emit: Emit): Promise<T> {
  const model = () => {
    const key = args.modelId ?? args.modelKey;
    const found = key ? models.get(key) : undefined;
    if (!found || args.hostId && found.hostId !== args.hostId) throw new Error('Model not found on this host.');
    return found;
  };
  const host = () => {
    const found = args.hostId ? hosts.get(args.hostId) : undefined;
    if (!found) throw new Error('Host not found.');
    return found;
  };
  const installModel = () => {
    if (!args.hostId || !args.modelId) return model();
    const target = host();
    if (args.runtime && args.runtime !== target.runtime) throw new Error('The selected model does not use that runtime.');
    if (target.runtime !== 'ollama') return model();
    const packageId = args.modelId.startsWith(`${target.id}/`) ? args.modelId.slice(target.id.length + 1) : args.modelId;
    const offer = ollamaOffers.get(packageId);
    if (!offer) throw new Error('Model not found on this host.');
    const id = `${target.id}/${packageId}`;
    return models.get(id) ?? {
      ...offer, id, modelKey: id, hostId: target.id, hostName: target.name, hostScope: target.scope,
      installed: false, loaded: false, loadedMemoryBytes: null, customInstalled: false,
      compatibility: target.scope === 'loopback' ? offer.localCompatibility ?? offer.compatibility : remoteOllamaCompatibility(offer, target),
    };
  };
  let result: unknown;
  switch (command) {
    case 'local_models_overview': {
      // An explicit probe refreshes the deterministic readings without making a network request.
      if (args.probeHostId) {
        const target = hosts.get(args.probeHostId);
        if (target?.enabled) probeHost(target);
      } else if (args.probeLan !== undefined) {
        for (const host of hosts.values()) {
          if (host.enabled && (host.scope === 'loopback' || args.probeLan && host.scope === 'lan')) probeHost(host);
        }
      }
      const visible = visibleHosts();
      const now = Date.now();
      const activeScore = (stat: MlxStat | undefined) => stat && now - stat.fetchedAtMs <= trendingMaxAgeMs ? stat.score : 0;
      const maxScore = Math.max(0, ...Array.from(mlxStats.values(), activeScore));
      const rankedMlx = [...mlxModels, discoveredMlx].flatMap(model => {
        const stat = mlxStats.get(model.runtimeModelId);
        return stat ? [{ model, downloads: stat.downloadsCount }] : [];
      });
      const rankSlots = rankedMlx.map(({ model }) => model.popularityRank);
      rankedMlx.sort((a, b) => b.downloads - a.downloads || a.model.popularityRank - b.model.popularityRank);
      const liveRanks = new Map(rankedMlx.map(({ model }, index) => [model.runtimeModelId, rankSlots[index]]));
      const catalog = [...models.values()].flatMap(model => {
        const owner = hosts.get(model.hostId);
        if (!owner?.enabled && !owner?.builtin) return [];
        const compatibility = owner.scope === 'lan' ? remoteModelCompatibility(model, owner) : model.compatibility;
        const visibleModel = { ...model, compatibility, ...(owner.enabled ? {} : { installed: false, loaded: false, loadedMemoryBytes: null }) };
        if (owner.id === ollama.id) {
          const offer = ollamaOffers.get(model.runtimeModelId);
          if (offer) {
            const packageRow = { ...offer, hostName: owner.name, hostScope: owner.scope };
            return visibleModel.installed
              ? [visibleModel, { ...packageRow, id: `ollama-offer/${model.runtimeModelId}` }]
              : [packageRow];
          }
        }
        if (model.runtime !== 'mlx' || refreshedAtMs === null) return [visibleModel];
        const stat = mlxStats.get(model.runtimeModelId);
        return [{
          ...visibleModel, downloadsCount: stat?.downloadsCount ?? null,
          popularityRank: liveRanks.get(model.runtimeModelId) ?? model.popularityRank,
          trendingScore: maxScore > 0 ? Math.max(0, Math.min(100, 100 * activeScore(stat) / maxScore)) : 0,
        }];
      });
      result = {
        hardware, hosts: visible, models: catalog,
        downloads: [...finishedDownloads.values(), ...Array.from(downloads.values(), job => job.progress)],
        defaultModelKey, monitorPreferences: preferences, catalogRefreshedAtMs: refreshedAtMs,
        runtimes: visible.flatMap(host => host.builtin && host.runtime !== 'openai' ? [{
          runtime: host.runtime, available: true, running: host.enabled && host.reachable,
          version: host.version, endpoint: host.url, detail: host.lastError,
        }] : []),
      } satisfies LocalModelsOverview;
      break;
    }
    case 'local_models_install': await install(installModel(), emit); break;
    case 'local_models_cancel_install': {
      const job = downloads.get(args.modelId ?? '');
      if (job && (!args.hostId || job.progress.hostId === args.hostId)) finishDownload(job, 'cancelled', emit);
      break;
    }
    case 'local_models_load':
    case 'local_models_unload':
    case 'local_models_remove': mutateModels(command, model(), emit, args); break;
    case 'local_models_set_default':
      if (args.modelKey && !model().installed) throw new Error('Install this model first.');
      defaultModelKey = args.modelKey ?? null;
      changed(emit, 'default');
      break;
    case 'local_models_refresh_catalog': {
      refreshedAtMs = Date.now();
      catalogRefreshes++;
      // Each refresh after the first drops a different model from the simulated live list.
      const omittedIndex = catalogRefreshes === 1 ? -1 : (catalogRefreshes - 2) % mlxModels.length;
      for (const [index, candidate] of mlxModels.entries()) {
        if (index === omittedIndex) continue;
        const seed = ((index + 2) % mlxModels.length + 1) * 185_000;
        const prior = mlxStats.get(candidate.runtimeModelId);
        mlxStats.set(candidate.runtimeModelId, {
          score: 60 + (index * 13 + catalogRefreshes * (index + 1)) % 40,
          fetchedAtMs: refreshedAtMs,
          downloadsCount: (prior?.downloadsCount ?? seed) + 173 * (index + 1),
        });
      }
      if (!models.has(discoveredMlx.id)) models.set(discoveredMlx.id, discoveredMlx);
      mlxStats.set(discoveredMlx.runtimeModelId, { score: 86, fetchedAtMs: refreshedAtMs, downloadsCount: 120_000 });
      changed(emit, 'catalog');
      const sourceNotes = ['Preview rankings simulate Hugging Face MLX metadata. Ollama uses bundled rankings.'];
      if (omittedIndex !== -1) sourceNotes.unshift('Simulated Hugging Face metadata was unavailable for 1 MLX model.');
      result = { refreshedAtMs, updatedCount: mlxModels.length + 1 - Number(omittedIndex !== -1), sourceNotes };
      break;
    }
    case 'local_models_save_host': {
      if (!args.input) throw new Error('Enter the host details first.');
      const id = args.input.id ?? `preview-host-${nextHost++}`;
      const previous = hosts.get(id);
      const next = hostFromInput(args.input, id);
      next.hostRevision = ++hostRevisionCounter;
      next.ollamaDispatchConsented = false;
      if (testedDraft && testedDraft.originHostId === args.input.id && testedDraft.originHostRevision === previous?.hostRevision
        && testedDraft.host.runtime === next.runtime && testedDraft.host.url === next.url) {
        next.reachable = testedDraft.host.reachable;
        next.latencyMs = testedDraft.host.latencyMs;
        next.lastCheckedAtMs = testedDraft.host.lastCheckedAtMs;
        testedDraft = undefined;
      }
      const retargeted = previous && (!previous.builtin || id === ollama.id) && (previous.url !== next.url || previous.runtime !== next.runtime);
      if (retargeted && defaultModelKey?.startsWith(`${id}/`)) defaultModelKey = null;
      for (const installed of models.values()) {
        if (installed.hostId !== id) continue;
        if (retargeted) {
          const curated = id === ollama.id ? sampleModels.find(model => model.id === installed.id) : undefined;
          if (curated) models.set(installed.id, { ...curated, installed: false, loaded: false, loadedMemoryBytes: null });
          else models.delete(installed.id);
        } else Object.assign(installed, {
          hostName: next.name, hostScope: installed.tags.includes('ollama-cloud') ? 'external' : next.scope,
        });
      }
      hosts.set(id, next);
      if (previous && (previous.enabled !== next.enabled || previous.name !== next.name
        || previous.url !== next.url || previous.runtime !== next.runtime || args.input.clearApiKey || args.input.apiKey)) {
        cancelHostDownloads(id, emit);
      }
      result = hostInfo(next);
      if (warnHostSaveCleanup && !next.builtin) {
        warnHostSaveCleanup = false;
        result = { ...hostInfo(next), warning: 'Host settings were saved, but at least one unused credential could not be removed. Cleanup will be retried on the next host change.' };
      }
      changed(emit, 'hostSaved');
      break;
    }
    case 'local_models_test_host': {
      if (args.hostId && args.originHostId && args.hostId !== args.originHostId) throw new Error('The saved host and the source of this draft do not match.');
      const originHostId = args.hostId ?? args.originHostId ?? args.input?.id;
      const origin = originHostId ? hosts.get(originHostId) : undefined;
      if (originHostId && !origin) throw new Error('The saved host for this test changed.');
      if (origin?.enabled === false) throw new Error('The saved host changed or was disabled before the test.');
      const candidate = args.input ? hostFromInput(args.input, args.hostId ?? args.input.id ?? 'unsaved', Boolean(args.hostId)) : host();
      if (origin?.id === mlx.id && candidate.id !== mlx.id) validateManagedMlxEndpoint(args.input?.url ?? candidate.url);
      result = testHost(candidate);
      if (args.input) testedDraft = { host: candidate, originHostId, originHostRevision: origin?.hostRevision };
      changed(emit, 'hostTested');
      break;
    }
    case 'local_models_delete_host': {
      const removed = host();
      if (removed.builtin) throw new Error('Built-in hosts cannot be removed.');
      for (const candidate of models.values()) if (candidate.hostId === removed.id) {
        models.delete(candidate.id);
        if (defaultModelKey === candidate.id) defaultModelKey = null;
      }
      hosts.delete(removed.id);
      hostRevisionCounter++;
      cancelHostDownloads(removed.id, emit);
      changed(emit, 'hostDeleted');
      if (failHostCredentialCleanup && removed.id === office.id) {
        failHostCredentialCleanup = false;
        throw new Error('Host settings were saved, but at least one unused credential could not be removed. Cleanup will be retried on the next host change.');
      }
      break;
    }
    case 'local_monitor_snapshot': result = snapshot(); break;
    case 'local_monitor_refresh': {
      for (const host of hosts.values()) if (host.enabled && host.scope !== 'external') probeHost(host);
      lastCheckedAtMs = Date.now();
      result = snapshot();
      emit('local-monitor-changed', structuredClone(result));
      break;
    }
    case 'local_monitor_preferences': result = preferences; break;
    case 'local_monitor_save_preferences': result = preferenceChange(args.preferences ?? {}, emit); break;
    case 'local_monitor_pin': result = preferenceChange({ pinned: args.pinned ?? true }, emit); break;
    case 'local_monitor_unpin': result = preferenceChange({ pinned: false }, emit); break;
    case 'local_monitor_set_expanded': result = preferenceChange({ expanded: args.expanded ?? false }, emit); break;
    case 'local_monitor_open_settings':
      if (document.getElementById('local-monitor-root')) location.assign('./?settings=local-models');
      else emit('local-monitor-open-settings', {});
      break;
    default: throw new Error(`Unknown Local Models preview command: ${command}`);
  }
  return structuredClone(result) as T;
}
