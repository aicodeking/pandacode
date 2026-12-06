import { decodeToolActivity } from './tool-activity.ts';
import { fieldsOf } from './tool-names.ts';
import { cleanOutput, exitCode, shellCommand, toolBlocked, toolFailed, traceKind, type Tool, type TraceKind } from './tool-trace.ts';

/** Local, on-device tallies of what tool calls ran, failed and were refused, per tool category or known shell program: `toolStats()` reads them, `resetToolStats()` clears them. Nothing leaves the app. */
export type ToolStat = {
  key: string; label: string; kind: string;
  runs: number; failures: number; blocked: number;
  lastError?: string; lastErrorAt?: number; lastRunAt: number;
  days: { day: string; runs: number; failures: number }[];
};

const STORE_KEY = 'pandacode.tool-failure-stats.v1';
const KEEP_DAYS = 30;
const SEEN_LIMIT = 5000;
const SHELL_PROGRAMS = new Set(['brew', 'bun', 'cargo', 'curl', 'docker', 'find', 'gh', 'git', 'go', 'grep', 'make', 'node', 'npm', 'npx', 'pnpm', 'python', 'python3', 'rg', 'ruby', 'uv', 'uvx', 'yarn']);
const TOOL_LABELS: Readonly<Record<TraceKind, string>> = {
  shell: 'Shell', read: 'Read', image: 'Image', edit: 'Edit', write: 'Write', search: 'Search', web: 'Web search',
  fetch: 'Fetch', todo: 'Tasks', agent: 'Agent', skill: 'Skill', mcp: 'MCP', tool: 'Other tool',
};
function safeError(error: unknown): error is string {
  return typeof error === 'string' && (error === 'Tool failed' || /^Exit code -?[0-9]{1,3}$/.test(error));
}

function identity(kind: TraceKind, executable = ''): Pick<ToolStat, 'key' | 'label' | 'kind'> {
  const command = kind === 'shell' && SHELL_PROGRAMS.has(executable) ? executable : '';
  return { key: command || kind, label: command ? `Shell · ${command}` : TOOL_LABELS[kind], kind };
}

let store: Map<string, ToolStat> | undefined;
/** Fingerprints of the terminal calls already counted, so a replayed record never tallies twice. */
const seen = new Set<string>();

const today = (): string => new Date().toISOString().slice(0, 10);

function isStat(value: unknown): value is ToolStat {
  if (!value || typeof value !== 'object') return false;
  const stat = value as Partial<ToolStat>;
  return typeof stat.key === 'string' && typeof stat.label === 'string' && typeof stat.kind === 'string'
    && typeof stat.runs === 'number' && typeof stat.failures === 'number' && typeof stat.blocked === 'number'
    && Number.isFinite(stat.lastRunAt) && (stat.lastErrorAt === undefined || Number.isFinite(stat.lastErrorAt)) && Array.isArray(stat.days);
}

/** Rewrite older tallies with canonical identifiers and error codes before using them. */
function load(): Map<string, ToolStat> {
  if (store) return store;
  store = new Map();
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORE_KEY) ?? '');
    if (Array.isArray(parsed)) {
      for (const stat of parsed) {
        if (!isStat(stat)) continue;
        const kind = Object.hasOwn(TOOL_LABELS, stat.kind) ? stat.kind as TraceKind : 'tool';
        const id = identity(kind, stat.key);
        const safe = store.get(id.key) ?? { ...id, runs: 0, failures: 0, blocked: 0, lastRunAt: 0, days: [] };
        safe.runs += stat.runs;
        safe.failures += stat.failures;
        safe.blocked += stat.blocked;
        safe.lastRunAt = Math.max(safe.lastRunAt, stat.lastRunAt);
        if (stat.failures && (stat.lastErrorAt ?? 0) >= (safe.lastErrorAt ?? 0)) {
          safe.lastError = safeError(stat.lastError) ? stat.lastError : 'Tool failed';
          safe.lastErrorAt = stat.lastErrorAt;
        }
        pruneDays(stat);
        for (const entry of stat.days) {
          const bucket = safe.days.find(day => day.day === entry.day);
          if (bucket) { bucket.runs += entry.runs; bucket.failures += entry.failures; }
          else safe.days.push(entry);
        }
        store.set(id.key, safe);
      }
      save();
    }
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
  const last = today();
  stat.days = stat.days
    .filter(entry => typeof entry?.day === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(entry.day) &&
      entry.day >= cutoff && entry.day <= last && Number.isSafeInteger(entry.runs) && Number.isSafeInteger(entry.failures))
    .map(({ day, runs, failures }) => ({ day, runs, failures }))
    .sort((a, b) => a.day.localeCompare(b.day));
}

