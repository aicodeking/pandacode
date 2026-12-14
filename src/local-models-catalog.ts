import type { CompatibilityTier, EndpointScope, LocalCatalogModel, LocalHostInfo, LocalRuntime, ModelCompatibility } from './local-models-types.ts';

export type LocalModelTab = 'all' | 'mlx' | 'ollama' | 'installed';
export type LocalModelSort = 'popular' | 'trending' | 'fastest' | 'size' | 'context';
export type LocalModelTagFilter = 'all' | 'sota-coding' | 'agentic' | 'reasoning' | 'fast';

export interface LocalModelFilters {
  tab: LocalModelTab;
  sort: LocalModelSort;
  tag: LocalModelTagFilter;
  compatibleOnly: boolean;
  query: string;
  hostId?: string | null;
}

// Live download counts are already reflected in the MLX rank slots.
const byPopularity = (a: LocalCatalogModel, b: LocalCatalogModel) =>
  (a.popularityRank || Number.MAX_SAFE_INTEGER) - (b.popularityRank || Number.MAX_SAFE_INTEGER);
const isIncompatible = (model: LocalCatalogModel) => model.compatibility.tier === 'incompatible';

export const ollamaDispatchNotice = 'This authorizes Load and Unload for this Ollama host revision only. Conversation prompts require separate confirmation. Ollama cannot enforce local-only dispatch on the server. Continue only if you trust this host.';

export function isOllamaCloudModel(runtime: LocalRuntime, modelId: string, scope?: EndpointScope): boolean {
  return runtime === 'ollama' && (scope === 'external' || /(?::cloud|-cloud(?::\s*latest)?)$/i.test(modelId.trim()));
}

export const localHostCapacity = { min: 1, max: 16_384 } as const;
export const localHostVramMaxGb = 4096;
export const validLocalHostCapacity = (value: number | null | undefined): value is number =>
  value != null && value >= localHostCapacity.min && value <= localHostCapacity.max;
export const validLocalHostVram = (value: number | null | undefined): value is number =>
  value != null && Number.isInteger(value) && value >= 1 && value <= localHostVramMaxGb;

export function externalHostApiKeyError(scope: EndpointScope, url: string, hasApiKey: boolean): string | null {
  return scope === 'external' && hasApiKey && new URL(url).protocol !== 'https:'
    ? 'External hosts require https:// when using an API key.' : null;
}

export function remoteModelCompatibility(model: LocalCatalogModel, host?: LocalHostInfo): ModelCompatibility {
  const requiredMemoryBytes = Math.max(model.ramRequiredBytes, model.downloadBytes);
  const decision = (tier: CompatibilityTier, label: string, reason: string): ModelCompatibility =>
    ({ tier, label, reason, requiredMemoryBytes, estimatedTokPerSec: null, fitsInGpu: false });
  const active = model.activeParamsBillions ?? 0;
  const fraction = active > 0 && active <= model.paramsBillions ? active / model.paramsBillions : 1;
  const estimateSpeed = (bandwidth: number) =>
    bandwidth > 0 && model.downloadBytes > 0 ? bandwidth * 1e9 * .55 / (model.downloadBytes * fraction) : null;
  const gib = 1024 ** 3;
  const ram = host?.scope === 'lan' && validLocalHostCapacity(host.hardwareRamGb) ? Math.floor(host.hardwareRamGb * gib) : 0;
  const bandwidth = host?.scope === 'lan' && validLocalHostCapacity(host.hardwareBandwidthGbs) ? host.hardwareBandwidthGbs : 0;
  if (!ram) {
    return {
      ...decision('unknown', 'Unknown fit', 'The remote host has not reported its hardware capacity.'),
      estimatedTokPerSec: estimateSpeed(bandwidth),
    };
  }
  const vram = validLocalHostVram(host?.hardwareVramGb) ? host.hardwareVramGb * gib : 0;
  if (vram && model.runtime === 'mlx') {
    return decision('incompatible', 'Requires Apple Silicon', 'MLX requires Apple Silicon (macOS), or connect a LAN Mac host');
  }
  if (!requiredMemoryBytes) {
    return decision('good', 'Memory estimate unavailable', 'The model or hardware did not report its memory requirements.');
  }
  // Native estimates retain 15% of discrete VRAM and reserve system memory for the OS.
  const gpuBudget = Math.floor(vram * 85 / 100);
  const fitsInGpu = requiredMemoryBytes <= gpuBudget;
  const memory = vram ? Math.max(0, ram - 2 * gib) + gpuBudget : ram;
  const usable = Math.min(memory, Math.floor(ram * 9 / 10) + gpuBudget);
  const result = requiredMemoryBytes > memory
    ? decision('incompatible', 'Insufficient memory', 'The weights and runtime overhead exceed usable memory.')
    : requiredMemoryBytes > usable
      ? decision('tight', 'Tight on memory', 'Close other apps or unload models to free memory.')
      : requiredMemoryBytes > Math.floor(usable * 3 / 4) || (vram > 0 && !fitsInGpu)
        ? decision('good', 'Fits with limited headroom', 'Use a shorter context if memory pressure rises.')
        : decision('great', 'Fits comfortably', 'There is room for model weights and runtime overhead.');
  const offloaded = Math.min(gpuBudget, requiredMemoryBytes) / requiredMemoryBytes;
  // Use the native fallback CPU bandwidth when part of the model stays in system RAM.
  const effectiveBandwidth = vram && bandwidth ? 1 / (offloaded / bandwidth + (1 - offloaded) / 36) : bandwidth;
  return {
    ...result, fitsInGpu,
    estimatedTokPerSec: result.tier === 'incompatible' ? null : estimateSpeed(effectiveBandwidth),
  };
}
export { remoteModelCompatibility as remoteOllamaCompatibility };

