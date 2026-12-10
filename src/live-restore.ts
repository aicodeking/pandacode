/* A running turn whose live steps were dropped (its thread was off screen, or memory was shed) gets them back from the
 * rows the backend has already saved for it (lib.rs saves each tool row as it happens, keyed by the tool's id, and the
 * narration before each new tool). main.ts `liveVisibleMessages` hides those rows from the transcript while the turn runs,
 * so the live card is the only place they can show. */
import { decodeToolActivity } from './tool-activity.ts';
import type { ToolActivity } from './types.ts';

export type RestorableEntry = { key: string; content: string | ToolActivity; commentary?: boolean; statusOnly?: boolean };
export type SavedRow = { id: number; role: string; content: string };

/** The saved tail as live entries: tool rows under the live key (`tool:<id>`, so later events update them in place) and
 *  narration as commentary. Errors stay with the live error rows; other roles are not steps. */
export function savedActivity(tail: readonly SavedRow[]): RestorableEntry[] {
  const entries: RestorableEntry[] = [];
  for (const row of tail) {
    if (row.role === 'tool') {
      const tool = decodeToolActivity(row.content);
      if (tool) entries.push({ key: 'tool:' + tool.id, content: tool });
    } else if (row.role === 'assistant' && row.content.trim()) {
      entries.push({ key: 'saved:' + row.id, content: row.content, commentary: true });
    }
  }
  return entries;
}

/** Saved steps first, in saved order, each replaced by its live entry when the live one is newer (same key); then the
 *  live entries the saved rows do not have yet. Narration already shown live (same text) is not repeated. Returns
 *  `live` itself when nothing changes. */
export function mergeSavedActivity<T extends RestorableEntry>(live: readonly T[], tail: readonly SavedRow[], liveText = ''): T[] | RestorableEntry[] {
  const saved = savedActivity(tail);
  if (!saved.length) return live as T[];
  const byKey = new Map(live.map(entry => [entry.key, entry]));
  // Live narration by its text: the saved row of the same words takes the live entry at the saved position.
  const narrated = new Map(live.flatMap(entry => entry.commentary && typeof entry.content === 'string' ? [[entry.content.trim(), entry] as const] : []));
  const streaming = liveText.trim();
  const merged: RestorableEntry[] = [], placed = new Set<RestorableEntry>();
  for (const entry of saved) {
    const text = entry.commentary ? (entry.content as string).trim() : '';
    // Still streaming in the reply: not a step yet.
    if (text && text === streaming && !narrated.has(text)) continue;
    const shown = (text ? narrated.get(text) : undefined) ?? byKey.get(entry.key) ?? entry;
    if (placed.has(shown)) continue;
    merged.push(shown); placed.add(shown);
  }
  for (const entry of live) if (!placed.has(entry)) merged.push(entry);
  return merged.length === live.length && merged.every((entry, index) => entry === live[index]) ? live as T[] : merged;
}
