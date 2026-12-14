import type { ContextUsage, ProviderId, ProviderModel } from './types';

/** Unknown IDs stay literal; never infer a version from a moving alias. */
export function fallbackModel(provider: ProviderId, id = 'default'): ProviderModel {
  id ||= 'default';
  if (provider === 'local' && id !== 'default') {
    return { id, name: 'Local model unavailable', description: 'Choose an installed local model.' };
  }
  if (id === 'default' && provider === 'glm') return { id, name: 'GLM-5.3', description: 'Default Z.AI Coding Plan model via Claude Code.' };
  if (id === 'default' && provider === 'mimo') return { id, name: 'MiMo-V2.6-Pro', description: 'Default MiMo Token Plan model via Claude Code.' };
  if (id === 'default' && provider === 'alibaba') return { id, name: 'Qwen3.8-Max', description: 'Default Alibaba Token Plan model via Claude Code.' };
  if (id === 'default') return { id, name: 'Default', description: 'Uses the model selected by your harness.' };
  const alias = provider === 'claude' ? ({ sonnet: 'Claude Sonnet', opus: 'Claude Opus', haiku: 'Claude Haiku' } as Record<string, string>)[id] : '';
  return { id, name: alias || id, description: alias ? 'Version resolved by Claude Code.' : '' };
}

/** Harnesses that accept only the model IDs they advertise: no custom IDs. */
export function advertisedModelsOnly(provider: ProviderId): boolean {
  return provider === 'github-copilot' || provider === 'devin' || provider === 'antigravity' || provider === 'local';
}

export const modelPickerVisibilityKey = (provider: ProviderId) => `pandacode.model-picker.hidden.${provider}`;

export function showsInModelPicker(provider: ProviderId): boolean {
  try { return localStorage.getItem(modelPickerVisibilityKey(provider)) !== '1'; }
  catch { return true; }
}

export function modelChoices(provider: ProviderId, catalog: ProviderModel[], current = ''): ProviderModel[] {
  if (provider === 'local') return catalog.filter(model => Boolean(model.id));
  const models = new Map<string, ProviderModel>([['default', fallbackModel(provider)]]);
  for (const model of catalog) if (model.id) models.set(model.id, model);
  if (current && !models.has(current)) models.set(current, fallbackModel(provider, current));
  return [...models.values()];
}

/** OpenCode's concrete IDs carry the endpoint before the first slash. */
export function modelEndpointLabel(provider: ProviderId, id: string): string {
  if (provider !== 'opencode' || id === 'default') return '';
  const slash = id.indexOf('/');
  if (slash <= 0 || slash === id.length - 1) return 'Native';
  const endpoint = id.slice(0, slash);
  if (endpoint === 'opencode-go') return 'OpenCode Go';
  if (['opencode', 'opencode-zen', 'zen'].includes(endpoint)) return 'OpenCode Zen';
  return endpoint;
}

export function modelEndpointLabels(provider: ProviderId, models: readonly Pick<ProviderModel, 'id' | 'name'>[]): Map<string, string> {
  const labels = new Map<string, string>();
  if (provider !== 'opencode') return labels;
  const counts = new Map<string, number>();
  for (const { id, name } of models) {
    const label = modelEndpointLabel(provider, id);
    if (!label) continue;
    labels.set(id, label);
    const key = JSON.stringify([name, label]);
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  for (const { id, name } of models) {
    const label = labels.get(id);
    if (label && (counts.get(JSON.stringify([name, label])) ?? 0) > 1) labels.set(id, `${label} · ${id}`);
  }
  return labels;
}

export function tokenCount(value: number): string {
  return new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 }).format(value);
}

export function modelLimits(model: { contextWindow?: number | null; maxOutputTokens?: number | null }): string {
  return [
    model.contextWindow ? `${tokenCount(model.contextWindow)} ctx` : '',
    model.maxOutputTokens ? `${tokenCount(model.maxOutputTokens)} out` : '',
  ].filter(Boolean).join(' · ');
}

export function contextSummary(usage?: ContextUsage | null, capacity?: number | null): { label: string; detail: string } | null {
  const window = usage?.contextWindow ?? capacity;
  if (usage) {
    const used = tokenCount(usage.usedTokens);
    return window
      ? { label: `${used} / ${tokenCount(window)} context`, detail: `${usage.usedTokens.toLocaleString()} of ${window.toLocaleString()} context tokens (${Math.round(usage.usedTokens / window * 100)}%). Last reported by the harness.` }
      : { label: `${used} tokens in context`, detail: `${usage.usedTokens.toLocaleString()} context tokens. Last reported by the harness; total capacity is unavailable.` };
  }
  return window ? { label: `${tokenCount(window)} context`, detail: `${window.toLocaleString()} token context window reported by the harness.` } : null;
}

/** Fill of the composer's context ring: the used share of the window, clamped to 0–1, and a state tone once it is nearly
 *  full. `ratio` is null when the harness reported no window (the ring then shows its track alone). */
export function contextFill(usage?: ContextUsage | null): { ratio: number | null; tone: 'warn' | 'danger' | null } {
  const window = usage?.contextWindow;
  if (!usage || !window) return { ratio: null, tone: null };
  const ratio = Math.min(1, Math.max(0, usage.usedTokens / window));
  return { ratio, tone: ratio >= CONTEXT_DANGER ? 'danger' : ratio >= CONTEXT_WARN ? 'warn' : null };
}
const CONTEXT_WARN = 0.75, CONTEXT_DANGER = 0.9;

export function parseContextUsage(value: unknown): ContextUsage | null {
  if (!value || typeof value !== 'object') return null;
  const { usedTokens, contextWindow } = value as Record<string, unknown>;
  if (typeof usedTokens !== 'number' || !Number.isSafeInteger(usedTokens) || usedTokens < 0 || usedTokens > 1_000_000_000) return null;
  if (contextWindow != null && (typeof contextWindow !== 'number' || !Number.isSafeInteger(contextWindow) || contextWindow <= 0 || contextWindow > 1_000_000_000)) return null;
  return { usedTokens, contextWindow: (contextWindow as number | null) ?? null };
}
