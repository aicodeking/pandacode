export const AUTO_SETTLE_KEY = 'pandacode.autoSettleMerged';
export const AUTO_SETTLE_REMOVE_KEY = 'pandacode.autoSettleRemoveWorktree';

export function autoSettleEnabled(): boolean {
  try { return localStorage.getItem(AUTO_SETTLE_KEY) === 'true'; } catch { return false; }
}

export function setAutoSettleEnabled(value: boolean): void {
  try { localStorage.setItem(AUTO_SETTLE_KEY, String(value)); } catch { /* Storage may be unavailable. */ }
}

export function autoSettleRemoveEnabled(): boolean {
  try { return localStorage.getItem(AUTO_SETTLE_REMOVE_KEY) === 'true'; } catch { return false; }
}

export function setAutoSettleRemoveEnabled(value: boolean): void {
  try { localStorage.setItem(AUTO_SETTLE_REMOVE_KEY, String(value)); } catch { /* Storage may be unavailable. */ }
}

// Transition-only avoids retro-settling on enable and re-settling deliberately reopened tasks on refresh.
export function mergedTransition(prevState: string | null | undefined, nextState: string | null | undefined): boolean {
  return Boolean(prevState) && prevState !== 'merged' && nextState === 'merged';
}

export function shouldAutoSettle(input: {
  enabled: boolean;
  stage: string;
  prevPullState?: string | null;
  nextPullState?: string | null;
}): boolean {
  return input.enabled && input.stage !== 'completed' && mergedTransition(input.prevPullState, input.nextPullState);
}

export function shouldRemoveWorktree(input: {
  removeEnabled: boolean;
  exists: boolean;
  clean: boolean;
  merged: boolean;
  hasUpstream?: boolean;
  ahead?: number;
}): boolean {
  const unpublished = !input.hasUpstream || (input.ahead ?? 0) > 0;
  return input.removeEnabled && input.exists && input.clean && input.merged && !unpublished;
}
