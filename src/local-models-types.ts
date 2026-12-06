export type LocalRuntime = 'mlx' | 'ollama' | 'openai';
export type LocalCatalogRuntime = 'mlx' | 'ollama';
export type EndpointScope = 'loopback' | 'lan' | 'external';
export type CompatibilityTier = 'great' | 'good' | 'tight' | 'unknown' | 'incompatible';
export type MemoryPressure = 'normal' | 'warn' | 'critical';
export type LocalMonitorStatus = 'idle' | 'loading' | 'prefilling' | 'generating' | 'tool_use' | 'error';

export interface SystemHardware {
  os: string;
  arch: string;
  cpuName: string;
  isAppleSilicon: boolean;
  totalRamBytes: number;
  availableRamBytes: number;
  usedRamBytes: number;
  memoryPressure: MemoryPressure;
  gpuName: string | null;
  gpuVramBytes: number | null;
  gpuVramUsedBytes: number | null;
  unifiedMemory: boolean;
  mlxSupported: boolean;
  mlxUnsupportedReason: string | null;
  bandwidthGbs: number | null;
  diskFreeBytes: number | null;
}

export interface LocalRuntimeStatus {
  runtime: LocalCatalogRuntime;
  available: boolean;
  running: boolean;
  version: string | null;
  endpoint: string;
  detail: string | null;
}

export interface LocalHostInfo {
  id: string;
  hostRevision?: number;
  name: string;
  runtime: LocalRuntime;
  url: string;
  enabled: boolean;
  builtin: boolean;
  scope: EndpointScope;
  hasApiKey: boolean;
  reachable: boolean;
  latencyMs: number | null;
  lastCheckedAtMs?: number | null;
  version: string | null;
  installedModelCount: number;
  loadedModelCount: number;
  lastError: string | null;
  warning: string | null;
  residencyStale?: boolean;
  residencySupported?: boolean;
  ollamaDispatchConsented?: boolean;
  hardwareRamGb?: number | null;
  hardwareVramGb?: number | null;
  hardwareBandwidthGbs?: number | null;
  allowUnattendedOllama?: boolean;
}

export interface LocalHostInput {
  id?: string;
  name: string;
  runtime: LocalRuntime;
  url: string;
  enabled: boolean;
  apiKey?: string | null;
  clearApiKey?: boolean;
  hardwareRamGb?: number | null;
  hardwareVramGb?: number | null;
  hardwareBandwidthGbs?: number | null;
  allowUnattendedOllama?: boolean;
}

export interface LocalHostTestResult {
  ok: boolean;
  scope: EndpointScope;
  latencyMs: number | null;
  version: string | null;
  installedModels: string[];
  loadedModels: string[];
  error: string | null;
  warning: string | null;
}

export interface ModelCompatibility {
  tier: CompatibilityTier;
  label: string;
  reason: string;
  requiredMemoryBytes: number;
  estimatedTokPerSec: number | null;
  fitsInGpu: boolean;
}

export interface LocalCatalogModel {
  id: string;
  modelKey: string;
  name: string;
  family: string;
  runtime: LocalRuntime;
  runtimeModelId: string;
  hostId: string;
  hostName: string;
  hostScope: EndpointScope;
  description: string;
  paramsBillions: number;
  activeParamsBillions: number | null;
  quantization: string;
  downloadBytes: number;
  ramRequiredBytes: number;
  contextWindow: number;
  popularityRank: number;
  trendingScore: number;
  downloadsCount: number | null;
  supportsTools?: boolean | null;
  tags: string[];
  license: string;
  installed: boolean;
  loaded: boolean;
  loadedMemoryBytes: number | null;
  customInstalled: boolean;
  verificationState?: 'verified' | 'unverified_cache';
  compatibility: ModelCompatibility;
  localCompatibility?: ModelCompatibility;
}

export interface LocalModelDownloadProgress {
  modelId: string;
  runtime: LocalCatalogRuntime;
  hostId: string;
  phase: 'queued' | 'resolving' | 'downloading' | 'verifying' | 'completed' | 'cancelled' | 'error';
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
  speedBytesPerSec: number | null;
  statusText: string;
  error: string | null;
}

export interface LocalLoadedModel {
  modelId: string;
  name: string;
  runtime: LocalRuntime;
  hostId: string;
  hostName: string;
  memoryBytes: number;
  vramBytes: number | null;
  contextWindow: number | null;
  expiresAtMs: number | null;
  canUnload?: boolean;
}

export interface LocalInferenceTelemetry {
  status: LocalMonitorStatus;
  sessionId: string | null;
  modelName: string | null;
  modelKey: string | null;
  runtime: LocalRuntime | null;
  hostName: string | null;
  hostScope: EndpointScope | null;
  tokensPerSec: number;
  tokensPerSecEstimated?: boolean;
  stalled?: boolean;
  lastTokenAtMs?: number | null;
  peakTokensPerSec: number;
  promptTokensPerSec: number | null;
  ttftMs: number | null;
  generatedTokens: number;
  promptTokens: number;
  contextUsedTokens: number;
  contextTokensEstimated?: boolean;
  contextWindow: number | null;
  elapsedMs: number;
  tpsHistory: number[];
  updatedAtMs: number;
}

export interface LocalMonitorPreferences {
  revision?: number;
  enabled: boolean;
  pinned: boolean;
  expanded: boolean;
  keepOnScreen: boolean;
}

export interface LocalMonitorPreferencesPatch {
  enabled?: boolean;
  pinned?: boolean;
  expanded?: boolean;
  keepOnScreen?: boolean;
}

export interface LocalMonitorSnapshot {
  hardware: SystemHardware;
  telemetry: LocalInferenceTelemetry;
  loadedModels: LocalLoadedModel[];
  hosts: LocalHostInfo[];
  preferences: LocalMonitorPreferences;
  preferencesRevision?: number;
  lastCheckedAtMs?: number | null;
  refreshIncomplete?: boolean;
  refreshNote?: string | null;
  updatedAtMs: number;
}

export interface LocalModelsOverview {
  hardware: SystemHardware;
  runtimes: LocalRuntimeStatus[];
  hosts: LocalHostInfo[];
  models: LocalCatalogModel[];
  downloads: LocalModelDownloadProgress[];
  defaultModelKey: string | null;
  monitorPreferences: LocalMonitorPreferences;
  catalogRefreshedAtMs: number | null;
}

export interface LocalCatalogRefreshResult {
  refreshedAtMs: number;
  updatedCount: number;
  sourceNotes: string[];
}
