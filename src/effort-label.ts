import type { ProviderModel } from './types';

/**
 * Where a shown reasoning effort came from:
 * - `explicit`: PandaCode asked for it (with the harness reporting the same value);
 * - `harness`: no PandaCode override, and the harness reported what it runs;
 * - `unknown`: the model has effort levels, but nobody reported which one is in use.
 */
export type EffortSource = 'explicit' | 'harness' | 'unknown';

export type ResolvedEffort = { label: string; source: EffortSource; value: string | null };

/**
 * The effort to show for a session, and where it came from.
 *
 * `override` is the level PandaCode saved for the session; `model.defaultReasoningEffort` is the
 * value the harness reported for its current effort option (ACP `configOptions` `currentValue`),
 * never an inference. Reading it sends nothing to the harness.
 *
 * Returns null when the model has no effort dimension at all, so the composer shows no pill.
 */
/** The picker's Default option: what leaving the effort to the harness means, and what it reported. */
export function defaultEffortDescription(model: ProviderModel | undefined): string {
  const base = "Use the harness's saved setting.";
  const reported = model?.defaultReasoningEffort?.trim() ?? '';
  if (reported && reported.toLowerCase() !== 'default') {
    const name = model?.reasoningEfforts?.find(effort => effort.id === reported)?.name ?? reported;
    return `${base} The harness reports ${name}.`;
  }
  // A model that offers levels but reports nothing is not the same as one with no levels: say so.
  return (model?.reasoningEfforts?.length ?? 0) ? `${base} The harness does not report which level it uses.` : base;
}

export function resolvedEffort(
  override: string | null | undefined,
  model: ProviderModel | undefined,
  harness: string,
): ResolvedEffort | null {
  const efforts = model?.reasoningEfforts ?? [];
  const nameOf = (id: string) => efforts.find(effort => effort.id === id)?.name ?? id;
  // A harness may report the word "default" itself: that says who decides, not what was decided.
  const reported = model?.defaultReasoningEffort?.trim() ?? '';
  const harnessValue = reported && reported.toLowerCase() !== 'default' ? reported : '';
  const chosen = override?.trim() ?? '';

  if (chosen) {
    // The harness acknowledged the request by reporting the same value back; without that, the
    // request is all we know, so it is shown bare, as before.
    return harnessValue === chosen
      ? { label: `${nameOf(chosen)} · Explicit`, source: 'explicit', value: chosen }
      : { label: nameOf(chosen), source: 'explicit', value: chosen };
  }
  if (harnessValue) {
    return { label: `${nameOf(harnessValue)} · ${harness}`, source: 'harness', value: harnessValue };
  }
  if (efforts.length) return { label: 'Default · Unknown', source: 'unknown', value: null };
  return null;
}