/** One FNV-1a word: a compact stand-in for the (up to 20 KB) recorded text, for dedupe keys only. */
function hashOf(value: string): string {
  let hash = 0x811c9dc5;
  for (let at = 0; at < value.length; at++) { hash ^= value.charCodeAt(at); hash = Math.imul(hash, 0x01000193); }
  return (hash >>> 0).toString(36);
}

/** What makes one terminal call the same again: its id when the record has one, its whole shape otherwise. */
function dedupeKey(tool: Tool, sessionId?: string): string {
  const id = (tool as { id?: unknown }).id;
  return JSON.stringify(typeof id === 'string' && id
    ? [sessionId, id]
    : [sessionId, hashOf(tool.name), tool.status, tool.input.length, tool.output.length, hashOf(tool.input), hashOf(tool.output)]);
}

function noteSeen(key: string): void {
  if (seen.size >= SEEN_LIMIT) for (const first of seen) { seen.delete(first); break; }
  seen.add(key);
}

/** Count one settled call (a completed or failed one; a running record is not an outcome yet). Seen calls return at once. */
export function recordTool(tool: Tool, sessionId?: string): void {
  if (tool.status === 'running') return;
  const mark = dedupeKey(tool, sessionId);
  if (seen.has(mark)) return;
  noteSeen(mark);
  const kind = traceKind(tool);
  const command = kind === 'shell' ? shellCommand(tool.input, fieldsOf(tool.input)).split(/\s/, 1)[0] ?? '' : '';
  const id = identity(kind, command);
  const blocked = toolBlocked(tool);
  const failed = toolFailed(tool) && !blocked;
  const stats = load();
  const stat = stats.get(id.key) ?? { ...id, runs: 0, failures: 0, blocked: 0, lastRunAt: 0, days: [] };
  stats.set(id.key, stat);
  const now = Date.now();
  stat.runs++;
  if (failed) {
    const code = kind === 'shell' ? exitCode(cleanOutput(tool.output)).code : undefined;
    stat.failures++;
    stat.lastError = code !== undefined && Number.isInteger(code) && Math.abs(code) <= 999 && code !== 0 ? `Exit code ${code}`
      : 'Tool failed';
    stat.lastErrorAt = now;
  }
  if (blocked) stat.blocked++;
  stat.lastRunAt = now;
  const day = today();
  const bucket = stat.days.find(entry => entry.day === day) ?? stat.days[stat.days.push({ day, runs: 0, failures: 0 }) - 1];
  bucket.runs++;
  if (failed) bucket.failures++;
  pruneDays(stat);
  save();
}

/** Decode a saved record and count it when settled; undecodable or still-running content is ignored. */
export function recordToolFromContent(content: string, sessionId?: string): void {
  const tool = decodeToolActivity(content);
  if (tool) recordTool(tool, sessionId);
}

/** Most failing first, then busiest: what the reader would want to look at. */
export function toolStats(): ToolStat[] {
  const stats = [...load().values()];
  for (const stat of stats) pruneDays(stat);
  return stats.sort((a, b) => b.failures - a.failures || b.runs - a.runs);
}

export function resetToolStats(): void {
  store = new Map();
  seen.clear();
  save();
}

// Scrub legacy excerpts on browser startup, even if the user does not open Tool health.
if (typeof window !== 'undefined') load();
