import type { ProviderModel } from './types';

export type EffortSource = 'explicit' | 'harness' | 'unknown';
export type ResolvedEffort = { label: string; source: EffortSource; value: string | null };

const effortName = (model: ProviderModel | undefined, id: string) =>
  model?.reasoningEfforts?.find(effort => effort.id === id)?.name ?? id;

const reportedEffort = (model: ProviderModel | undefined) => {
  const value = model?.defaultReasoningEffort?.trim() ?? '';
  return value.toLowerCase() === 'default' ? '' : value;
};

/** The picker's Default option: what leaving the effort to the harness means, and what it reported. */
export function defaultEffortDescription(model: ProviderModel | undefined): string {
  const base = "Use the harness's saved setting.";
  const reported = reportedEffort(model);
  if (reported) return `${base} The harness reports ${effortName(model, reported)}.`;
  return model?.reasoningEfforts?.length ? `${base} The harness does not report which level it uses.` : base;
}

/**
 * The effort to show for a session, and where it came from.
 *
 * `override` is the level PandaCode saved for the session; `model.defaultReasoningEffort` is the
 * value the harness reported for its current effort option (ACP `configOptions` `currentValue`),
 * never an inference. Reading it sends nothing to the harness.
 *
 * Returns null when the model has no effort dimension at all, so the composer shows no pill.
 */
export function resolvedEffort(
  override: string | null | undefined,
  model: ProviderModel | undefined,
  harness: string,
): ResolvedEffort | null {
  const efforts = model?.reasoningEfforts ?? [];
  const reported = reportedEffort(model), chosen = override?.trim() ?? '';
  if (chosen) return { label: `${effortName(model, chosen)}${reported === chosen ? ' · Explicit' : ''}`, source: 'explicit', value: chosen };
  if (reported) return { label: `${effortName(model, reported)} · ${harness}`, source: 'harness', value: reported };
  return efforts.length ? { label: 'Default · Unknown', source: 'unknown', value: null } : null;
}
