import { t } from './i18n.ts';
/* Token saver: per-thread guidance that makes agents spend fewer tokens. Packs are
 * short, benchmarked or well-understood instructions sent as a folded context block
 * with a message — only when they change, and as an occasional reminder — so every
 * harness gets them and they don't cost more than they save.
 *
 * A pack that leans on a local tool declares `needs`; detection lives in `saver-tools.ts`
 * and `src-tauri/src/token_saver.rs`, so adding a tool touches one row in each. A pack
 * carries its own guidance, savings share, optional model gate and optional saved switch,
 * so the panel renders any tool without tool-specific branches.
 *
 * Caveman Full is caveman-micro (MIT, kuba-guzik/caveman-micro), the 85-token distillation
 * of Caveman (Apache-2.0, JuliusBrussee/caveman); Lite and Ultra and the exceptions follow
 * Caveman's own rules. Savings figures are the projects' published benchmarks or estimates. */

import { toolInfo, type ToolId, type Tools } from './saver-tools.ts';

export type PackId = 'caveman' | 'lean-code' | 'quiet-tools' | 'rtk' | 'gortex' | 'pxpipe';
export type Level = 'lite' | 'full' | 'ultra';

/** What a pack sees when it decides whether it applies and what it says. */
export type PackContext = {
  level: Level;
  tools: Tools;
  /** The thread's provider and model, when the panel knows them. */
  model: { provider: string; model: string } | null;
  /** Models of eligible workers in the thread, when the panel knows them. */
  workerModels?: { provider: string; model: string }[] | null;
  /** Saved per-pack switches, keyed by pack id. */
  prefs: Record<string, boolean>;
};

export type Pack = {
  id: PackId;
  title: string;
  summary: string;
  saves: string;
  source: string;
  /** The optional tool this pack leans on; without it the pack stays inert. */
  needs?: ToolId;
  /** The guidance it adds to the folded block. */
  guidance: string | ((context: PackContext) => string);
  /** Share of tokens it can save, for the meter; savings compound, they don't add. */
  share: number | ((level: Level) => number);
  /** A second gate beyond its tool: a model that cannot read the output, say. */
  eligible?: (context: PackContext) => boolean;
  /** Why `eligible` said no, for the row's tooltip. */
  blockedReason?: string;
  /** A saved on/off switch shown under the list; off marks this pack skipped. */
  setting?: { label: string; default: boolean };
};

export type ThreadSaver = { packs: PackId[]; level: Level; sentKey?: string; turns?: number; /** When the current configuration was last sent, for measured usage. */ changedAt?: number };
type Store = { defaults: ThreadSaver | null; threads: Record<string, ThreadSaver>; prefs: Record<string, boolean> };

const CAVEMAN: Record<Level, string> = {
  lite: 'Answer first. No greeting, preamble, recap, or offers of further help. Short sentences in normal grammar. Keep every technical detail, path, number and error exact.',
  full: [
    'Respond like smart caveman. Cut all filler, keep technical substance.',
    '- Drop articles (a, an, the), filler (just, really, basically, actually).',
    '- Drop pleasantries (sure, certainly, happy to).',
    '- No hedging. Fragments fine. Short synonyms.',
    '- Technical terms stay exact. Code blocks unchanged.',
    '- Pattern: [thing] [action] [reason]. [next step].',
  ].join('\n'),
  ultra: [
    'Telegraphic. Answer first, then reason, then next step. Drop articles, connectives and pleasantries.',
    '- One point per line; lists over prose. Code, diffs and commands over explanation.',
    '- No text between routine tool calls; one line per phase, one result line at the end.',
    '- Never drop not/never/no/only. Code, paths, numbers and errors stay verbatim.',
  ].join('\n'),
};
const EXCEPTIONS = 'Use plain full sentences for security warnings, irreversible actions, ordered steps, questions to the user, and anything written to files, commits, PRs or docs.';