export function hasSpeedEstimates(models: readonly LocalCatalogModel[]): boolean {
  return models.some(model => model.compatibility.estimatedTokPerSec != null);
}

export function localHostStatus(host: LocalHostInfo): 'Disabled' | 'Connected' | 'Unchecked' | 'Offline' {
  if (!host.enabled) return 'Disabled';
  if (host.reachable) return 'Connected';
  return host.lastCheckedAtMs == null && !host.lastError ? 'Unchecked' : 'Offline';
}

const compare: Record<LocalModelSort, (a: LocalCatalogModel, b: LocalCatalogModel) => number> = {
  popular: byPopularity,
  trending: (a, b) => b.trendingScore - a.trendingScore,
  fastest: (a, b) => Number(isIncompatible(a)) - Number(isIncompatible(b))
    || (b.compatibility.estimatedTokPerSec ?? -1) - (a.compatibility.estimatedTokPerSec ?? -1),
  size: (a, b) => a.downloadBytes - b.downloadBytes,
  context: (a, b) => b.contextWindow - a.contextWindow,
};

export function uniqueCatalogModels(models: readonly LocalCatalogModel[]): LocalCatalogModel[] {
  const ranked = new Set<string>();
  return models.filter(model => {
    if (model.installed) return true;
    const key = `${model.runtime}/${model.runtimeModelId}`;
    if (ranked.has(key)) return false;
    ranked.add(key);
    return true;
  });
}

export function filterAndSortLocalModels(models: readonly LocalCatalogModel[], filters: LocalModelFilters): LocalCatalogModel[] {
  const { tab, sort, tag, compatibleOnly, hostId } = filters;
  const words = filters.query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const matching = models.filter(model => {
    if (tab === 'installed' ? !model.installed : tab !== 'all' && model.runtime !== tab) return false;
    if ((compatibleOnly && (isIncompatible(model) || model.compatibility.tier === 'unknown')) || (hostId && model.hostId !== hostId)) return false;
    if (tag !== 'all' && !model.tags.some(value => value.toLowerCase() === tag)) return false;
    if (!words.length) return true;
    const text = [model.name, model.family, model.runtimeModelId, model.hostName, model.description, ...model.tags].join(' ').toLowerCase();
    return words.every(word => text.includes(word));
  });
  const order = sort === 'fastest' && !hasSpeedEstimates(matching) ? 'popular' : sort;
  matching.sort((a, b) => compare[order](a, b) || byPopularity(a, b) || a.name.localeCompare(b.name)
    || Number(b.hostId === `local-${b.runtime}`) - Number(a.hostId === `local-${a.runtime}`) || a.id.localeCompare(b.id));
  // Keep the best-ranked offer across hosts after applying the host and search filters.
  return uniqueCatalogModels(matching);
}

const number = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  let unit = 0;
  while (bytes >= 1024 && unit < units.length - 1) {
    bytes /= 1024;
    unit++;
  }
  return `${number.format(bytes)} ${units[unit]}`;
}

export function formatSpeed(bytesPerSec: number | null): string {
  return bytesPerSec == null || !Number.isFinite(bytesPerSec) || bytesPerSec < 0 ? '—' : `${formatBytes(bytesPerSec)}/s`;
}

export function formatContext(tokens: number): string {
  if (!(tokens > 0) || !Number.isFinite(tokens)) return '—';
  const step = tokens % 1000 !== 0 && tokens % 1024 === 0 ? 1024 : 1000;
  if (tokens >= step ** 2) return `${number.format(tokens / step ** 2)}M`;
  if (tokens >= step) return `${number.format(tokens / step)}K`;
  return number.format(tokens);
}

export function formatParams(billions: number, activeBillions: number | null): string {
  if (!(billions > 0) || !Number.isFinite(billions)) return '—';
  const total = `${number.format(billions)}B`;
  return activeBillions != null && activeBillions > 0 && activeBillions < billions ? `${total} MoE` : total;
}

const compatibilityTones: Record<CompatibilityTier, 'success' | 'info' | 'warn' | 'unknown' | 'danger'> = {
  great: 'success', good: 'info', tight: 'warn', unknown: 'unknown', incompatible: 'danger',
};

