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
 *  live entries the saved rows do not have yet. Narration already shown live (same text) is not repeated, matched one
 *  to one in order, so two lines of the same words stay two lines. Returns `live` itself when nothing changes. */
export function mergeSavedActivity<T extends RestorableEntry>(live: readonly T[], tail: readonly SavedRow[], liveText = ''): T[] | RestorableEntry[] {
  const saved = savedActivity(tail);
  if (!saved.length) return live as T[];
  const byKey = new Map(live.map(entry => [entry.key, entry]));
  // Live narration not yet keyed to a saved row, by its text in order: each saved row of the same words takes the next
  // unplaced one at the saved position.
  const savedKeys = new Set(saved.map(entry => entry.key)), narrated = new Map<string, RestorableEntry[]>();
  for (const entry of live) if (entry.commentary && typeof entry.content === 'string' && !savedKeys.has(entry.key)) narrated.set(entry.content.trim(), [...(narrated.get(entry.content.trim()) ?? []), entry]);
  // Only the newest narration can be the reply still streaming.
  const streaming = liveText.trim(), newest = saved.map(entry => Boolean(entry.commentary)).lastIndexOf(true);
  const merged: RestorableEntry[] = [], placed = new Set<RestorableEntry>();
  for (const [index, entry] of saved.entries()) {
    const text = entry.commentary ? (entry.content as string).trim() : '';
    const shown = byKey.get(entry.key) ?? (text ? narrated.get(text)?.find(item => !placed.has(item)) : undefined);
    // Still streaming in the reply: not a step yet.
    if (!shown && text && index === newest && text === streaming) continue;
    if (shown && placed.has(shown)) continue;
    merged.push(shown ?? entry); placed.add(shown ?? entry);
  }
  for (const entry of live) if (!placed.has(entry)) merged.push(entry);
  return merged.length === live.length && merged.every((entry, index) => entry === live[index]) ? live as T[] : merged;
}

/** True when the saved tail holds the tool under live key `key` (`tool:<id>`). */
export const savedHasTool = (tail: readonly SavedRow[], key: string): boolean => savedActivity(tail).some(entry => entry.key === key);