export const PACKS: Pack[] = [
  {
    id: 'caveman', title: 'Caveman', summary: 'Terse replies: answer first, no filler, every technical fact kept.', saves: '15–65% of replies', source: 'caveman · caveman-micro benchmarks',
    share: level => level === 'lite' ? 0.12 : level === 'full' ? 0.25 : 0.35,
    guidance: context => `${CAVEMAN[context.level]}\n\n${EXCEPTIONS}`,
  },
  { id: 'lean-code', title: 'Lean code', summary: 'Least code that works: reuse what exists, no speculative extras, diffs not whole files.', saves: '~20–40% of code output (est.)', source: 'YAGNI, as in ponytail and Chisle', share: 0.12, guidance: 'Write the least code that fully solves the task. Reuse existing helpers, the standard library and platform features before adding code or dependencies. No speculative abstractions, options or unrequested features. No new comments or docs unless asked. In chat, show changed lines with minimal context, not whole files.' },
  { id: 'quiet-tools', title: 'Quiet tools', summary: 'Targeted searches, line ranges, quiet flags, no re-reading files.', saves: '~20–50% of tool input (est.)', source: 'context hygiene', share: 0.15, guidance: 'Keep tool output small. Search with targeted patterns (rg -n pattern path, rg -l) instead of listing or dumping trees. Read only the line ranges you need; do not re-read a file you already read unless it changed. Use quiet flags (git --no-pager, -q, --silent) and cap long output with head or tail. Run the tests closest to the change before the full suite.' },
  {
    id: 'rtk', title: 'RTK compression', summary: 'Runs commands through rtk, which compresses their output before the agent reads it.', saves: '60–90% of command output', source: 'rtk-ai/rtk', needs: 'rtk', share: 0.2,
    guidance: 'rtk is installed and compresses command output. Prefix shell commands with rtk: rtk git status, rtk git diff, rtk git log, rtk ls, rtk read <file>, rtk grep <pattern>, rtk find, and test runners such as rtk npm test or rtk cargo test. If rtk rejects a command, run it plainly.',
  },
  {
    id: 'gortex', title: 'Gortex graph', summary: 'Asks a local code graph for symbols, callers and blast radius instead of reading files.', saves: 'up to ~50× fewer tokens per lookup', source: 'zzet/gortex', needs: 'gortex', share: 0.2,
    guidance: 'Gortex has indexed this repository into a local code graph. Ask the graph instead of reading files: use its MCP tools (explore, search, relations, trace, analyze) for symbols, callers, imports and blast radius in one call, then read only the file ranges it names. If the graph is missing or stale, run `gortex index .`; fall back to rg or ast-grep when Gortex is not wired into this agent.',
  },
  {
    id: 'pxpipe', title: 'pxpipe images', summary: 'Renders bulky reads to dense PNG pages, so the agent reads images instead of long text.', saves: '~50–80% of bulky reads (est.)', source: 'teamchong/pxpipe · offline export', needs: 'pxpipe', share: 0.2,
    blockedReason: 'Requires a supported thread model or an active worker with one (Fable, Gemini 4 / 3.6–3.8 Flash).',
    setting: { label: 'Enable pxpipe on supported models', default: true },
    eligible: context => [context.model, ...(context.workerModels ?? [])].some(supportsPxpipe),
    // The bare command name: an absolute path would leak the user's home folder into every
    // harness transcript and break on any machine (or Connect viewer) where it differs.
    guidance: context => supportsPxpipe(context.model) ? [
      'pxpipe is installed. It renders bulky text to dense PNG pages; an image costs tokens by its pixels, not by how much text it holds.',
      'Before reading a large file, folder, log or diff, run `pxpipe export <path>`. It prints a folder holding page-*.png, factsheet.txt and prompt.txt.',
      'Read factsheet.txt first, then Read the page-*.png images instead of the source text.',
      'Keep small files, exact identifiers and recent context as text, and fall back to reading the file if a page is unreadable.',
    ].join('\n') : 'pxpipe is installed. Only workers with supported models (Fable, Gemini 4 or Gemini 3.6–3.8 Flash) should use it. For bulky reads assigned to them, tell those workers to run `pxpipe export <path>`, read factsheet.txt and then read the page-*.png images. Read source text directly for your own work and for other workers.',
  },
];

const supportsPxpipe = (model: PackContext['model']): boolean => Boolean(model && readsImagePages(model.provider, model.model));

/** Whether a provider/model reads pxpipe's dense image pages at full fidelity. */
export function readsImagePages(provider: string, model: string): boolean {
  if (provider === 'grok' || provider === 'zcode') return false;
  if (provider === 'claude') return /fable/i.test(model);
  if (provider === 'antigravity') return /gemini-(?:4|3\.[678]-flash)/i.test(model);
  return false;
}
export const LEVELS: { id: Level; label: string; hint: string }[] = [
  { id: 'lite', label: t('Lite'), hint: t('Brief, normal grammar') },
  { id: 'full', label: t('Full'), hint: t('Caveman voice') },
  { id: 'ultra', label: t('Ultra'), hint: t('Telegraphic') },
];

const KEY = 'pandacode.tokenSaver';
/** Guidance is restated this many messages after it was last sent, so long threads keep it. */
export const REMIND_EVERY = 8;
export const HEADER = 'Response style (PandaCode token saver';

function read(): Store {
  try {
    const value = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (value && typeof value === 'object') return { defaults: value.defaults ?? null, threads: value.threads ?? {}, prefs: value.prefs && typeof value.prefs === 'object' ? value.prefs : {} };
  } catch { /* Start fresh. */ }
  return { defaults: null, threads: {}, prefs: {} };
}
function write(store: Store): void {
  try { localStorage.setItem(KEY, JSON.stringify(store)); } catch { /* This session keeps it. */ }
}
const valid = (packs: unknown): PackId[] => Array.isArray(packs) ? PACKS.map(pack => pack.id).filter(id => packs.includes(id)) : [];