export function compatibilityBadge(compat: ModelCompatibility) {
  const speed = compat.estimatedTokPerSec;
  const memory = compat.requiredMemoryBytes > 0
    ? `Estimated memory: ${formatBytes(compat.requiredMemoryBytes)} (${compat.requiredMemoryBytes.toLocaleString()} bytes).`
    : '';
  return {
    tone: compatibilityTones[compat.tier],
    text: speed != null && speed > 0 ? `${compat.label} · ~${number.format(speed)} tok/s` : compat.label,
    detail: [compat.reason, memory].filter(Boolean).join(' '),
  };
}

type HostUrlValidation =
  | { ok: true; url: string; scope: EndpointScope; warning: string | null }
  | { ok: false; error: string };

export const defaultHostPorts: Record<LocalRuntime, string> = { ollama: '11434', mlx: '8080', openai: '8000' };

function ipv4Scope([a, b]: number[]): EndpointScope {
  if (a === 127) return 'loopback';
  if (a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168)
    || (a === 100 && b >= 64 && b <= 127)) return 'lan';
  return 'external';
}

/** Immediate input feedback only. The native connection still validates resolved addresses. */
export function validateHostUrlInput(raw: string, runtime: LocalRuntime = 'ollama'): HostUrlValidation {
  const input = raw.trim();
  if (!input) return { ok: false, error: 'Enter a host IP address or URL.' };
  const invalid = { ok: false, error: 'Enter a valid HTTP or HTTPS host URL.' } as const;
  if (input.length > 1024 || /[\s\u0000-\u001f\u007f\\]/.test(input) || /^\//.test(input)) return invalid;

  const hasScheme = /^[a-z][a-z\d+.-]*:\/\//i.test(input);
  const address = /^[\da-f.]*:[\da-f:.]*:[\da-f:.]*$/i.test(input) ? `[${input}]` : input;
  const authority = address.replace(/^[a-z][a-z\d+.-]*:\/\//i, '').split(/[/?#]/, 1)[0];
  let url: URL;
  try {
    url = new URL(hasScheme ? address : `http://${address}`);
  } catch {
    return invalid;
  }
  if (!['http:', 'https:'].includes(url.protocol) || !url.hostname) return invalid;
  if (!authority || url.port === '0') return invalid;
  if (authority.includes('@') || /[?#]/.test(input)) {
    return { ok: false, error: 'Remove credentials, query parameters and fragments from the URL.' };
  }
  if (!hasScheme && (address === authority || address === `${authority}/`) && !/:\d*$/.test(authority)) {
    url.port = defaultHostPorts[runtime];
  }

  const host = url.hostname.replace(/\.$/, '');
  const mapped = host.match(/^\[::ffff:([\da-f]{1,4}):([\da-f]{1,4})\]$/);
  const ipv4 = mapped
    ? mapped.slice(1).flatMap(hex => { const part = Number.parseInt(hex, 16); return [part >> 8, part & 255]; })
    : /^\d+(\.\d+){3}$/.test(host) ? host.split('.').map(Number) : null;
  const metadataHosts = ['metadata', 'metadata.google', 'metadata.google.internal', 'instance-data', 'instance-data.ec2.internal',
    '[fd00:ec2::254]', '[fd00:ec2::23]', '[fd20:ce::254]'];
  if ((ipv4?.[0] === 169 && ipv4[1] === 254) || host.endsWith('.metadata.google.internal') || metadataHosts.includes(host)
    || ipv4?.join('.') === '100.100.100.200' || ipv4?.join('.') === '168.63.129.16') {
    return { ok: false, error: 'Link-local IPv4 and cloud metadata addresses cannot be used as model hosts.' };
  }
  const compatibleV6 = !mapped && host !== '[::1]' && /^\[::[\da-f]+(?::[\da-f]+)?\]$/.test(host);
  if (ipv4?.[0] === 0 || (ipv4 && ipv4[0] >= 224) || compatibleV6 || /^(\[::\]|\[ff[\da-f]{2}:)/.test(host)) {
    return { ok: false, error: 'Enter a specific host address.' };
  }

  let scope: EndpointScope = 'external';
  if (ipv4) scope = ipv4Scope(ipv4);
  else if (host === 'localhost' || host === '[::1]') scope = 'loopback';
  else if (host.endsWith('.local') || /^\[(?:f[cd]|fe[89ab])/.test(host)
    || (!host.startsWith('[') && !host.includes('.'))) scope = 'lan';

  let warning: string | null = null;
  if (scope === 'external') warning = url.protocol === 'http:'
    ? 'External hosts should use HTTPS. HTTP sends prompts and any API key unencrypted.'
    : 'Requests and model prompts will be sent to this external host.';
  else if (scope === 'lan' && url.protocol === 'http:') warning = 'HTTP sends requests and any API key unencrypted on your network.';
  return { ok: true, url: url.href.replace(/\/+$/, ''), scope, warning };
}
