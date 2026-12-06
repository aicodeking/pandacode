/** Banked usage resets ("spend one to clear a window now"), shared by the Usage panel and its node tests:
 * agent-usage.ts imports CSS for its card markup, so these pure helpers live where a test can import them. */

/** One banked reset from `agent_usage` (`UsageReset` in agent_usage.rs): the window it clears, how many are
 * banked, when the earliest of them expires, and the opaque id that spends one (`agent_usage_use_reset`). */
export interface UsageReset { window: string; available: number; expiresAt?: string | null; id: string }

/** "5-hour window" and "5 hours" name the same window: lowercase, hyphens to spaces, plural s dropped. */
function windowKey(value: string): string {
  return value.toLowerCase().replace(/[-‐‑‒–—]+/g, ' ').replace(/\s+/g, ' ').trim()
    .split(' ').map(token => token.length > 3 && token.endsWith('s') ? token.slice(0, -1) : token).join(' ');
}

/** How much of a window is left: 100 − used, clamped to the meter's 0..100 and given to one decimal. */
export function leftPercent(used: number): number {
  const left = 100 - used;
  return Number.isFinite(left) ? Math.round(Math.min(100, Math.max(0, left)) * 10) / 10 : 0;
}

/** The banked reset that clears a window, or null: same name (case, hyphen and plural differences aside) or one
 * name containing the other ("Codex · Weekly" matches "Weekly"); nothing banked, or already expired, is no match. */
export function resetForWindow(resets: UsageReset[] | undefined | null, label: string, now = Date.now()): UsageReset | null {
  const key = windowKey(label);
  if (!key) return null;
  for (const reset of resets ?? []) {
    if (!(reset.available > 0)) continue;
    const expires = reset.expiresAt ? new Date(reset.expiresAt).getTime() : Number.NaN;
    if (Number.isFinite(expires) && expires < now) continue;
    const other = windowKey(reset.window);
    if (other && (key === other || key.includes(other) || other.includes(key))) return reset;
  }
  return null;
}
