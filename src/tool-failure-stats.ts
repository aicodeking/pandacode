import { decodeToolActivity } from './tool-activity.ts';
import { fieldsOf } from './tool-names.ts';
import { clip, shellCommand, toolBlocked, toolFailed, traceKind, type Tool } from './tool-trace.ts';

/** Local, on-device tallies of what tool calls ran, failed and were refused, per tool (shell calls per first
 *  command token, `git`, `npm`): `toolStats()` reads them, `resetToolStats()` clears them. Nothing leaves the app. */
export type ToolStat = {
  key: string; label: string; kind: string;
  runs: number; failures: number; blocked: number;
  lastError?: string; lastErrorAt?: number; lastRunAt: number;
  days: { day: string; runs: number; failures: number }[];
};

const STORE_KEY = 'pandacode.tool-failure-stats.v1';
const KEEP_DAYS = 30;
const MAX_ENTRIES = 300;
const SEEN_LIMIT = 5000;
const ERROR_CHARS = 200;

let store: Map<string, ToolStat> | undefined;
/** Fingerprints of the terminal calls already counted, so a replayed record never tallies twice. */
const seen = new Set<string>();

const today = (): string => new Date().toISOString().slice(0, 10);

function isStat(value: unknown): value is ToolStat {
  if (!value || typeof value !== 'object') return false;
  const stat = value as Partial<ToolStat>;
  return typeof stat.key === 'string' && typeof stat.label === 'string' && typeof stat.kind === 'string'
    && typeof stat.runs === 'number' && typeof stat.failures === 'number' && typeof stat.blocked === 'number'
    && typeof stat.lastRunAt === 'number' && Array.isArray(stat.days);
}

/** Loaded lazily, so the module stays inert until a call is counted (and importable where storage is absent). */
function load(): Map<string, ToolStat> {
  if (store) return store;
  store = new Map();
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORE_KEY) ?? '');
    if (Array.isArray(parsed)) for (const stat of parsed) if (isStat(stat)) { pruneDays(stat); store.set(stat.key, stat); }
  } catch { /* nothing saved yet, or something unreadable: start empty */ }
  return store;
}

function save(): void {
  if (!store) return;
  try { localStorage.setItem(STORE_KEY, JSON.stringify([...store.values()])); } catch { /* storage full or absent */ }
}

/** A day older than the 30-day window's first day, so every kept day is within it. */
function pruneDays(stat: ToolStat): void {
  const cutoff = new Date(Date.now() - (KEEP_DAYS - 1) * 86_400_000).toISOString().slice(0, 10);
  stat.days = stat.days.filter(entry => typeof entry?.day === 'string' && entry.day >= cutoff).sort((a, b) => a.day < b.day ? -1 : 1);
}

/** One FNV-1a word: a compact stand-in for the (up to 20 KB) recorded text, for dedupe keys only. */
function hashOf(value: string): string {
  let hash = 0x811c9dc5;
  for (let at = 0; at < value.length; at++) { hash ^= value.charCodeAt(at); hash = Math.imul(hash, 0x01000193); }
  return (hash >>> 0).toString(36);
}

/** What makes one terminal call the same again: its id when the record has one, its whole shape otherwise. */
function dedupeKey(tool: Tool): string {
  const id = (tool as { id?: unknown }).id;
  return typeof id === 'string' && id ? `id:${id}\0${tool.status}`
    : `fp:${tool.name}\0${tool.status}\0${tool.input.length}\0${tool.output.length}\0${hashOf(tool.input)}\0${hashOf(tool.output)}`;
}

function noteSeen(key: string): void {
  if (seen.size >= SEEN_LIMIT) for (const first of seen) { seen.delete(first); break; }
  seen.add(key);
}

/** The 300th entry's newest competition: whoever ran longest ago gives up its place. */
function evict(stats: Map<string, ToolStat>): void {
  while (stats.size > MAX_ENTRIES) {
    let oldest: ToolStat | undefined;
    for (const stat of stats.values()) if (!oldest || stat.lastRunAt < oldest.lastRunAt) oldest = stat;
    if (!oldest) break;
    stats.delete(oldest.key);
  }
}

/** Count one settled call (a completed or failed one; a running record is not an outcome yet). Seen calls return at once. */
export function recordTool(tool: Tool): void {
  if (tool.status === 'running') return;
  const mark = dedupeKey(tool);
  if (seen.has(mark)) return;
  noteSeen(mark);
  const kind = traceKind(tool);
  const command = kind === 'shell' ? shellCommand(tool.input, fieldsOf(tool.input)).split(/\s/, 1)[0] ?? '' : '';
  const key = command || tool.name || kind;
  const blocked = toolBlocked(tool);
  const failed = toolFailed(tool) && !blocked;
  const stats = load();
  const stat = stats.get(key) ?? { key, label: command ? `${tool.name || kind} · ${command}` : tool.name || kind, kind, runs: 0, failures: 0, blocked: 0, lastRunAt: 0, days: [] };
  stats.set(key, stat);
  const now = Date.now();
  stat.runs++;
  if (failed) { stat.failures++; stat.lastError = clip(tool.output, ERROR_CHARS); stat.lastErrorAt = now; }
  if (blocked) stat.blocked++;
  stat.lastRunAt = now;
  const day = today();
  const bucket = stat.days.find(entry => entry.day === day) ?? stat.days[stat.days.push({ day, runs: 0, failures: 0 }) - 1];
  bucket.runs++;
  if (failed) bucket.failures++;
  pruneDays(stat);
  evict(stats);
  save();
}

/** Decode a saved record and count it when settled; undecodable or still-running content is ignored. */
export function recordToolFromContent(content: string): void {
  const tool = decodeToolActivity(content);
  if (tool) recordTool(tool);
}

/** Most failing first, then busiest: what the reader would want to look at. */
export function toolStats(): ToolStat[] {
  return [...load().values()].sort((a, b) => b.failures - a.failures || b.runs - a.runs);
}

export function resetToolStats(): void {
  store = new Map();
  seen.clear();
  save();
}