/** A thread's saver; a new thread starts from the saved default, if any. */
export function threadSaver(sessionId: string): ThreadSaver {
  const store = read(), saved = store.threads[sessionId] ?? store.defaults ?? { packs: [], level: 'full' };
  return { ...saved, packs: valid(saved.packs), level: LEVELS.some(level => level.id === saved.level) ? saved.level : 'full', changedAt: typeof saved.changedAt === 'number' ? saved.changedAt : undefined };
}
export function updateThread(sessionId: string, patch: Partial<Pick<ThreadSaver, 'packs' | 'level'>>): ThreadSaver {
  const store = read(), next = { ...threadSaver(sessionId), ...patch };
  write({ ...store, threads: { ...store.threads, [sessionId]: next } });
  return next;
}
export function defaults(): ThreadSaver | null { return read().defaults; }
export function setDefaults(value: ThreadSaver | null): void {
  const store = read();
  write({ ...store, defaults: value && { packs: valid(value.packs), level: value.level } });
}

/** Every saved pack switch, as stored; a pack's own default applies when it has no entry. */
export function savedPrefs(): Record<string, boolean> { return read().prefs; }
/** A pack's saved switch, falling back to its declared default (on). */
export function packEnabled(id: PackId): boolean {
  const pack = PACKS.find(item => item.id === id);
  return read().prefs[id] ?? pack?.setting?.default ?? true;
}
export function setPackEnabled(id: PackId, on: boolean): void {
  const store = read();
  write({ ...store, prefs: { ...store.prefs, [id]: on } });
}

/** Whether a pack can work here: its saved switch is on, its tool is installed, and it has no other objection. */
export function packAvailable(id: PackId, context: PackContext): boolean {
  const pack = PACKS.find(item => item.id === id);
  if (!pack) return false;
  if (!(context.prefs[id] ?? pack.setting?.default ?? true)) return false;
  if (pack.needs && !toolInfo(context.tools, pack.needs)?.installed) return false;
  return !pack.eligible || pack.eligible(context);
}

/** The packs that can work here, in the stored order. */
export function availablePacks(packs: PackId[], context: PackContext): PackId[] {
  return packs.filter(id => packAvailable(id, context));
}

/** The guidance for a set of packs, or an explicit switch-off. */
export function guidance(packs: PackId[], context: PackContext): string {
  const active = availablePacks(packs, context);
  if (!active.length) return `${HEADER}): off. Answer in your normal style again.`;
  const lines = active.map(id => { const pack = PACKS.find(item => item.id === id)!; return typeof pack.guidance === 'function' ? pack.guidance(context) : pack.guidance; });
  return `${HEADER}, applies to this whole thread until changed; reader pays per token):\n${lines.join('\n\n')}`;
}

/**
 * The block to append to an outgoing message, or '' when nothing needs saying: guidance
 * goes out when it changes, on a thread's first message, and every REMIND_EVERY messages.
 */
export function contextFor(sessionId: string, context: PackContext): string {
  const saver = threadSaver(sessionId);
  const active = availablePacks(saver.packs, context);
  const delegatedPxpipe = active.includes('pxpipe') && !supportsPxpipe(context.model);
  const key = active.length ? `${active.join(',')}:${saver.level}${delegatedPxpipe ? ':workers' : ''}` : '';
  const turns = (saver.turns ?? 0) + 1;
  const changed = key !== (saver.sentKey ?? '');
  const due = Boolean(key) && (changed || turns >= REMIND_EVERY);
  const store = read();
  write({ ...store, threads: { ...store.threads, [sessionId]: { ...saver, sentKey: key, turns: due || changed ? 0 : turns, ...(changed && { changedAt: Date.now() }) } } });
  if (!changed && !due) return '';
  return `\n\n${guidance(saver.packs, { ...context, level: saver.level })}`;
}

/** Rough combined share of tokens saved, for the meter: savings compound, they don't add. */
export function estimate(packs: PackId[], context: PackContext): number {
  const kept = availablePacks(packs, context).reduce((left, id) => {
    const pack = PACKS.find(item => item.id === id)!;
    const share = typeof pack.share === 'function' ? pack.share(context.level) : pack.share;
    return left * (1 - share);
  }, 1);
  return Math.round((1 - kept) * 100);
}

/** Share of the context window at which the panel offers to tighten a thread's saver. */
export const CONTEXT_TIGHTEN_AT = 0.75;

/** What Tighten applies in one click: packs to add, and Ultra when the level is below it. */
export type Tighten = { addPacks: PackId[]; level?: Level };

/** The tightening to offer once a thread's context is mostly full, or null when nothing is left or the window is unknown. */
export function suggestion(packs: PackId[], level: Level, usage: { usedTokens: number; contextWindow?: number | null } | null | undefined): Tighten | null {
  if (!usage?.contextWindow || usage.usedTokens / usage.contextWindow < CONTEXT_TIGHTEN_AT) return null;
  const addPacks = (['caveman', 'quiet-tools'] as PackId[]).filter(id => !packs.includes(id));
  const nextLevel = level !== 'ultra' ? 'ultra' as Level : undefined;
  if (!addPacks.length && !nextLevel) return null;
  return { addPacks, ...(nextLevel && { level: nextLevel }) };
}
